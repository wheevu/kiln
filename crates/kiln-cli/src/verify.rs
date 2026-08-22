use crate::args::{GlobalArgs, OutputFormat, VerifyArgs};
use crate::exit::CommandError;
use crate::resolve_root;
use kiln_core::ExperimentId;
use kiln_store::Store;
use serde::Serialize;
use std::io::Write;

#[derive(Serialize)]
struct VerifyOutput {
    experiment_id: String,
    ok: bool,
    missing: Vec<String>,
    extra: Vec<String>,
    size_mismatch: Vec<String>,
    hash_mismatch: Vec<String>,
}

pub fn execute(global: &GlobalArgs, args: VerifyArgs) -> Result<(), CommandError> {
    let root = resolve_root(global)?;

    let experiment_id: ExperimentId = args
        .experiment_id
        .parse()
        .map_err(|e| CommandError::input(anyhow::anyhow!("invalid experiment ID: {e}")))?;

    let store = Store::new(&root);
    let experiment_str = experiment_id.to_string();

    let report = store
        .verify_manifest(&experiment_str)
        .map_err(CommandError::integrity)?;

    let output = VerifyOutput {
        experiment_id: experiment_str,
        ok: report.is_ok(),
        missing: report.missing,
        extra: report.extra,
        size_mismatch: report.size_mismatch,
        hash_mismatch: report.hash_mismatch,
    };

    let mut stdout = std::io::stdout();
    match global.format {
        OutputFormat::Human => {
            if output.ok {
                writeln!(stdout, "experiment {}: manifest OK", output.experiment_id)?;
            } else {
                writeln!(
                    stdout,
                    "experiment {}: manifest CORRUPT",
                    output.experiment_id
                )?;
                if !output.missing.is_empty() {
                    writeln!(stdout, "  missing: {}", output.missing.join(", "))?;
                }
                if !output.extra.is_empty() {
                    writeln!(stdout, "  extra: {}", output.extra.join(", "))?;
                }
                if !output.size_mismatch.is_empty() {
                    writeln!(
                        stdout,
                        "  size_mismatch: {}",
                        output.size_mismatch.join(", ")
                    )?;
                }
                if !output.hash_mismatch.is_empty() {
                    writeln!(
                        stdout,
                        "  hash_mismatch: {}",
                        output.hash_mismatch.join(", ")
                    )?;
                }
            }
        }
        OutputFormat::Json => {
            crate::output::print_result(&mut stdout, global.format, &output)?;
        }
    }

    if !output.ok {
        return Err(CommandError::integrity(anyhow::anyhow!(
            "manifest verification failed for experiment {}",
            output.experiment_id
        )));
    }

    Ok(())
}
