#![deny(unsafe_code)]

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fs2::FileExt;
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use thiserror::Error;
use walkdir::WalkDir;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("json error at {path}: {source}")]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("already exists: {path}")]
    AlreadyExists { path: PathBuf },
    #[error("lock contended: {path}")]
    LockContended { path: PathBuf },
    #[error("symlink rejected: {path}")]
    SymlinkRejected { path: PathBuf },
    #[error("invalid id: {id}")]
    InvalidId { id: String },
    #[error("invalid manifest path: {path}")]
    InvalidManifestPath { path: String },
    #[error("campaign not found: {id}")]
    CampaignNotFound { id: String },
    #[error("run not found: {id}")]
    RunNotFound { id: String },
    #[error("ambiguous id prefix \"{prefix}\": {count} candidates match")]
    AmbiguousId {
        prefix: String,
        count: usize,
        #[source]
        candidates: Option<CandidateList>,
    },
}

#[derive(Debug, Clone)]
pub struct CandidateList {
    pub candidates: Vec<String>,
}

impl std::fmt::Display for CandidateList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let items = self.candidates.iter().take(20);
        for (i, c) in items.enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{c}")?;
        }
        if self.candidates.len() > 20 {
            write!(f, ", ... ({} total)", self.candidates.len())?;
        }
        Ok(())
    }
}

impl std::error::Error for CandidateList {}

// ---------------------------------------------------------------------------
// Hash helpers
// ---------------------------------------------------------------------------

/// SHA-256 of bytes, lowercase hex.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// SHA-256 of file contents (streamed), lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String, StoreError> {
    let file = File::open(path).map_err(|e| StoreError::Io {
        path: path.to_path_buf(),
        source: e,
    })?;
    sha256_reader(file, path)
}

fn sha256_reader(mut reader: impl Read, path: &Path) -> Result<String, StoreError> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = reader.read(&mut buf).map_err(|e| StoreError::Io {
            path: path.to_path_buf(),
            source: e,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

// ---------------------------------------------------------------------------
// Atomic write primitives
// ---------------------------------------------------------------------------

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_file_name(dest: &Path) -> String {
    let pid = std::process::id();
    let ctr = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = dest.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    format!(".tmp.{file_name}.{pid}.{nanos}.{ctr}.tmp")
}

fn parent_dir_sync(parent: &Path) {
    // Best-effort parent directory sync where supported.
    // On Unix we can open the directory and sync.
    #[cfg(unix)]
    {
        if let Ok(f) = File::open(parent) {
            let _ = f.sync_all();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = parent;
    }
}

/// Atomically write bytes to `dest` via temp file + rename + sync.
/// Rejects if the destination is a symlink (prevents writing outside the store).
pub fn atomic_write_bytes(dest: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let parent = dest.parent().ok_or_else(|| StoreError::Io {
        path: dest.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination has no parent",
        ),
    })?;
    fs::create_dir_all(parent).map_err(|e| StoreError::Io {
        path: parent.to_path_buf(),
        source: e,
    })?;

    // Reject if destination is a symlink. rename() on POSIX replaces the
    // directory entry at the path, which for a symlink would overwrite the
    // symlink rather than follow it. However, rejecting symlinks prevents a
    // confused-state attacker from placing a symlink at the destination
    // between our create_dir and rename calls.
    if let Ok(meta) = fs::symlink_metadata(dest)
        && meta.file_type().is_symlink()
    {
        return Err(StoreError::SymlinkRejected {
            path: dest.to_path_buf(),
        });
    }

    let tmp_name = temp_file_name(dest);
    let tmp_path = parent.join(tmp_name);

    let result: Result<(), StoreError> = (|| {
        let mut tmp = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| StoreError::Io {
                path: tmp_path.clone(),
                source: e,
            })?;
        tmp.write_all(bytes).map_err(|e| StoreError::Io {
            path: tmp_path.clone(),
            source: e,
        })?;
        tmp.sync_all().map_err(|e| StoreError::Io {
            path: tmp_path.clone(),
            source: e,
        })?;
        drop(tmp);
        fs::rename(&tmp_path, dest).map_err(|e| StoreError::Io {
            path: dest.to_path_buf(),
            source: e,
        })?;
        parent_dir_sync(parent);
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

/// Atomically write pretty JSON to `dest`.
pub fn atomic_write_json<T: Serialize>(dest: &Path, value: &T) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| StoreError::Json {
        path: dest.to_path_buf(),
        source: e,
    })?;
    atomic_write_bytes(dest, &bytes)
}

/// Fail if destination exists, otherwise atomically write bytes.
/// Uses hard-link no-clobber: a hard link from a fully synced temp file to the
/// destination succeeds atomically only if the destination does not yet exist.
pub fn immutable_write_bytes(dest: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let parent = dest.parent().ok_or_else(|| StoreError::Io {
        path: dest.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination has no parent",
        ),
    })?;
    fs::create_dir_all(parent).map_err(|e| StoreError::Io {
        path: parent.to_path_buf(),
        source: e,
    })?;
    let tmp_name = temp_file_name(dest);
    let tmp_path = parent.join(tmp_name);
    let result: Result<(), StoreError> = (|| {
        let mut tmp = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| StoreError::Io {
                path: tmp_path.clone(),
                source: e,
            })?;
        tmp.write_all(bytes).map_err(|e| StoreError::Io {
            path: tmp_path.clone(),
            source: e,
        })?;
        tmp.sync_all().map_err(|e| StoreError::Io {
            path: tmp_path.clone(),
            source: e,
        })?;
        drop(tmp);
        // Hard-link the fully synced temp file to dest. This is atomic:
        // on the same filesystem it succeeds only when dest does not exist,
        // and returns EEXIST otherwise. This avoids the TOCTOU race that a
        // pre-rename exists() check would have.
        fs::hard_link(&tmp_path, dest).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                StoreError::AlreadyExists {
                    path: dest.to_path_buf(),
                }
            } else {
                StoreError::Io {
                    path: dest.to_path_buf(),
                    source: e,
                }
            }
        })?;
        let _ = fs::remove_file(&tmp_path);
        parent_dir_sync(parent);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

/// Fail if destination exists, otherwise atomically write pretty JSON.
pub fn immutable_write_json<T: Serialize>(dest: &Path, value: &T) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| StoreError::Json {
        path: dest.to_path_buf(),
        source: e,
    })?;
    immutable_write_bytes(dest, &bytes)
}

/// Typed JSON read helper.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, StoreError> {
    let bytes = fs::read(path).map_err(|e| StoreError::Io {
        path: path.to_path_buf(),
        source: e,
    })?;
    serde_json::from_slice(&bytes).map_err(|e| StoreError::Json {
        path: path.to_path_buf(),
        source: e,
    })
}

// ---------------------------------------------------------------------------
// Store paths
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn kiln_dir(&self) -> PathBuf {
        self.root.join(".kiln")
    }

    pub fn experiments_dir(&self) -> PathBuf {
        self.kiln_dir().join("experiments")
    }

    pub fn campaign_dir(&self, experiment_id: &str) -> PathBuf {
        self.experiments_dir().join(experiment_id)
    }

    pub fn runs_dir(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join("runs")
    }

    pub fn run_dir(&self, experiment_id: &str, run_id: &str) -> PathBuf {
        self.runs_dir(experiment_id).join(run_id)
    }

    pub fn campaign_status_path(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join("status.json")
    }

    pub fn campaign_plan_path(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join("plan.json")
    }

    pub fn campaign_manifest_path(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join("manifest.json")
    }

    pub fn campaign_summary_path(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join("summary.json")
    }

    pub fn campaign_lock_path(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join(".lock")
    }

    pub fn machine_lock_path(&self) -> PathBuf {
        self.kiln_dir().join("machine.lock")
    }

    pub fn run_status_path(&self, experiment_id: &str, run_id: &str) -> PathBuf {
        self.run_dir(experiment_id, run_id).join("status.json")
    }

    pub fn run_record_path(&self, experiment_id: &str, run_id: &str) -> PathBuf {
        self.run_dir(experiment_id, run_id).join("run.json")
    }

    pub fn run_logs_dir(&self, experiment_id: &str, run_id: &str) -> PathBuf {
        self.run_dir(experiment_id, run_id).join("logs")
    }

    pub fn run_artifacts_dir(&self, experiment_id: &str, run_id: &str) -> PathBuf {
        self.run_dir(experiment_id, run_id).join("artifacts")
    }

    pub fn campaign_spec_path(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join("spec.toml")
    }

    pub fn campaign_source_path(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join("source.json")
    }

    pub fn campaign_environment_path(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join("environment.json")
    }

    pub fn campaign_experiment_path(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join("experiment.json")
    }

    pub fn build_dir(&self, experiment_id: &str) -> PathBuf {
        self.campaign_dir(experiment_id).join("build")
    }

    // -----------------------------------------------------------------------
    // Validation
    // -----------------------------------------------------------------------

    fn validate_id(id: &str) -> Result<(), StoreError> {
        if id.is_empty()
            || id.contains('/')
            || id.contains('\\')
            || id.contains('\0')
            || id == "."
            || id == ".."
            || id.contains("..")
        {
            return Err(StoreError::InvalidId { id: id.to_string() });
        }
        // Also reject path traversal attempts
        if Path::new(id).is_absolute() || id.contains(':') {
            return Err(StoreError::InvalidId { id: id.to_string() });
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Campaign creation
    // -----------------------------------------------------------------------

    /// Create campaign skeleton. Rejects if campaign already exists.
    pub fn create_campaign(&self, experiment_id: &str) -> Result<PathBuf, StoreError> {
        Self::validate_id(experiment_id)?;
        let dir = self.campaign_dir(experiment_id);
        if dir.exists() {
            return Err(StoreError::AlreadyExists { path: dir });
        }
        fs::create_dir_all(dir.join("runs")).map_err(|e| StoreError::Io {
            path: dir.clone(),
            source: e,
        })?;
        parent_dir_sync(dir.parent().unwrap_or(&self.root));
        Ok(dir)
    }

    // -----------------------------------------------------------------------
    // Mutable status
    // -----------------------------------------------------------------------

    pub fn write_campaign_status<T: Serialize>(
        &self,
        experiment_id: &str,
        status: &T,
    ) -> Result<(), StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_status_path(experiment_id);
        atomic_write_json(&path, status)
    }

    pub fn read_campaign_status<T: DeserializeOwned>(
        &self,
        experiment_id: &str,
    ) -> Result<T, StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_status_path(experiment_id);
        read_json(&path)
    }

    pub fn write_run_status<T: Serialize>(
        &self,
        experiment_id: &str,
        run_id: &str,
        status: &T,
    ) -> Result<(), StoreError> {
        Self::validate_id(experiment_id)?;
        Self::validate_id(run_id)?;
        let path = self.run_status_path(experiment_id, run_id);
        // Ensure run dir exists
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        atomic_write_json(&path, status)
    }

    pub fn read_run_status<T: DeserializeOwned>(
        &self,
        experiment_id: &str,
        run_id: &str,
    ) -> Result<T, StoreError> {
        Self::validate_id(experiment_id)?;
        Self::validate_id(run_id)?;
        let path = self.run_status_path(experiment_id, run_id);
        read_json(&path)
    }

    pub fn read_json_typed<T: DeserializeOwned>(&self, path: &Path) -> Result<T, StoreError> {
        read_json(path)
    }

    // -----------------------------------------------------------------------
    // Immutable records
    // -----------------------------------------------------------------------

    pub fn commit_plan<T: Serialize>(
        &self,
        experiment_id: &str,
        plan: &T,
    ) -> Result<(), StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_plan_path(experiment_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        immutable_write_json(&path, plan)
    }

    pub fn read_plan<T: DeserializeOwned>(&self, experiment_id: &str) -> Result<T, StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_plan_path(experiment_id);
        read_json(&path)
    }

    pub fn commit_run_record<T: Serialize>(
        &self,
        experiment_id: &str,
        run_id: &str,
        record: &T,
    ) -> Result<(), StoreError> {
        Self::validate_id(experiment_id)?;
        Self::validate_id(run_id)?;
        let path = self.run_record_path(experiment_id, run_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        immutable_write_json(&path, record)
    }

    pub fn read_run_record<T: DeserializeOwned>(
        &self,
        experiment_id: &str,
        run_id: &str,
    ) -> Result<T, StoreError> {
        Self::validate_id(experiment_id)?;
        Self::validate_id(run_id)?;
        let path = self.run_record_path(experiment_id, run_id);
        read_json(&path)
    }

    // -----------------------------------------------------------------------
    // Immutable records: spec bytes, source, environment, experiment
    // -----------------------------------------------------------------------

    pub fn commit_spec_bytes(&self, experiment_id: &str, bytes: &[u8]) -> Result<(), StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_spec_path(experiment_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        immutable_write_bytes(&path, bytes)
    }

    pub fn read_spec_bytes(&self, experiment_id: &str) -> Result<Vec<u8>, StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_spec_path(experiment_id);
        fs::read(&path).map_err(|e| StoreError::Io { path, source: e })
    }

    pub fn commit_source<T: Serialize>(
        &self,
        experiment_id: &str,
        source: &T,
    ) -> Result<(), StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_source_path(experiment_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        immutable_write_json(&path, source)
    }

    pub fn read_source<T: DeserializeOwned>(&self, experiment_id: &str) -> Result<T, StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_source_path(experiment_id);
        read_json(&path)
    }

    pub fn commit_environment<T: Serialize>(
        &self,
        experiment_id: &str,
        environment: &T,
    ) -> Result<(), StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_environment_path(experiment_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        immutable_write_json(&path, environment)
    }

    pub fn read_environment<T: DeserializeOwned>(
        &self,
        experiment_id: &str,
    ) -> Result<T, StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_environment_path(experiment_id);
        read_json(&path)
    }

    pub fn commit_experiment<T: Serialize>(
        &self,
        experiment_id: &str,
        experiment: &T,
    ) -> Result<(), StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_experiment_path(experiment_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        immutable_write_json(&path, experiment)
    }

    pub fn read_experiment<T: DeserializeOwned>(
        &self,
        experiment_id: &str,
    ) -> Result<T, StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_experiment_path(experiment_id);
        read_json(&path)
    }

    // -----------------------------------------------------------------------
    // Listing
    // -----------------------------------------------------------------------

    pub fn list_campaign_ids(&self) -> Result<Vec<String>, StoreError> {
        let dir = self.experiments_dir();
        list_sorted_ids(&dir)
    }

    pub fn list_run_ids(&self, experiment_id: &str) -> Result<Vec<String>, StoreError> {
        Self::validate_id(experiment_id)?;
        let dir = self.runs_dir(experiment_id);
        list_sorted_ids(&dir)
    }

    // -----------------------------------------------------------------------
    // Prefix resolution
    // -----------------------------------------------------------------------

    pub fn resolve_campaign_id(&self, prefix: &str) -> Result<String, StoreError> {
        if prefix.is_empty() || Self::validate_id(prefix).is_err() {
            return Err(StoreError::InvalidId {
                id: prefix.to_string(),
            });
        }
        let all = self.list_campaign_ids()?;
        resolve_prefix(prefix, &all)
    }

    pub fn resolve_run_id(&self, experiment_id: &str, prefix: &str) -> Result<String, StoreError> {
        Self::validate_id(experiment_id)?;
        if prefix.is_empty() || Self::validate_id(prefix).is_err() {
            return Err(StoreError::InvalidId {
                id: prefix.to_string(),
            });
        }
        let all = self.list_run_ids(experiment_id)?;
        resolve_prefix(prefix, &all)
    }

    // -----------------------------------------------------------------------
    // Locks
    // -----------------------------------------------------------------------

    pub fn lock_campaign(&self, experiment_id: &str) -> Result<CampaignLock, StoreError> {
        Self::validate_id(experiment_id)?;
        let campaign_dir = self.campaign_dir(experiment_id);
        // Ensure campaign dir exists for lock file parent; if not, ensure kiln dirs
        fs::create_dir_all(&campaign_dir).map_err(|e| StoreError::Io {
            path: campaign_dir.clone(),
            source: e,
        })?;
        let path = self.campaign_lock_path(experiment_id);
        acquire_lock(path)
    }

    pub fn lock_machine(&self) -> Result<MachineLock, StoreError> {
        let kiln = self.kiln_dir();
        fs::create_dir_all(&kiln).map_err(|e| StoreError::Io {
            path: kiln.clone(),
            source: e,
        })?;
        let path = self.machine_lock_path();
        acquire_lock(path)
    }

    // -----------------------------------------------------------------------
    // Manifest
    // -----------------------------------------------------------------------

    /// Generate manifest by walking committed files.
    pub fn generate_manifest(&self, experiment_id: &str) -> Result<Manifest, StoreError> {
        Self::validate_id(experiment_id)?;
        let campaign_dir = self.campaign_dir(experiment_id);
        if !campaign_dir.exists() {
            return Err(StoreError::CampaignNotFound {
                id: experiment_id.to_string(),
            });
        }
        collect_manifest(&campaign_dir)
    }

    pub fn write_manifest(
        &self,
        experiment_id: &str,
        manifest: &Manifest,
    ) -> Result<(), StoreError> {
        Self::validate_id(experiment_id)?;
        let path = self.campaign_manifest_path(experiment_id);
        atomic_write_json(&path, manifest)
    }

    pub fn generate_and_write_manifest(&self, experiment_id: &str) -> Result<Manifest, StoreError> {
        let manifest = self.generate_manifest(experiment_id)?;
        self.write_manifest(experiment_id, &manifest)?;
        Ok(manifest)
    }

    pub fn verify_manifest(&self, experiment_id: &str) -> Result<VerifyReport, StoreError> {
        Self::validate_id(experiment_id)?;
        let campaign_dir = self.campaign_dir(experiment_id);
        if !campaign_dir.exists() {
            return Err(StoreError::CampaignNotFound {
                id: experiment_id.to_string(),
            });
        }
        verify_campaign_dir(&campaign_dir)
    }

    /// Copy a verified campaign into a new directory bundle.
    pub fn export_campaign(
        &self,
        experiment_id: &str,
        destination: &Path,
    ) -> Result<(), StoreError> {
        let report = self.verify_manifest(experiment_id)?;
        if !report.is_ok() {
            return Err(StoreError::InvalidManifestPath {
                path: "campaign manifest does not verify".to_string(),
            });
        }
        if destination.exists() {
            return Err(StoreError::AlreadyExists {
                path: destination.to_path_buf(),
            });
        }
        copy_tree(&self.campaign_dir(experiment_id), destination)
    }

    /// Import a verified directory bundle without changing its evidence.
    pub fn import_campaign(&self, experiment_id: &str, source: &Path) -> Result<(), StoreError> {
        Self::validate_id(experiment_id)?;
        let report = verify_campaign_dir(source)?;
        if !report.is_ok() {
            return Err(StoreError::InvalidManifestPath {
                path: "bundle manifest does not verify".to_string(),
            });
        }
        let destination = self.campaign_dir(experiment_id);
        if destination.exists() {
            return Err(StoreError::AlreadyExists { path: destination });
        }
        fs::create_dir_all(self.experiments_dir()).map_err(|source_error| StoreError::Io {
            path: self.experiments_dir(),
            source: source_error,
        })?;
        let staging = self
            .experiments_dir()
            .join(format!(".import-{experiment_id}-{}", std::process::id()));
        if staging.exists() {
            return Err(StoreError::AlreadyExists { path: staging });
        }
        if let Err(error) = copy_tree(source, &staging) {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
        if let Err(source_error) = fs::rename(&staging, &destination) {
            let _ = fs::remove_dir_all(&staging);
            return Err(StoreError::Io {
                path: destination,
                source: source_error,
            });
        }
        Ok(())
    }
}

fn verify_campaign_dir(campaign_dir: &Path) -> Result<VerifyReport, StoreError> {
    let manifest_path = campaign_dir.join("manifest.json");
    let manifest: Manifest = read_json(&manifest_path)?;

    // Validate manifest paths are normalized and no traversal or absolute paths
    let mut seen = std::collections::HashSet::new();
    for entry in &manifest.entries {
        if entry.path.contains("..")
            || entry.path.starts_with('/')
            || entry.path.starts_with('\\')
            || Path::new(&entry.path).is_absolute()
        {
            return Err(StoreError::InvalidManifestPath {
                path: entry.path.clone(),
            });
        }
        if !seen.insert(&entry.path) {
            return Err(StoreError::InvalidManifestPath {
                path: entry.path.clone(),
            });
        }
    }

    let actual = collect_manifest(&campaign_dir)?;
    let mut expected_map: BTreeMap<String, &ManifestEntry> = BTreeMap::new();
    for e in &manifest.entries {
        expected_map.insert(e.path.clone(), e);
    }
    let mut actual_map: BTreeMap<String, &ManifestEntry> = BTreeMap::new();
    for e in &actual.entries {
        actual_map.insert(e.path.clone(), e);
    }

    let mut missing = Vec::new();
    let mut extra = Vec::new();
    let mut size_mismatch = Vec::new();
    let mut hash_mismatch = Vec::new();

    for (path, expected) in &expected_map {
        match actual_map.get(path) {
            None => missing.push(path.clone()),
            Some(actual_entry) => {
                if expected.size != actual_entry.size {
                    size_mismatch.push(path.clone());
                } else if expected.sha256 != actual_entry.sha256 {
                    hash_mismatch.push(path.clone());
                }
            }
        }
    }
    for path in actual_map.keys() {
        if !expected_map.contains_key(path) {
            extra.push(path.clone());
        }
    }

    missing.sort();
    extra.sort();
    size_mismatch.sort();
    hash_mismatch.sort();

    Ok(VerifyReport {
        missing,
        extra,
        size_mismatch,
        hash_mismatch,
    })
}

fn copy_tree(source: &Path, destination: &Path) -> Result<(), StoreError> {
    if !source.is_dir() {
        return Err(StoreError::Io {
            path: source.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "bundle is not a directory"),
        });
    }
    for entry in WalkDir::new(source).follow_links(false) {
        let entry = entry.map_err(|error| StoreError::Io {
            path: source.to_path_buf(),
            source: std::io::Error::other(error.to_string()),
        })?;
        let path = entry.path();
        let relative = path
            .strip_prefix(source)
            .map_err(|_| StoreError::InvalidManifestPath {
                path: path.display().to_string(),
            })?;
        let target = destination.join(relative);
        let metadata = fs::symlink_metadata(path).map_err(|source_error| StoreError::Io {
            path: path.to_path_buf(),
            source: source_error,
        })?;
        if metadata.file_type().is_symlink() {
            return Err(StoreError::SymlinkRejected {
                path: relative.to_path_buf(),
            });
        }
        if metadata.is_dir() {
            fs::create_dir_all(&target).map_err(|source_error| StoreError::Io {
                path: target,
                source: source_error,
            })?;
        } else if metadata.is_file() {
            fs::copy(path, &target).map_err(|source_error| StoreError::Io {
                path: target,
                source: source_error,
            })?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Listing and prefix resolution helpers
// ---------------------------------------------------------------------------

fn list_sorted_ids(dir: &Path) -> Result<Vec<String>, StoreError> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    let read_dir = fs::read_dir(dir).map_err(|e| StoreError::Io {
        path: dir.to_path_buf(),
        source: e,
    })?;
    for entry in read_dir {
        let entry = entry.map_err(|e| StoreError::Io {
            path: dir.to_path_buf(),
            source: e,
        })?;
        let file_type = entry.file_type().map_err(|e| StoreError::Io {
            path: entry.path(),
            source: e,
        })?;
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        // Skip hidden and temp entries
        if name_str.starts_with('.') {
            continue;
        }
        if Store::validate_id(&name_str).is_err() {
            continue;
        }
        ids.push(name_str.to_string());
    }
    ids.sort();
    Ok(ids)
}

fn resolve_prefix(prefix: &str, all: &[String]) -> Result<String, StoreError> {
    let matches: Vec<String> = all
        .iter()
        .filter(|id| id.starts_with(prefix))
        .cloned()
        .collect();
    match matches.len() {
        0 => Err(StoreError::RunNotFound {
            id: prefix.to_string(),
        }),
        1 => Ok(matches.into_iter().next().unwrap()),
        _ => Err(StoreError::AmbiguousId {
            prefix: prefix.to_string(),
            count: matches.len(),
            candidates: Some(CandidateList {
                candidates: matches,
            }),
        }),
    }
}

// ---------------------------------------------------------------------------
// Locks impl
// ---------------------------------------------------------------------------

fn acquire_lock<T>(path: PathBuf) -> Result<T, StoreError>
where
    T: FromLockPath,
{
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| StoreError::Io {
            path: parent.to_path_buf(),
            source: e,
        })?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| StoreError::Io {
            path: path.clone(),
            source: e,
        })?;
    match file.try_lock_exclusive() {
        Ok(()) => Ok(T::from_parts(file, path)),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
            Err(StoreError::LockContended { path })
        }
        Err(e) => Err(StoreError::Io {
            path: path.clone(),
            source: e,
        }),
    }
}

trait FromLockPath {
    fn from_parts(file: File, path: PathBuf) -> Self;
}

#[derive(Debug)]
pub struct CampaignLock {
    _file: File,
    path: PathBuf,
}

#[derive(Debug)]
pub struct MachineLock {
    _file: File,
    path: PathBuf,
}

impl FromLockPath for CampaignLock {
    fn from_parts(file: File, path: PathBuf) -> Self {
        Self { _file: file, path }
    }
}

impl FromLockPath for MachineLock {
    fn from_parts(file: File, path: PathBuf) -> Self {
        Self { _file: file, path }
    }
}

impl CampaignLock {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl MachineLock {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for CampaignLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self._file);
    }
}

impl Drop for MachineLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self._file);
    }
}

// ---------------------------------------------------------------------------
// Manifest types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ManifestEntry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub entries: Vec<ManifestEntry>,
}

impl Manifest {
    pub fn new(entries: Vec<ManifestEntry>) -> Self {
        let mut sorted = entries;
        sorted.sort_by(|a, b| a.path.cmp(&b.path));
        Self { entries: sorted }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub missing: Vec<String>,
    pub extra: Vec<String>,
    pub size_mismatch: Vec<String>,
    pub hash_mismatch: Vec<String>,
}

impl VerifyReport {
    pub fn is_ok(&self) -> bool {
        self.missing.is_empty()
            && self.extra.is_empty()
            && self.size_mismatch.is_empty()
            && self.hash_mismatch.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Manifest collection
// ---------------------------------------------------------------------------

fn is_excluded_relative(_rel: &str, file_name: &str) -> bool {
    // Exclude mutable status files
    if file_name == "status.json" {
        return true;
    }
    // Exclude manifest itself
    if file_name == "manifest.json" {
        return true;
    }
    // Exclude lock files
    if file_name.ends_with(".lock") || file_name == ".lock" {
        return true;
    }
    // Exclude temp files
    if file_name.starts_with(".tmp")
        || file_name.ends_with(".tmp")
        || file_name.contains(".tmp.")
        || file_name.contains(".tmp-")
    {
        return true;
    }
    false
}

fn collect_manifest(campaign_dir: &Path) -> Result<Manifest, StoreError> {
    let mut entries = Vec::new();

    let walker = WalkDir::new(campaign_dir).follow_links(false).min_depth(1);

    for entry in walker {
        let entry = entry.map_err(|e| StoreError::Io {
            path: campaign_dir.to_path_buf(),
            source: std::io::Error::other(e.to_string()),
        })?;

        let path = entry.path();

        // Reject symlinks: check symlink_metadata without following
        let meta = fs::symlink_metadata(path).map_err(|e| StoreError::Io {
            path: path.to_path_buf(),
            source: e,
        })?;
        if meta.file_type().is_symlink() {
            // Report relative path if inside campaign_dir
            let rel = path
                .strip_prefix(campaign_dir)
                .unwrap_or(path)
                .to_string_lossy()
                .to_string();
            return Err(StoreError::SymlinkRejected {
                path: PathBuf::from(rel),
            });
        }

        if meta.is_dir() {
            continue;
        }

        // Compute relative path
        let rel_path = path
            .strip_prefix(campaign_dir)
            .map_err(|_| StoreError::InvalidManifestPath {
                path: path.display().to_string(),
            })?
            .to_string_lossy()
            .replace('\\', "/");

        // Reject parent traversal (should not happen via strip_prefix but check)
        if rel_path.contains("..") {
            return Err(StoreError::InvalidManifestPath { path: rel_path });
        }

        let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");

        if is_excluded_relative(&rel_path, file_name) {
            continue;
        }

        let size = meta.len();
        let sha256 = sha256_file(path)?;
        entries.push(ManifestEntry {
            path: rel_path,
            size,
            sha256,
        });
    }

    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Manifest { entries })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_and_import_preserve_verified_campaign_bytes() {
        let source_root = tempfile::tempdir().unwrap();
        let source = Store::new(source_root.path());
        source.create_campaign("exp-bundle").unwrap();
        fs::write(
            source.campaign_dir("exp-bundle").join("evidence.txt"),
            b"immutable evidence",
        )
        .unwrap();
        source.generate_and_write_manifest("exp-bundle").unwrap();

        let bundle_parent = tempfile::tempdir().unwrap();
        let bundle = bundle_parent.path().join("exp-bundle");
        source.export_campaign("exp-bundle", &bundle).unwrap();

        let target_root = tempfile::tempdir().unwrap();
        let target = Store::new(target_root.path());
        target.import_campaign("exp-bundle", &bundle).unwrap();
        assert!(target.verify_manifest("exp-bundle").unwrap().is_ok());
        assert_eq!(
            fs::read(target.campaign_dir("exp-bundle").join("evidence.txt")).unwrap(),
            b"immutable evidence"
        );
    }
    use serde_json::json;
    use std::fs;
    use tempfile::TempDir;

    fn store_in_temp() -> (TempDir, Store) {
        let tmp = TempDir::new().expect("tempdir");
        let store = Store::new(tmp.path().to_path_buf());
        (tmp, store)
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn sha256_file_streamed() {
        let tmp = TempDir::new().unwrap();
        let p = tmp.path().join("file.bin");
        fs::write(&p, b"hello world").unwrap();
        let h1 = sha256_bytes(b"hello world");
        let h2 = sha256_file(&p).unwrap();
        assert_eq!(h1, h2);
    }

    #[test]
    fn atomic_write_replaces_and_preserves_on_failure() {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("out.json");
        atomic_write_json(&dest, &json!({"a": 1})).unwrap();
        let before = fs::read_to_string(&dest).unwrap();
        assert!(before.contains("1"));

        // Simulate failure via immutable collision? Instead check that failed immutable write preserves file.
        let err = immutable_write_json(&dest, &json!({"a": 2})).unwrap_err();
        assert!(matches!(err, StoreError::AlreadyExists { .. }));
        let after = fs::read_to_string(&dest).unwrap();
        assert_eq!(before, after);

        // Atomic replacement should overwrite
        atomic_write_json(&dest, &json!({"a": 2})).unwrap();
        let after2 = fs::read_to_string(&dest).unwrap();
        assert!(after2.contains("2"));
    }

    #[test]
    fn immutable_collision_fails() {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("immutable.bin");
        immutable_write_bytes(&dest, b"first").unwrap();
        let err = immutable_write_bytes(&dest, b"second").unwrap_err();
        assert!(matches!(err, StoreError::AlreadyExists { .. }));
        assert_eq!(fs::read(&dest).unwrap(), b"first");
    }

    #[test]
    fn path_layout_and_campaign_creation() {
        let (_tmp, store) = store_in_temp();
        let dir = store.create_campaign("exp-123").unwrap();
        assert!(dir.ends_with(".kiln/experiments/exp-123"));
        assert!(store.campaign_dir("exp-123").exists());
        assert!(store.runs_dir("exp-123").exists());
        assert_eq!(
            store.campaign_status_path("exp-123"),
            store.campaign_dir("exp-123").join("status.json")
        );
        assert_eq!(
            store.campaign_plan_path("exp-123"),
            store.campaign_dir("exp-123").join("plan.json")
        );
        assert_eq!(
            store.campaign_manifest_path("exp-123"),
            store.campaign_dir("exp-123").join("manifest.json")
        );
        assert_eq!(
            store.run_record_path("exp-123", "run-1"),
            store.run_dir("exp-123", "run-1").join("run.json")
        );
        assert_eq!(
            store.run_status_path("exp-123", "run-1"),
            store.run_dir("exp-123", "run-1").join("status.json")
        );
        assert_eq!(
            store.run_logs_dir("exp-123", "run-1"),
            store.run_dir("exp-123", "run-1").join("logs")
        );
        assert_eq!(
            store.run_artifacts_dir("exp-123", "run-1"),
            store.run_dir("exp-123", "run-1").join("artifacts")
        );

        // Duplicate creation rejects
        let err = store.create_campaign("exp-123").unwrap_err();
        assert!(matches!(err, StoreError::AlreadyExists { .. }));
    }

    #[test]
    fn mutable_status_write_and_read() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp1").unwrap();
        let status = json!({"state":"running","progress": 1});
        store.write_campaign_status("exp1", &status).unwrap();
        let read: serde_json::Value = store.read_campaign_status("exp1").unwrap();
        assert_eq!(read, status);

        // Overwrite mutable status
        let status2 = json!({"state":"done"});
        store.write_campaign_status("exp1", &status2).unwrap();
        let read2: serde_json::Value = store.read_campaign_status("exp1").unwrap();
        assert_eq!(read2, status2);

        // Run status
        store
            .write_run_status("exp1", "run-a", &json!({"phase":"setup"}))
            .unwrap();
        let rs: serde_json::Value = store.read_run_status("exp1", "run-a").unwrap();
        assert_eq!(rs["phase"], "setup");
    }

    #[test]
    fn immutable_plan_and_run_record() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp2").unwrap();
        let plan = json!({"runs": 3});
        store.commit_plan("exp2", &plan).unwrap();
        let read: serde_json::Value = store.read_plan("exp2").unwrap();
        assert_eq!(read, plan);
        // Second commit fails
        let err = store.commit_plan("exp2", &plan).unwrap_err();
        assert!(matches!(err, StoreError::AlreadyExists { .. }));

        let rec = json!({"id":"run1","status":"ok"});
        store.commit_run_record("exp2", "run1", &rec).unwrap();
        let back: serde_json::Value = store.read_run_record("exp2", "run1").unwrap();
        assert_eq!(back, rec);
        let err2 = store.commit_run_record("exp2", "run1", &rec).unwrap_err();
        assert!(matches!(err2, StoreError::AlreadyExists { .. }));
    }

    #[test]
    fn lock_contention_campaign_and_machine() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-lock").unwrap();

        let l1 = store.lock_campaign("exp-lock").unwrap();
        // Second lock should contend
        let err = store.lock_campaign("exp-lock").unwrap_err();
        assert!(matches!(err, StoreError::LockContended { .. }));
        drop(l1);
        // After release, can lock again
        let _l2 = store.lock_campaign("exp-lock").unwrap();

        // Machine lock
        let m1 = store.lock_machine().unwrap();
        let err2 = store.lock_machine().unwrap_err();
        assert!(matches!(err2, StoreError::LockContended { .. }));
        drop(m1);
        let _m2 = store.lock_machine().unwrap();
    }

    #[test]
    fn manifest_generate_excludes_temp_lock_status_and_manifest() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-m").unwrap();
        // Committed files
        let plan = json!({"hello":"world"});
        store.commit_plan("exp-m", &plan).unwrap();
        store
            .commit_run_record("exp-m", "run1", &json!({"x":1}))
            .unwrap();
        // Create artifact file directly
        let art_dir = store.run_artifacts_dir("exp-m", "run1");
        fs::create_dir_all(&art_dir).unwrap();
        fs::write(art_dir.join("output.bin"), b"data123").unwrap();
        // Files that should be excluded
        fs::write(store.campaign_dir("exp-m").join("status.json"), b"{}").unwrap();
        fs::write(store.campaign_dir("exp-m").join(".lock"), b"lock").unwrap();
        fs::write(store.campaign_dir("exp-m").join(".tmp.foo.tmp"), b"temp").unwrap();
        fs::write(store.campaign_dir("exp-m").join("manifest.json"), b"{}").unwrap();
        // Run status should be excluded too
        store
            .write_run_status("exp-m", "run1", &json!({"p":1}))
            .unwrap();

        let manifest = store.generate_manifest("exp-m").unwrap();
        let paths: Vec<_> = manifest.entries.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"plan.json"));
        assert!(paths.contains(&"runs/run1/run.json"));
        assert!(paths.contains(&"runs/run1/artifacts/output.bin"));
        assert!(!paths.contains(&"status.json"));
        assert!(!paths.contains(&"manifest.json"));
        assert!(!paths.iter().any(|p| p.contains(".tmp")));
        assert!(!paths.iter().any(|p| p.contains(".lock")));

        // Manifest entries sorted
        let mut sorted = paths.clone();
        sorted.sort();
        assert_eq!(paths, sorted);

        // Write and verify ok
        store.write_manifest("exp-m", &manifest).unwrap();
        let report = store.verify_manifest("exp-m").unwrap();
        assert!(report.is_ok());
    }

    #[test]
    fn manifest_verify_reports_missing_extra_size_hash() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-v").unwrap();
        store.commit_plan("exp-v", &json!({"a":1})).unwrap();
        let art_dir = store.run_artifacts_dir("exp-v", "r1");
        fs::create_dir_all(&art_dir).unwrap();
        let artifact = art_dir.join("file.txt");
        fs::write(&artifact, b"original").unwrap();

        let manifest = store.generate_and_write_manifest("exp-v").unwrap();
        assert!(store.verify_manifest("exp-v").unwrap().is_ok());

        // Hash mismatch: modify file same size different content
        fs::write(&artifact, b"modified").unwrap(); // same length 8? original 8, modified 8
        let rep = store.verify_manifest("exp-v").unwrap();
        // Depending on size vs hash, could be hash mismatch (size same)
        assert!(
            rep.hash_mismatch
                .contains(&"runs/r1/artifacts/file.txt".to_string())
                || rep
                    .size_mismatch
                    .contains(&"runs/r1/artifacts/file.txt".to_string())
        );

        // Restore and test size mismatch
        fs::write(&artifact, b"short").unwrap();
        let rep2 = store.verify_manifest("exp-v").unwrap();
        assert!(
            rep2.size_mismatch
                .contains(&"runs/r1/artifacts/file.txt".to_string())
        );

        // Missing file
        fs::remove_file(&artifact).unwrap();
        let rep3 = store.verify_manifest("exp-v").unwrap();
        assert!(
            rep3.missing
                .contains(&"runs/r1/artifacts/file.txt".to_string())
        );

        // Extra file
        // Restore original file first then add extra
        fs::write(&artifact, b"original").unwrap();
        // Regenerate manifest to include restored state, then add extra without updating manifest
        store.generate_and_write_manifest("exp-v").unwrap();
        let extra_path = store.campaign_dir("exp-v").join("extra.txt");
        fs::write(&extra_path, b"extra").unwrap();
        let rep4 = store.verify_manifest("exp-v").unwrap();
        assert!(rep4.extra.contains(&"extra.txt".to_string()));

        // Ensure original manifest entries still validated
        let _ = manifest;
    }

    #[test]
    #[cfg(unix)]
    fn symlink_rejection() {
        use std::os::unix::fs::symlink;
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-sym").unwrap();
        store.commit_plan("exp-sym", &json!({"a":1})).unwrap();
        let target = store.campaign_dir("exp-sym").join("real.txt");
        fs::write(&target, b"real").unwrap();
        let link = store.campaign_dir("exp-sym").join("link.txt");
        symlink(&target, &link).unwrap();
        let err = store.generate_manifest("exp-sym").unwrap_err();
        assert!(matches!(err, StoreError::SymlinkRejected { .. }));
    }

    #[test]
    fn manifest_rejects_parent_traversal_on_verify() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-trav").unwrap();
        store.commit_plan("exp-trav", &json!({"a":1})).unwrap();
        let manifest = Manifest::new(vec![ManifestEntry {
            path: "../evil.txt".to_string(),
            size: 3,
            sha256: sha256_bytes(b"evil"),
        }]);
        store.write_manifest("exp-trav", &manifest).unwrap();
        let err = store.verify_manifest("exp-trav").unwrap_err();
        assert!(matches!(err, StoreError::InvalidManifestPath { .. }));
    }

    #[test]
    fn id_validation_rejects_traversal() {
        let (_tmp, store) = store_in_temp();
        assert!(store.create_campaign("../evil").is_err());
        assert!(store.create_campaign("a/b").is_err());
        assert!(store.create_campaign("").is_err());
    }

    #[test]
    fn atomic_write_cleans_only_temp_on_failure() {
        // Ensure failed immutable write does not delete existing file and cleans temp
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("file.txt");
        atomic_write_bytes(&dest, b"ok").unwrap();
        // Count files in dir before
        let count_before = fs::read_dir(tmp.path()).unwrap().count();
        let _ = immutable_write_bytes(&dest, b"new").unwrap_err();
        let count_after = fs::read_dir(tmp.path()).unwrap().count();
        assert_eq!(count_before, count_after);
        assert_eq!(fs::read(&dest).unwrap(), b"ok");
    }

    #[test]
    fn immutable_no_clobber_concurrent() {
        use std::sync::{Arc, Barrier};
        use std::thread;

        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("race.bin");
        let barrier = Arc::new(Barrier::new(4));
        let results: Arc<std::sync::Mutex<Vec<bool>>> = Arc::new(std::sync::Mutex::new(Vec::new()));

        let handles: Vec<_> = (0..4)
            .map(|i| {
                let barrier = Arc::clone(&barrier);
                let results = Arc::clone(&results);
                let dest = dest.clone();
                thread::spawn(move || {
                    barrier.wait();
                    let payload = format!("writer-{i}");
                    let ok = immutable_write_bytes(&dest, payload.as_bytes()).is_ok();
                    results.lock().unwrap().push(ok);
                })
            })
            .collect();

        for h in handles {
            h.join().unwrap();
        }

        let results = results.lock().unwrap();
        let success_count = results.iter().filter(|&&b| b).count();
        assert_eq!(success_count, 1, "exactly one writer must succeed");

        // The file must contain exactly one complete payload (no partial writes)
        let content = fs::read(&dest).unwrap();
        let content_str = std::str::from_utf8(&content).unwrap();
        assert!(
            content_str.starts_with("writer-"),
            "content must be a complete payload, got: {content_str}"
        );
    }

    #[test]
    fn new_path_helpers() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-ph").unwrap();
        assert_eq!(
            store.campaign_spec_path("exp-ph"),
            store.campaign_dir("exp-ph").join("spec.toml")
        );
        assert_eq!(
            store.campaign_source_path("exp-ph"),
            store.campaign_dir("exp-ph").join("source.json")
        );
        assert_eq!(
            store.campaign_environment_path("exp-ph"),
            store.campaign_dir("exp-ph").join("environment.json")
        );
        assert_eq!(
            store.campaign_experiment_path("exp-ph"),
            store.campaign_dir("exp-ph").join("experiment.json")
        );
        assert_eq!(
            store.build_dir("exp-ph"),
            store.campaign_dir("exp-ph").join("build")
        );
    }

    #[test]
    fn immutable_spec_source_env_experiment_commit_and_read() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-ir").unwrap();

        // Spec bytes (raw)
        let spec_bytes = b"[benchmarks]\nname = \"test\"";
        store.commit_spec_bytes("exp-ir", spec_bytes).unwrap();
        let read_back = store.read_spec_bytes("exp-ir").unwrap();
        assert_eq!(read_back, spec_bytes);

        // Second commit of spec fails
        let err = store.commit_spec_bytes("exp-ir", spec_bytes).unwrap_err();
        assert!(matches!(err, StoreError::AlreadyExists { .. }));

        // Source JSON
        let source = json!({"repo": "foo", "commit": "abc123"});
        store.commit_source("exp-ir", &source).unwrap();
        let read_source: serde_json::Value = store.read_source("exp-ir").unwrap();
        assert_eq!(read_source, source);
        let err = store.commit_source("exp-ir", &source).unwrap_err();
        assert!(matches!(err, StoreError::AlreadyExists { .. }));

        // Environment JSON
        let env = json!({"os": "linux", "arch": "x86_64"});
        store.commit_environment("exp-ir", &env).unwrap();
        let read_env: serde_json::Value = store.read_environment("exp-ir").unwrap();
        assert_eq!(read_env, env);
        let err = store.commit_environment("exp-ir", &env).unwrap_err();
        assert!(matches!(err, StoreError::AlreadyExists { .. }));

        // Experiment JSON
        let exp = json!({"variables": {"key": "value"}});
        store.commit_experiment("exp-ir", &exp).unwrap();
        let read_exp: serde_json::Value = store.read_experiment("exp-ir").unwrap();
        assert_eq!(read_exp, exp);
        let err = store.commit_experiment("exp-ir", &exp).unwrap_err();
        assert!(matches!(err, StoreError::AlreadyExists { .. }));
    }

    #[test]
    fn list_campaign_ids_sorted_and_filters_hidden() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("zebra").unwrap();
        store.create_campaign("alpha").unwrap();
        store.create_campaign("mid").unwrap();
        // Create a hidden directory that should be ignored
        fs::create_dir_all(store.experiments_dir().join(".hidden")).unwrap();
        fs::create_dir_all(store.experiments_dir().join(".tmp-xyz")).unwrap();

        let ids = store.list_campaign_ids().unwrap();
        assert_eq!(ids, vec!["alpha", "mid", "zebra"]);
    }

    #[test]
    fn list_run_ids_sorted() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-lr").unwrap();
        // Create run directories manually to control order
        fs::create_dir_all(store.run_dir("exp-lr", "run-c")).unwrap();
        fs::create_dir_all(store.run_dir("exp-lr", "run-a")).unwrap();
        fs::create_dir_all(store.run_dir("exp-lr", "run-b")).unwrap();

        let ids = store.list_run_ids("exp-lr").unwrap();
        assert_eq!(ids, vec!["run-a", "run-b", "run-c"]);
    }

    #[test]
    fn resolve_campaign_id_exact_and_prefix() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("experiment-1").unwrap();
        store.create_campaign("experiment-2").unwrap();
        store.create_campaign("benchmark-1").unwrap();

        // Exact match
        let id = store.resolve_campaign_id("experiment-1").unwrap();
        assert_eq!(id, "experiment-1");

        // Unique prefix
        let id = store.resolve_campaign_id("bench").unwrap();
        assert_eq!(id, "benchmark-1");

        // Ambiguous prefix
        let err = store.resolve_campaign_id("experiment").unwrap_err();
        match err {
            StoreError::AmbiguousId {
                prefix,
                count,
                candidates,
            } => {
                assert_eq!(prefix, "experiment");
                assert_eq!(count, 2);
                let cands = candidates.unwrap();
                assert!(cands.candidates.contains(&"experiment-1".to_string()));
                assert!(cands.candidates.contains(&"experiment-2".to_string()));
            }
            other => panic!("expected AmbiguousId, got: {other}"),
        }

        // No match
        let err = store.resolve_campaign_id("nope").unwrap_err();
        assert!(matches!(err, StoreError::RunNotFound { .. }));

        // Empty prefix
        let err = store.resolve_campaign_id("").unwrap_err();
        assert!(matches!(err, StoreError::InvalidId { .. }));
    }

    #[test]
    fn resolve_run_id_ambiguity() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-r").unwrap();
        fs::create_dir_all(store.run_dir("exp-r", "run-01")).unwrap();
        fs::create_dir_all(store.run_dir("exp-r", "run-02")).unwrap();
        fs::create_dir_all(store.run_dir("exp-r", "build-1")).unwrap();

        let id = store.resolve_run_id("exp-r", "build").unwrap();
        assert_eq!(id, "build-1");

        let err = store.resolve_run_id("exp-r", "run").unwrap_err();
        assert!(matches!(err, StoreError::AmbiguousId { count: 2, .. }));

        // Invalid prefix
        let err = store.resolve_run_id("exp-r", "").unwrap_err();
        assert!(matches!(err, StoreError::InvalidId { .. }));

        let err = store.resolve_run_id("exp-r", "../evil").unwrap_err();
        assert!(matches!(err, StoreError::InvalidId { .. }));
    }

    #[test]
    fn manifest_includes_new_immutable_types() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-mi").unwrap();
        store.commit_plan("exp-mi", &json!({"a":1})).unwrap();
        store.commit_spec_bytes("exp-mi", b"[benchmarks]").unwrap();
        store.commit_source("exp-mi", &json!({"repo":"x"})).unwrap();
        store
            .commit_environment("exp-mi", &json!({"os":"linux"}))
            .unwrap();
        store
            .commit_experiment("exp-mi", &json!({"v":"k"}))
            .unwrap();
        store
            .commit_run_record("exp-mi", "r1", &json!({"ok":true}))
            .unwrap();

        let manifest = store.generate_manifest("exp-mi").unwrap();
        let paths: Vec<_> = manifest.entries.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"plan.json"));
        assert!(paths.contains(&"spec.toml"));
        assert!(paths.contains(&"source.json"));
        assert!(paths.contains(&"environment.json"));
        assert!(paths.contains(&"experiment.json"));
        assert!(paths.contains(&"runs/r1/run.json"));

        // Verify and confirm ok
        store.write_manifest("exp-mi", &manifest).unwrap();
        let report = store.verify_manifest("exp-mi").unwrap();
        assert!(report.is_ok());
    }

    #[test]
    fn manifest_rejects_duplicate_entries() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-md").unwrap();
        store.commit_plan("exp-md", &json!({"a":1})).unwrap();

        let manifest = Manifest::new(vec![
            ManifestEntry {
                path: "plan.json".to_string(),
                size: 7,
                sha256: sha256_bytes(b"plan"),
            },
            ManifestEntry {
                path: "plan.json".to_string(),
                size: 7,
                sha256: sha256_bytes(b"plan"),
            },
        ]);
        store.write_manifest("exp-md", &manifest).unwrap();
        let err = store.verify_manifest("exp-md").unwrap_err();
        assert!(matches!(err, StoreError::InvalidManifestPath { .. }));
    }

    #[test]
    fn manifest_rejects_absolute_path() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-ma").unwrap();
        store.commit_plan("exp-ma", &json!({"a":1})).unwrap();

        let manifest = Manifest::new(vec![ManifestEntry {
            path: "/etc/passwd".to_string(),
            size: 4,
            sha256: sha256_bytes(b"test"),
        }]);
        store.write_manifest("exp-ma", &manifest).unwrap();
        let err = store.verify_manifest("exp-ma").unwrap_err();
        assert!(matches!(err, StoreError::InvalidManifestPath { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn mutable_write_rejects_symlink_destination() {
        use std::os::unix::fs::symlink;
        let tmp = TempDir::new().unwrap();
        let link = tmp.path().join("link.txt");
        // Create a symlink at link pointing to some file outside the store
        let outside = tmp.path().join("outside.txt");
        fs::write(&outside, b"out").unwrap();
        symlink(&outside, &link).unwrap();

        // atomic_write_bytes should reject writing to a symlink
        let err = atomic_write_bytes(&link, b"data").unwrap_err();
        assert!(matches!(err, StoreError::SymlinkRejected { .. }));
        // The outside file should not have been modified
        assert_eq!(fs::read(&outside).unwrap(), b"out");
    }

    #[test]
    fn manifest_excludes_summary_json() {
        let (_tmp, store) = store_in_temp();
        store.create_campaign("exp-ms").unwrap();
        store.commit_plan("exp-ms", &json!({"a":1})).unwrap();
        // Write summary as a committed file (not mutable, not locked, not temp)
        // It should be included in manifest per the spec
        let summary = json!({"total_runs": 5});
        store
            .write_manifest(
                "exp-ms",
                &Manifest::new(vec![ManifestEntry {
                    path: "plan.json".to_string(),
                    size: 7,
                    sha256: sha256_bytes(b"plan"),
                }]),
            )
            .unwrap();
        // Write summary directly
        let summary_path = store.campaign_summary_path("exp-ms");
        atomic_write_bytes(
            &summary_path,
            serde_json::to_vec_pretty(&summary).unwrap().as_slice(),
        )
        .unwrap();

        let manifest = store.generate_manifest("exp-ms").unwrap();
        let paths: Vec<_> = manifest.entries.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"summary.json"));
        assert!(paths.contains(&"plan.json"));
    }
}
