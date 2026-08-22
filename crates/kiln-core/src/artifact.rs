//! Artifact and artifact manifest types.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// A captured artifact with provenance information.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Artifact {
    pub path: PathBuf,
    pub sha256: String,
    pub media_type: String,
    pub size: u64,
}

/// Manifest of all artifacts committed for a run or campaign.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArtifactManifest {
    pub artifacts: BTreeMap<String, Artifact>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_roundtrip() {
        let a = Artifact {
            path: PathBuf::from("results/bench.json"),
            sha256: "abc123def456".to_string(),
            media_type: "application/json".to_string(),
            size: 2048,
        };
        let json = serde_json::to_string(&a).unwrap();
        let parsed: Artifact = serde_json::from_str(&json).unwrap();
        assert_eq!(a, parsed);
    }

    #[test]
    fn artifact_manifest_roundtrip() {
        let mut manifest = ArtifactManifest {
            artifacts: BTreeMap::new(),
        };
        manifest.artifacts.insert(
            "bench.json".to_string(),
            Artifact {
                path: PathBuf::from("results/bench.json"),
                sha256: "abc123".to_string(),
                media_type: "application/json".to_string(),
                size: 1024,
            },
        );
        manifest.artifacts.insert(
            "output.bin".to_string(),
            Artifact {
                path: PathBuf::from("results/output.bin"),
                sha256: "def456".to_string(),
                media_type: "application/octet-stream".to_string(),
                size: 4096,
            },
        );
        let json = serde_json::to_string(&manifest).unwrap();
        let parsed: ArtifactManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(manifest, parsed);
    }

    #[test]
    fn artifact_manifest_btreemap_sorted() {
        let mut manifest = ArtifactManifest {
            artifacts: BTreeMap::new(),
        };
        manifest.artifacts.insert(
            "z-file".to_string(),
            Artifact {
                path: PathBuf::from("z"),
                sha256: "1".to_string(),
                media_type: "text/plain".to_string(),
                size: 1,
            },
        );
        manifest.artifacts.insert(
            "a-file".to_string(),
            Artifact {
                path: PathBuf::from("a"),
                sha256: "2".to_string(),
                media_type: "text/plain".to_string(),
                size: 2,
            },
        );
        let json = serde_json::to_string(&manifest).unwrap();
        // BTreeMap ensures sorted keys in JSON output
        let a_pos = json.find("a-file").unwrap();
        let z_pos = json.find("z-file").unwrap();
        assert!(a_pos < z_pos);
    }
}
