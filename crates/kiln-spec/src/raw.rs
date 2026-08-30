//! Private TOML serde structures. Not part of the public API.

use serde::Deserialize;
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// Top-level
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct RawSpec {
    pub schema: u32,
    pub name: String,
    pub experiment_seed: Option<u64>,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    pub build: Option<RawBuild>,
    pub run: RawRun,
    #[serde(default)]
    pub matrix: Option<BTreeMap<String, RawMatrixDim>>,
    #[serde(default)]
    pub capture: Option<RawCapture>,
    #[serde(default)]
    pub execution: Option<RawExecution>,
    #[serde(default)]
    pub setup: Option<RawCommandOrArray>,
    #[serde(default)]
    pub teardown: Option<RawCommandOrArray>,
}

// ---------------------------------------------------------------------------
// Build
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct RawBuild {
    pub command: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
}

// ---------------------------------------------------------------------------
// Run
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct RawRun {
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub warmup: Option<usize>,
    #[serde(default)]
    pub repetitions: Option<u32>,
    #[serde(default)]
    pub timeout: Option<String>,
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
}

// ---------------------------------------------------------------------------
// Setup / teardown: single table or array-of-tables
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawCommandOrArray {
    Single(RawCommandEntry),
    Multiple(Vec<RawCommandEntry>),
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawCommandEntry {
    pub command: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
}

// ---------------------------------------------------------------------------
// Matrix: dimension can be a single scalar or an array of scalars
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawMatrixDim {
    Single(RawMatrixValue),
    Array(Vec<RawMatrixValue>),
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawMatrixValue {
    Bool(bool),
    Integer(i64),
    Float(f64),
    String(String),
}

// ---------------------------------------------------------------------------
// Capture
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct RawCapture {
    #[serde(default = "default_true")]
    pub stdout: bool,
    #[serde(default = "default_true")]
    pub stderr: bool,
    #[serde(default = "default_true")]
    pub environment: bool,
    #[serde(default = "default_true")]
    pub git: bool,
    #[serde(default)]
    pub metrics: Option<RawMetricSetting>,
    #[serde(default)]
    pub files: Option<Vec<RawArtifactRequest>>,
}

/// Metrics can be specified as a single table or an array of tables.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawMetricSetting {
    Single(RawMetricSource),
    Array(Vec<RawMetricSource>),
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawMetricSource {
    pub source: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawArtifactRequest {
    pub path: String,
    #[serde(default)]
    pub media_type: Option<String>,
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct RawExecution {
    #[serde(default = "default_one")]
    pub parallelism: u32,
    #[serde(default = "default_true")]
    pub exclusive_machine: bool,
    #[serde(default)]
    pub cpu_sets: Vec<Vec<usize>>,
    #[serde(default = "default_machine_mode")]
    pub machine_mode: String,
    #[serde(default = "default_execution_order")]
    pub order: String,
}

// ---------------------------------------------------------------------------
// Defaults
// ---------------------------------------------------------------------------

fn default_true() -> bool {
    true
}

fn default_one() -> u32 {
    1
}

fn default_machine_mode() -> String {
    "warm".to_string()
}

fn default_execution_order() -> String {
    "plan".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_minimal_spec() {
        let toml_str = r#"
schema = 1
name = "test"

[run]
command = "echo hi"
"#;
        let raw: RawSpec = toml::from_str(toml_str).unwrap();
        assert_eq!(raw.schema, 1);
        assert_eq!(raw.name, "test");
        assert_eq!(raw.run.command, "echo hi");
        assert!(raw.run.argv.is_empty());
        assert!(raw.matrix.is_none());
        assert!(raw.build.is_none());
    }

    #[test]
    fn parse_full_spec() {
        let toml_str = r#"
schema = 1
name = "full"
experiment_seed = 42

[build]
command = "cargo build"

[run]
command = "cargo bench --filter {backend}"
warmup = 3
repetitions = 5
timeout = "30s"

[matrix]
backend = ["sqlite", "postgres"]
cache = ["none", "lru"]

[capture]
stdout = true
stderr = false
environment = true
git = true

[capture.metrics]
source = "stdout-json"

[[capture.files]]
path = "results.json"
media_type = "application/json"

[execution]
parallelism = 1
exclusive_machine = true

[[setup]]
command = "echo setup1"
[[setup]]
command = "echo setup2"

[teardown]
command = "echo teardown"
"#;
        let raw: RawSpec = toml::from_str(toml_str).unwrap();
        assert_eq!(raw.experiment_seed, Some(42));
        assert_eq!(raw.build.as_ref().unwrap().command, "cargo build");
        assert_eq!(raw.run.warmup, Some(3));
        assert_eq!(raw.run.repetitions, Some(5));
        let matrix = raw.matrix.as_ref().unwrap();
        assert_eq!(matrix.len(), 2);
        let setup = raw.setup.as_ref().unwrap();
        // Should parse as array-of-tables
        match setup {
            RawCommandOrArray::Multiple(entries) => assert_eq!(entries.len(), 2),
            _ => panic!("expected array-of-tables for setup"),
        }
    }

    #[test]
    fn parse_single_setup() {
        let toml_str = r#"
schema = 1
name = "single-setup"

[run]
command = "echo hi"

[setup]
command = "echo setup"
"#;
        let raw: RawSpec = toml::from_str(toml_str).unwrap();
        let setup = raw.setup.as_ref().unwrap();
        match setup {
            RawCommandOrArray::Single(entry) => assert_eq!(entry.command, "echo setup"),
            _ => panic!("expected single table for setup"),
        }
    }
}
