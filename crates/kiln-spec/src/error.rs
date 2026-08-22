//! Spec-level errors with field-specific messages.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum SpecError {
    #[error("TOML parse error: {message}")]
    Toml { message: String },

    #[error("invalid schema version: {got} (expected 1)")]
    InvalidSchema { got: u32 },

    #[error("experiment name is empty")]
    EmptyName,

    #[error("run command is empty")]
    EmptyCommand,

    #[error("matrix dimension '{name}' has no values")]
    EmptyDimension { name: String },

    #[error("matrix dimension '{name}' contains duplicate value: {value:?}")]
    DuplicateValue { name: String, value: String },

    #[error(
        "matrix dimension '{name}' has unsupported value type (expected bool, int, float, or string)"
    )]
    UnsupportedValueType { name: String },

    #[error("matrix dimension '{name}' contains non-finite float: {value}")]
    NonFiniteFloat { name: String, value: f64 },

    #[error("repetitions must be at least 1, got {got}")]
    ZeroRepetitions { got: u32 },

    #[error("invalid timeout '{value}': {reason}")]
    InvalidTimeout { value: String, reason: String },

    #[error("unsupported metric source: '{0}'")]
    UnsupportedMetricSource(String),

    #[error("parallelism must be 1 (v0.1 limitation), got {got}")]
    NonUnitParallelism { got: u32 },

    #[error("filter references unknown dimension '{0}'")]
    UnknownDimension(String),

    #[error("filter selects unknown value '{value}' in dimension '{dimension}'")]
    UnknownFilterValue { dimension: String, value: String },

    #[error("unknown placeholder '{{{0}}}' in command template")]
    UnknownPlaceholder(String),

    #[error("unmatched '{{' in command template")]
    UnmatchedOpenBrace,

    #[error("unmatched '}}' in command template")]
    UnmatchedCloseBrace,

    #[error("matrix placeholder '{{{placeholder}}}' not allowed in {context}")]
    MatrixPlaceholderInContext {
        placeholder: String,
        context: String,
    },

    #[error("run-specific placeholder '{{{placeholder}}}' not allowed in {context}")]
    RunPlaceholderInContext {
        placeholder: String,
        context: String,
    },

    #[error("environment variable name '{name}' is invalid (must match [A-Za-z_][A-Za-z0-9_]*)")]
    InvalidEnvName { name: String },

    #[error("NUL byte not allowed in {field}")]
    NulByte { field: String },

    #[error("I/O error reading {path}: {reason}")]
    Io { path: PathBuf, reason: String },

    #[error("kiln-core error: {0}")]
    Core(#[from] kiln_core::CoreError),
}

impl SpecError {
    pub fn toml_parse(err: toml::de::Error) -> Self {
        Self::Toml {
            message: err.to_string(),
        }
    }
}
