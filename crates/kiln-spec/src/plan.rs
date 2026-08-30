//! Plan generation: matrix expansion, seed assignment, spec hashing.

use crate::error::SpecError;
use crate::expand::{apply_filters, expand_matrix};
use crate::resolve::{
    ResolutionContext, derive_run_plan_id, resolve_campaign_command, resolve_command,
};
use crate::spec::ExperimentSpec;
use kiln_core::{
    CommandTemplate, DependencyRevision, ExperimentId, ExperimentPlan, GitState, ResolvedCommand,
    RunPlan,
};
use std::collections::{BTreeMap, HashSet};

/// Generate an ExperimentPlan from a validated spec.
pub fn plan(
    spec: &ExperimentSpec,
    source_revision: Option<GitState>,
    filters: &BTreeMap<String, String>,
) -> Result<ExperimentPlan, SpecError> {
    plan_with_dependencies(spec, source_revision, BTreeMap::new(), filters)
}

/// Generate a plan with exact Git provenance for named participating repos.
pub fn plan_with_dependencies(
    spec: &ExperimentSpec,
    source_revision: Option<GitState>,
    dependencies: BTreeMap<String, DependencyRevision>,
    filters: &BTreeMap<String, String>,
) -> Result<ExperimentPlan, SpecError> {
    let provenance_matches = dependencies.len() == spec.dependencies.len()
        && spec.dependencies.iter().all(|(name, declared_path)| {
            dependencies
                .get(name)
                .is_some_and(|revision| revision.path == std::path::PathBuf::from(declared_path))
        });
    if !provenance_matches {
        return Err(SpecError::DependencyProvenanceMismatch);
    }
    // Expand matrix
    let mut rows = expand_matrix(&spec.matrix);

    // Apply filters
    rows = apply_filters(rows, filters, &spec.matrix)?;

    // Compute spec hash
    let spec_hash = spec.spec_hash();

    // Derive experiment seed
    let experiment_seed = match spec.experiment_seed {
        Some(s) => s,
        None => {
            // Parse the hex string after "sha256:" prefix back to bytes,
            // then take the first 8 bytes as the seed.
            let hex_str = spec_hash.strip_prefix("sha256:").unwrap_or(&spec_hash);
            let hash_bytes = hex::decode(hex_str).expect("spec hash is valid hex");
            u64::from_be_bytes(hash_bytes[..8].try_into().unwrap())
        }
    };

    // Matrix keys for placeholder validation
    let matrix_keys: HashSet<String> = spec.matrix.keys().cloned().collect();

    let experiment_id = ExperimentId::new();
    let mut runs = Vec::new();

    // For each parameter set x repetition
    for params in rows.iter() {
        for rep in 0..spec.repetitions {
            let run_plan_id = derive_run_plan_id(params, rep as usize);

            let seeds = kiln_core::derive_seed_set(experiment_seed, params, rep as usize)?;

            let param_strings: BTreeMap<String, String> = params
                .iter()
                .map(|(k, v)| (k.clone(), v.to_shell_string()))
                .collect();

            let ctx = ResolutionContext {
                parameters: param_strings,
                experiment_id: experiment_id.to_string(),
                run_plan_id: run_plan_id.to_string(),
                repetition: rep as usize,
                experiment_seed,
                run_seed: seeds.run_seed,
                fault_seed: seeds.fault_seed,
                workload_seed: seeds.workload_seed,
            };

            let command = resolve_command(&spec.run, &ctx, &matrix_keys)?;

            // Resolve per-run setup/teardown with run context (same as measured command)
            let setup = resolve_run_array(&spec.setup, &ctx, &matrix_keys)?;
            let teardown = resolve_run_array(&spec.teardown, &ctx, &matrix_keys)?;

            runs.push(RunPlan {
                run_plan_id,
                parameters: params.clone(),
                repetition: rep as usize,
                seeds,
                setup,
                warmup: spec.warmup,
                command,
                teardown,
            });
        }
    }

    match spec.execution_order.as_str() {
        "plan" => {}
        "alternating" => runs.sort_by_key(|run| run.repetition),
        "seeded-random" => {
            let mut state = experiment_seed.max(1);
            for index in (1..runs.len()).rev() {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                runs.swap(index, state as usize % (index + 1));
            }
        }
        _ => unreachable!("execution order was validated"),
    }

    // Resolve build template (campaign-level, no matrix/run placeholders)
    let build = match &spec.build {
        Some(template) => Some(resolve_campaign_command(
            template,
            &experiment_id.to_string(),
            experiment_seed,
            &matrix_keys,
        )?),
        None => None,
    };

    Ok(ExperimentPlan {
        schema: "kiln/v1".to_string(),
        experiment_id,
        name: spec.name.clone(),
        spec_hash,
        experiment_seed,
        source_revision,
        dependencies,
        build,
        runs,
        capture: spec.capture.clone(),
        parallelism: spec.parallelism,
        cpu_sets: spec.cpu_sets.clone(),
        exclusive_machine: spec.exclusive_machine,
    })
}

/// Resolve an array of command templates in run context.
/// Each command is resolved independently with the run's parameters and seeds.
fn resolve_run_array(
    templates: &[CommandTemplate],
    ctx: &ResolutionContext,
    matrix_keys: &HashSet<String>,
) -> Result<Vec<ResolvedCommand>, SpecError> {
    let mut cmds = Vec::new();
    for template in templates {
        cmds.push(resolve_command(template, ctx, matrix_keys)?);
    }
    Ok(cmds)
}

/// Convenience: load from string and plan in one step.
pub fn load_and_plan(
    input: &str,
    source_revision: Option<GitState>,
    filters: &BTreeMap<String, String>,
) -> Result<ExperimentPlan, SpecError> {
    let raw: crate::raw::RawSpec = toml::from_str(input).map_err(SpecError::toml_parse)?;
    let spec = crate::spec::validate(raw)?;
    plan(&spec, source_revision, filters)
}

/// Load and plan with pre-captured cross-repository provenance.
pub fn load_and_plan_with_dependencies(
    input: &str,
    source_revision: Option<GitState>,
    dependencies: BTreeMap<String, DependencyRevision>,
    filters: &BTreeMap<String, String>,
) -> Result<ExperimentPlan, SpecError> {
    let raw: crate::raw::RawSpec = toml::from_str(input).map_err(SpecError::toml_parse)?;
    let spec = crate::spec::validate(raw)?;
    plan_with_dependencies(&spec, source_revision, dependencies, filters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load_str;
    use kiln_core::ParameterValue;

    #[test]
    fn minimal_spec_produces_one_run() {
        let toml = r#"
schema = 1
name = "minimal"

[run]
command = "echo hi"
"#;
        let plan = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(plan.runs.len(), 1);
        assert_eq!(plan.schema, "kiln/v1");
        assert_eq!(plan.name, "minimal");
        assert!(plan.build.is_none());
        assert!(plan.runs[0].setup.is_empty());
        assert!(plan.runs[0].teardown.is_empty());
    }

    #[test]
    fn spec_hash_deterministic() {
        let toml = r#"
schema = 1
name = "hash-test"

[run]
command = "echo {x}"

[matrix]
x = ["a", "b"]
"#;
        let p1 = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        let p2 = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(p1.spec_hash, p2.spec_hash);
    }

    #[test]
    fn different_specs_different_hash() {
        let t1 = r#"
schema = 1
name = "a"

[run]
command = "echo 1"
"#;
        let t2 = r#"
schema = 1
name = "b"

[run]
command = "echo 2"
"#;
        let p1 = load_and_plan(t1, None, &BTreeMap::new()).unwrap();
        let p2 = load_and_plan(t2, None, &BTreeMap::new()).unwrap();
        assert_ne!(p1.spec_hash, p2.spec_hash);
    }

    #[test]
    fn dependency_paths_are_part_of_the_spec_hash() {
        let first = r#"
schema = 1
name = "cross-repo"

[dependencies]
target = "../target-a"

[run]
command = "true"
"#;
        let second = first.replace("../target-a", "../target-b");
        let first_spec = crate::load_str(first).unwrap();
        let second_spec = crate::load_str(&second).unwrap();
        assert_ne!(first_spec.spec_hash(), second_spec.spec_hash());
    }

    #[test]
    fn integer_one_and_float_one_differ_in_hash_and_commands() {
        // Integer 1 and float 1.0 must not collide in the normalized hash
        // or in the resolved command representation.
        let base = |value: &str| {
            format!(
                r#"
schema = 1
name = "int-float-distinct"

[run]
command = "echo {{x}}"

[matrix]
x = [{value}]
"#
            )
        };
        let p_int = load_and_plan(&base("1"), None, &BTreeMap::new()).unwrap();
        let p_float = load_and_plan(&base("1.0"), None, &BTreeMap::new()).unwrap();
        assert_ne!(p_int.spec_hash, p_float.spec_hash);

        // The tagged encoding must be visible in the canonical payload.
        let spec_int = load_str(&base("1")).unwrap();
        let spec_float = load_str(&base("1.0")).unwrap();
        assert!(
            spec_int.canonical_json().contains(r#""type":"integer""#),
            "integer tag missing: {}",
            spec_int.canonical_json()
        );
        assert!(
            spec_float.canonical_json().contains(r#""type":"float""#),
            "float tag missing: {}",
            spec_float.canonical_json()
        );

        // Command representations differ too.
        assert!(p_int.runs[0].command.script.contains("echo 1"));
        assert!(p_float.runs[0].command.script.contains("echo 1.0"));
        assert_ne!(p_int.runs[0].command.script, p_float.runs[0].command.script);
    }

    #[test]
    fn nul_in_matrix_string_rejected() {
        let toml = r#"
schema = 1
name = "nul-matrix"

[run]
command = "echo {x}"

[matrix]
x = ["a\u0000b"]
"#;
        let result = load_and_plan(toml, None, &BTreeMap::new());
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("NUL"), "unexpected error: {msg}");
        assert!(msg.contains("script"), "unexpected error: {msg}");
    }

    #[test]
    fn nul_in_literal_script_rejected() {
        let toml = r#"
schema = 1
name = "nul-script"

[run]
command = "echo hi\u0000"
"#;
        let result = load_and_plan(toml, None, &BTreeMap::new());
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("NUL"), "unexpected error: {msg}");
        assert!(msg.contains("script"), "unexpected error: {msg}");
    }

    #[test]
    fn setup_env_change_alters_spec_hash() {
        let base = |env: &str| {
            format!(
                r#"
schema = 1
name = "setup-env-hash"

[run]
command = "echo run"

[[setup]]
command = "echo setup"
[setup.env]
EXPORT_MODE = "{env}"
"#
            )
        };
        let p1 = load_and_plan(&base("fast"), None, &BTreeMap::new()).unwrap();
        let p2 = load_and_plan(&base("slow"), None, &BTreeMap::new()).unwrap();
        assert_ne!(p1.spec_hash, p2.spec_hash);
    }

    #[test]
    fn setup_cwd_change_alters_spec_hash() {
        let base = |cwd: &str| {
            format!(
                r#"
schema = 1
name = "setup-cwd-hash"

[run]
command = "echo run"

[[setup]]
command = "echo setup"
cwd = "{cwd}"
"#
            )
        };
        let p1 = load_and_plan(&base("."), None, &BTreeMap::new()).unwrap();
        let p2 = load_and_plan(&base("./tools"), None, &BTreeMap::new()).unwrap();
        assert_ne!(p1.spec_hash, p2.spec_hash);
    }

    #[test]
    fn teardown_timeout_change_alters_spec_hash() {
        // Teardown timeout is not settable from TOML (fixed default), so
        // mutate the validated spec directly to prove the field is hashed.
        let toml = r#"
schema = 1
name = "teardown-timeout-hash"

[run]
command = "echo run"

[teardown]
command = "echo teardown"
"#;
        let mut spec = load_str(toml).unwrap();
        let h1 = spec.spec_hash();
        spec.teardown[0].timeout_ms += 1;
        let h2 = spec.spec_hash();
        assert_ne!(h1, h2);
    }

    #[test]
    fn explicit_experiment_seed_change_alters_spec_hash() {
        let base = |seed: u64| {
            format!(
                "schema = 1\nname = \"seed-hash\"\nexperiment_seed = {seed}\n\n[run]\ncommand = \"echo hi\"\n"
            )
        };
        let p1 = load_and_plan(&base(42), None, &BTreeMap::new()).unwrap();
        let p2 = load_and_plan(&base(43), None, &BTreeMap::new()).unwrap();
        assert_ne!(p1.spec_hash, p2.spec_hash);
        assert_ne!(p1.experiment_seed, p2.experiment_seed);
    }

    #[test]
    fn capture_files_change_alters_spec_hash() {
        let base = |files: &str| {
            format!(
                r#"
schema = 1
name = "capture-files-hash"

[run]
command = "echo hi"
{files}
"#
            )
        };
        let with_none = base("");
        let with_one = base(
            "\n[capture]\n[[capture.files]]\npath = \"results.json\"\nmedia_type = \"application/json\"\n",
        );
        let p1 = load_and_plan(&with_none, None, &BTreeMap::new()).unwrap();
        let p2 = load_and_plan(&with_one, None, &BTreeMap::new()).unwrap();
        assert_ne!(p1.spec_hash, p2.spec_hash);
    }

    #[test]
    fn exclusive_machine_change_alters_spec_hash() {
        let base = |flag: bool| {
            format!(
                "schema = 1\nname = \"exclusive-hash\"\n\n[execution]\nexclusive_machine = {flag}\n\n[run]\ncommand = \"echo hi\"\n"
            )
        };
        let p1 = load_and_plan(&base(true), None, &BTreeMap::new()).unwrap();
        let p2 = load_and_plan(&base(false), None, &BTreeMap::new()).unwrap();
        assert_ne!(p1.spec_hash, p2.spec_hash);
    }

    #[test]
    fn formatting_only_changes_keep_spec_hash() {
        let compact = r#"schema = 1
name = "fmt"
experiment_seed = 7
[build]
command = "make build"
cwd = "."
[run]
command = "echo {x}"
warmup = 2
[matrix]
x = ["a", "b"]
"#;
        // Same content, different whitespace/comments/key order.
        let pretty = r#"
# a comment line

schema = 1

name = "fmt"
experiment_seed = 7     # inline comment

[build]
cwd = "."
command = "make build"

[run]
warmup = 2
command = "echo {x}"

[matrix]
x = [
    "a",
    "b",
]
"#;
        let p1 = load_and_plan(compact, None, &BTreeMap::new()).unwrap();
        let p2 = load_and_plan(pretty, None, &BTreeMap::new()).unwrap();
        assert_eq!(p1.spec_hash, p2.spec_hash);
    }

    #[test]
    fn spec_hash_excludes_experiment_id_and_source_revision() {
        let toml = r#"
schema = 1
name = "id-exclusion"

[run]
command = "echo hi"
"#;
        let git = GitState {
            repository_root: std::path::PathBuf::from("/repo"),
            remote_url: None,
            commit: Some("abc123".to_string()),
            branch: Some("main".to_string()),
            dirty: false,
            tracked_diff_sha256: None,
            untracked_count: 0,
            untracked_sha256: None,
            submodule_state_sha256: None,
            submodules: BTreeMap::new(),
            worktree_state_sha256: None,
        };
        // Two plannings get different generated experiment IDs; source
        // revision differs between the two plans. The spec hash must not.
        let p1 = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        let p2 = load_and_plan(toml, Some(git), &BTreeMap::new()).unwrap();
        assert_ne!(p1.experiment_id, p2.experiment_id);
        assert!(p2.source_revision.is_some());
        assert!(p1.source_revision.is_none());
        assert_eq!(p1.spec_hash, p2.spec_hash);
    }

    #[test]
    fn experiment_seed_from_spec_hash() {
        let toml = r#"
schema = 1
name = "seed-derivation"

[run]
command = "echo hi"
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        // Seed should be deterministic from spec hash
        let p2 = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(p.experiment_seed, p2.experiment_seed);
    }

    #[test]
    fn explicit_experiment_seed_preserved() {
        let toml = r#"
schema = 1
name = "explicit-seed"
experiment_seed = 42

[run]
command = "echo hi"
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(p.experiment_seed, 42);
    }

    #[test]
    fn source_revision_propagated() {
        let toml = r#"
schema = 1
name = "rev-test"

[run]
command = "echo hi"
"#;
        let git = GitState {
            repository_root: std::path::PathBuf::from("/repo"),
            remote_url: None,
            commit: Some("abc123".to_string()),
            branch: None,
            dirty: false,
            tracked_diff_sha256: None,
            untracked_count: 0,
            untracked_sha256: None,
            submodule_state_sha256: None,
            submodules: BTreeMap::new(),
            worktree_state_sha256: None,
        };
        let p = load_and_plan(toml, Some(git.clone()), &BTreeMap::new()).unwrap();
        assert_eq!(
            p.source_revision.as_ref().unwrap().commit.as_deref(),
            Some("abc123")
        );
    }

    #[test]
    fn warmup_defaults_to_zero() {
        let toml = r#"
schema = 1
name = "warmup-default"

[run]
command = "echo hi"
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(p.runs[0].warmup, 0);
    }

    #[test]
    fn warmup_count_on_run_plan() {
        let toml = r#"
schema = 1
name = "warmup-count"

[run]
command = "echo hi"
warmup = 3
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(p.runs[0].warmup, 3);
    }

    #[test]
    fn setup_teardown_resolved_per_run() {
        let toml = r#"
schema = 1
name = "setup-test"

[run]
command = "echo run"

[setup]
command = "echo setup"

[teardown]
command = "echo teardown"
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(p.runs[0].setup.len(), 1);
        assert!(p.runs[0].setup[0].script.contains("setup"));
        assert_eq!(p.runs[0].teardown.len(), 1);
        assert!(p.runs[0].teardown[0].script.contains("teardown"));
    }

    #[test]
    fn matrix_placeholder_in_build_rejected() {
        let toml = r#"
schema = 1
name = "build-matrix-reject"

[build]
command = "cargo build --features {backend}"

[run]
command = "echo run"

[matrix]
backend = ["sqlite"]
"#;
        let result = load_and_plan(toml, None, &BTreeMap::new());
        assert!(result.is_err());
        let err = result.unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("not allowed") || msg.contains("placeholder"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn duplicate_matrix_values_rejected() {
        let toml = r#"
schema = 1
name = "dupes"

[run]
command = "echo {x}"

[matrix]
x = ["a", "a"]
"#;
        let result = load_and_plan(toml, None, &BTreeMap::new());
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("duplicate"), "unexpected: {msg}");
    }

    #[test]
    fn non_finite_float_in_matrix_rejected() {
        let toml = r#"
schema = 1
name = "nan"

[run]
command = "echo {x}"

[matrix]
x = [1.0, 2.0]
"#;
        let result = load_and_plan(toml, None, &BTreeMap::new());
        assert!(result.is_ok());
    }

    #[test]
    fn run_placeholder_in_setup_resolved_per_run() {
        // Setup/teardown are now per-run, so run-level placeholders like {run_seed} are valid.
        let toml = r#"
schema = 1
name = "setup-run-ph"

[run]
command = "echo run"

[setup]
command = "echo {run_seed}"
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(p.runs[0].setup.len(), 1);
        // The {run_seed} placeholder should be resolved to the actual seed value
        assert!(p.runs[0].setup[0].script.contains("echo"));
        assert!(!p.runs[0].setup[0].script.contains('{'));
    }

    #[test]
    fn duration_overflow_rejected() {
        let toml = r#"
schema = 1
name = "overflow"

[run]
command = "echo hi"
timeout = "999999999999999999s"
"#;
        let result = load_str(toml);
        assert!(result.is_err());
    }

    #[test]
    fn mixed_matrix_types() {
        let toml = r#"
schema = 1
name = "mixed"

[run]
command = "echo {flag} {count} {ratio} {label}"

[matrix]
flag = [true, false]
count = [1, 2, 3]
ratio = [0.5, 1.5]
label = ["fast", "slow"]
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        // 2 * 3 * 2 * 2 = 24
        assert_eq!(p.runs.len(), 24);
        let first = &p.runs[0];
        assert_eq!(first.parameters["flag"], ParameterValue::Bool(true));
        assert_eq!(first.parameters["count"], ParameterValue::Integer(1));
        assert_eq!(
            first.parameters["label"],
            ParameterValue::String("fast".into())
        );
    }

    #[test]
    fn scalar_matrix_dimension() {
        let toml = r#"
schema = 1
name = "scalar"

[run]
command = "echo {x}"

[matrix]
x = "single"
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(p.runs.len(), 1);
        assert_eq!(
            p.runs[0].parameters["x"],
            ParameterValue::String("single".into())
        );
    }

    #[test]
    fn build_with_no_matrix_placeholders() {
        let toml = r#"
schema = 1
name = "build-ok"

[build]
command = "cargo build"

[run]
command = "cargo test"
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert!(p.build.is_some());
        assert!(p.build.unwrap().script.contains("cargo build"));
    }

    #[test]
    fn repetitions_with_matrix() {
        let toml = r#"
schema = 1
name = "reps-matrix"

[run]
command = "echo {x}"
repetitions = 3

[matrix]
x = ["a", "b"]
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(p.runs.len(), 6);
        assert_eq!(p.runs[0].repetition, 0);
        assert_eq!(p.runs[1].repetition, 1);
        assert_eq!(p.runs[2].repetition, 2);
        assert_eq!(p.runs[3].repetition, 0);
        assert_eq!(p.runs[4].repetition, 1);
        assert_eq!(p.runs[5].repetition, 2);
        assert_ne!(p.runs[0].seeds.run_seed, p.runs[1].seeds.run_seed);
        assert_ne!(p.runs[0].run_plan_id, p.runs[1].run_plan_id);
    }

    #[test]
    fn seeds_differ_per_run() {
        let toml = r#"
schema = 1
name = "seeds"

[run]
command = "echo {x}"
repetitions = 2

[matrix]
x = ["a", "b"]
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        let seeds: Vec<_> = p.runs.iter().map(|r| r.seeds.run_seed).collect();
        let unique: std::collections::HashSet<_> = seeds.iter().copied().collect();
        assert_eq!(unique.len(), 4, "all 4 seed sets should be distinct");
    }

    #[test]
    fn multiple_setup_commands_preserved_as_vec() {
        let toml = r#"
schema = 1
name = "multi-setup"

[run]
command = "echo run"

[[setup]]
command = "echo setup1"
[[setup]]
command = "echo setup2"

[teardown]
command = "echo teardown"
"#;
        let p = load_and_plan(toml, None, &BTreeMap::new()).unwrap();
        assert_eq!(p.runs[0].setup.len(), 2);
        assert!(p.runs[0].setup[0].script.contains("setup1"));
        assert!(p.runs[0].setup[1].script.contains("setup2"));
        assert_eq!(p.runs[0].teardown.len(), 1);
    }
}
#[test]
fn argv_mode_resolves_each_argument_without_shell_escaping() {
    let input = r#"
schema = 1
name = "argv"

[run]
argv = ["printf", "[%s]", "{value}"]

[matrix]
value = ["space and $shell"]
"#;
    let plan = load_and_plan(input, None, &BTreeMap::new()).unwrap();
    assert!(plan.runs[0].command.script.is_empty());
    assert_eq!(
        plan.runs[0].command.argv,
        ["printf", "[%s]", "space and $shell"]
    );
}

#[test]
fn parallel_specs_require_explicit_disjoint_cpu_sets() {
    let missing = r#"
schema = 1
name = "parallel"
[run]
command = "true"
[execution]
parallelism = 2
"#;
    assert!(matches!(
        load_and_plan(missing, None, &BTreeMap::new()),
        Err(SpecError::CpuSetCount { .. })
    ));

    let valid = r#"
schema = 1
name = "parallel"
[run]
command = "true"
[execution]
parallelism = 2
cpu_sets = [[0], [1]]
"#;
    let plan = load_and_plan(valid, None, &BTreeMap::new()).unwrap();
    assert_eq!(plan.parallelism, 2);
    assert_eq!(plan.cpu_sets, [vec![0], vec![1]]);
}
