//! End-to-end tests for kiln-engine.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::process::CommandExt;
use std::process::Command;

use kiln_core::*;
use tempfile::TempDir;

use crate::Engine;
use crate::StoredRunStatus;
use crate::error::EngineError;
use kiln_runner::{ExecutionRequest, NativeRunner, Runner};

/// Helper: init a git repo in tmp with an initial commit.
fn git_init(tmp: &TempDir) {
    Command::new("git")
        .args(["init", tmp.path().to_str().unwrap()])
        .output()
        .unwrap();
    Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@test.com",
            "commit",
            "--allow-empty",
            "-m",
            "init",
        ])
        .current_dir(tmp.path())
        .output()
        .unwrap();
}

/// Helper: build a minimal plan.
fn make_plan(tmp: &TempDir, name: &str, commands: Vec<&str>) -> ExperimentPlan {
    let runs: Vec<RunPlan> = commands
        .into_iter()
        .enumerate()
        .map(|(i, cmd)| {
            let mut params = Parameters::new();
            params.insert("idx".to_string(), ParameterValue::Integer(i as i64));
            RunPlan {
                run_plan_id: RunPlanId::new(),
                parameters: params,
                repetition: 0,
                seeds: SeedSet {
                    experiment_seed: 42,
                    run_seed: 100 + i as u64,
                    fault_seed: 200,
                    workload_seed: 300,
                },
                setup: vec![],
                warmup: 0,
                command: ResolvedCommand {
                    script: cmd.to_string(),
                    argv: vec![],
                    cwd: tmp.path().to_path_buf(),
                    timeout_ms: 10_000,
                    env: BTreeMap::new(),
                },
                teardown: vec![],
            }
        })
        .collect();

    ExperimentPlan {
        schema: "kiln/v1".to_string(),
        experiment_id: ExperimentId::new(),
        name: name.to_string(),
        spec_hash: "test-hash".to_string(),
        experiment_seed: 42,
        source_revision: None,
        dependencies: BTreeMap::new(),
        build: None,
        runs,
        capture: CapturePlan {
            environment: true,
            git: false,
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
fn successful_matrix_plan() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = make_plan(
        &tmp,
        "matrix-test",
        vec!["echo run1", "echo run2", "echo run3"],
    );
    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.total_runs, 3);
    assert_eq!(result.completed_runs, 3);
    assert_eq!(result.failed_runs, 0);
    assert_eq!(result.final_state, CampaignState::Complete);
    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records.len(), 3);
    for record in &records {
        assert_eq!(record.verdict, RunVerdict::Complete);
        assert_eq!(record.exit_status, ExitStatus::Code(0));
    }
}

#[test]
fn bounded_parallel_runs_overlap_without_timing_assumptions() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let first = tmp.path().join("first-ready");
    let second = tmp.path().join("second-ready");
    let wait_for_peer = |mine: &std::path::Path, peer: &std::path::Path| {
        format!(
            "touch '{}'; for _ in $(seq 1 200); do [ -e '{}' ] && exit 0; sleep 0.01; done; exit 1",
            mine.display(),
            peer.display()
        )
    };
    let first_command = wait_for_peer(&first, &second);
    let second_command = wait_for_peer(&second, &first);
    let mut plan = make_plan(
        &tmp,
        "parallel",
        vec![first_command.as_str(), second_command.as_str()],
    );
    plan.parallelism = 2;
    plan.capture.environment = false;
    // The spec layer requires explicit CPU sets. This engine-level test leaves
    // them empty so it remains portable on macOS, where affinity is unsupported.
    plan.cpu_sets.clear();

    let result = engine.run(&plan, "").unwrap();

    assert_eq!(result.completed_runs, 2);
}

#[test]
fn setup_warmup_teardown_ordering() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let order_file = tmp.path().join("order.txt");
    let of = order_file.to_str().unwrap().to_string();

    let plan = ExperimentPlan {
        schema: "kiln/v1".to_string(),
        experiment_id: ExperimentId::new(),
        name: "order-test".to_string(),
        spec_hash: "order-hash".to_string(),
        experiment_seed: 42,
        source_revision: None,
        dependencies: BTreeMap::new(),
        build: None,
        runs: vec![RunPlan {
            run_plan_id: RunPlanId::new(),
            parameters: Parameters::new(),
            repetition: 0,
            seeds: SeedSet {
                experiment_seed: 42,
                run_seed: 100,
                fault_seed: 200,
                workload_seed: 300,
            },
            setup: vec![ResolvedCommand {
                script: format!("echo setup >> {of}"),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            }],
            warmup: 2,
            command: ResolvedCommand {
                script: format!("echo measured >> {of}"),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            },
            teardown: vec![ResolvedCommand {
                script: format!("echo teardown >> {of}"),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            }],
        }],
        capture: CapturePlan {
            environment: true,
            git: false,
            stdout: false,
            stderr: false,
            metric_source: MetricSource::None,
            files: vec![],
        },
        parallelism: 1,
        cpu_sets: vec![],
        exclusive_machine: false,
    };

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 1);

    let content = fs::read_to_string(&order_file).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(
        lines,
        vec!["setup", "measured", "measured", "measured", "teardown"]
    );
}

#[test]
fn timeout_run() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = ExperimentPlan {
        schema: "kiln/v1".to_string(),
        experiment_id: ExperimentId::new(),
        name: "timeout-test".to_string(),
        spec_hash: "timeout-hash".to_string(),
        experiment_seed: 42,
        source_revision: None,
        dependencies: BTreeMap::new(),
        build: None,
        runs: vec![RunPlan {
            run_plan_id: RunPlanId::new(),
            parameters: Parameters::new(),
            repetition: 0,
            seeds: SeedSet {
                experiment_seed: 42,
                run_seed: 100,
                fault_seed: 200,
                workload_seed: 300,
            },
            setup: vec![],
            warmup: 0,
            command: ResolvedCommand {
                script: "sleep 60".to_string(),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 200,
                env: BTreeMap::new(),
            },
            teardown: vec![],
        }],
        capture: CapturePlan {
            environment: true,
            git: false,
            stdout: false,
            stderr: false,
            metric_source: MetricSource::None,
            files: vec![],
        },
        parallelism: 1,
        cpu_sets: vec![],
        exclusive_machine: false,
    };
    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.failed_runs, 1);
    assert_eq!(result.final_state, CampaignState::Failed);
    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].verdict, RunVerdict::TimedOut);

    // The attempt must end with a terminal RunStatus matching the verdict.
    let eid_str = plan.experiment_id.to_string();
    let run_id_str = records[0].run_id.to_string();
    let status: StoredRunStatus = engine.store.read_run_status(&eid_str, &run_id_str).unwrap();
    assert_eq!(status.state, RunState::TimedOut);
}

#[test]
fn failed_run_followed_by_next() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = make_plan(&tmp, "fail-next", vec!["exit 1", "echo ok"]);
    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.total_runs, 2);
    assert_eq!(result.completed_runs, 1);
    assert_eq!(result.failed_runs, 1);
    assert_eq!(result.final_state, CampaignState::Failed);
    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records.len(), 2);
    let failed = records
        .iter()
        .find(|r| r.verdict == RunVerdict::Failed)
        .unwrap();
    assert_eq!(failed.exit_status, ExitStatus::Code(1));
    let ok = records
        .iter()
        .find(|r| r.verdict == RunVerdict::Complete)
        .unwrap();
    assert_eq!(ok.exit_status, ExitStatus::Code(0));

    // Terminal statuses must match each verdict.
    let eid_str = plan.experiment_id.to_string();
    for record in &records {
        let status: StoredRunStatus = engine
            .store
            .read_run_status(&eid_str, &record.run_id.to_string())
            .unwrap();
        let expected = match record.verdict {
            RunVerdict::Complete => RunState::Complete,
            _ => RunState::Failed,
        };
        assert_eq!(status.state, expected);
    }
}

#[test]
fn manifest_written_after_summary_and_verifies() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = make_plan(&tmp, "manifest-test", vec!["echo a", "echo b"]);
    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.final_state, CampaignState::Complete);

    // summary.json is written before the manifest, so the manifest covers it.
    let eid_str = plan.experiment_id.to_string();
    let manifest: kiln_store::Manifest = engine
        .store
        .read_json_typed(&engine.store.campaign_manifest_path(&eid_str))
        .unwrap();
    let paths: Vec<_> = manifest.entries.iter().map(|e| e.path.as_str()).collect();
    assert!(
        paths.contains(&"summary.json"),
        "manifest must cover summary.json, got: {paths:?}"
    );

    let report = engine.store.verify_manifest(&eid_str).unwrap();
    assert!(
        report.is_ok(),
        "manifest verify failed after successful run: {report:?}"
    );
}

#[test]
fn initial_source_drift_does_not_create_campaign() {
    let tmp = TempDir::new().unwrap();
    git_init(&tmp);
    let engine = Engine::new(tmp.path());
    let source = GitState {
        repository_root: tmp.path().to_path_buf(),
        remote_url: None,
        commit: Some("deadbeef".to_string()),
        branch: None,
        dirty: false,
        tracked_diff_sha256: None,
        untracked_count: 0,
        untracked_sha256: None,
        submodule_state_sha256: None,
        submodules: std::collections::BTreeMap::new(),
        worktree_state_sha256: None,
    };
    let plan = ExperimentPlan {
        schema: "kiln/v1".to_string(),
        experiment_id: ExperimentId::new(),
        name: "resume-drift".to_string(),
        spec_hash: "drift-hash".to_string(),
        experiment_seed: 42,
        source_revision: Some(source),
        dependencies: BTreeMap::new(),
        build: Some(ResolvedCommand {
            script: "echo build".to_string(),
            argv: vec![],
            cwd: tmp.path().to_path_buf(),
            timeout_ms: 5000,
            env: BTreeMap::new(),
        }),
        runs: vec![RunPlan {
            run_plan_id: RunPlanId::new(),
            parameters: Parameters::new(),
            repetition: 0,
            seeds: SeedSet {
                experiment_seed: 42,
                run_seed: 100,
                fault_seed: 200,
                workload_seed: 300,
            },
            setup: vec![],
            warmup: 0,
            command: ResolvedCommand {
                script: "echo ok".to_string(),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            },
            teardown: vec![],
        }],
        capture: CapturePlan {
            environment: false,
            git: false,
            stdout: false,
            stderr: false,
            metric_source: MetricSource::None,
            files: vec![],
        },
        parallelism: 1,
        cpu_sets: vec![],
        exclusive_machine: false,
    };

    // Source verification happens before Kiln creates campaign state.
    let err = engine.run(&plan, "").unwrap_err();
    assert!(matches!(err, EngineError::SourceDrift { .. }));

    let eid_str = plan.experiment_id.to_string();
    assert!(!engine.store.campaign_dir(&eid_str).exists());
}

#[test]
fn dependency_drift_does_not_create_campaign() {
    let root = TempDir::new().unwrap();
    let dependency = TempDir::new().unwrap();
    git_init(&dependency);
    let mut plan = make_plan(&root, "dependency-drift", vec!["true"]);
    plan.dependencies.insert(
        "target".to_string(),
        DependencyRevision {
            path: dependency.path().to_path_buf(),
            git: kiln_capture::capture_git(dependency.path()).unwrap(),
        },
    );
    fs::write(dependency.path().join("new-untracked-file"), b"drift").unwrap();

    let engine = Engine::new(root.path());
    let error = engine.run(&plan, "").unwrap_err();
    assert!(matches!(error, EngineError::SourceDrift { .. }));
    assert!(
        !engine
            .store
            .campaign_dir(&plan.experiment_id.to_string())
            .exists()
    );
}

#[test]
fn resume_after_failed_campaign_does_not_retry_failures() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = make_plan(&tmp, "resume-failed", vec!["exit 1", "echo ok"]);

    let first = engine.run(&plan, "").unwrap();
    assert_eq!(first.completed_runs, 1);
    assert_eq!(first.failed_runs, 1);
    assert_eq!(first.final_state, CampaignState::Failed);

    let records_before = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records_before.len(), 2);

    // Resume must treat the terminal failure as finished: no retry, but it
    // stays failed in the final counters and state.
    let second = engine.resume(&plan.experiment_id).unwrap();
    assert_eq!(second.total_runs, 2);
    assert_eq!(second.completed_runs, 1);
    assert_eq!(second.failed_runs, 1);
    assert_eq!(second.final_state, CampaignState::Failed);

    let records_after = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(
        records_after.len(),
        records_before.len(),
        "terminal failure must not be retried"
    );
    let failed = records_after
        .iter()
        .find(|r| r.run_plan_id == plan.runs[0].run_plan_id)
        .unwrap();
    assert_eq!(failed.verdict, RunVerdict::Failed);
    assert_eq!(failed.exit_status, ExitStatus::Code(1));
}

#[test]
fn setup_failure_still_runs_teardown_and_commits_record() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let marker = tmp.path().join("teardown-marker.txt");
    let mk = marker.to_str().unwrap().to_string();

    let plan = ExperimentPlan {
        schema: "kiln/v1".to_string(),
        experiment_id: ExperimentId::new(),
        name: "setup-fail-teardown".to_string(),
        spec_hash: "hash".to_string(),
        experiment_seed: 42,
        source_revision: None,
        dependencies: BTreeMap::new(),
        build: None,
        runs: vec![RunPlan {
            run_plan_id: RunPlanId::new(),
            parameters: Parameters::new(),
            repetition: 0,
            seeds: SeedSet {
                experiment_seed: 42,
                run_seed: 100,
                fault_seed: 200,
                workload_seed: 300,
            },
            setup: vec![ResolvedCommand {
                script: "exit 3".to_string(),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            }],
            warmup: 0,
            command: ResolvedCommand {
                script: "echo measured".to_string(),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            },
            teardown: vec![ResolvedCommand {
                script: format!("echo teardown >> {mk}"),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            }],
        }],
        capture: CapturePlan {
            environment: false,
            git: false,
            stdout: false,
            stderr: false,
            metric_source: MetricSource::None,
            files: vec![],
        },
        parallelism: 1,
        cpu_sets: vec![],
        exclusive_machine: false,
    };

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 0);
    assert_eq!(result.failed_runs, 1);
    assert_eq!(result.final_state, CampaignState::Failed);

    // Teardown ran even though setup failed.
    let content = fs::read_to_string(&marker).unwrap();
    assert_eq!(content.trim(), "teardown");

    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].verdict, RunVerdict::FailedSetup);
    assert_eq!(records[0].exit_status, ExitStatus::Code(3));
    // The measured command never executed.
    assert_eq!(records[0].duration_ns, 0);

    let eid_str = plan.experiment_id.to_string();
    let status: StoredRunStatus = engine
        .store
        .read_run_status(&eid_str, &records[0].run_id.to_string())
        .unwrap();
    assert_eq!(status.state, RunState::Failed);
}

#[test]
fn warmup_failure_still_runs_teardown() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let marker = tmp.path().join("teardown-marker.txt");
    let mk = marker.to_str().unwrap().to_string();

    let plan = ExperimentPlan {
        schema: "kiln/v1".to_string(),
        experiment_id: ExperimentId::new(),
        name: "warmup-fail-teardown".to_string(),
        spec_hash: "hash".to_string(),
        experiment_seed: 42,
        source_revision: None,
        dependencies: BTreeMap::new(),
        build: None,
        runs: vec![RunPlan {
            run_plan_id: RunPlanId::new(),
            parameters: Parameters::new(),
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
                script: "exit 4".to_string(),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            },
            teardown: vec![ResolvedCommand {
                script: format!("echo teardown >> {mk}"),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            }],
        }],
        capture: CapturePlan {
            environment: false,
            git: false,
            stdout: false,
            stderr: false,
            metric_source: MetricSource::None,
            files: vec![],
        },
        parallelism: 1,
        cpu_sets: vec![],
        exclusive_machine: false,
    };

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.failed_runs, 1);

    let content = fs::read_to_string(&marker).unwrap();
    assert_eq!(content.trim(), "teardown");

    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].verdict, RunVerdict::FailedWarmup);
    assert_eq!(records[0].exit_status, ExitStatus::Code(4));
}

#[test]
fn measured_spawn_error_commits_failed_record_then_teardown() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let marker = tmp.path().join("teardown-marker.txt");
    let mk = marker.to_str().unwrap().to_string();

    let plan = ExperimentPlan {
        schema: "kiln/v1".to_string(),
        experiment_id: ExperimentId::new(),
        name: "spawn-error".to_string(),
        spec_hash: "hash".to_string(),
        experiment_seed: 42,
        source_revision: None,
        dependencies: BTreeMap::new(),
        build: None,
        runs: vec![RunPlan {
            run_plan_id: RunPlanId::new(),
            parameters: Parameters::new(),
            repetition: 0,
            seeds: SeedSet {
                experiment_seed: 42,
                run_seed: 100,
                fault_seed: 200,
                workload_seed: 300,
            },
            setup: vec![],
            warmup: 0,
            command: ResolvedCommand {
                script: "echo unreachable".to_string(),
                argv: vec![],
                // Nonexistent cwd makes the runner fail before spawn.
                cwd: tmp.path().join("does-not-exist"),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            },
            teardown: vec![ResolvedCommand {
                script: format!("echo teardown >> {mk}"),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            }],
        }],
        capture: CapturePlan {
            environment: false,
            git: false,
            stdout: false,
            stderr: false,
            metric_source: MetricSource::None,
            files: vec![],
        },
        parallelism: 1,
        cpu_sets: vec![],
        exclusive_machine: false,
    };

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.failed_runs, 1);
    assert_eq!(result.final_state, CampaignState::Failed);

    // Teardown still ran after the runner error.
    let content = fs::read_to_string(&marker).unwrap();
    assert_eq!(content.trim(), "teardown");

    // A committed RunRecord with SpawnError and Failed verdict exists.
    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].verdict, RunVerdict::Failed);
    match &records[0].exit_status {
        ExitStatus::SpawnError(detail) => {
            assert!(!detail.is_empty());
        }
        other => panic!("expected SpawnError, got {other:?}"),
    }

    let eid_str = plan.experiment_id.to_string();
    let status: StoredRunStatus = engine
        .store
        .read_run_status(&eid_str, &records[0].run_id.to_string())
        .unwrap();
    assert_eq!(status.state, RunState::Failed);
}

#[test]
fn duration_covers_measured_execution_only() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());

    let plan = ExperimentPlan {
        schema: "kiln/v1".to_string(),
        experiment_id: ExperimentId::new(),
        name: "duration-only-measured".to_string(),
        spec_hash: "hash".to_string(),
        experiment_seed: 42,
        source_revision: None,
        dependencies: BTreeMap::new(),
        build: None,
        runs: vec![RunPlan {
            run_plan_id: RunPlanId::new(),
            parameters: Parameters::new(),
            repetition: 0,
            seeds: SeedSet {
                experiment_seed: 42,
                run_seed: 100,
                fault_seed: 200,
                workload_seed: 300,
            },
            setup: vec![ResolvedCommand {
                script: "sleep 0.3".to_string(),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 10_000,
                env: BTreeMap::new(),
            }],
            warmup: 0,
            command: ResolvedCommand {
                script: "sleep 0.3".to_string(),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 10_000,
                env: BTreeMap::new(),
            },
            teardown: vec![ResolvedCommand {
                script: "sleep 0.3".to_string(),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 10_000,
                env: BTreeMap::new(),
            }],
        }],
        capture: CapturePlan {
            environment: false,
            git: false,
            stdout: false,
            stderr: false,
            metric_source: MetricSource::None,
            files: vec![],
        },
        parallelism: 1,
        cpu_sets: vec![],
        exclusive_machine: false,
    };

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 1);

    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    let duration_ns = records[0].duration_ns;
    // Measured sleep is ~300ms; if setup or teardown leaked into duration_ns
    // it would approach or exceed ~600ms.
    assert!(
        (150_000_000..=450_000_000).contains(&duration_ns),
        "duration_ns should cover measured execution only, got {duration_ns}"
    );
}

#[test]
fn env_capture_disabled_uses_empty_snapshot_without_capture() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let mut plan = make_plan(&tmp, "env-disabled", vec!["echo ok"]);
    plan.capture.environment = false;

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 1);

    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    let env = &records[0].environment;
    assert!(env.os.is_empty());
    assert!(env.arch.is_empty());
    assert!(env.hostname.is_empty());
    assert!(env.tools.is_empty());
}

#[test]
fn resume_recovers_nonterminal_status_with_dead_process_group() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = make_plan(&tmp, "crash-recovery", vec!["echo only"]);

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 1);

    let eid_str = plan.experiment_id.to_string();
    let original = engine.read_run_records(&plan.experiment_id).unwrap();
    let original_rid = original[0].run_id;
    let original_rid_str = original_rid.to_string();

    // Simulate a crash: mutable status remains, immutable record is gone.
    fs::remove_file(engine.store.run_record_path(&eid_str, &original_rid_str)).unwrap();

    // A process group from an already-reaped child: definitely dead.
    let probe = ExecutionRequest {
        command: "true".to_string(),
        argv: vec![],
        cpu_affinity: vec![],
        cwd: tmp.path().to_path_buf(),
        env: std::collections::HashMap::new(),
        stdout_path: tmp.path().join("probe.out"),
        stderr_path: tmp.path().join("probe.err"),
        timeout: std::time::Duration::from_secs(5),
        termination_grace: std::time::Duration::from_secs(1),
        runtime_env: None,
    };
    let probe_result = NativeRunner::new().execute(&probe).unwrap();

    let stale_status = StoredRunStatus {
        run_id: original_rid,
        run_plan_id: plan.runs[0].run_plan_id,
        experiment_id: plan.experiment_id,
        state: RunState::Running,
        stage: Some("measured".to_string()),
        process_id: Some(u32::try_from(probe_result.pid).unwrap()),
        process_group_id: Some(probe_result.process_group_id),
    };
    engine
        .store
        .write_run_status(&eid_str, &original_rid_str, &stale_status)
        .unwrap();

    let resumed = engine.resume(&plan.experiment_id).unwrap();
    assert_eq!(resumed.total_runs, 1);
    assert_eq!(resumed.completed_runs, 1);
    assert_eq!(resumed.failed_runs, 0);
    assert_eq!(resumed.final_state, CampaignState::Complete);

    // Both the preserved Interrupted record under the original RunId and a
    // fresh successful record under a new RunId must exist.
    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records.len(), 2);
    let interrupted = records
        .iter()
        .find(|r| r.run_id == original_rid)
        .expect("interrupted record must be preserved under original RunId");
    assert_eq!(interrupted.verdict, RunVerdict::Interrupted);
    assert_eq!(interrupted.run_plan_id, plan.runs[0].run_plan_id);
    let fresh = records
        .iter()
        .find(|r| r.verdict == RunVerdict::Complete)
        .expect("fresh successful record must exist");
    assert_ne!(fresh.run_id, original_rid);
    assert_eq!(fresh.run_plan_id, plan.runs[0].run_plan_id);

    // The recovered attempt ends with a terminal Interrupted status.
    let status: StoredRunStatus = engine
        .store
        .read_run_status(&eid_str, &original_rid_str)
        .unwrap();
    assert_eq!(status.state, RunState::Interrupted);
}

#[test]
fn resume_refuses_live_process_group() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = make_plan(&tmp, "live-pgid", vec!["echo only"]);

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 1);

    let eid_str = plan.experiment_id.to_string();
    let original = engine.read_run_records(&plan.experiment_id).unwrap();
    let original_rid = original[0].run_id;
    let original_rid_str = original_rid.to_string();

    fs::remove_file(engine.store.run_record_path(&eid_str, &original_rid_str)).unwrap();

    // Our own process group is definitely alive.
    let live_pgid = nix::unistd::getpgrp().as_raw();
    let stale_status = StoredRunStatus {
        run_id: original_rid,
        run_plan_id: plan.runs[0].run_plan_id,
        experiment_id: plan.experiment_id,
        state: RunState::Running,
        stage: Some("measured".to_string()),
        process_id: Some(std::process::id()),
        process_group_id: Some(live_pgid),
    };
    engine
        .store
        .write_run_status(&eid_str, &original_rid_str, &stale_status)
        .unwrap();

    let err = engine.resume(&plan.experiment_id).unwrap_err();
    match err {
        EngineError::InterruptProcessAlive { run_id, pgid } => {
            assert_eq!(run_id, original_rid_str);
            assert_eq!(pgid, live_pgid);
        }
        other => panic!("expected InterruptProcessAlive, got {other:?}"),
    }

    // Refusal leaves the store untouched: no synthetic record was committed.
    assert!(
        engine
            .read_run_records(&plan.experiment_id)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn source_drift_block() {
    let tmp = TempDir::new().unwrap();
    git_init(&tmp);
    let engine = Engine::new(tmp.path());
    let source = GitState {
        repository_root: tmp.path().to_path_buf(),
        remote_url: None,
        commit: Some("deadbeef".to_string()),
        branch: None,
        dirty: false,
        tracked_diff_sha256: None,
        untracked_count: 0,
        untracked_sha256: None,
        submodule_state_sha256: None,
        submodules: std::collections::BTreeMap::new(),
        worktree_state_sha256: None,
    };
    let plan = ExperimentPlan {
        schema: "kiln/v1".to_string(),
        experiment_id: ExperimentId::new(),
        name: "drift-test".to_string(),
        spec_hash: "drift-hash".to_string(),
        experiment_seed: 42,
        source_revision: Some(source),
        dependencies: BTreeMap::new(),
        build: None,
        runs: vec![RunPlan {
            run_plan_id: RunPlanId::new(),
            parameters: Parameters::new(),
            repetition: 0,
            seeds: SeedSet {
                experiment_seed: 42,
                run_seed: 100,
                fault_seed: 200,
                workload_seed: 300,
            },
            setup: vec![],
            warmup: 0,
            command: ResolvedCommand {
                script: "echo ok".to_string(),
                argv: vec![],
                cwd: tmp.path().to_path_buf(),
                timeout_ms: 5000,
                env: BTreeMap::new(),
            },
            teardown: vec![],
        }],
        capture: CapturePlan {
            environment: true,
            git: false,
            stdout: false,
            stderr: false,
            metric_source: MetricSource::None,
            files: vec![],
        },
        parallelism: 1,
        cpu_sets: vec![],
        exclusive_machine: false,
    };
    let result = engine.run(&plan, "");
    assert!(result.is_err());
    let err = result.unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("source drift") || msg.contains("commit drift"),
        "unexpected error: {msg}"
    );
}

#[test]
fn resume_from_synthetic_interrupted_record() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = make_plan(&tmp, "resume-test", vec!["echo first", "echo second"]);

    // Run the full plan first (stores full plan on disk, records both runs).
    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 2);

    // Overwrite second run's record with Interrupted verdict to simulate a crash.
    let eid_str = plan.experiment_id.to_string();
    let second_run_id = engine
        .read_run_records(&plan.experiment_id)
        .unwrap()
        .into_iter()
        .find(|record| record.run_plan_id == plan.runs[1].run_plan_id)
        .unwrap()
        .run_id;
    let second_run_id = second_run_id.to_string();
    let record_path = engine.store.run_record_path(&eid_str, &second_run_id);
    let interrupted_record = RunRecord {
        run_id: RunId::new(),
        run_plan_id: plan.runs[1].run_plan_id,
        experiment_id: plan.experiment_id,
        parameters: plan.runs[1].parameters.clone(),
        repetition: plan.runs[1].repetition,
        seeds: plan.runs[1].seeds.clone(),
        started_at: String::new(),
        duration_ns: 0,
        exit_status: ExitStatus::SpawnError("interrupted".to_string()),
        environment: EnvironmentSnapshot {
            os: "test".to_string(),
            arch: "test".to_string(),
            hostname: "test".to_string(),
            kernel: None,
            logical_cpus: None,
            total_ram_bytes: None,
            load_average: None,
            tools: BTreeMap::new(),
            extra: BTreeMap::new(),
        },
        metrics: MetricSet::new(),
        artifacts: std::collections::BTreeMap::new(),
        verdict: RunVerdict::Interrupted,
        stage_errors: vec!["test: synthetic interrupt".to_string()],
    };
    std::fs::remove_file(&record_path).unwrap();
    engine
        .store
        .commit_run_record(&eid_str, &second_run_id, &interrupted_record)
        .unwrap();

    // Resume: the second run should be re-executed.
    let result = engine.resume(&plan.experiment_id).unwrap();
    assert_eq!(result.total_runs, 2);
    assert_eq!(result.completed_runs, 2);
    assert_eq!(result.failed_runs, 0);
    assert_eq!(result.final_state, CampaignState::Complete);
}

#[test]
fn completed_record_unchanged_on_resume() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = make_plan(&tmp, "idempotent", vec!["echo first", "echo second"]);

    // Run fully.
    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 2);

    // Read records before resume.
    let records_before = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records_before.len(), 2);

    // Resume (should be no-op since all complete).
    let result = engine.resume(&plan.experiment_id).unwrap();
    assert_eq!(result.completed_runs, 2);
    assert_eq!(result.final_state, CampaignState::Complete);

    // Read records after resume.
    let records_after = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records_after.len(), 2);
    // Records should be identical.
    for (before, after) in records_before.iter().zip(records_after.iter()) {
        assert_eq!(before.run_id, after.run_id);
        assert_eq!(before.verdict, after.verdict);
        assert_eq!(before.duration_ns, after.duration_ns);
    }
}

// ---------------------------------------------------------------------------
// Stdout/stderr capture hardening
// ---------------------------------------------------------------------------

#[test]
fn stdout_capture_symlink_fails_closed_and_outside_target_untouched() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());

    // The victim lives outside every run directory.
    let victim = tmp.path().join("victim.txt");
    fs::write(&victim, "do-not-touch").unwrap();
    let victim_path = victim.to_str().unwrap().to_string();

    let mut plan = make_plan(&tmp, "symlink-capture", vec!["echo measured output"]);
    plan.capture.stdout = true;
    plan.runs[0].setup = vec![ResolvedCommand {
        // Park a symlink at the capture destination before the measured
        // command runs; the copy must never follow it.
        script: format!("ln -s '{victim_path}' \"$KILN_RUN_DIR/artifacts/stdout.log\""),
        argv: vec![],
        cwd: tmp.path().to_path_buf(),
        timeout_ms: 5000,
        env: BTreeMap::new(),
    }];
    plan.runs[0].teardown = vec![ResolvedCommand {
        // Remove the planted link so campaign finalization (whose manifest
        // walk rejects any symlink) can still certify the store.
        script: "rm -f \"$KILN_RUN_DIR/artifacts/stdout.log\"".to_string(),
        argv: vec![],
        cwd: tmp.path().to_path_buf(),
        timeout_ms: 5000,
        env: BTreeMap::new(),
    }];

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 0);
    assert_eq!(result.failed_runs, 1);

    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].verdict, RunVerdict::FailedCapture);
    assert!(
        records[0]
            .stage_errors
            .iter()
            .any(|e| e.contains("capture stdout log failed")),
        "requested log copy failure must be recorded, got: {:?}",
        records[0].stage_errors
    );

    // The outside target is byte-identical: the capture never followed the
    // link, and nothing was captured through it.
    assert_eq!(fs::read_to_string(&victim).unwrap(), "do-not-touch");
    assert!(
        !records[0].artifacts.contains_key("stdout.log"),
        "failed capture must not produce a stdout.log artifact"
    );
}

#[test]
fn stderr_capture_symlink_fails_closed() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());

    let victim = tmp.path().join("victim-err.txt");
    fs::write(&victim, "untouched").unwrap();
    let victim_path = victim.to_str().unwrap().to_string();

    let mut plan = make_plan(&tmp, "symlink-capture-stderr", vec!["echo boom >&2"]);
    plan.capture.stderr = true;
    plan.runs[0].setup = vec![ResolvedCommand {
        script: format!("ln -s '{victim_path}' \"$KILN_RUN_DIR/artifacts/stderr.log\""),
        argv: vec![],
        cwd: tmp.path().to_path_buf(),
        timeout_ms: 5000,
        env: BTreeMap::new(),
    }];
    plan.runs[0].teardown = vec![ResolvedCommand {
        script: "rm -f \"$KILN_RUN_DIR/artifacts/stderr.log\"".to_string(),
        argv: vec![],
        cwd: tmp.path().to_path_buf(),
        timeout_ms: 5000,
        env: BTreeMap::new(),
    }];

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.failed_runs, 1);

    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records[0].verdict, RunVerdict::FailedCapture);
    assert!(
        records[0]
            .stage_errors
            .iter()
            .any(|e| e.contains("capture stderr log failed"))
    );
    assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
}

#[test]
fn stdout_capture_succeeds_and_hashes_without_symlink() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());

    let mut plan = make_plan(&tmp, "capture-ok", vec!["echo hello capture"]);
    plan.capture.stdout = true;

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 1);

    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records[0].verdict, RunVerdict::Complete);
    let artifact = &records[0].artifacts["stdout.log"];
    assert_eq!(artifact.media_type, "text/plain");

    let eid_str = plan.experiment_id.to_string();
    let run_dir = engine
        .store
        .run_dir(&eid_str, &records[0].run_id.to_string());
    let captured = fs::read_to_string(run_dir.join("artifacts").join("stdout.log")).unwrap();
    assert_eq!(captured, "hello capture\n");
}

// ---------------------------------------------------------------------------
// Launch handshake: crash recovery without a persisted PGID
// ---------------------------------------------------------------------------

#[test]
fn resume_refuses_live_launcher_even_when_status_pgid_absent() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = make_plan(&tmp, "live-launcher", vec!["echo only"]);

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 1);

    let eid_str = plan.experiment_id.to_string();
    let original = engine.read_run_records(&plan.experiment_id).unwrap();
    let original_rid = original[0].run_id;
    let original_rid_str = original_rid.to_string();

    // Crash after spawn but before observer persistence: no immutable
    // record, status without PGID, but launch.pid on disk.
    fs::remove_file(engine.store.run_record_path(&eid_str, &original_rid_str)).unwrap();
    let run_dir = engine.store.run_dir(&eid_str, &original_rid_str);
    let mut live_child = Command::new("/bin/sh")
        .arg("-c")
        .arg("while :; do sleep 1; done")
        .arg(&original_rid_str)
        .process_group(0)
        .spawn()
        .unwrap();
    let live_pgid = i32::try_from(live_child.id()).unwrap();
    fs::write(
        run_dir.join("launch.pid"),
        format!("{live_pgid} {original_rid_str}\n"),
    )
    .unwrap();
    let stale_status = StoredRunStatus {
        run_id: original_rid,
        run_plan_id: plan.runs[0].run_plan_id,
        experiment_id: plan.experiment_id,
        state: RunState::Running,
        stage: Some("measured".to_string()),
        process_id: None,
        process_group_id: None,
    };
    engine
        .store
        .write_run_status(&eid_str, &original_rid_str, &stale_status)
        .unwrap();

    let err = engine.resume(&plan.experiment_id).unwrap_err();
    match err {
        EngineError::InterruptProcessAlive { run_id, pgid } => {
            assert_eq!(run_id, original_rid_str);
            assert_eq!(pgid, live_pgid);
        }
        other => panic!("expected InterruptProcessAlive, got {other:?}"),
    }
    let _ = nix::sys::signal::killpg(
        nix::unistd::Pid::from_raw(live_pgid),
        nix::sys::signal::Signal::SIGKILL,
    );
    let _ = live_child.wait();

    // Refusal leaves the store untouched.
    assert!(
        engine
            .read_run_records(&plan.experiment_id)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn resume_recovers_dead_launcher_without_status_pgid_and_cleans_launch_pid() {
    let tmp = TempDir::new().unwrap();
    let engine = Engine::new(tmp.path());
    let plan = make_plan(&tmp, "dead-launcher", vec!["echo only"]);

    let result = engine.run(&plan, "").unwrap();
    assert_eq!(result.completed_runs, 1);

    let eid_str = plan.experiment_id.to_string();
    let original = engine.read_run_records(&plan.experiment_id).unwrap();
    let original_rid = original[0].run_id;
    let original_rid_str = original_rid.to_string();

    fs::remove_file(engine.store.run_record_path(&eid_str, &original_rid_str)).unwrap();
    let run_dir = engine.store.run_dir(&eid_str, &original_rid_str);

    // A process group from an already-reaped child: definitely dead.
    let probe = ExecutionRequest {
        command: "true".to_string(),
        argv: vec![],
        cpu_affinity: vec![],
        cwd: tmp.path().to_path_buf(),
        env: std::collections::HashMap::new(),
        stdout_path: tmp.path().join("probe.out"),
        stderr_path: tmp.path().join("probe.err"),
        timeout: std::time::Duration::from_secs(5),
        termination_grace: std::time::Duration::from_secs(1),
        runtime_env: None,
    };
    let probe_result = NativeRunner::new().execute(&probe).unwrap();

    fs::write(
        run_dir.join("launch.pid"),
        format!("{} {original_rid_str}\n", probe_result.process_group_id),
    )
    .unwrap();
    let stale_status = StoredRunStatus {
        run_id: original_rid,
        run_plan_id: plan.runs[0].run_plan_id,
        experiment_id: plan.experiment_id,
        state: RunState::Running,
        stage: Some("measured".to_string()),
        process_id: None,
        process_group_id: None,
    };
    engine
        .store
        .write_run_status(&eid_str, &original_rid_str, &stale_status)
        .unwrap();

    let resumed = engine.resume(&plan.experiment_id).unwrap();
    assert_eq!(resumed.completed_runs, 1);

    let records = engine.read_run_records(&plan.experiment_id).unwrap();
    assert_eq!(records.len(), 2);
    let interrupted = records
        .iter()
        .find(|r| r.run_id == original_rid)
        .expect("interrupted record must exist under original RunId");
    assert_eq!(interrupted.verdict, RunVerdict::Interrupted);

    // Dead launcher record is cleaned after recovery.
    assert!(!run_dir.join("launch.pid").exists());
}

// ---------------------------------------------------------------------------
// Untracked provenance
// ---------------------------------------------------------------------------

#[test]
fn untracked_content_change_blocks_resume_without_count_change() {
    let tmp = TempDir::new().unwrap();
    git_init(&tmp);

    // .kiln/ is ignored so the store never pollutes the fingerprint.
    fs::write(tmp.path().join(".gitignore"), ".kiln/\n").unwrap();
    // Untracked file whose content will change without changing the count.
    fs::write(tmp.path().join("seed.txt"), "version-1").unwrap();

    let engine = Engine::new(tmp.path());
    let source = kiln_capture::capture_git(tmp.path()).unwrap();
    assert_eq!(source.untracked_count, 2, ".gitignore + seed.txt");
    assert!(source.untracked_sha256.is_some());

    let mut plan = make_plan(&tmp, "untracked-drift", vec!["echo ok"]);
    plan.source_revision = Some(source);

    let first = engine.run(&plan, "").unwrap();
    assert_eq!(first.completed_runs, 1);

    // Content changes, count does not: resume must refuse.
    fs::write(tmp.path().join("seed.txt"), "version-2").unwrap();

    let err = engine.resume(&plan.experiment_id).unwrap_err();
    match &err {
        EngineError::SourceDrift { detail } => {
            assert!(
                detail.contains("untracked content drift"),
                "unexpected drift detail: {detail}"
            );
        }
        other => panic!("expected SourceDrift, got {other:?}"),
    }

    let eid_str = plan.experiment_id.to_string();
    let status: crate::StoredCampaignStatus = engine.store.read_campaign_status(&eid_str).unwrap();
    assert_eq!(status.state, CampaignState::Blocked);
}
