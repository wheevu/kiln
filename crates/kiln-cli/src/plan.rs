use crate::args::{GlobalArgs, OutputFormat, PlanArgs};
use crate::exit::CommandError;
use crate::{build_filters, resolve_root};
use serde::Serialize;
use std::io::Write;

#[derive(Serialize)]
struct PlanOutput {
    experiment_id: String,
    name: String,
    spec_hash: String,
    total_runs: usize,
    plan: Option<kiln_core::ExperimentPlan>,
}

pub fn execute(global: &GlobalArgs, args: PlanArgs) -> Result<(), CommandError> {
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

    // Capture Git state only if spec says capture.git.
    let spec = kiln_spec::load_str(&input).map_err(CommandError::input)?;
    let git_state = crate::plan_git_capture(spec.capture.git, &root)?;
    let dependencies = crate::plan_dependency_capture(&spec.dependencies, &root)?;

    let plan =
        kiln_spec::load_and_plan_with_dependencies(&input, git_state, dependencies, &filters)
            .map_err(CommandError::input)?;

    let output = PlanOutput {
        experiment_id: plan.experiment_id.to_string(),
        name: plan.name.clone(),
        spec_hash: plan.spec_hash.clone(),
        total_runs: plan.runs.len(),
        plan: if global.format == OutputFormat::Json {
            Some(plan)
        } else {
            None
        },
    };

    let mut stdout = std::io::stdout();
    match global.format {
        OutputFormat::Human => {
            writeln!(
                stdout,
                "experiment {} ({}): {} run{}",
                output.experiment_id,
                output.name,
                output.total_runs,
                if output.total_runs == 1 { "" } else { "s" }
            )?;
        }
        OutputFormat::Json => {
            crate::output::print_result(&mut stdout, global.format, &output)?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    fn test_spec() -> &'static str {
        r#"schema = 1
name = "test-plan"

[run]
command = "echo {x}"
warmup = 0
repetitions = 2

[matrix]
x = ["a", "b"]
"#
    }

    #[test]
    fn plan_handler_produces_valid_json() {
        let tmp = TempDir::new().unwrap();
        let spec_path = tmp.path().join("test.toml");
        std::fs::write(&spec_path, test_spec()).unwrap();

        let global = GlobalArgs {
            root: Some(tmp.path().to_path_buf()),
            format: OutputFormat::Json,
        };
        let args = PlanArgs {
            spec: spec_path,
            set: vec![],
        };

        // Test the output struct serialization directly.
        let plan = kiln_spec::load_and_plan(test_spec(), None, &BTreeMap::new()).unwrap();
        let output = PlanOutput {
            experiment_id: plan.experiment_id.to_string(),
            name: plan.name.clone(),
            spec_hash: plan.spec_hash.clone(),
            total_runs: plan.runs.len(),
            plan: Some(plan),
        };

        let json = serde_json::to_string_pretty(&output).unwrap();
        // Verify valid JSON.
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["total_runs"], 4);
        assert_eq!(parsed["name"], "test-plan");
        assert!(parsed["experiment_id"].is_string());
        assert!(parsed["spec_hash"].is_string());
        // The plan array should have 2 runs.
        assert_eq!(parsed["plan"]["runs"].as_array().unwrap().len(), 4);

        // Suppress unused variable warnings for the handler args we constructed
        // to verify they compile and the spec file was written.
        let _ = global;
        let _ = args;
    }

    #[test]
    fn plan_handler_with_filters() {
        let mut filters = BTreeMap::new();
        filters.insert("x".to_string(), "a".to_string());
        let plan = kiln_spec::load_and_plan(test_spec(), None, &filters).unwrap();
        assert_eq!(plan.runs.len(), 2); // x=a with 2 repetitions
        assert_eq!(plan.runs[0].parameters["x"].to_string(), "a");
    }
}
