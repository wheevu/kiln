use crate::args::{GlobalArgs, OutputFormat, RunArgs};
use crate::exit::CommandError;
use crate::{build_filters, resolve_root};
use kiln_engine::{CampaignResult, Engine};
use std::io::Write;

pub fn execute(global: &GlobalArgs, args: RunArgs) -> Result<(), CommandError> {
    let root = resolve_root(global)?;
    let spec_path = if args.spec.is_relative() {
        root.join(&args.spec)
    } else {
        args.spec
    };

    let input = std::fs::read_to_string(&spec_path).map_err(|e| {
        CommandError::input(anyhow::anyhow!(
            "failed to read spec {}: {e}",
            spec_path.display()
        ))
    })?;

    let filters = build_filters(&args.set).map_err(CommandError::input)?;

    let spec = kiln_spec::load_str(&input).map_err(CommandError::input)?;
    let git_state = crate::plan_git_capture(spec.capture.git, &root)?;
    let dependencies = crate::plan_dependency_capture(&spec.dependencies, &root)?;

    let plan =
        kiln_spec::load_and_plan_with_dependencies(&input, git_state, dependencies, &filters)
            .map_err(CommandError::input)?;

    let engine = Engine::new(root);
    // Engine errors classify themselves: SourceDrift exits 6, all other
    // engine failures exit 3. The original spec text is passed through so
    // the stored spec matches the planned one byte for byte.
    let result = engine.run(&plan, &input)?;

    print_result(global, &result)?;

    // A campaign that finished with failed runs is a contract failure even
    // though execution itself completed; report after printing the result.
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

pub(crate) fn print_result(
    global: &GlobalArgs,
    result: &CampaignResult,
) -> Result<(), CommandError> {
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
