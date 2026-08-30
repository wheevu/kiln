//! Git state and environment snapshot types.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Snapshot of the Git repository state at the time of experiment planning.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GitState {
    pub repository_root: PathBuf,
    pub remote_url: Option<String>,
    pub commit: Option<String>,
    pub branch: Option<String>,
    pub dirty: bool,
    pub tracked_diff_sha256: Option<String>,
    pub untracked_count: u64,
    /// SHA-256 fingerprint over every untracked file's relative path plus its
    /// content (or its symlink target bytes, without following the link).
    ///
    /// Filenames are folded into the hash and never stored. `None` when the
    /// working tree has no untracked files.
    #[serde(default)]
    pub untracked_sha256: Option<String>,
    pub submodule_state_sha256: Option<String>,
    /// Exact submodule path to commit mapping when submodules exist.
    #[serde(default)]
    pub submodules: BTreeMap<String, String>,
    /// Hash of `git worktree list --porcelain` for worktree provenance.
    #[serde(default)]
    pub worktree_state_sha256: Option<String>,
}

/// Environment snapshot capturing machine state for reproducibility.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EnvironmentSnapshot {
    pub os: String,
    pub arch: String,
    pub hostname: String,
    pub kernel: Option<String>,
    pub logical_cpus: Option<usize>,
    pub total_ram_bytes: Option<u64>,
    pub load_average: Option<[f64; 3]>,
    pub tools: BTreeMap<String, String>,
    pub extra: BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_state_roundtrip() {
        let state = GitState {
            repository_root: PathBuf::from("/home/user/kiln"),
            remote_url: Some("https://github.com/user/kiln.git".to_string()),
            commit: Some("abc123def456".to_string()),
            branch: Some("main".to_string()),
            dirty: false,
            tracked_diff_sha256: None,
            untracked_count: 0,
            untracked_sha256: None,
            submodule_state_sha256: None,
            submodules: BTreeMap::new(),
            worktree_state_sha256: None,
        };
        let json = serde_json::to_string(&state).unwrap();
        let parsed: GitState = serde_json::from_str(&json).unwrap();
        assert_eq!(state, parsed);
    }

    #[test]
    fn git_state_dirty_with_diff() {
        let state = GitState {
            repository_root: PathBuf::from("/repo"),
            remote_url: None,
            commit: None,
            branch: None,
            dirty: true,
            tracked_diff_sha256: Some("abc123".to_string()),
            untracked_count: 5,
            untracked_sha256: Some("fingerprint".to_string()),
            submodule_state_sha256: Some("def456".to_string()),
            submodules: BTreeMap::from([("deps/lib".to_string(), "def456".to_string())]),
            worktree_state_sha256: Some("worktrees".to_string()),
        };
        let json = serde_json::to_string(&state).unwrap();
        let parsed: GitState = serde_json::from_str(&json).unwrap();
        assert_eq!(state, parsed);
        assert!(parsed.dirty);
    }

    #[test]
    fn git_state_deserializes_without_untracked_sha256() {
        // source.json written before untracked provenance existed must still load.
        let legacy = r#"{
            "repository_root": "/repo",
            "remote_url": null,
            "commit": null,
            "branch": null,
            "dirty": false,
            "tracked_diff_sha256": null,
            "untracked_count": 0,
            "submodule_state_sha256": null
        }"#;
        let parsed: GitState = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.untracked_sha256, None);
        assert!(parsed.submodules.is_empty());
        assert_eq!(parsed.worktree_state_sha256, None);
    }

    #[test]
    fn environment_snapshot_roundtrip() {
        let mut tools = BTreeMap::new();
        tools.insert("rustc".to_string(), "1.75.0".to_string());
        tools.insert("cargo".to_string(), "1.75.0".to_string());

        let mut extra = BTreeMap::new();
        extra.insert("VARIANT".to_string(), "avx2".to_string());

        let env = EnvironmentSnapshot {
            os: "macos".to_string(),
            arch: "aarch64".to_string(),
            hostname: "dev-machine".to_string(),
            kernel: Some("24.0.0".to_string()),
            logical_cpus: Some(12),
            total_ram_bytes: Some(17_179_869_184),
            load_average: Some([1.5, 2.0, 1.8]),
            tools,
            extra,
        };
        let json = serde_json::to_string(&env).unwrap();
        let parsed: EnvironmentSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(env, parsed);
    }

    #[test]
    fn environment_snapshot_optional_fields_none() {
        let env = EnvironmentSnapshot {
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
            hostname: "ci-runner".to_string(),
            kernel: None,
            logical_cpus: None,
            total_ram_bytes: None,
            load_average: None,
            tools: BTreeMap::new(),
            extra: BTreeMap::new(),
        };
        let json = serde_json::to_string(&env).unwrap();
        let parsed: EnvironmentSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(env, parsed);
        assert!(parsed.kernel.is_none());
        assert!(parsed.logical_cpus.is_none());
        assert!(parsed.total_ram_bytes.is_none());
        assert!(parsed.load_average.is_none());
    }
}
