//! Kiln specification loader, validator, and planner.

pub mod error;
pub mod expand;
pub mod plan;
pub mod raw;
pub mod resolve;
pub mod spec;

// Re-export core types used by the public API.
pub use kiln_core::{
    ArtifactRequest, CapturePlan, CommandTemplate, ExperimentId, MetricSource, ParameterValue,
    Parameters, ResolvedCommand, RunPlanId, SeedSet,
};

pub use error::SpecError;
pub use plan::{load_and_plan, load_and_plan_with_dependencies, plan, plan_with_dependencies};

use std::path::Path;

/// Load and validate a spec from a TOML string.
pub fn load_str(input: &str) -> Result<spec::ExperimentSpec, SpecError> {
    let raw: raw::RawSpec = toml::from_str(input).map_err(SpecError::toml_parse)?;
    spec::validate(raw)
}

/// Load and validate a spec from a file path.
pub fn load_path(path: impl AsRef<Path>) -> Result<spec::ExperimentSpec, SpecError> {
    let path = path.as_ref();
    let input = std::fs::read_to_string(path).map_err(|e| SpecError::Io {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })?;
    load_str(&input)
}

/// Resolve a command template against a context (public helper).
pub fn resolve_command(
    template: &CommandTemplate,
    ctx: &resolve::ResolutionContext,
    matrix_keys: &std::collections::HashSet<String>,
) -> Result<ResolvedCommand, SpecError> {
    resolve::resolve_command(template, ctx, matrix_keys)
}
