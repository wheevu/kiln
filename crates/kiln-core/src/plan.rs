//! Experiment plan and run plan types.

use serde::{Deserialize, Serialize};

use crate::capture::CapturePlan;
use crate::command::ResolvedCommand;
use crate::git::GitState;
use crate::id::{ExperimentId, RunPlanId};
use crate::parameter::Parameters;
use crate::seed::SeedSet;

/// A named repository participating in a cross-repository campaign.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DependencyRevision {
    pub path: std::path::PathBuf,
    pub git: GitState,
}

/// A fully resolved experiment plan ready for execution.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExperimentPlan {
    pub schema: String,
    pub experiment_id: ExperimentId,
    pub name: String,
    pub spec_hash: String,
    pub experiment_seed: u64,
    pub source_revision: Option<GitState>,
    #[serde(default)]
    pub dependencies: std::collections::BTreeMap<String, DependencyRevision>,
    pub build: Option<ResolvedCommand>,
    pub runs: Vec<RunPlan>,
    pub capture: CapturePlan,
    #[serde(default = "default_parallelism")]
    pub parallelism: u32,
    #[serde(default)]
    pub cpu_sets: Vec<Vec<usize>>,
    pub exclusive_machine: bool,
}

fn default_parallelism() -> u32 {
    1
}

/// A single run within an experiment plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunPlan {
    pub run_plan_id: RunPlanId,
    pub parameters: Parameters,
    pub repetition: usize,
    pub seeds: SeedSet,
    pub setup: Vec<ResolvedCommand>,
    pub warmup: usize,
    pub command: ResolvedCommand,
    pub teardown: Vec<ResolvedCommand>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::MetricSource;
    use crate::command::ResolvedCommand;
    use crate::parameter::ParameterValue;
    use crate::seed::SeedSet;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn make_plan() -> ExperimentPlan {
        let mut params = Parameters::new();
        params.insert("size".to_string(), ParameterValue::Integer(1024));

        let run_plan = RunPlan {
            run_plan_id: RunPlanId::new(),
            parameters: params,
            repetition: 0,
            seeds: SeedSet {
                experiment_seed: 42,
                run_seed: 100,
                fault_seed: 200,
                workload_seed: 300,
            },
            setup: vec![],
            warmup: 2,
            command: ResolvedCommand {
                script: "echo hello".to_string(),
                argv: vec![],
                cwd: PathBuf::from("."),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            },
            teardown: vec![],
        };

        ExperimentPlan {
            schema: "kiln/v1".to_string(),
            experiment_id: ExperimentId::new(),
            name: "test-experiment".to_string(),
            spec_hash: "abc123".to_string(),
            experiment_seed: 42,
            source_revision: None,
            dependencies: BTreeMap::new(),
            build: None,
            runs: vec![run_plan],
            capture: CapturePlan {
                environment: true,
                git: true,
                stdout: false,
                stderr: false,
                metric_source: MetricSource::None,
                files: vec![],
            },
            parallelism: 1,
            cpu_sets: vec![],
            exclusive_machine: false,
        }
    }

    #[test]
    fn experiment_plan_roundtrip() {
        let plan = make_plan();
        let json = serde_json::to_string(&plan).unwrap();
        let parsed: ExperimentPlan = serde_json::from_str(&json).unwrap();
        assert_eq!(plan, parsed);
    }

    #[test]
    fn run_plan_roundtrip() {
        let plan = make_plan();
        let run = &plan.runs[0];
        let json = serde_json::to_string(run).unwrap();
        let parsed: RunPlan = serde_json::from_str(&json).unwrap();
        assert_eq!(*run, parsed);
    }

    #[test]
    fn experiment_plan_with_git_state() {
        let mut plan = make_plan();
        plan.source_revision = Some(crate::git::GitState {
            repository_root: PathBuf::from("/repo"),
            remote_url: Some("https://example.com/repo.git".to_string()),
            commit: Some("abc123".to_string()),
            branch: Some("main".to_string()),
            dirty: false,
            tracked_diff_sha256: None,
            untracked_count: 0,
            untracked_sha256: None,
            submodule_state_sha256: None,
            submodules: BTreeMap::new(),
            worktree_state_sha256: None,
        });
        let json = serde_json::to_string(&plan).unwrap();
        let parsed: ExperimentPlan = serde_json::from_str(&json).unwrap();
        assert_eq!(plan, parsed);
    }
}
