use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::Digest;

use kiln_core::{Artifact, ArtifactManifest, ArtifactRequest};

use crate::error::CaptureError;

/// Canonicalize a path, rejecting symlinks.
fn canonicalize_no_symlink(path: &Path) -> Result<PathBuf, CaptureError> {
    let meta = fs::symlink_metadata(path).map_err(|e| CaptureError::ArtifactIo {
        path: path.to_path_buf(),
        source: e,
    })?;
    if meta.file_type().is_symlink() {
        return Err(CaptureError::ArtifactSymlink(path.to_path_buf()));
    }
    path.canonicalize().map_err(|e| CaptureError::ArtifactIo {
        path: path.to_path_buf(),
        source: e,
    })
}

/// Check that `child` is inside `root` (or equal to it).
fn path_within(child: &Path, root: &Path) -> bool {
    child == root || child.starts_with(root)
}

/// Create the artifacts root directory, plus any missing tail, one
/// component at a time.
///
/// The leaf itself must never be a symlink. Once the walk enters
/// territory that kiln created or that lies below the first missing
/// component, every further symlink is rejected outright. Ancestors
/// above the caller-provided root are environment (e.g. macOS
/// `/var` -> `/private/var`) and are traversed rather than judged.
fn ensure_artifacts_root(dir: &Path) -> Result<(), CaptureError> {
    let components: Vec<_> = dir.components().collect();
    let mut prefix = PathBuf::new();
    let mut owned = false;

    for (index, component) in components.iter().enumerate() {
        prefix.push(component);
        let is_leaf = index + 1 == components.len();

        match fs::symlink_metadata(&prefix) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    // Leaf links are always rejected; interior links are
                    // rejected once inside kiln-owned territory. Tolerated
                    // environment ancestors are passed through untouched.
                    if owned || is_leaf {
                        return Err(CaptureError::ArtifactSymlink(prefix));
                    }
                    continue;
                }
                if !meta.is_dir() {
                    return Err(CaptureError::ArtifactNotDirectory(prefix));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&prefix).map_err(|e| CaptureError::ArtifactIo {
                    path: prefix.clone(),
                    source: e,
                })?;
                owned = true;
            }
            Err(e) => {
                return Err(CaptureError::ArtifactIo {
                    path: prefix,
                    source: e,
                });
            }
        }
    }

    Ok(())
}

/// Ensure `dir`, which must resolve directly under the canonical
/// artifacts `root`, exists. Everything below the root is kiln-owned,
/// so every component is checked with `symlink_metadata` and no
/// symlink is ever traversed or created through.
fn ensure_dir_under_root(root: &Path, dir: &Path) -> Result<(), CaptureError> {
    let relative = dir
        .strip_prefix(root)
        .map_err(|_| CaptureError::ArtifactTraversal(dir.to_path_buf()))?;

    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(CaptureError::ArtifactSymlink(current));
                }
                if !meta.is_dir() {
                    return Err(CaptureError::ArtifactNotDirectory(current));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|e| CaptureError::ArtifactIo {
                    path: current.clone(),
                    source: e,
                })?;
            }
            Err(e) => {
                return Err(CaptureError::ArtifactIo {
                    path: current,
                    source: e,
                });
            }
        }
    }

    Ok(())
}

/// Guess media type from file extension (minimal, v0.1).
fn guess_media_type(path: &Path) -> String {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "json" => "application/json".to_string(),
        "txt" | "log" => "text/plain".to_string(),
        "csv" => "text/csv".to_string(),
        "html" => "text/html".to_string(),
        "png" => "image/png".to_string(),
        "jpg" | "jpeg" => "image/jpeg".to_string(),
        "gz" => "application/gzip".to_string(),
        "tar" => "application/x-tar".to_string(),
        _ => "application/octet-stream".to_string(),
    }
}

/// Normalize a destination path: strip leading separators, reject traversal.
fn normalize_destination(dest: &Path) -> Result<PathBuf, CaptureError> {
    let as_str = dest.to_string_lossy();
    let stripped = as_str.trim_start_matches('/').trim_start_matches('\\');

    if stripped.is_empty() {
        return Err(CaptureError::ArtifactTraversal(dest.to_path_buf()));
    }

    let normalized = PathBuf::from(stripped);
    for component in normalized.components() {
        if component == std::path::Component::ParentDir {
            return Err(CaptureError::ArtifactTraversal(dest.to_path_buf()));
        }
    }

    Ok(normalized)
}

/// Copy declared artifacts into the artifacts directory.
///
/// - `requests`: core `ArtifactRequest` values where `path` is relative to
///   `working_dir` and serves as the destination path under `artifacts_dir`.
/// - `working_dir`: base for resolving relative source paths.
/// - `allowed_run_dir`: containment root for sources (must not escape).
/// - `artifacts_dir`: destination directory where files are copied.
///
/// Returns a core `ArtifactManifest` keyed by relative destination path.
pub fn declare_artifacts(
    requests: &[ArtifactRequest],
    working_dir: &Path,
    allowed_run_dir: &Path,
    artifacts_dir: &Path,
) -> Result<ArtifactManifest, CaptureError> {
    declare_artifacts_with_limit(
        requests,
        working_dir,
        allowed_run_dir,
        artifacts_dir,
        u64::MAX,
    )
}

/// Copy declared artifacts while rejecting the collection before any copy
/// when its total source size exceeds `max_total_bytes`.
pub fn declare_artifacts_with_limit(
    requests: &[ArtifactRequest],
    working_dir: &Path,
    allowed_run_dir: &Path,
    artifacts_dir: &Path,
    max_total_bytes: u64,
) -> Result<ArtifactManifest, CaptureError> {
    let canonical_work = canonicalize_no_symlink(working_dir)?;
    let canonical_allowed = canonicalize_no_symlink(allowed_run_dir)?;

    let mut requested_bytes = 0u64;
    for request in requests {
        if request.path.is_absolute() {
            return Err(CaptureError::ArtifactTraversal(request.path.clone()));
        }
        let source = canonicalize_no_symlink(&canonical_work.join(&request.path))?;
        let metadata = fs::metadata(&source).map_err(|source_error| CaptureError::ArtifactIo {
            path: source,
            source: source_error,
        })?;
        requested_bytes =
            requested_bytes
                .checked_add(metadata.len())
                .ok_or(CaptureError::ArtifactQuota {
                    actual: u64::MAX,
                    limit: max_total_bytes,
                })?;
    }
    if requested_bytes > max_total_bytes {
        return Err(CaptureError::ArtifactQuota {
            actual: requested_bytes,
            limit: max_total_bytes,
        });
    }

    // Build the artifacts directory without ever creating through a
    // symlink, then use the canonical form for all destination math so
    // that containment checks cannot be fooled by link components.
    ensure_artifacts_root(artifacts_dir)?;
    let canonical_artifacts = canonicalize_no_symlink(artifacts_dir)?;

    let mut results = BTreeMap::new();
    let mut seen_keys: BTreeMap<String, usize> = BTreeMap::new();

    for req in requests {
        let req_path = &req.path;

        // Reject absolute paths in v0.1 to avoid ambiguity
        if req_path.is_absolute() {
            return Err(CaptureError::ArtifactTraversal(req_path.clone()));
        }

        // Resolve source relative to working_dir
        let resolved = canonical_work.join(req_path);

        let canonical_source = canonicalize_no_symlink(&resolved)?;

        // Reject if escapes working dir
        if !path_within(&canonical_source, &canonical_work) {
            return Err(CaptureError::ArtifactTraversal(canonical_source));
        }

        // Reject if escapes allowed run dir
        if !path_within(&canonical_source, &canonical_allowed) {
            return Err(CaptureError::ArtifactTraversal(canonical_source));
        }

        // Must be a regular file
        let meta = fs::metadata(&canonical_source).map_err(|e| CaptureError::ArtifactIo {
            path: canonical_source.clone(),
            source: e,
        })?;
        if !meta.is_file() {
            return Err(CaptureError::ArtifactNotFile(canonical_source));
        }

        // Normalize destination path
        let dest_rel = normalize_destination(req_path)?;
        let dest_key = dest_rel.to_string_lossy().to_string();

        // Avoid overwrite collisions
        if seen_keys.contains_key(&dest_key) {
            return Err(CaptureError::ArtifactDestinationExists(
                artifacts_dir.join(&dest_rel),
            ));
        }
        seen_keys.insert(dest_key.clone(), results.len());

        let dest_path = canonical_artifacts.join(&dest_rel);

        // Defense in depth: the normalized relative path must land inside
        // the canonical artifacts directory.
        if !path_within(&dest_path, &canonical_artifacts) {
            return Err(CaptureError::ArtifactTraversal(dest_path));
        }

        // Ensure the destination parent exists without crossing symlinks.
        if let Some(parent) = dest_path.parent() {
            ensure_dir_under_root(&canonical_artifacts, parent)?;
        }

        // Stream-copy with SHA-256. The destination is opened with
        // `create_new(true)` (O_CREAT | O_EXCL): it never follows a
        // symlink, never truncates, and never overwrites an existing
        // entry, including dangling links.
        let mut src_file =
            fs::File::open(&canonical_source).map_err(|e| CaptureError::ArtifactIo {
                path: canonical_source.clone(),
                source: e,
            })?;
        let mut dst_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest_path)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    CaptureError::ArtifactDestinationExists(dest_path.clone())
                } else {
                    CaptureError::ArtifactIo {
                        path: dest_path.clone(),
                        source: e,
                    }
                }
            })?;

        let mut hasher = sha2::Sha256::new();
        let mut buf = [0u8; 8192];
        let mut size: u64 = 0;
        loop {
            let n = src_file
                .read(&mut buf)
                .map_err(|e| CaptureError::ArtifactIo {
                    path: canonical_source.clone(),
                    source: e,
                })?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            dst_file
                .write_all(&buf[..n])
                .map_err(|e| CaptureError::ArtifactIo {
                    path: dest_path.clone(),
                    source: e,
                })?;
            size += n as u64;
        }
        dst_file.sync_all().map_err(|e| CaptureError::ArtifactIo {
            path: dest_path.clone(),
            source: e,
        })?;

        let sha256 = hex::encode(hasher.finalize());
        let media_type = req
            .media_type
            .clone()
            .unwrap_or_else(|| guess_media_type(req_path));

        results.insert(
            dest_key,
            Artifact {
                path: dest_rel,
                sha256,
                media_type,
                size,
            },
        );
    }

    Ok(ArtifactManifest { artifacts: results })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash;
    use tempfile::TempDir;

    #[test]
    fn copies_file_and_hashes() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let arts = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&run).unwrap();

        let src = work.join("data.bin");
        fs::write(&src, b"hello artifact").unwrap();

        let reqs = vec![ArtifactRequest {
            path: PathBuf::from("data.bin"),
            media_type: None,
        }];

        let manifest = declare_artifacts(&reqs, &work, &run, &arts).unwrap();
        assert_eq!(manifest.artifacts.len(), 1);
        let a = &manifest.artifacts["data.bin"];
        assert_eq!(a.path, PathBuf::from("data.bin"));
        assert_eq!(a.size, 14);
        assert!(arts.join("data.bin").exists());

        let expected = hash::sha256_bytes(b"hello artifact");
        assert_eq!(a.sha256, expected);
    }

    #[test]
    fn quota_rejects_before_copying_any_artifact() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let arts = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("large.bin"), [0u8; 16]).unwrap();
        let request = [ArtifactRequest {
            path: PathBuf::from("large.bin"),
            media_type: None,
        }];

        let error = declare_artifacts_with_limit(&request, &work, &run, &arts, 8).unwrap_err();
        assert!(matches!(error, CaptureError::ArtifactQuota { .. }));
        assert!(!arts.exists());
    }

    #[test]
    fn uses_request_media_type_when_provided() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let arts = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&run).unwrap();

        fs::write(work.join("out.bin"), b"data").unwrap();

        let reqs = vec![ArtifactRequest {
            path: PathBuf::from("out.bin"),
            media_type: Some("application/octet-stream".to_string()),
        }];

        let manifest = declare_artifacts(&reqs, &work, &run, &arts).unwrap();
        let a = &manifest.artifacts["out.bin"];
        assert_eq!(a.media_type, "application/octet-stream");
    }

    #[test]
    fn rejects_symlink_source() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let arts = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&run).unwrap();

        let target = work.join("real.txt");
        fs::write(&target, "real").unwrap();
        let link = work.join("link.txt");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let reqs = vec![ArtifactRequest {
            path: PathBuf::from("link.txt"),
            media_type: None,
        }];

        let err = declare_artifacts(&reqs, &work, &run, &arts).unwrap_err();
        assert!(matches!(err, CaptureError::ArtifactSymlink(_)));
    }

    #[test]
    fn rejects_traversal_source() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let arts = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&run).unwrap();

        let outside = tmp.path().join("run").join("outside.txt");
        fs::write(&outside, "sneaky").unwrap();

        let reqs = vec![ArtifactRequest {
            path: PathBuf::from("../outside.txt"),
            media_type: None,
        }];

        let err = declare_artifacts(&reqs, &work, &run, &arts).unwrap_err();
        assert!(matches!(err, CaptureError::ArtifactTraversal(_)));
    }

    #[test]
    fn rejects_overwrite_collision() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let arts = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&run).unwrap();

        fs::write(work.join("a.txt"), "data").unwrap();
        fs::write(work.join("b.txt"), "data").unwrap();

        let reqs = vec![
            ArtifactRequest {
                path: PathBuf::from("a.txt"),
                media_type: None,
            },
            ArtifactRequest {
                path: PathBuf::from("a.txt"),
                media_type: None,
            },
        ];

        let err = declare_artifacts(&reqs, &work, &run, &arts).unwrap_err();
        assert!(matches!(err, CaptureError::ArtifactDestinationExists(_)));
    }

    #[test]
    fn rejects_absolute_source_path() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let arts = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&run).unwrap();

        let reqs = vec![ArtifactRequest {
            path: PathBuf::from("/etc/hostname"),
            media_type: None,
        }];

        let err = declare_artifacts(&reqs, &work, &run, &arts).unwrap_err();
        assert!(matches!(err, CaptureError::ArtifactTraversal(_)));
    }

    #[test]
    fn rejects_symlinked_artifacts_dir() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let real_arts = tmp.path().join("real-arts");
        let arts_link = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&run).unwrap();
        fs::create_dir_all(&real_arts).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real_arts, &arts_link).unwrap();

        fs::write(work.join("a.txt"), "data").unwrap();
        let reqs = vec![ArtifactRequest {
            path: PathBuf::from("a.txt"),
            media_type: None,
        }];

        let err = declare_artifacts(&reqs, &work, &run, &arts_link).unwrap_err();
        assert!(matches!(err, CaptureError::ArtifactSymlink(_)));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_dangling_final_symlink_destination() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let arts = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&run).unwrap();

        // Dangling symlink at the destination pointing outside the tree.
        let outside_target = tmp.path().join("escape.txt");
        let dest_link = arts.join("out.txt");
        fs::create_dir_all(&arts).unwrap();
        std::os::unix::fs::symlink(&outside_target, &dest_link).unwrap();

        fs::write(work.join("out.txt"), b"payload").unwrap();
        let reqs = vec![ArtifactRequest {
            path: PathBuf::from("out.txt"),
            media_type: None,
        }];

        let err = declare_artifacts(&reqs, &work, &run, &arts).unwrap_err();
        assert!(matches!(err, CaptureError::ArtifactDestinationExists(_)));

        // The dangling link must not have been followed: the outside file
        // must remain nonexistent and the link must still be a symlink.
        assert!(!outside_target.exists(), "symlink target was created");
        let meta = fs::symlink_metadata(&dest_link).unwrap();
        assert!(meta.file_type().is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_intermediate_parent_symlink_targeting_outside() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let arts = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&arts).unwrap();

        // Intermediate destination parent is a symlink to an existing
        // directory outside the artifacts tree.
        let victim_dir = tmp.path().join("victim");
        fs::create_dir_all(&victim_dir).unwrap();
        let sub_link = arts.join("sub");
        std::os::unix::fs::symlink(&victim_dir, &sub_link).unwrap();

        fs::create_dir_all(work.join("sub")).unwrap();
        fs::write(work.join("sub").join("out.txt"), b"payload").unwrap();
        let reqs = vec![ArtifactRequest {
            path: PathBuf::from("sub/out.txt"),
            media_type: None,
        }];

        let err = declare_artifacts(&reqs, &work, &run, &arts).unwrap_err();
        assert!(matches!(err, CaptureError::ArtifactSymlink(_)));

        // Nothing may have been written through the link.
        assert!(
            !victim_dir.join("out.txt").exists(),
            "file escaped through intermediate symlink"
        );
        assert_eq!(fs::read_dir(&victim_dir).unwrap().count(), 0);
    }

    #[test]
    fn rejects_existing_destination_file_without_truncating() {
        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run = tmp.path().join("run");
        let arts = tmp.path().join("artifacts");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&arts).unwrap();

        fs::write(work.join("a.txt"), "fresh data").unwrap();
        fs::write(arts.join("a.txt"), "original").unwrap();

        let reqs = vec![ArtifactRequest {
            path: PathBuf::from("a.txt"),
            media_type: None,
        }];

        let err = declare_artifacts(&reqs, &work, &run, &arts).unwrap_err();
        assert!(matches!(err, CaptureError::ArtifactDestinationExists(_)));
        assert_eq!(fs::read_to_string(arts.join("a.txt")).unwrap(), "original");
    }
}
