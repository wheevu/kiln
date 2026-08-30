//! Kiln engine: campaign lifecycle orchestration and resume behavior.
//!
//! Creates campaigns, persists immutable plans, executes build and run phases,
//! captures evidence, and resumes interrupted campaigns.

pub mod error;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use kiln_capture::{
    capture_environment, declare_artifacts_with_limit, extract_stdout_json, run_preflight,
};
use kiln_core::{
    ArtifactRequest, CampaignState, EnvironmentSnapshot, ExitStatus, ExperimentId, ExperimentPlan,
    MetricSet, RunId, RunPlan, RunPlanId, RunRecord, RunState, RunVerdict,
};
use kiln_runner::{ExecutionRequest, NativeRunner, OnSpawn, Outcome, Runner};
use kiln_store::Store;

pub use error::EngineError;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// Result of executing or resuming a campaign.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CampaignResult {
    pub experiment_id: ExperimentId,
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
    pub final_state: CampaignState,
}

// ---------------------------------------------------------------------------
// Internal mutable status types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredCampaignStatus {
    pub experiment_id: ExperimentId,
    pub state: CampaignState,
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredRunStatus {
    pub run_id: RunId,
    pub run_plan_id: RunPlanId,
    pub experiment_id: ExperimentId,
    pub state: RunState,
    pub stage: Option<String>,
    pub process_id: Option<u32>,
    pub process_group_id: Option<i32>,
}

/// Outcome classification of one run plan derived from its attempt records.
///
/// A plan is finished when it has either a Complete attempt or any terminal
/// failure attempt. Interrupted-only plans are unfinished and eligible for a
/// retry with a fresh RunId.
#[derive(Debug, Default)]
struct PlanTally {
    completed: HashSet<RunPlanId>,
    failed: HashSet<RunPlanId>,
}

impl PlanTally {
    fn is_finished(&self, run_plan_id: RunPlanId) -> bool {
        self.completed.contains(&run_plan_id) || self.failed.contains(&run_plan_id)
    }
}

/// Derive per-plan outcomes from immutable run records keyed by plan ID.
///
/// A later Complete wins over an earlier Interrupted. A terminal failure
/// counts as failed unless a Complete exists for the same plan.
fn tally_plan_outcomes(records: &[RunRecord]) -> PlanTally {
    let mut tally = PlanTally::default();
    for record in records {
        match &record.verdict {
            RunVerdict::Complete => {
                tally.completed.insert(record.run_plan_id);
                tally.failed.remove(&record.run_plan_id);
            }
            RunVerdict::Interrupted => {}
            _ => {
                if !tally.completed.contains(&record.run_plan_id) {
                    tally.failed.insert(record.run_plan_id);
                }
            }
        }
    }
    tally
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

/// The engine orchestrates campaign execution and resume.
pub struct Engine {
    root: PathBuf,
    store: Store,
}

impl Engine {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let store = Store::new(root.clone());
        Self { root, store }
    }

    pub fn run(
        &self,
        plan: &ExperimentPlan,
        original_spec: &str,
    ) -> Result<CampaignResult, EngineError> {
        let eid = plan.experiment_id;
        let eid_str = eid.to_string();
        let total = plan.runs.len();

        self.verify_source(plan)?;
        let preflight = run_preflight(&self.root, 1024 * 1024 * 1024, &plan.cpu_sets)?;
        self.store.create_campaign(&eid_str)?;
        let _campaign_lock = self.store.lock_campaign(&eid_str)?;
        let _machine_lock = if plan.exclusive_machine {
            Some(self.store.lock_machine()?)
        } else {
            None
        };
        self.store.commit_plan(&eid_str, plan)?;

        let preflight_path = self.store.campaign_dir(&eid_str).join("preflight.json");
        let preflight_bytes =
            serde_json::to_vec_pretty(&preflight).map_err(|source| EngineError::Json {
                path: preflight_path.clone(),
                source,
            })?;
        kiln_store::immutable_write_bytes(&preflight_path, &preflight_bytes)?;

        let spec_path = self.store.campaign_dir(&eid_str).join("spec.toml");
        kiln_store::immutable_write_bytes(&spec_path, original_spec.as_bytes())?;

        if let Some(ref source) = plan.source_revision {
            let source_path = self.store.campaign_dir(&eid_str).join("source.json");
            let bytes = serde_json::to_vec_pretty(source).map_err(|e| EngineError::Json {
                path: source_path.clone(),
                source: e,
            })?;
            kiln_store::immutable_write_bytes(&source_path, &bytes)?;
        }

        self.write_campaign_status(&eid_str, CampaignState::Planned, 0, 0, total)?;

        if let Some(ref build_cmd) = plan.build {
            self.write_campaign_status(&eid_str, CampaignState::Building, 0, 0, total)?;
            self.execute_build(&eid_str, build_cmd)?;
            self.write_campaign_status(&eid_str, CampaignState::Ready, 0, 0, total)?;
        }

        let mut completed: usize = 0;
        let mut failed: usize = 0;
        self.write_campaign_status(&eid_str, CampaignState::Running, 0, 0, total)?;

        let indexed_runs: Vec<_> = plan.runs.iter().enumerate().collect();
        for batch in indexed_runs.chunks(plan.parallelism as usize) {
            for verdict in self.execute_run_batch(plan, batch, &eid_str)? {
                match verdict {
                    RunVerdict::Complete => completed += 1,
                    _ => failed += 1,
                }
                let state = if failed > 0 {
                    CampaignState::Failed
                } else {
                    CampaignState::Running
                };
                self.write_campaign_status(&eid_str, state, completed, failed, total)?;
            }
        }

        // Final counters are derived from the immutable records, not the loop.
        let records = self.read_run_records(&plan.experiment_id)?;
        let tally = tally_plan_outcomes(&records);
        completed = tally.completed.len();
        failed = tally.failed.len();

        let final_state = if failed == 0 {
            CampaignState::Complete
        } else {
            CampaignState::Failed
        };
        self.write_campaign_status(&eid_str, final_state.clone(), completed, failed, total)?;

        // Summary first so the manifest covers it.
        let summary = serde_json::json!({
            "experiment_id": eid_str,
            "total_runs": total,
            "completed_runs": completed,
            "failed_runs": failed,
            "final_state": final_state,
        });
        let summary_path = self.store.campaign_summary_path(&eid_str);
        kiln_store::atomic_write_json(&summary_path, &summary)?;

        let _manifest = self.store.generate_and_write_manifest(&eid_str)?;

        Ok(CampaignResult {
            experiment_id: eid,
            total_runs: total,
            completed_runs: completed,
            failed_runs: failed,
            final_state,
        })
    }

    pub fn resume(&self, experiment_id: &ExperimentId) -> Result<CampaignResult, EngineError> {
        let eid_str = experiment_id.to_string();
        let plan: ExperimentPlan = self.store.read_plan(&eid_str)?;

        let _campaign_lock = self.store.lock_campaign(&eid_str)?;
        let _machine_lock = if plan.exclusive_machine {
            Some(self.store.lock_machine()?)
        } else {
            None
        };

        let total = plan.runs.len();

        // Source freshness gates both the rebuild and any further attempts.
        if let Err(e @ EngineError::SourceDrift { .. }) = self.verify_source(&plan) {
            let tally = tally_plan_outcomes(&self.read_run_records(experiment_id)?);
            self.write_campaign_status(
                &eid_str,
                CampaignState::Blocked,
                tally.completed.len(),
                tally.failed.len(),
                total,
            )?;
            return Err(e);
        }

        // Rebuild only when a previous session never reached Ready.
        let stored_status: StoredCampaignStatus = self.store.read_campaign_status(&eid_str)?;
        let pre_tally = tally_plan_outcomes(&self.read_run_records(experiment_id)?);

        let needs_build = matches!(
            stored_status.state,
            CampaignState::Planned | CampaignState::Building
        ) && plan.build.is_some();

        if needs_build {
            self.write_campaign_status(
                &eid_str,
                CampaignState::Building,
                pre_tally.completed.len(),
                pre_tally.failed.len(),
                total,
            )?;
            if let Some(ref build_cmd) = plan.build {
                self.execute_build(&eid_str, build_cmd)?;
            }
            self.write_campaign_status(
                &eid_str,
                CampaignState::Ready,
                pre_tally.completed.len(),
                pre_tally.failed.len(),
                total,
            )?;
        }

        // Recover crash leftovers before deriving what still needs to run.
        self.resume_inspect_and_fix(&plan)?;

        let tally = tally_plan_outcomes(&self.read_run_records(experiment_id)?);
        let mut completed = tally.completed.len();
        let mut failed = tally.failed.len();

        self.write_campaign_status(&eid_str, CampaignState::Running, completed, failed, total)?;

        let pending: Vec<_> = plan
            .runs
            .iter()
            .enumerate()
            .filter(|(_, run_plan)| !tally.is_finished(run_plan.run_plan_id))
            .collect();
        for batch in pending.chunks(plan.parallelism as usize) {
            // Finished plans are never re-executed: Complete stays complete and
            // a terminal failure stays failed instead of being auto-retried.
            for verdict in self.execute_run_batch(&plan, batch, &eid_str)? {
                match verdict {
                    RunVerdict::Complete => completed += 1,
                    _ => failed += 1,
                }
                let state = if failed > 0 {
                    CampaignState::Failed
                } else {
                    CampaignState::Running
                };
                self.write_campaign_status(&eid_str, state, completed, failed, total)?;
            }
        }

        let final_state = if failed == 0 {
            CampaignState::Complete
        } else {
            CampaignState::Failed
        };
        self.write_campaign_status(&eid_str, final_state.clone(), completed, failed, total)?;

        // Summary first so the manifest covers it.
        let summary = serde_json::json!({
            "experiment_id": eid_str,
            "total_runs": total,
            "completed_runs": completed,
            "failed_runs": failed,
            "final_state": final_state,
        });
        let summary_path = self.store.campaign_summary_path(&eid_str);
        kiln_store::atomic_write_json(&summary_path, &summary)?;

        let _manifest = self.store.generate_and_write_manifest(&eid_str)?;

        Ok(CampaignResult {
            experiment_id: *experiment_id,
            total_runs: total,
            completed_runs: completed,
            failed_runs: failed,
            final_state,
        })
    }

    pub fn read_run_records(
        &self,
        experiment_id: &ExperimentId,
    ) -> Result<Vec<RunRecord>, EngineError> {
        let eid_str = experiment_id.to_string();
        let runs_dir = self.store.runs_dir(&eid_str);
        if !runs_dir.exists() {
            return Ok(Vec::new());
        }

        let mut records = Vec::new();
        let mut entries: Vec<_> = std::fs::read_dir(&runs_dir)
            .map_err(|e| EngineError::Io {
                path: runs_dir.clone(),
                source: e,
            })?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
            .collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let run_json = entry.path().join("run.json");
            if run_json.exists() {
                let record: RunRecord = self.store.read_json_typed(&run_json)?;
                records.push(record);
            }
        }
        Ok(records)
    }

    /// Execute a bounded batch while retaining the plan's stored order.
    ///
    /// Batches are formed from consecutive plan entries. Threads launch in
    /// that order and results are joined in the same order. Completion timing
    /// may differ, but neither the immutable plan nor result accounting is
    /// reordered.
    fn execute_run_batch(
        &self,
        plan: &ExperimentPlan,
        batch: &[(usize, &RunPlan)],
        experiment_id: &str,
    ) -> Result<Vec<RunVerdict>, EngineError> {
        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(batch.len());
            for (index, run_plan) in batch {
                let cpu_affinity = plan
                    .cpu_sets
                    .get(*index % plan.cpu_sets.len().max(1))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                handles.push(scope.spawn(move || {
                    self.execute_single_run(plan, run_plan, experiment_id, cpu_affinity)
                }));
            }

            handles
                .into_iter()
                .map(|handle| handle.join().map_err(|_| EngineError::WorkerPanicked)?)
                .collect()
        })
    }
}

// ---------------------------------------------------------------------------
// Private helpers
// ---------------------------------------------------------------------------

/// Filesystem locations shared by every command step of one run attempt.
struct AttemptPaths<'a> {
    run_dir: &'a Path,
    logs_dir: &'a Path,
}

/// How a single command step terminated.
enum StepOutcome {
    /// Exited 0.
    Succeeded,
    /// Non-zero exit, signal, timeout, or spawn failure.
    Failed {
        exit_status: ExitStatus,
        message: String,
    },
}

/// Persists PID/PGID before the runner releases the stopped child.
struct SpawnStatusRecorder<'a> {
    store: &'a Store,
    experiment_id: ExperimentId,
    experiment_id_str: &'a str,
    run_id: RunId,
    run_id_str: &'a str,
    run_plan_id: RunPlanId,
    stage: RefCell<Option<String>>,
}

impl SpawnStatusRecorder<'_> {
    fn set_stage(&self, stage: Option<String>) {
        *self.stage.borrow_mut() = stage;
    }
}

impl OnSpawn for SpawnStatusRecorder<'_> {
    fn on_spawn(&self, pid: i32, pgid: i32) -> Result<(), kiln_runner::RunnerError> {
        let process_id =
            u32::try_from(pid).map_err(|_| kiln_runner::RunnerError::SpawnPersistFailed {
                detail: format!("child pid {pid} cannot be represented as u32"),
            })?;
        let status = StoredRunStatus {
            run_id: self.run_id,
            run_plan_id: self.run_plan_id,
            experiment_id: self.experiment_id,
            state: RunState::Running,
            stage: self.stage.borrow().clone(),
            process_id: Some(process_id),
            process_group_id: Some(pgid),
        };
        self.store
            .write_run_status(self.experiment_id_str, self.run_id_str, &status)
            .map_err(|error| kiln_runner::RunnerError::SpawnPersistFailed {
                detail: error.to_string(),
            })
    }
}

impl Engine {
    fn write_campaign_status(
        &self,
        experiment_id: &str,
        state: CampaignState,
        completed: usize,
        failed: usize,
        total: usize,
    ) -> Result<(), EngineError> {
        let eid: ExperimentId = match self
            .store
            .read_campaign_status::<StoredCampaignStatus>(experiment_id)
        {
            Ok(s) => s.experiment_id,
            Err(_) => experiment_id.parse().map_err(|_| EngineError::Io {
                path: self.store.campaign_status_path(experiment_id),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "invalid experiment id",
                ),
            })?,
        };
        let status = StoredCampaignStatus {
            experiment_id: eid,
            state,
            total_runs: total,
            completed_runs: completed,
            failed_runs: failed,
        };
        self.store.write_campaign_status(experiment_id, &status)?;
        Ok(())
    }

    fn verify_source(&self, plan: &ExperimentPlan) -> Result<(), EngineError> {
        if let Some(source) = &plan.source_revision {
            self.verify_git_state(&self.root, source, "source")?;
        }
        for (name, dependency) in &plan.dependencies {
            let path = if dependency.path.is_absolute() {
                dependency.path.clone()
            } else {
                self.root.join(&dependency.path)
            };
            self.verify_git_state(&path, &dependency.git, &format!("dependency '{name}'"))?;
        }
        Ok(())
    }

    fn verify_git_state(
        &self,
        path: &Path,
        source: &kiln_core::GitState,
        label: &str,
    ) -> Result<(), EngineError> {
        let current = kiln_capture::capture_git(path)?;

        if let (Some(expected), Some(actual)) = (&source.commit, &current.commit) {
            if expected != actual {
                return Err(EngineError::SourceDrift {
                    detail: format!("{label} commit drift: expected {expected}, got {actual}"),
                });
            }
        } else if source.commit.is_some() != current.commit.is_some() {
            return Err(EngineError::SourceDrift {
                detail: format!(
                    "{label} commit presence drift: expected {:?}, got {:?}",
                    source.commit, current.commit
                ),
            });
        }

        if source.tracked_diff_sha256 != current.tracked_diff_sha256 {
            return Err(EngineError::SourceDrift {
                detail: format!(
                    "{label} tracked diff drift: expected {:?}, got {:?}",
                    source.tracked_diff_sha256, current.tracked_diff_sha256
                ),
            });
        }

        if source.dirty != current.dirty {
            return Err(EngineError::SourceDrift {
                detail: format!(
                    "{label} dirty drift: expected {}, got {}",
                    source.dirty, current.dirty
                ),
            });
        }

        if source.untracked_count != current.untracked_count {
            return Err(EngineError::SourceDrift {
                detail: format!(
                    "{label} untracked count drift: expected {}, got {}",
                    source.untracked_count, current.untracked_count
                ),
            });
        }

        if source.untracked_sha256 != current.untracked_sha256 {
            return Err(EngineError::SourceDrift {
                detail: format!(
                    "{label} untracked content drift: expected {:?}, got {:?}",
                    source.untracked_sha256, current.untracked_sha256
                ),
            });
        }

        if source.submodule_state_sha256 != current.submodule_state_sha256 {
            return Err(EngineError::SourceDrift {
                detail: format!(
                    "{label} submodule state drift: expected {:?}, got {:?}",
                    source.submodule_state_sha256, current.submodule_state_sha256
                ),
            });
        }
        if source.submodules != current.submodules {
            return Err(EngineError::SourceDrift {
                detail: format!(
                    "{label} submodule commits drift: expected {:?}, got {:?}",
                    source.submodules, current.submodules
                ),
            });
        }
        if source.worktree_state_sha256 != current.worktree_state_sha256 {
            return Err(EngineError::SourceDrift {
                detail: format!("{label} git worktree state drift"),
            });
        }

        Ok(())
    }

    fn execute_build(
        &self,
        experiment_id: &str,
        build_cmd: &kiln_core::ResolvedCommand,
    ) -> Result<(), EngineError> {
        let campaign_dir = self.store.campaign_dir(experiment_id);
        let build_dir = campaign_dir.join("build");
        std::fs::create_dir_all(&build_dir).map_err(|e| EngineError::Io {
            path: build_dir.clone(),
            source: e,
        })?;

        let stdout_path = build_dir.join("stdout.log");
        let stderr_path = build_dir.join("stderr.log");
        let cwd = self.resolve_cwd(&build_cmd.cwd);

        let request = ExecutionRequest {
            command: build_cmd.script.clone(),
            argv: build_cmd.argv.clone(),
            cpu_affinity: vec![],
            cwd,
            env: build_cmd
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            stdout_path,
            stderr_path,
            timeout: std::time::Duration::from_millis(build_cmd.timeout_ms),
            termination_grace: std::time::Duration::from_secs(5),
            runtime_env: None,
        };

        let runner = NativeRunner::new();
        let result = runner.execute(&request)?;

        match result.outcome {
            Outcome::Exited(0) => Ok(()),
            _ => {
                self.write_campaign_status(experiment_id, CampaignState::Failed, 0, 0, 0)?;
                Err(EngineError::BuildFailed)
            }
        }
    }

    fn resolve_cwd(&self, cwd: &Path) -> PathBuf {
        if cwd.is_absolute() {
            cwd.to_path_buf()
        } else {
            self.root.join(cwd)
        }
    }

    fn build_request(
        &self,
        cmd: &kiln_core::ResolvedCommand,
        stdout_path: PathBuf,
        stderr_path: PathBuf,
        run_id_str: &str,
        run_dir: &Path,
        cpu_affinity: &[usize],
    ) -> ExecutionRequest {
        let cwd = self.resolve_cwd(&cmd.cwd);
        let env: std::collections::HashMap<String, String> = cmd
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        ExecutionRequest {
            command: cmd.script.clone(),
            argv: cmd.argv.clone(),
            cpu_affinity: cpu_affinity.to_vec(),
            cwd,
            env,
            stdout_path,
            stderr_path,
            timeout: std::time::Duration::from_millis(cmd.timeout_ms),
            termination_grace: std::time::Duration::from_secs(5),
            // Configuring run_dir activates the runner's launch handshake:
            // no attempt command executes until its PID/PGID is durably
            // observable via <run_dir>/launch.pid and OnSpawn persistence.
            runtime_env: Some(kiln_runner::RuntimeEnv {
                run_id: Some(run_id_str.to_string()),
                run_dir: Some(run_dir.to_path_buf()),
            }),
        }
    }

    /// Execute one auxiliary command (setup, warmup, or teardown step).
    ///
    /// Spawn metadata is persisted through the recorder before the runner
    /// waits; any deferred recorder failure is surfaced into `stage_errors`
    /// once the runner has returned and the child has been reaped.
    fn execute_step(
        &self,
        cmd: &kiln_core::ResolvedCommand,
        paths: &AttemptPaths<'_>,
        stage: &str,
        run_id_str: &str,
        recorder: &SpawnStatusRecorder<'_>,
        cpu_affinity: &[usize],
    ) -> StepOutcome {
        let request = self.build_request(
            cmd,
            paths.logs_dir.join(format!("{stage}.stdout.log")),
            paths.logs_dir.join(format!("{stage}.stderr.log")),
            run_id_str,
            paths.run_dir,
            cpu_affinity,
        );

        let runner = NativeRunner::new();
        let result = runner.execute_with_observer(&request, recorder);

        match result {
            Ok(r) => match r.outcome {
                Outcome::Exited(0) => StepOutcome::Succeeded,
                other => StepOutcome::Failed {
                    exit_status: outcome_to_exit_status(&other),
                    message: format!("{other:?}"),
                },
            },
            Err(e) => StepOutcome::Failed {
                exit_status: ExitStatus::SpawnError(e.to_string()),
                message: format!("runner error: {e}"),
            },
        }
    }

    /// Execute one run attempt end to end.
    ///
    /// Every attempt runs in a fresh RunId directory. Once the attempt has
    /// started, control always reaches teardown and then finalization: setup,
    /// warmup, measured, and capture failures set the verdict and halt forward
    /// progress but never skip teardown, and every attempt finishes with an
    /// immutable RunRecord plus a terminal mutable RunStatus matching the
    /// verdict. `duration_ns` records measured execution only.
    fn execute_single_run(
        &self,
        plan: &ExperimentPlan,
        run_plan: &RunPlan,
        experiment_id: &str,
        cpu_affinity: &[usize],
    ) -> Result<RunVerdict, EngineError> {
        let run_id = RunId::new();
        let run_id_str = run_id.to_string();
        let run_dir = self.store.run_dir(experiment_id, &run_id_str);
        let logs_dir = run_dir.join("logs");
        let artifacts_dir = run_dir.join("artifacts");
        std::fs::create_dir_all(&logs_dir).map_err(|e| EngineError::Io {
            path: logs_dir.clone(),
            source: e,
        })?;
        std::fs::create_dir_all(&artifacts_dir).map_err(|e| EngineError::Io {
            path: artifacts_dir.clone(),
            source: e,
        })?;
        let paths = AttemptPaths {
            run_dir: &run_dir,
            logs_dir: &logs_dir,
        };

        // Environment snapshot honors the capture flag; a disabled capture is
        // an empty snapshot taken without invoking the capturer.
        let (env_snapshot, env_capture_error) = if plan.capture.environment {
            match capture_environment() {
                Ok(snapshot) => (snapshot, None),
                Err(e) => (
                    empty_env(),
                    Some(format!("environment capture failed: {e}")),
                ),
            }
        } else {
            (empty_env(), None)
        };

        let eid: ExperimentId = experiment_id.parse()?;
        let recorder = SpawnStatusRecorder {
            store: &self.store,
            experiment_id: eid,
            experiment_id_str: experiment_id,
            run_id,
            run_id_str: &run_id_str,
            run_plan_id: run_plan.run_plan_id,
            stage: RefCell::new(None),
        };

        self.write_run_status(
            experiment_id,
            &run_id_str,
            run_plan,
            RunState::Planned,
            None,
        )?;

        let started_at = time::OffsetDateTime::now_utc();
        let mut stage_errors: Vec<String> = Vec::new();
        let mut verdict = RunVerdict::Complete;
        let mut exit_status = ExitStatus::Code(0);
        let mut halted = false;
        let mut duration_ns: u128 = 0;

        // An environment capture failure is evidence of a broken capture, not
        // a silent fallback.
        if let Some(message) = env_capture_error {
            stage_errors.push(message);
            verdict = RunVerdict::FailedCapture;
        }

        // --- SETUP ---
        for (i, cmd) in run_plan.setup.iter().enumerate() {
            let stage = format!("setup-{i}");
            self.write_run_status(
                experiment_id,
                &run_id_str,
                run_plan,
                RunState::SettingUp,
                Some(stage.clone()),
            )?;
            recorder.set_stage(Some(stage.clone()));

            match self.execute_step(cmd, &paths, &stage, &run_id_str, &recorder, cpu_affinity) {
                StepOutcome::Succeeded => {}
                StepOutcome::Failed {
                    exit_status: failed_status,
                    message,
                } => {
                    stage_errors.push(format!("{stage} failed: {message}"));
                    exit_status = failed_status;
                    verdict = RunVerdict::FailedSetup;
                    halted = true;
                    break;
                }
            }
        }

        // --- WARMUP ---
        if !halted {
            for w in 0..run_plan.warmup {
                let stage = format!("warmup-{w}");
                self.write_run_status(
                    experiment_id,
                    &run_id_str,
                    run_plan,
                    RunState::WarmingUp,
                    Some(stage.clone()),
                )?;
                recorder.set_stage(Some(stage.clone()));

                match self.execute_step(
                    &run_plan.command,
                    &paths,
                    &stage,
                    &run_id_str,
                    &recorder,
                    cpu_affinity,
                ) {
                    StepOutcome::Succeeded => {}
                    StepOutcome::Failed {
                        exit_status: failed_status,
                        message,
                    } => {
                        stage_errors.push(format!("{stage} failed: {message}"));
                        exit_status = failed_status;
                        verdict = RunVerdict::FailedWarmup;
                        halted = true;
                        break;
                    }
                }
            }
        }

        // --- MEASURED ---
        let measured_stdout = run_dir.join("stdout.log");
        let measured_stderr = run_dir.join("stderr.log");

        if !halted {
            let stage = "measured".to_string();
            self.write_run_status(
                experiment_id,
                &run_id_str,
                run_plan,
                RunState::Running,
                Some(stage.clone()),
            )?;
            recorder.set_stage(Some(stage));

            let request = self.build_request(
                &run_plan.command,
                measured_stdout.clone(),
                measured_stderr.clone(),
                &run_id_str,
                &run_dir,
                cpu_affinity,
            );

            let runner = NativeRunner::new();
            let measured_result = runner.execute_with_observer(&request, &recorder);

            match measured_result {
                Ok(result) => {
                    duration_ns = result.duration_ns;
                    exit_status = outcome_to_exit_status(&result.outcome);
                    match result.outcome {
                        Outcome::Exited(0) => {}
                        Outcome::Exited(_) => verdict = RunVerdict::Failed,
                        Outcome::Signaled(_) => verdict = RunVerdict::Crashed,
                        Outcome::TimedOut => verdict = RunVerdict::TimedOut,
                    }
                }
                Err(e) => {
                    // A runner failure on the measured command is still an
                    // attempt: commit SpawnError with a Failed verdict.
                    stage_errors.push(format!("measured runner error: {e}"));
                    exit_status = ExitStatus::SpawnError(e.to_string());
                    verdict = RunVerdict::Failed;
                }
            }
        }

        // --- CAPTURE ---
        let mut metrics = MetricSet::new();
        let mut artifacts = BTreeMap::new();

        if !halted {
            self.write_run_status(
                experiment_id,
                &run_id_str,
                run_plan,
                RunState::Capturing,
                Some("capture".to_string()),
            )?;

            if matches!(
                plan.capture.metric_source,
                kiln_core::MetricSource::StdoutJson
            ) && measured_stdout.exists()
            {
                match extract_stdout_json(&measured_stdout) {
                    Ok(m) => metrics = m,
                    Err(e) => {
                        stage_errors.push(format!("capture metrics failed: {e}"));
                        if verdict == RunVerdict::Complete {
                            verdict = RunVerdict::FailedCapture;
                        }
                    }
                }
            }

            if !plan.capture.files.is_empty() {
                match declare_artifacts_with_limit(
                    &plan.capture.files,
                    &run_dir,
                    &run_dir,
                    &artifacts_dir,
                    256 * 1024 * 1024,
                ) {
                    Ok(manifest) => artifacts = manifest.artifacts,
                    Err(e) => {
                        stage_errors.push(format!("capture artifacts failed: {e}"));
                        if verdict == RunVerdict::Complete {
                            verdict = RunVerdict::FailedCapture;
                        }
                    }
                }
            }

            if plan.capture.stdout
                && measured_stdout.exists()
                && !artifacts.contains_key("stdout.log")
            {
                let request = [ArtifactRequest {
                    path: PathBuf::from("stdout.log"),
                    media_type: None,
                }];
                match declare_artifacts_with_limit(
                    &request,
                    &run_dir,
                    &run_dir,
                    &artifacts_dir,
                    64 * 1024 * 1024,
                ) {
                    Ok(mut manifest) => {
                        if let Some(a) = manifest.artifacts.remove("stdout.log") {
                            artifacts.insert("stdout.log".to_string(), a);
                        }
                    }
                    Err(e) => {
                        stage_errors.push(format!("capture stdout log failed: {e}"));
                        if verdict == RunVerdict::Complete {
                            verdict = RunVerdict::FailedCapture;
                        }
                    }
                }
            }
            if plan.capture.stderr
                && measured_stderr.exists()
                && !artifacts.contains_key("stderr.log")
            {
                let request = [ArtifactRequest {
                    path: PathBuf::from("stderr.log"),
                    media_type: None,
                }];
                match declare_artifacts_with_limit(
                    &request,
                    &run_dir,
                    &run_dir,
                    &artifacts_dir,
                    64 * 1024 * 1024,
                ) {
                    Ok(mut manifest) => {
                        if let Some(a) = manifest.artifacts.remove("stderr.log") {
                            artifacts.insert("stderr.log".to_string(), a);
                        }
                    }
                    Err(e) => {
                        stage_errors.push(format!("capture stderr log failed: {e}"));
                        if verdict == RunVerdict::Complete {
                            verdict = RunVerdict::FailedCapture;
                        }
                    }
                }
            }
        }

        // --- TEARDOWN ---
        // Always executed once the attempt has started, regardless of how any
        // earlier phase ended.
        for (i, cmd) in run_plan.teardown.iter().enumerate() {
            let stage = format!("teardown-{i}");
            self.write_run_status(
                experiment_id,
                &run_id_str,
                run_plan,
                RunState::TearingDown,
                Some(stage.clone()),
            )?;
            recorder.set_stage(Some(stage.clone()));

            match self.execute_step(cmd, &paths, &stage, &run_id_str, &recorder, cpu_affinity) {
                StepOutcome::Succeeded => {}
                StepOutcome::Failed {
                    exit_status: failed_status,
                    message,
                } => {
                    stage_errors.push(format!("{stage} failed: {message}"));
                    if verdict == RunVerdict::Complete {
                        exit_status = failed_status;
                        verdict = RunVerdict::FailedTeardown;
                    }
                }
            }
        }

        // --- FINALIZE ---
        let duration_u64 =
            u64::try_from(duration_ns).map_err(|_| EngineError::DurationOverflow(duration_ns))?;

        let record = RunRecord {
            run_id,
            run_plan_id: run_plan.run_plan_id,
            experiment_id: plan.experiment_id,
            parameters: run_plan.parameters.clone(),
            repetition: run_plan.repetition,
            seeds: run_plan.seeds.clone(),
            started_at: started_at
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap_or_default(),
            duration_ns: duration_u64,
            exit_status,
            environment: env_snapshot,
            metrics,
            artifacts,
            verdict: verdict.clone(),
            stage_errors,
        };

        self.store
            .commit_run_record(experiment_id, &run_id_str, &record)?;

        // Terminal mutable status matching the committed verdict.
        self.write_run_status(
            experiment_id,
            &run_id_str,
            run_plan,
            terminal_run_state(&verdict),
            None,
        )?;
        remove_launch_pid(&run_dir)?;

        Ok(verdict)
    }

    fn write_run_status(
        &self,
        experiment_id: &str,
        run_id: &str,
        run_plan: &RunPlan,
        state: RunState,
        stage: Option<String>,
    ) -> Result<(), EngineError> {
        let eid: ExperimentId = experiment_id.parse().map_err(|_| EngineError::Io {
            path: self.store.run_status_path(experiment_id, run_id),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid experiment id"),
        })?;
        let rid: RunId = run_id.parse().map_err(|_| EngineError::Io {
            path: self.store.run_status_path(experiment_id, run_id),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid run id"),
        })?;
        let status = StoredRunStatus {
            run_id: rid,
            run_plan_id: run_plan.run_plan_id,
            experiment_id: eid,
            state,
            stage,
            process_id: None,
            process_group_id: None,
        };
        self.store
            .write_run_status(experiment_id, run_id, &status)?;
        Ok(())
    }

    /// Scan every run directory and recover crash leftovers.
    ///
    /// For a status without an immutable run.json: if the stored process group
    /// still appears alive, resuming is refused. Otherwise an Interrupted
    /// record is committed under the original RunId (the plan itself is then
    /// retried with a fresh RunId by the normal resume loop).
    fn resume_inspect_and_fix(&self, plan: &ExperimentPlan) -> Result<(), EngineError> {
        let eid_str = plan.experiment_id.to_string();
        let runs_dir = self.store.runs_dir(&eid_str);
        if !runs_dir.exists() {
            return Ok(());
        }

        let mut entries: Vec<_> = std::fs::read_dir(&runs_dir)
            .map_err(|e| EngineError::Io {
                path: runs_dir.clone(),
                source: e,
            })?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
            .collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let run_id_str = entry.file_name().to_string_lossy().into_owned();
            let dir = entry.path();
            let record_path = dir.join("run.json");
            if record_path.exists() {
                // This attempt already has an immutable terminal record.
                continue;
            }
            let status_path = dir.join("status.json");
            if !status_path.exists() {
                continue;
            }
            let status: StoredRunStatus = self.store.read_json_typed(&status_path)?;

            // Check both durable identity sources. The launch token remains
            // in the supervisor command line, which distinguishes this
            // attempt from an unrelated process that later reused the PID.
            let launch = read_launch_identity(&dir)?;
            if let Some(identity) = &launch {
                if identity.token != run_id_str {
                    return Err(EngineError::RecoveryMetadata {
                        run_id: run_id_str.clone(),
                        detail: "launch token does not match run id".to_string(),
                    });
                }
                if let Some(stored_pgid) = status.process_group_id
                    && stored_pgid != identity.pgid
                {
                    return Err(EngineError::RecoveryMetadata {
                        run_id: run_id_str.clone(),
                        detail: format!(
                            "status pgid {stored_pgid} disagrees with launch pgid {}",
                            identity.pgid
                        ),
                    });
                }
            }

            let candidate_pgid = launch
                .as_ref()
                .map(|identity| identity.pgid)
                .or(status.process_group_id);
            if let Some(pgid) = candidate_pgid
                && process_group_alive(pgid)
            {
                let belongs_to_attempt = match &launch {
                    Some(identity) => process_command_has_token(pgid, &identity.token),
                    None => true,
                };
                if belongs_to_attempt {
                    return Err(EngineError::InterruptProcessAlive {
                        run_id: run_id_str.clone(),
                        pgid,
                    });
                }
                // The numeric PID was reused by another process. The original
                // attempt is gone, so stale launch metadata must not block
                // recovery.
                remove_launch_pid(&dir)?;
            }

            // Attribute the attempt to its run plan; directories that do not
            // belong to this plan are left untouched.
            let Some(attempt_plan) = plan
                .runs
                .iter()
                .find(|rp| rp.run_plan_id == status.run_plan_id)
            else {
                continue;
            };

            let record = RunRecord {
                run_id: status.run_id,
                run_plan_id: status.run_plan_id,
                experiment_id: plan.experiment_id,
                parameters: attempt_plan.parameters.clone(),
                repetition: attempt_plan.repetition,
                seeds: attempt_plan.seeds.clone(),
                started_at: String::new(),
                duration_ns: 0,
                exit_status: ExitStatus::SpawnError("interrupted before completion".to_string()),
                environment: empty_env(),
                metrics: MetricSet::new(),
                artifacts: BTreeMap::new(),
                verdict: RunVerdict::Interrupted,
                stage_errors: vec!["crash recovery: process did not complete".to_string()],
            };
            self.store
                .commit_run_record(&eid_str, &run_id_str, &record)?;

            // The launcher record identified a dead group; it must not leak
            // into later recovery passes.
            remove_launch_pid(&dir)?;

            // Terminal mutable status matching the Interrupted verdict.
            let terminal = StoredRunStatus {
                run_id: status.run_id,
                run_plan_id: status.run_plan_id,
                experiment_id: status.experiment_id,
                state: RunState::Interrupted,
                stage: status.stage.clone(),
                process_id: None,
                process_group_id: None,
            };
            self.store
                .write_run_status(&eid_str, &run_id_str, &terminal)?;
        }

        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Map a final verdict to the terminal mutable RunState it must be recorded
/// with.
fn terminal_run_state(verdict: &RunVerdict) -> RunState {
    match verdict {
        RunVerdict::Complete => RunState::Complete,
        RunVerdict::TimedOut => RunState::TimedOut,
        RunVerdict::Crashed => RunState::Crashed,
        RunVerdict::Interrupted => RunState::Interrupted,
        RunVerdict::Failed
        | RunVerdict::FailedSetup
        | RunVerdict::FailedWarmup
        | RunVerdict::FailedCapture
        | RunVerdict::FailedTeardown => RunState::Failed,
    }
}

/// Whether a process group still has at least one live member.
///
/// Uses a zero-signal probe (`killpg(pgid, None)`): no signal is delivered,
/// only existence is checked. Unknown probe failures are treated as alive so
/// resume refuses rather than racing a running process group.
fn process_group_alive(pgid: i32) -> bool {
    match nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pgid), None) {
        Ok(()) => true,
        Err(nix::errno::Errno::ESRCH) => false,
        Err(_) => true,
    }
}

#[derive(Debug)]
struct LaunchIdentity {
    pgid: i32,
    token: String,
}

/// Read the durable `pid token` launcher record.
fn read_launch_identity(run_dir: &Path) -> Result<Option<LaunchIdentity>, EngineError> {
    let path = run_dir.join("launch.pid");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(EngineError::Io { path, source }),
    };
    let mut parts = text.split_whitespace();
    let pgid = parts
        .next()
        .and_then(|part| part.parse::<i32>().ok())
        .ok_or_else(|| EngineError::RecoveryMetadata {
            run_id: run_dir
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("unknown")
                .to_string(),
            detail: "launch.pid has no valid pid".to_string(),
        })?;
    let token = parts
        .next()
        .filter(|token| !token.is_empty())
        .ok_or_else(|| EngineError::RecoveryMetadata {
            run_id: run_dir
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("unknown")
                .to_string(),
            detail: "launch.pid has no token".to_string(),
        })?
        .to_string();
    if parts.next().is_some() {
        return Err(EngineError::RecoveryMetadata {
            run_id: token,
            detail: "launch.pid has unexpected fields".to_string(),
        });
    }
    Ok(Some(LaunchIdentity { pgid, token }))
}

/// Confirm the live supervisor command line still carries this attempt token.
fn process_command_has_token(pid: i32, token: &str) -> bool {
    let output = Command::new("ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output();
    let Ok(output) = output else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .any(|argument| argument == token)
}

/// Remove the launcher record once the attempt is resolved. A missing file
/// is fine; anything else is surfaced rather than silently ignored.
fn remove_launch_pid(run_dir: &Path) -> Result<(), EngineError> {
    let path = run_dir.join("launch.pid");
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(EngineError::Io { path, source }),
    }
}

fn outcome_to_exit_status(outcome: &Outcome) -> ExitStatus {
    match outcome {
        Outcome::Exited(code) => ExitStatus::Code(*code),
        Outcome::Signaled(sig) => ExitStatus::Signal(*sig),
        Outcome::TimedOut => ExitStatus::Code(124),
    }
}

fn empty_env() -> EnvironmentSnapshot {
    EnvironmentSnapshot {
        os: String::new(),
        arch: String::new(),
        hostname: String::new(),
        kernel: None,
        logical_cpus: None,
        total_ram_bytes: None,
        load_average: None,
        tools: BTreeMap::new(),
        extra: BTreeMap::new(),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
