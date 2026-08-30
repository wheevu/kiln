use std::collections::BTreeMap;

use kiln_core::ExperimentId;
use kiln_engine::Engine;
use kiln_store::Store;

use crate::args::{GlobalArgs, ReplicateArgs};
use crate::exit::CommandError;
use crate::resolve_root;

pub fn execute(global: &GlobalArgs, args: ReplicateArgs) -> Result<(), CommandError> {
    let root = resolve_root(global)?;
    let source_id: ExperimentId = args
        .experiment_id
        .parse()
        .map_err(|error| CommandError::input(anyhow::anyhow!("invalid experiment ID: {error}")))?;
    let store = Store::new(&root);
    let source_id = source_id.to_string();
    let verification = store
        .verify_manifest(&source_id)
        .map_err(CommandError::integrity)?;
    if !verification.is_ok() {
        return Err(CommandError::integrity(anyhow::anyhow!(
            "source campaign manifest does not verify"
        )));
    }
    let spec_path = store.campaign_spec_path(&source_id);
    let input = std::fs::read_to_string(&spec_path).map_err(|error| {
        CommandError::input(anyhow::anyhow!(
            "failed to read source spec {}: {error}",
            spec_path.display()
        ))
    })?;
    let spec = kiln_spec::load_str(&input).map_err(CommandError::input)?;
    let git_state = crate::plan_git_capture(spec.capture.git, &root)?;
    let dependencies = crate::plan_dependency_capture(&spec.dependencies, &root)?;
    let plan = kiln_spec::load_and_plan_with_dependencies(
        &input,
        git_state,
        dependencies,
        &BTreeMap::new(),
    )
    .map_err(CommandError::input)?;
    let result = Engine::new(root).run(&plan, &input)?;
    crate::run_cmd::print_result(global, &result)?;
    if result.failed_runs > 0 {
        return Err(CommandError::execution(anyhow::anyhow!(
            "replication {} finished with {} failed run(s)",
            result.experiment_id,
            result.failed_runs
        )));
    }
    Ok(())
}
