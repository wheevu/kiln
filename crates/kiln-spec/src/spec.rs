//! Validated, normalized experiment specification.

use kiln_core::{
    ArtifactRequest, CapturePlan, CommandTemplate, MetricSource, ParameterValue,
    canonical_json_bytes, sha256_canonical,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Tagged representation of a matrix value for canonical hashing.
///
/// A bare JSON scalar cannot distinguish `Integer(1)` from `Float(1.0)`
/// (both would serialize to `1`), so each value carries an explicit
/// variant tag: `{"type": "integer", "value": 1}` vs
/// `{"type": "float", "value": 1.0}`.
#[derive(Serialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
enum HashMatrixValue<'a> {
    Integer(i64),
    Float(f64),
    Bool(bool),
    String(&'a str),
}

impl<'a> From<&'a ParameterValue> for HashMatrixValue<'a> {
    fn from(v: &'a ParameterValue) -> Self {
        match v {
            ParameterValue::Integer(n) => Self::Integer(*n),
            ParameterValue::Float(f) => Self::Float(*f),
            ParameterValue::Bool(b) => Self::Bool(*b),
            ParameterValue::String(s) => Self::String(s),
        }
    }
}

/// Complete normalized view of a specification for content hashing.
///
/// Covers every behavior field: seed policy, all four command templates
/// (script, cwd, timeout, env), matrix dimensions and values, warmup,
/// repetitions, capture plan, and execution settings.
///
/// Deliberately excludes the generated experiment ID and the source
/// revision: those identify or contextualize an execution of the spec,
/// not the spec's behavior.
#[derive(Serialize)]
struct SpecHashPayload<'a> {
    schema: u32,
    name: &'a str,
    experiment_seed: Option<u64>,
    dependencies: &'a BTreeMap<String, String>,
    build: Option<&'a CommandTemplate>,
    run: &'a CommandTemplate,
    setup: &'a [CommandTemplate],
    teardown: &'a [CommandTemplate],
    warmup: usize,
    repetitions: u32,
    timeout_ms: u64,
    parallelism: u32,
    cpu_sets: &'a [Vec<usize>],
    machine_mode: &'a str,
    execution_order: &'a str,
    exclusive_machine: bool,
    /// Matrix values as tagged objects so integer/float/bool/string
    /// variants stay distinguishable (e.g. integer 1 vs float 1.0).
    matrix: BTreeMap<&'a str, Vec<HashMatrixValue<'a>>>,
    capture: &'a CapturePlan,
}

/// A fully validated and normalized experiment specification.
#[derive(Debug, Clone)]
pub struct ExperimentSpec {
    pub name: String,
    pub experiment_seed: Option<u64>,
    pub dependencies: BTreeMap<String, String>,
    pub build: Option<CommandTemplate>,
    pub run: CommandTemplate,
    pub warmup: usize,
    pub repetitions: u32,
    pub timeout_ms: u64,
    pub matrix: BTreeMap<String, Vec<ParameterValue>>,
    pub capture: CapturePlan,
    pub setup: Vec<CommandTemplate>,
    pub teardown: Vec<CommandTemplate>,
    pub parallelism: u32,
    pub cpu_sets: Vec<Vec<usize>>,
    pub machine_mode: String,
    pub execution_order: String,
    pub exclusive_machine: bool,
}

impl ExperimentSpec {
    /// Build the complete normalized hash payload for this spec.
    fn hash_payload(&self) -> SpecHashPayload<'_> {
        let matrix: BTreeMap<&str, Vec<HashMatrixValue>> = self
            .matrix
            .iter()
            .map(|(dim, values)| (dim.as_str(), values.iter().map(Into::into).collect()))
            .collect();
        SpecHashPayload {
            schema: 1,
            name: &self.name,
            experiment_seed: self.experiment_seed,
            dependencies: &self.dependencies,
            build: self.build.as_ref(),
            run: &self.run,
            setup: &self.setup,
            teardown: &self.teardown,
            warmup: self.warmup,
            repetitions: self.repetitions,
            timeout_ms: self.timeout_ms,
            parallelism: self.parallelism,
            cpu_sets: &self.cpu_sets,
            machine_mode: &self.machine_mode,
            execution_order: &self.execution_order,
            exclusive_machine: self.exclusive_machine,
            matrix,
            capture: &self.capture,
        }
    }

    /// Canonical JSON for spec-hash computation.
    pub fn canonical_json(&self) -> String {
        let bytes = canonical_json_bytes(&self.hash_payload())
            .expect("spec hash payload serialization should not fail");
        String::from_utf8(bytes).expect("canonical JSON is UTF-8")
    }

    /// Compute the spec hash as `sha256:<hex-digest>` from the canonical JSON.
    pub fn spec_hash(&self) -> String {
        let digest = sha256_canonical(&self.hash_payload())
            .expect("spec hash payload serialization should not fail");
        format!("sha256:{digest}")
    }
}

/// Spec-level parse + validate, returning a validated ExperimentSpec.
pub(crate) fn validate(
    raw: crate::raw::RawSpec,
) -> Result<ExperimentSpec, crate::error::SpecError> {
    if raw.schema != 1 {
        return Err(crate::error::SpecError::InvalidSchema { got: raw.schema });
    }
    if raw.name.is_empty() {
        return Err(crate::error::SpecError::EmptyName);
    }
    if raw
        .dependencies
        .iter()
        .any(|(name, path)| name.trim().is_empty() || path.trim().is_empty())
    {
        return Err(crate::error::SpecError::InvalidDependency);
    }
    let has_script = !raw.run.command.is_empty();
    let has_argv = !raw.run.argv.is_empty();
    if has_script == has_argv {
        return Err(crate::error::SpecError::AmbiguousRunCommand);
    }
    if has_argv && raw.run.argv.iter().any(String::is_empty) {
        return Err(crate::error::SpecError::InvalidArgv);
    }

    let warmup = raw.run.warmup.unwrap_or(0);

    let timeout_ms = match &raw.run.timeout {
        Some(s) => {
            parse_duration_ms(s).map_err(|reason| crate::error::SpecError::InvalidTimeout {
                value: s.clone(),
                reason,
            })?
        }
        None => 60_000,
    };

    let repetitions = raw.run.repetitions.unwrap_or(1);
    if repetitions == 0 {
        return Err(crate::error::SpecError::ZeroRepetitions { got: 0 });
    }

    let parallelism = raw.execution.as_ref().map_or(1, |e| e.parallelism);
    if parallelism == 0 {
        return Err(crate::error::SpecError::ZeroParallelism);
    }
    let cpu_sets = raw
        .execution
        .as_ref()
        .map_or_else(Vec::new, |e| e.cpu_sets.clone());
    if parallelism > 1 {
        if cpu_sets.len() != parallelism as usize || cpu_sets.iter().any(Vec::is_empty) {
            return Err(crate::error::SpecError::CpuSetCount {
                parallelism,
                got: cpu_sets.len(),
            });
        }
        let mut seen = std::collections::HashSet::new();
        for cpu in cpu_sets.iter().flatten() {
            if !seen.insert(*cpu) {
                return Err(crate::error::SpecError::CpuSetOverlap { cpu: *cpu });
            }
        }
    }
    let exclusive_machine = raw.execution.as_ref().is_none_or(|e| e.exclusive_machine);
    let machine_mode = raw
        .execution
        .as_ref()
        .map_or("warm", |execution| execution.machine_mode.as_str());
    if !matches!(machine_mode, "warm" | "cold") {
        return Err(crate::error::SpecError::MachineMode(
            machine_mode.to_string(),
        ));
    }
    if machine_mode == "cold" && (!exclusive_machine || parallelism != 1 || warmup != 0) {
        return Err(crate::error::SpecError::InvalidColdMode);
    }
    let execution_order = raw
        .execution
        .as_ref()
        .map_or("plan", |execution| execution.order.as_str());
    if !matches!(execution_order, "plan" | "alternating" | "seeded-random") {
        return Err(crate::error::SpecError::ExecutionOrder(
            execution_order.to_string(),
        ));
    }

    let matrix = validate_matrix(raw.matrix.as_ref())?;

    let default_cwd = std::path::PathBuf::from(".");

    let build = raw.build.map(|b| CommandTemplate {
        script: b.command,
        argv: vec![],
        cwd: b
            .cwd
            .map(PathBuf::from)
            .unwrap_or_else(|| default_cwd.clone()),
        timeout_ms,
        env: b.env.unwrap_or_default(),
    });

    let run = CommandTemplate {
        script: raw.run.command,
        argv: raw.run.argv,
        cwd: raw
            .run
            .cwd
            .map(PathBuf::from)
            .unwrap_or_else(|| default_cwd.clone()),
        timeout_ms,
        env: raw.run.env.unwrap_or_default(),
    };

    let setup = validate_command_array(raw.setup)?;
    let teardown = validate_command_array(raw.teardown)?;

    // Capture
    let capture = match raw.capture {
        Some(c) => {
            let metric_source = match c.metrics {
                Some(crate::raw::RawMetricSetting::Single(ref m)) => match m.source.as_str() {
                    "stdout-json" => MetricSource::StdoutJson,
                    other => {
                        return Err(crate::error::SpecError::UnsupportedMetricSource(
                            other.to_string(),
                        ));
                    }
                },
                Some(crate::raw::RawMetricSetting::Array(ref arr)) => {
                    if arr.len() != 1 {
                        return Err(crate::error::SpecError::UnsupportedMetricSource(
                            "expected exactly one metric source".to_string(),
                        ));
                    }
                    match arr[0].source.as_str() {
                        "stdout-json" => MetricSource::StdoutJson,
                        other => {
                            return Err(crate::error::SpecError::UnsupportedMetricSource(
                                other.to_string(),
                            ));
                        }
                    }
                }
                None => MetricSource::None,
            };
            CapturePlan {
                stdout: c.stdout,
                stderr: c.stderr,
                environment: c.environment,
                git: c.git,
                metric_source,
                files: c
                    .files
                    .unwrap_or_default()
                    .into_iter()
                    .map(|f| ArtifactRequest {
                        path: PathBuf::from(f.path),
                        media_type: f.media_type,
                    })
                    .collect(),
            }
        }
        None => CapturePlan {
            stdout: true,
            stderr: true,
            environment: true,
            git: true,
            metric_source: MetricSource::None,
            files: vec![],
        },
    };

    Ok(ExperimentSpec {
        name: raw.name,
        experiment_seed: raw.experiment_seed,
        dependencies: raw.dependencies,
        build,
        run,
        warmup,
        repetitions,
        timeout_ms,
        matrix,
        capture,
        setup,
        teardown,
        parallelism,
        cpu_sets,
        machine_mode: machine_mode.to_string(),
        execution_order: execution_order.to_string(),
        exclusive_machine,
    })
}

// ---------------------------------------------------------------------------
// Matrix validation
// ---------------------------------------------------------------------------

fn convert_raw_value(
    name: &str,
    raw_val: &crate::raw::RawMatrixValue,
) -> Result<ParameterValue, crate::error::SpecError> {
    match raw_val {
        crate::raw::RawMatrixValue::Bool(b) => Ok(ParameterValue::Bool(*b)),
        crate::raw::RawMatrixValue::Integer(n) => Ok(ParameterValue::Integer(*n)),
        crate::raw::RawMatrixValue::Float(f) => {
            if !f.is_finite() {
                return Err(crate::error::SpecError::NonFiniteFloat {
                    name: name.to_string(),
                    value: *f,
                });
            }
            Ok(ParameterValue::Float(*f))
        }
        crate::raw::RawMatrixValue::String(s) => Ok(ParameterValue::String(s.clone())),
    }
}

fn validate_matrix(
    raw: Option<&BTreeMap<String, crate::raw::RawMatrixDim>>,
) -> Result<BTreeMap<String, Vec<ParameterValue>>, crate::error::SpecError> {
    let raw = match raw {
        Some(m) => m,
        None => return Ok(BTreeMap::new()),
    };

    let mut result = BTreeMap::new();

    for (name, raw_dim) in raw {
        let values = match raw_dim {
            crate::raw::RawMatrixDim::Single(v) => vec![convert_raw_value(name, v)?],
            crate::raw::RawMatrixDim::Array(arr) => {
                let mut vals = Vec::new();
                for v in arr {
                    vals.push(convert_raw_value(name, v)?);
                }
                vals
            }
        };
        result.insert(name.clone(), values);
    }

    for (name, values) in &result {
        if values.is_empty() {
            return Err(crate::error::SpecError::EmptyDimension { name: name.clone() });
        }
        let mut seen = std::collections::HashSet::new();
        for v in values {
            let key = v.to_shell_string();
            if !seen.insert(key.clone()) {
                return Err(crate::error::SpecError::DuplicateValue {
                    name: name.clone(),
                    value: key,
                });
            }
        }
    }

    Ok(result)
}

// ---------------------------------------------------------------------------
// Setup/teardown array validation
// ---------------------------------------------------------------------------

fn validate_command_array(
    raw: Option<crate::raw::RawCommandOrArray>,
) -> Result<Vec<CommandTemplate>, crate::error::SpecError> {
    let default_cwd = std::path::PathBuf::from(".");
    let timeout_ms = 60_000;

    Ok(match raw {
        None => vec![],
        Some(crate::raw::RawCommandOrArray::Single(entry)) => {
            if entry.command.is_empty() {
                return Err(crate::error::SpecError::EmptyCommand);
            }
            vec![CommandTemplate {
                script: entry.command,
                argv: vec![],
                cwd: entry
                    .cwd
                    .map(PathBuf::from)
                    .unwrap_or_else(|| default_cwd.clone()),
                timeout_ms,
                env: entry.env.unwrap_or_default(),
            }]
        }
        Some(crate::raw::RawCommandOrArray::Multiple(entries)) => {
            let mut cmds = Vec::new();
            for entry in entries {
                if entry.command.is_empty() {
                    return Err(crate::error::SpecError::EmptyCommand);
                }
                cmds.push(CommandTemplate {
                    script: entry.command,
                    argv: vec![],
                    cwd: entry
                        .cwd
                        .map(PathBuf::from)
                        .unwrap_or_else(|| default_cwd.clone()),
                    timeout_ms,
                    env: entry.env.unwrap_or_default(),
                });
            }
            cmds
        }
    })
}

// ---------------------------------------------------------------------------
// Duration parsing
// ---------------------------------------------------------------------------

/// Parse a human-readable duration string into milliseconds.
pub fn parse_duration_ms(s: &str) -> Result<u64, String> {
    if let Ok(n) = s.parse::<u64>() {
        return n
            .checked_mul(1000)
            .ok_or_else(|| format!("duration overflow: {s}"));
    }
    let parsed =
        humantime::parse_duration(s).map_err(|e| format!("invalid duration '{s}': {e}"))?;
    let ms = parsed.as_millis();
    u64::try_from(ms).map_err(|_| format!("duration overflow: {s}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_seconds() {
        assert_eq!(parse_duration_ms("60s").unwrap(), 60_000);
    }

    #[test]
    fn parse_millis() {
        assert_eq!(parse_duration_ms("500ms").unwrap(), 500);
    }

    #[test]
    fn parse_compound() {
        assert_eq!(parse_duration_ms("1m30s").unwrap(), 90_000);
    }

    #[test]
    fn parse_plain_number_as_seconds() {
        assert_eq!(parse_duration_ms("30").unwrap(), 30_000);
    }

    #[test]
    fn parse_invalid() {
        assert!(parse_duration_ms("abc").is_err());
    }
}
