use crate::args::{GlobalArgs, InspectArgs, OutputFormat};
use crate::exit::CommandError;
use crate::resolve_root;
use kiln_core::{ExperimentId, RunRecord};
use kiln_store::Store;
use serde::Serialize;
use std::io::Write;

#[derive(Serialize)]
struct ExperimentInspect {
    experiment_id: String,
    plan: Option<kiln_core::ExperimentPlan>,
    status: Option<serde_json::Value>,
    verification: Option<VerificationSummary>,
}

#[derive(Serialize)]
struct VerificationSummary {
    ok: bool,
    missing: Vec<String>,
    extra: Vec<String>,
    size_mismatch: Vec<String>,
    hash_mismatch: Vec<String>,
}

#[derive(Serialize)]
struct RunInspect {
    run: RunRecord,
}

pub fn execute(global: &GlobalArgs, args: InspectArgs) -> Result<(), CommandError> {
    let root = resolve_root(global)?;
    let store = Store::new(&root);

    // Check if it's in EXPERIMENT/RUN form.
    if args.id.contains('/') {
        let parts: Vec<&str> = args.id.splitn(2, '/').collect();
        let experiment_str = parts[0];
        let run_str = parts[1];

        // Validate both are valid ULIDs.
        if experiment_str.parse::<ExperimentId>().is_err() {
            return Err(CommandError::input(anyhow::anyhow!(
                "invalid experiment ID: {}",
                experiment_str
            )));
        }

        return inspect_run_by_experiment(&global.format, &store, experiment_str, run_str)
            .map_err(CommandError::from);
    }

    // Try as a full ULID experiment ID first.
    if let Ok(experiment_id) = args.id.parse::<ExperimentId>() {
        let experiment_str = experiment_id.to_string();
        if store.campaign_dir(&experiment_str).exists() {
            return inspect_experiment(&global.format, &store, &experiment_str)
                .map_err(CommandError::from);
        }
    }

    // Try as a run ID prefix: scan all experiments.
    let experiments_dir = store.experiments_dir();
    if !experiments_dir.exists() {
        return Err(CommandError::input(anyhow::anyhow!("no experiments found")));
    }

    let mut matching_runs: Vec<(String, String)> = Vec::new(); // (experiment_id, run_id)
    for entry in std::fs::read_dir(&experiments_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let experiment_id = entry.file_name().to_string_lossy().to_string();
        let runs_dir = store.runs_dir(&experiment_id);
        if !runs_dir.exists() {
            continue;
        }
        for run_entry in std::fs::read_dir(&runs_dir)? {
            let run_entry = run_entry?;
            if !run_entry.file_type()?.is_dir() {
                continue;
            }
            let run_id = run_entry.file_name().to_string_lossy().to_string();
            if run_id == args.id || run_id.starts_with(&args.id) {
                matching_runs.push((experiment_id.clone(), run_id));
            }
        }
    }

    match matching_runs.len() {
        0 => Err(CommandError::input(anyhow::anyhow!(
            "no experiment or run found matching '{}'",
            args.id
        ))),
        1 => {
            let (exp, run) = &matching_runs[0];
            inspect_run_by_experiment(&global.format, &store, exp, run).map_err(CommandError::from)
        }
        _ => {
            // Ambiguous prefix: fail rather than guess.
            let candidates: Vec<String> = matching_runs
                .iter()
                .map(|(e, r)| format!("{e}/{r}"))
                .collect();
            Err(CommandError::input(anyhow::anyhow!(
                "ambiguous run prefix '{}': matches {} runs: {}. Use full ID or EXPERIMENT/RUN form.",
                args.id,
                candidates.len(),
                candidates.join(", ")
            )))
        }
    }
}

fn inspect_experiment(
    format: &OutputFormat,
    store: &Store,
    experiment_id: &str,
) -> anyhow::Result<()> {
    let plan: Option<kiln_core::ExperimentPlan> = store.read_plan(experiment_id).ok();

    let status: Option<serde_json::Value> = store.read_campaign_status(experiment_id).ok();

    let verification =
        store
            .verify_manifest(experiment_id)
            .ok()
            .map(|report| VerificationSummary {
                ok: report.is_ok(),
                missing: report.missing,
                extra: report.extra,
                size_mismatch: report.size_mismatch,
                hash_mismatch: report.hash_mismatch,
            });

    let output = ExperimentInspect {
        experiment_id: experiment_id.to_string(),
        plan,
        status,
        verification,
    };

    let mut stdout = std::io::stdout();
    match format {
        OutputFormat::Human => {
            writeln!(stdout, "experiment: {}", output.experiment_id)?;
            if let Some(ref plan) = output.plan {
                writeln!(stdout, "  name: {}", plan.name)?;
                writeln!(stdout, "  runs: {}", plan.runs.len())?;
                writeln!(stdout, "  spec_hash: {}", plan.spec_hash)?;
            }
            if let Some(ref status) = output.status {
                writeln!(
                    stdout,
                    "  state: {}",
                    status
                        .get("state")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                )?;
            }
            if let Some(ref v) = output.verification {
                if v.ok {
                    writeln!(stdout, "  manifest: OK")?;
                } else {
                    writeln!(stdout, "  manifest: CORRUPT")?;
                    if !v.missing.is_empty() {
                        writeln!(stdout, "    missing: {}", v.missing.join(", "))?;
                    }
                    if !v.extra.is_empty() {
                        writeln!(stdout, "    extra: {}", v.extra.join(", "))?;
                    }
                    if !v.size_mismatch.is_empty() {
                        writeln!(stdout, "    size_mismatch: {}", v.size_mismatch.join(", "))?;
                    }
                    if !v.hash_mismatch.is_empty() {
                        writeln!(stdout, "    hash_mismatch: {}", v.hash_mismatch.join(", "))?;
                    }
                }
            }
        }
        OutputFormat::Json => {
            crate::output::print_result(&mut stdout, *format, &output)?;
        }
    }
    Ok(())
}

fn inspect_run_by_experiment(
    format: &OutputFormat,
    store: &Store,
    experiment_id: &str,
    run_id: &str,
) -> anyhow::Result<()> {
    let record: RunRecord = store.read_run_record(experiment_id, run_id)?;

    let output = RunInspect { run: record };

    let mut stdout = std::io::stdout();
    match format {
        OutputFormat::Human => {
            writeln!(stdout, "run: {}/{}", experiment_id, run_id)?;
            writeln!(stdout, "  verdict: {:?}", output.run.verdict)?;
            writeln!(stdout, "  exit: {:?}", output.run.exit_status)?;
            writeln!(
                stdout,
                "  duration: {}ms",
                output.run.duration_ns / 1_000_000
            )?;
            if !output.run.stage_errors.is_empty() {
                writeln!(stdout, "  errors:")?;
                for err in &output.run.stage_errors {
                    writeln!(stdout, "    - {err}")?;
                }
            }
        }
        OutputFormat::Json => {
            crate::output::print_result(&mut stdout, *format, &output)?;
        }
    }
    Ok(())
}
