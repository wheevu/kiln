use std::io::Write;

use kiln_core::{ExperimentId, ExperimentPlan};
use kiln_store::Store;

use crate::args::{ExportArgs, GlobalArgs, ImportArgs, OutputFormat};
use crate::exit::CommandError;
use crate::resolve_root;

fn resolve_path(root: &std::path::Path, path: std::path::PathBuf) -> std::path::PathBuf {
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

pub fn export(global: &GlobalArgs, args: ExportArgs) -> Result<(), CommandError> {
    let root = resolve_root(global)?;
    let experiment_id: ExperimentId = args
        .experiment_id
        .parse()
        .map_err(|error| CommandError::input(anyhow::anyhow!("invalid experiment ID: {error}")))?;
    let destination = resolve_path(&root, args.destination);
    Store::new(&root)
        .export_campaign(&experiment_id.to_string(), &destination)
        .map_err(CommandError::integrity)?;
    print_bundle(global, "exported", &experiment_id.to_string(), &destination)
}

pub fn import(global: &GlobalArgs, args: ImportArgs) -> Result<(), CommandError> {
    let root = resolve_root(global)?;
    let bundle = resolve_path(&root, args.bundle);
    let plan_path = bundle.join("plan.json");
    let plan: ExperimentPlan =
        kiln_store::read_json(&plan_path).map_err(CommandError::integrity)?;
    let experiment_id = plan.experiment_id.to_string();
    Store::new(&root)
        .import_campaign(&experiment_id, &bundle)
        .map_err(CommandError::integrity)?;
    print_bundle(global, "imported", &experiment_id, &bundle)
}

fn print_bundle(
    global: &GlobalArgs,
    action: &str,
    experiment_id: &str,
    path: &std::path::Path,
) -> Result<(), CommandError> {
    let mut stdout = std::io::stdout();
    match global.format {
        OutputFormat::Human => writeln!(
            stdout,
            "{action} experiment {experiment_id}: {}",
            path.display()
        )?,
        OutputFormat::Json => crate::output::print_result(
            &mut stdout,
            global.format,
            &serde_json::json!({
                "action": action,
                "experiment_id": experiment_id,
                "path": path,
            }),
        )?,
    }
    Ok(())
}
