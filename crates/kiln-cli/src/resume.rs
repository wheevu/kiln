use crate::args::{GlobalArgs, OutputFormat, ResumeArgs};
use crate::exit::CommandError;
use crate::resolve_root;
use kiln_core::ExperimentId;
use kiln_engine::{CampaignResult, Engine};
use std::io::Write;

pub fn execute(global: &GlobalArgs, args: ResumeArgs) -> Result<(), CommandError> {
    let root = resolve_root(global)?;

    let experiment_id: ExperimentId = args
        .experiment_id
        .parse()
        .map_err(|e| CommandError::input(anyhow::anyhow!("invalid experiment ID: {e}")))?;

    let engine = Engine::new(root);
    // SourceDrift exits 6, other engine failures exit 3.
    let result = engine.resume(&experiment_id)?;

    print_result(global, &result)?;

    if result.failed_runs > 0 {
        return Err(CommandError::execution(anyhow::anyhow!(
            "campaign {} finished with {} of {} run(s) failed",
            result.experiment_id,
            result.failed_runs,
            result.total_runs
        )));
    }

    Ok(())
}

fn print_result(global: &GlobalArgs, result: &CampaignResult) -> Result<(), CommandError> {
    let mut stdout = std::io::stdout();
    match global.format {
        OutputFormat::Human => {
            writeln!(
                stdout,
                "experiment {}: {}/{} runs completed (state: {})",
                result.experiment_id,
                result.completed_runs,
                result.total_runs,
                serde_json::to_string(&result.final_state)
                    .unwrap_or_else(|_| "unknown".into())
                    .trim_matches('"')
            )?;
            if result.failed_runs > 0 {
                writeln!(stdout, "  {} runs failed", result.failed_runs)?;
            }
        }
        OutputFormat::Json => {
            crate::output::print_result(&mut stdout, global.format, result)?;
        }
    }
    Ok(())
}
