#![deny(unsafe_code)]

pub mod artifacts;
pub mod environment;
mod error;
pub mod git;
pub mod hash;
pub mod metrics;
pub mod preflight;

pub use artifacts::{declare_artifacts, declare_artifacts_with_limit};
pub use environment::capture_environment;
pub use error::CaptureError;
pub use git::capture_git;
pub use hash::{sha256_bytes, sha256_file};
pub use metrics::extract_stdout_json;
pub use preflight::{PreflightReport, run_preflight};

// Re-export core domain types for downstream consumers.
pub use kiln_core::{
    Artifact, ArtifactManifest, ArtifactRequest, CapturePlan, Metric, MetricSet, MetricValue,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    /// Integration test: capture outputs embed directly in RunRecord without conversion.
    #[test]
    fn capture_outputs_embed_in_run_record() {
        use kiln_core::{
            ExitStatus, ExperimentId, ParameterValue, RunId, RunPlanId, RunRecord, RunVerdict,
            SeedSet,
        };

        let tmp = TempDir::new().unwrap();
        let work = tmp.path().join("run").join("work");
        let run_dir = tmp.path().join("run");
        let arts_dir = tmp.path().join("artifacts");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();

        // Create a source file for artifact capture
        std::fs::write(work.join("result.json"), b"{\"ok\":true}").unwrap();

        // Simulate capture: git (skip if not a repo), environment, metrics, artifacts
        let env = capture_environment().unwrap();

        // Write a fake stdout with metrics
        let stdout_path = tmp.path().join("stdout.json");
        let mut f = std::fs::File::create(&stdout_path).unwrap();
        writeln!(
            f,
            r#"{{"kiln_metrics": {{"latency": {{"value": 1.5, "unit": "ms"}}, "passed": true}}}}"#
        )
        .unwrap();
        let metrics = extract_stdout_json(&stdout_path).unwrap();

        let reqs = vec![ArtifactRequest {
            path: std::path::PathBuf::from("result.json"),
            media_type: Some("application/json".to_string()),
        }];
        let manifest = declare_artifacts(&reqs, &work, &run_dir, &arts_dir).unwrap();

        // Build a RunRecord using capture outputs directly - no conversion needed
        let mut params = kiln_core::Parameters::new();
        params.insert("threads".to_string(), ParameterValue::Integer(4));

        let record = RunRecord {
            run_id: RunId::new(),
            run_plan_id: RunPlanId::new(),
            experiment_id: ExperimentId::new(),
            parameters: params,
            repetition: 0,
            seeds: SeedSet {
                experiment_seed: 42,
                run_seed: 100,
                fault_seed: 200,
                workload_seed: 300,
            },
            started_at: "2026-01-01T00:00:00Z".to_string(),
            duration_ns: 1_000_000_000,
            exit_status: ExitStatus::Code(0),
            environment: env,
            metrics,
            artifacts: manifest.artifacts,
            verdict: RunVerdict::Complete,
            stage_errors: vec![],
        };

        // Verify roundtrip: serialize and deserialize the complete record
        let json = serde_json::to_string_pretty(&record).unwrap();
        let parsed: RunRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(record, parsed);

        // Verify the embedded data
        assert!(parsed.metrics.contains_key("latency"));
        assert!(parsed.metrics.contains_key("passed"));
        assert!(parsed.artifacts.contains_key("result.json"));
        assert!(!parsed.environment.os.is_empty());
    }
}
