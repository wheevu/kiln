//! Capture domain: metric sources, artifact requests, and capture plans.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where to source metrics from a run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum MetricSource {
    /// No metric capture.
    None,
    /// Parse structured metrics from stdout JSON.
    StdoutJson,
}

/// A declared file artifact to capture after a run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArtifactRequest {
    pub path: PathBuf,
    pub media_type: Option<String>,
}

/// Capture plan describing what to gather after each run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CapturePlan {
    pub environment: bool,
    pub git: bool,
    pub stdout: bool,
    pub stderr: bool,
    pub metric_source: MetricSource,
    pub files: Vec<ArtifactRequest>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_source_roundtrip() {
        let m = MetricSource::StdoutJson;
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(json, "\"stdout_json\"");
        let parsed: MetricSource = serde_json::from_str(&json).unwrap();
        assert_eq!(m, parsed);
    }

    #[test]
    fn metric_source_none_roundtrip() {
        let m = MetricSource::None;
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(json, "\"none\"");
        let parsed: MetricSource = serde_json::from_str(&json).unwrap();
        assert_eq!(m, parsed);
    }

    #[test]
    fn artifact_request_roundtrip() {
        let req = ArtifactRequest {
            path: PathBuf::from("results/output.json"),
            media_type: Some("application/json".to_string()),
        };
        let json = serde_json::to_string(&req).unwrap();
        let parsed: ArtifactRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(req, parsed);
    }

    #[test]
    fn capture_plan_roundtrip() {
        let plan = CapturePlan {
            environment: true,
            git: true,
            stdout: false,
            stderr: false,
            metric_source: MetricSource::StdoutJson,
            files: vec![
                ArtifactRequest {
                    path: PathBuf::from("bench.json"),
                    media_type: None,
                },
                ArtifactRequest {
                    path: PathBuf::from("output.bin"),
                    media_type: Some("application/octet-stream".to_string()),
                },
            ],
        };
        let json = serde_json::to_string(&plan).unwrap();
        let parsed: CapturePlan = serde_json::from_str(&json).unwrap();
        assert_eq!(plan, parsed);
    }
}
