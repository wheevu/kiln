//! Run record type for completed or failed runs.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::artifact::Artifact;
use crate::exit::{ExitStatus, RunVerdict};
use crate::git::EnvironmentSnapshot;
use crate::id::{ExperimentId, RunId, RunPlanId};
use crate::metric::MetricSet;
use crate::parameter::Parameters;
use crate::seed::SeedSet;

/// Complete record of a single run attempt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunRecord {
    pub run_id: RunId,
    pub run_plan_id: RunPlanId,
    pub experiment_id: ExperimentId,
    pub parameters: Parameters,
    pub repetition: usize,
    pub seeds: SeedSet,
    pub started_at: String,
    pub duration_ns: u64,
    pub exit_status: ExitStatus,
    pub environment: EnvironmentSnapshot,
    pub metrics: MetricSet,
    pub artifacts: BTreeMap<String, Artifact>,
    pub verdict: RunVerdict,
    pub stage_errors: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit::ExitStatus;
    use crate::parameter::ParameterValue;
    use std::path::PathBuf;

    fn make_record() -> RunRecord {
        let mut params = Parameters::new();
        params.insert("threads".to_string(), ParameterValue::Integer(8));
        params.insert(
            "dataset".to_string(),
            ParameterValue::String("small".to_string()),
        );

        let mut metrics = MetricSet::new();
        metrics.insert(
            "latency_p99".to_string(),
            crate::metric::Metric {
                value: crate::metric::MetricValue::Float(1.23),
                unit: Some("ms".to_string()),
                aggregation: Some("p99".to_string()),
            },
        );

        let mut artifacts = BTreeMap::new();
        artifacts.insert(
            "bench.json".to_string(),
            Artifact {
                path: PathBuf::from("results/bench.json"),
                sha256: "abc123".to_string(),
                media_type: "application/json".to_string(),
                size: 1024,
            },
        );

        let mut tools = BTreeMap::new();
        tools.insert("rustc".to_string(), "1.75.0".to_string());
        let mut extra = BTreeMap::new();
        extra.insert("CC".to_string(), "clang".to_string());

        RunRecord {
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
            duration_ns: 1_500_000_000,
            exit_status: ExitStatus::Code(0),
            environment: EnvironmentSnapshot {
                os: "macos".to_string(),
                arch: "aarch64".to_string(),
                hostname: "dev".to_string(),
                kernel: Some("24.0.0".to_string()),
                logical_cpus: Some(8),
                total_ram_bytes: Some(8_589_934_592),
                load_average: Some([1.0, 2.0, 1.5]),
                tools,
                extra,
            },
            metrics,
            artifacts,
            verdict: RunVerdict::Complete,
            stage_errors: vec![],
        }
    }

    #[test]
    fn run_record_roundtrip() {
        let record = make_record();
        let json = serde_json::to_string(&record).unwrap();
        let parsed: RunRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(record, parsed);
    }

    #[test]
    fn run_record_with_stage_errors() {
        let mut record = make_record();
        record.stage_errors = vec![
            "setup failed: missing dep".to_string(),
            "capture failed: file not found".to_string(),
        ];
        record.verdict = RunVerdict::FailedCapture;
        let json = serde_json::to_string(&record).unwrap();
        let parsed: RunRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(record, parsed);
        assert_eq!(parsed.stage_errors.len(), 2);
    }

    #[test]
    fn run_record_with_failed_verdict() {
        let mut record = make_record();
        record.exit_status = ExitStatus::Code(1);
        record.verdict = RunVerdict::Failed;
        record.duration_ns = 500_000_000;
        let json = serde_json::to_string(&record).unwrap();
        let parsed: RunRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(record, parsed);
    }
}
