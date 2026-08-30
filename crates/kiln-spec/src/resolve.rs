//! Command resolution: brace-placeholder substitution with per-field quoting.

use kiln_core::{CommandTemplate, Parameters, RunPlanId};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

/// How resolved placeholder values are inserted into the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubstitutionMode {
    /// Values are shell-escaped so they stay single words inside `/bin/sh -c`.
    /// Used for command scripts.
    Shell,
    /// Values are inserted verbatim. Used for cwd paths and env values,
    /// which are passed to the process without a shell interpretation.
    Raw,
}

/// Built-in placeholder names available at run-plan level.
const RUN_BUILTINS: &[&str] = &[
    "experiment_id",
    "run_plan_id",
    "repetition",
    "experiment_seed",
    "run_seed",
    "fault_seed",
    "workload_seed",
];

/// Built-in placeholders available in build/setup/teardown (no run context).
const CAMPAIGN_BUILTINS: &[&str] = &["experiment_id", "experiment_seed"];

/// Context for placeholder resolution.
#[derive(Debug, Clone)]
pub struct ResolutionContext {
    pub parameters: BTreeMap<String, String>,
    pub experiment_id: String,
    pub run_plan_id: String,
    pub repetition: usize,
    pub experiment_seed: u64,
    pub run_seed: u64,
    pub fault_seed: u64,
    pub workload_seed: u64,
}

impl ResolutionContext {
    fn resolve(&self, name: &str) -> Option<String> {
        match name {
            "experiment_id" => Some(self.experiment_id.clone()),
            "run_plan_id" => Some(self.run_plan_id.clone()),
            "repetition" => Some(self.repetition.to_string()),
            "experiment_seed" => Some(self.experiment_seed.to_string()),
            "run_seed" => Some(self.run_seed.to_string()),
            "fault_seed" => Some(self.fault_seed.to_string()),
            "workload_seed" => Some(self.workload_seed.to_string()),
            _ => self.parameters.get(name).cloned(),
        }
    }
}

/// Resolve all brace placeholders in a string, shell-escaping substituted
/// values. Intended for command scripts.
pub fn resolve_placeholders(
    input: &str,
    ctx: &ResolutionContext,
    matrix_keys: &HashSet<String>,
    allowed_builtins: &[&str],
) -> Result<String, crate::error::SpecError> {
    substitute(
        input,
        ctx,
        matrix_keys,
        allowed_builtins,
        SubstitutionMode::Shell,
    )
}

/// Resolve all brace placeholders in a string without quoting substituted
/// values. Intended for cwd paths and environment values.
pub fn resolve_placeholders_raw(
    input: &str,
    ctx: &ResolutionContext,
    matrix_keys: &HashSet<String>,
    allowed_builtins: &[&str],
) -> Result<String, crate::error::SpecError> {
    substitute(
        input,
        ctx,
        matrix_keys,
        allowed_builtins,
        SubstitutionMode::Raw,
    )
}

fn substitute(
    input: &str,
    ctx: &ResolutionContext,
    matrix_keys: &HashSet<String>,
    allowed_builtins: &[&str],
    mode: SubstitutionMode,
) -> Result<String, crate::error::SpecError> {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                let mut name = String::new();
                let mut matched_close = false;
                for c in &mut chars {
                    if c == '}' {
                        matched_close = true;
                        break;
                    }
                    name.push(c);
                }
                if !matched_close {
                    return Err(crate::error::SpecError::UnmatchedOpenBrace);
                }
                if name.is_empty() {
                    return Err(crate::error::SpecError::UnmatchedOpenBrace);
                }

                let is_matrix = matrix_keys.contains(&name);
                let is_allowed = allowed_builtins.contains(&name.as_str());

                if !is_matrix && !is_allowed {
                    if RUN_BUILTINS.contains(&name.as_str())
                        && !CAMPAIGN_BUILTINS.contains(&name.as_str())
                    {
                        return Err(crate::error::SpecError::RunPlaceholderInContext {
                            placeholder: name,
                            context: "build/setup/teardown".to_string(),
                        });
                    }
                    return Err(crate::error::SpecError::UnknownPlaceholder(name));
                }

                let resolved = ctx
                    .resolve(&name)
                    .ok_or_else(|| crate::error::SpecError::UnknownPlaceholder(name.clone()))?;
                match mode {
                    SubstitutionMode::Shell => {
                        output.push_str(&shell_escape::escape(resolved.into()))
                    }
                    SubstitutionMode::Raw => output.push_str(&resolved),
                }
            }
            '}' => {
                return Err(crate::error::SpecError::UnmatchedCloseBrace);
            }
            _ => {
                output.push(ch);
            }
        }
    }

    Ok(output)
}

/// Whether `name` is a portable environment variable name:
/// `[A-Za-z_][A-Za-z0-9_]*`.
fn is_portable_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Reject NUL bytes in a resolved field value.
fn reject_nul(value: &str, field: &str) -> Result<(), crate::error::SpecError> {
    if value.contains('\0') {
        return Err(crate::error::SpecError::NulByte {
            field: field.to_string(),
        });
    }
    Ok(())
}

/// Shared resolution for run and campaign contexts.
///
/// Scripts are shell-escaped; cwd and env values are substituted raw.
/// Resolved env names must be portable identifiers; scripts, cwd, and env
/// values must not contain NUL bytes.
fn resolve_template(
    template: &CommandTemplate,
    ctx: &ResolutionContext,
    matrix_keys: &HashSet<String>,
    allowed_builtins: &[&str],
) -> Result<kiln_core::ResolvedCommand, crate::error::SpecError> {
    let script = if template.argv.is_empty() {
        let value = resolve_placeholders(&template.script, ctx, matrix_keys, allowed_builtins)?;
        reject_nul(&value, "script")?;
        value
    } else {
        String::new()
    };
    let argv = template
        .argv
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let resolved = resolve_placeholders_raw(value, ctx, matrix_keys, allowed_builtins)?;
            reject_nul(&resolved, &format!("argv[{index}]"))?;
            Ok(resolved)
        })
        .collect::<Result<Vec<_>, crate::error::SpecError>>()?;

    let cwd_str = template.cwd.to_string_lossy().into_owned();
    let cwd_resolved = resolve_placeholders_raw(&cwd_str, ctx, matrix_keys, allowed_builtins)?;
    reject_nul(&cwd_resolved, "cwd")?;

    let mut env = BTreeMap::new();
    for (k, v) in &template.env {
        let k_resolved = resolve_placeholders_raw(k, ctx, matrix_keys, allowed_builtins)?;
        if !is_portable_env_name(&k_resolved) {
            return Err(crate::error::SpecError::InvalidEnvName { name: k_resolved });
        }
        let v_resolved = resolve_placeholders_raw(v, ctx, matrix_keys, allowed_builtins)?;
        reject_nul(&v_resolved, &format!("environment variable '{k_resolved}'"))?;
        env.insert(k_resolved, v_resolved);
    }

    Ok(kiln_core::ResolvedCommand {
        script,
        argv,
        cwd: PathBuf::from(cwd_resolved),
        timeout_ms: template.timeout_ms,
        env,
    })
}

/// Resolve a command template in the context of a specific run plan.
pub fn resolve_command(
    template: &CommandTemplate,
    ctx: &ResolutionContext,
    matrix_keys: &HashSet<String>,
) -> Result<kiln_core::ResolvedCommand, crate::error::SpecError> {
    resolve_template(template, ctx, matrix_keys, RUN_BUILTINS)
}

/// Resolve build/setup/teardown templates in campaign context.
pub fn resolve_campaign_command(
    template: &CommandTemplate,
    experiment_id: &str,
    experiment_seed: u64,
    matrix_keys: &HashSet<String>,
) -> Result<kiln_core::ResolvedCommand, crate::error::SpecError> {
    let ctx = ResolutionContext {
        parameters: BTreeMap::new(),
        experiment_id: experiment_id.to_string(),
        run_plan_id: String::new(),
        repetition: 0,
        experiment_seed,
        run_seed: 0,
        fault_seed: 0,
        workload_seed: 0,
    };
    resolve_template(template, &ctx, matrix_keys, CAMPAIGN_BUILTINS)
}

/// Derive a deterministic run plan ID from parameters and repetition.
pub fn derive_run_plan_id(params: &Parameters, repetition: usize) -> RunPlanId {
    let canonical = serde_json::to_string(params).expect("params serialize");
    let input = format!(
        "kiln-rp:{params}:{rep}",
        params = hex::encode(canonical.as_bytes()),
        rep = repetition,
    );
    let hash = Sha256::digest(input.as_bytes());
    let value = u128::from_be_bytes(hash[..16].try_into().unwrap());
    RunPlanId::from_u128(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_core::ParameterValue;

    fn make_ctx() -> ResolutionContext {
        let mut params = BTreeMap::new();
        params.insert("backend".into(), "sqlite".into());
        ResolutionContext {
            parameters: params,
            experiment_id: "exp-123".into(),
            run_plan_id: "rp-456".into(),
            repetition: 2,
            experiment_seed: 42,
            run_seed: 100,
            fault_seed: 200,
            workload_seed: 300,
        }
    }

    #[test]
    fn resolve_matrix_placeholder() {
        let ctx = make_ctx();
        let matrix_keys: HashSet<String> = ["backend".into()].into();
        let result =
            resolve_placeholders("echo {backend}", &ctx, &matrix_keys, RUN_BUILTINS).unwrap();
        assert!(result.contains("sqlite"));
        assert!(!result.contains('{'));
    }

    #[test]
    fn resolve_builtin_placeholders() {
        let ctx = make_ctx();
        let matrix_keys = HashSet::new();
        let result = resolve_placeholders(
            "{experiment_seed} {run_seed} {fault_seed} {workload_seed}",
            &ctx,
            &matrix_keys,
            RUN_BUILTINS,
        )
        .unwrap();
        assert!(result.contains("42"));
        assert!(result.contains("100"));
        assert!(result.contains("200"));
        assert!(result.contains("300"));
        assert!(!result.contains('{'));
    }

    #[test]
    fn shell_escape_special_chars() {
        let ctx = ResolutionContext {
            parameters: BTreeMap::from([("val".into(), "hello world".into())]),
            experiment_id: "e".into(),
            run_plan_id: "r".into(),
            repetition: 0,
            experiment_seed: 0,
            run_seed: 0,
            fault_seed: 0,
            workload_seed: 0,
        };
        let matrix_keys: HashSet<String> = ["val".into()].into();
        let result = resolve_placeholders("echo {val}", &ctx, &matrix_keys, RUN_BUILTINS).unwrap();
        assert!(result.contains("'hello world'") || result.contains("\"hello world\""));
    }

    #[test]
    fn script_quoted_but_cwd_and_env_raw() {
        let ctx = ResolutionContext {
            parameters: BTreeMap::from([("val".into(), "hello world".into())]),
            experiment_id: "e".into(),
            run_plan_id: "r".into(),
            repetition: 0,
            experiment_seed: 0,
            run_seed: 0,
            fault_seed: 0,
            workload_seed: 0,
        };
        let matrix_keys: HashSet<String> = ["val".into()].into();
        let template = CommandTemplate {
            script: "echo {val}".into(),
            argv: vec![],
            cwd: PathBuf::from("dir {val}"),
            timeout_ms: 60_000,
            env: BTreeMap::from([("VALUE".into(), "{val}".into())]),
        };
        let resolved = resolve_command(&template, &ctx, &matrix_keys).unwrap();
        // Script values are shell-escaped into a single word.
        assert!(
            resolved.script.contains("'hello world'")
                || resolved.script.contains("\"hello world\"")
        );
        // cwd and env values are raw substitutions, no quoting added.
        assert_eq!(resolved.cwd, PathBuf::from("dir hello world"));
        assert_eq!(
            resolved.env.get("VALUE").map(String::as_str),
            Some("hello world")
        );
    }

    #[test]
    fn campaign_cwd_and_env_raw() {
        let template = CommandTemplate {
            script: "echo {experiment_id}".into(),
            argv: vec![],
            cwd: PathBuf::from("build dir {experiment_id}"),
            timeout_ms: 60_000,
            env: BTreeMap::from([("EXP".into(), "{experiment_seed}".into())]),
        };
        let matrix_keys = HashSet::new();
        let resolved = resolve_campaign_command(&template, "exp 1", 42, &matrix_keys).unwrap();
        assert_eq!(resolved.cwd, PathBuf::from("build dir exp 1"));
        assert_eq!(resolved.env.get("EXP").map(String::as_str), Some("42"));
    }

    #[test]
    fn env_name_must_be_portable() {
        let ctx = make_ctx();
        let matrix_keys = HashSet::new();
        let template = CommandTemplate {
            script: "echo hi".into(),
            argv: vec![],
            cwd: PathBuf::from("."),
            timeout_ms: 60_000,
            env: BTreeMap::from([("MY-VAR".into(), "1".into())]),
        };
        let result = resolve_command(&template, &ctx, &matrix_keys);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("MY-VAR"), "unexpected error: {msg}");
        assert!(msg.contains("[A-Za-z_]"), "unexpected error: {msg}");
    }

    #[test]
    fn env_name_placeholder_must_resolve_to_portable_name() {
        let ctx = ResolutionContext {
            parameters: BTreeMap::from([("suffix".into(), "with space".into())]),
            experiment_id: "e".into(),
            run_plan_id: "r".into(),
            repetition: 0,
            experiment_seed: 0,
            run_seed: 0,
            fault_seed: 0,
            workload_seed: 0,
        };
        let matrix_keys: HashSet<String> = ["suffix".into()].into();
        let template = CommandTemplate {
            script: "echo hi".into(),
            argv: vec![],
            cwd: PathBuf::from("."),
            timeout_ms: 60_000,
            env: BTreeMap::from([("PREFIX_{suffix}".into(), "1".into())]),
        };
        let result = resolve_command(&template, &ctx, &matrix_keys);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("PREFIX_with space")
        );
    }

    #[test]
    fn env_name_placeholder_to_valid_name_allowed() {
        let ctx = ResolutionContext {
            parameters: BTreeMap::from([("suffix".into(), "MODE".into())]),
            experiment_id: "e".into(),
            run_plan_id: "r".into(),
            repetition: 0,
            experiment_seed: 0,
            run_seed: 0,
            fault_seed: 0,
            workload_seed: 0,
        };
        let matrix_keys: HashSet<String> = ["suffix".into()].into();
        let template = CommandTemplate {
            script: "echo hi".into(),
            argv: vec![],
            cwd: PathBuf::from("."),
            timeout_ms: 60_000,
            env: BTreeMap::from([("KILN_{suffix}".into(), "fast".into())]),
        };
        let resolved = resolve_command(&template, &ctx, &matrix_keys).unwrap();
        assert_eq!(
            resolved.env.get("KILN_MODE").map(String::as_str),
            Some("fast")
        );
    }

    #[test]
    fn nul_in_cwd_rejected() {
        let ctx = make_ctx();
        let matrix_keys = HashSet::new();
        let template = CommandTemplate {
            script: "echo hi".into(),
            argv: vec![],
            cwd: PathBuf::from("dir\0x"),
            timeout_ms: 60_000,
            env: BTreeMap::new(),
        };
        let result = resolve_command(&template, &ctx, &matrix_keys);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("NUL"), "unexpected error: {msg}");
        assert!(msg.contains("cwd"), "unexpected error: {msg}");
    }

    #[test]
    fn nul_in_env_value_rejected() {
        let ctx = make_ctx();
        let matrix_keys = HashSet::new();
        let template = CommandTemplate {
            script: "echo hi".into(),
            argv: vec![],
            cwd: PathBuf::from("."),
            timeout_ms: 60_000,
            env: BTreeMap::from([("FLAG".into(), "a\0b".into())]),
        };
        let result = resolve_command(&template, &ctx, &matrix_keys);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("NUL"), "unexpected error: {msg}");
        assert!(msg.contains("FLAG"), "unexpected error: {msg}");
    }

    #[test]
    fn nul_in_script_rejected() {
        let ctx = make_ctx();
        let matrix_keys = HashSet::new();
        let template = CommandTemplate {
            script: "echo hi\0".into(),
            argv: vec![],
            cwd: PathBuf::from("."),
            timeout_ms: 60_000,
            env: BTreeMap::new(),
        };
        let result = resolve_command(&template, &ctx, &matrix_keys);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("NUL"), "unexpected error: {msg}");
        assert!(msg.contains("script"), "unexpected error: {msg}");
    }

    #[test]
    fn nul_in_resolved_matrix_value_rejected() {
        // A literal script can be clean but a matrix substitution can
        // introduce the NUL byte; the resolved script must still be checked.
        let ctx = ResolutionContext {
            parameters: BTreeMap::from([("val".into(), "a\0b".into())]),
            experiment_id: "e".into(),
            run_plan_id: "r".into(),
            repetition: 0,
            experiment_seed: 0,
            run_seed: 0,
            fault_seed: 0,
            workload_seed: 0,
        };
        let matrix_keys: HashSet<String> = ["val".into()].into();
        let template = CommandTemplate {
            script: "echo {val}".into(),
            argv: vec![],
            cwd: PathBuf::from("."),
            timeout_ms: 60_000,
            env: BTreeMap::new(),
        };
        let result = resolve_command(&template, &ctx, &matrix_keys);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("NUL"), "unexpected error: {msg}");
        assert!(msg.contains("script"), "unexpected error: {msg}");
    }

    #[test]
    fn nul_in_campaign_script_rejected() {
        let matrix_keys = HashSet::new();
        let template = CommandTemplate {
            script: "make \0build".into(),
            argv: vec![],
            cwd: PathBuf::from("."),
            timeout_ms: 60_000,
            env: BTreeMap::new(),
        };
        let result = resolve_campaign_command(&template, "e", 0, &matrix_keys);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("NUL"), "unexpected error: {msg}");
        assert!(msg.contains("script"), "unexpected error: {msg}");
    }

    #[test]
    fn unknown_placeholder_error() {
        let ctx = make_ctx();
        let matrix_keys = HashSet::new();
        let result = resolve_placeholders("echo {unknown}", &ctx, &matrix_keys, RUN_BUILTINS);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("unknown placeholder"));
    }

    #[test]
    fn unmatched_open_brace_error() {
        let ctx = make_ctx();
        let matrix_keys = HashSet::new();
        let result = resolve_placeholders("echo {foo", &ctx, &matrix_keys, RUN_BUILTINS);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("unmatched"));
    }

    #[test]
    fn unmatched_close_brace_error() {
        let ctx = make_ctx();
        let matrix_keys = HashSet::new();
        let result = resolve_placeholders("echo foo}", &ctx, &matrix_keys, RUN_BUILTINS);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("unmatched"));
    }

    #[test]
    fn run_placeholder_in_campaign_context() {
        let matrix_keys = HashSet::new();
        let template = CommandTemplate {
            script: "echo {run_seed}".into(),
            argv: vec![],
            cwd: PathBuf::from("."),
            timeout_ms: 60_000,
            env: BTreeMap::new(),
        };
        let result = resolve_campaign_command(&template, "e", 0, &matrix_keys);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("not allowed"));
    }

    #[test]
    fn campaign_builtins_work_in_campaign_context() {
        let matrix_keys = HashSet::new();
        let template = CommandTemplate {
            script: "echo {experiment_id} {experiment_seed}".into(),
            argv: vec![],
            cwd: PathBuf::from("."),
            timeout_ms: 60_000,
            env: BTreeMap::new(),
        };
        let result = resolve_campaign_command(&template, "exp-1", 42, &matrix_keys).unwrap();
        assert!(result.script.contains("exp-1"));
        assert!(result.script.contains("42"));
    }

    #[test]
    fn derive_run_plan_id_deterministic() {
        let mut params = BTreeMap::new();
        params.insert("x".into(), ParameterValue::Integer(1));
        let a = derive_run_plan_id(&params, 0);
        let b = derive_run_plan_id(&params, 0);
        assert_eq!(a, b);
    }

    #[test]
    fn derive_run_plan_id_differs_by_rep() {
        let mut params = BTreeMap::new();
        params.insert("x".into(), ParameterValue::Integer(1));
        let a = derive_run_plan_id(&params, 0);
        let b = derive_run_plan_id(&params, 1);
        assert_ne!(a, b);
    }
}
