use std::process::ExitCode;

mod args;
mod bundle;
mod compare_cmd;
mod exit;
mod init;
mod inspect;
mod output;
mod plan;
mod replicate;
mod resume;
mod run_cmd;
mod set_parser;
mod verify;

use clap::Parser;

fn main() -> ExitCode {
    let cli = args::Cli::parse();

    let result = match cli.command {
        args::Command::Init => init::execute(&cli.global),
        args::Command::Plan(cmd) => plan::execute(&cli.global, cmd),
        args::Command::Run(cmd) => run_cmd::execute(&cli.global, cmd),
        args::Command::Resume(cmd) => resume::execute(&cli.global, cmd),
        args::Command::Inspect(cmd) => inspect::execute(&cli.global, cmd),
        args::Command::Compare(cmd) => compare_cmd::execute(&cli.global, cmd),
        args::Command::Verify(cmd) => verify::execute(&cli.global, cmd),
        args::Command::Replicate(cmd) => replicate::execute(&cli.global, cmd),
        args::Command::Export(cmd) => bundle::export(&cli.global, cmd),
        args::Command::Import(cmd) => bundle::import(&cli.global, cmd),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // Single diagnostic point: command handlers classify failures but
            // never print their own error lines.
            eprintln!("error: {e}");
            ExitCode::from(e.kind().exit_code())
        }
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

use args::GlobalArgs;
use exit::CommandError;

/// Resolve the root path, defaulting to current directory.
///
/// A bad root is user input, so this classifies directly as a spec/input
/// failure (exit 2) instead of leaking through the anyhow fallback to
/// internal exit 1.
pub(crate) fn resolve_root(global: &GlobalArgs) -> Result<std::path::PathBuf, CommandError> {
    let root = global
        .root
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));
    if !root.is_dir() {
        return Err(CommandError::input(anyhow::anyhow!(
            "root path is not a directory: {}",
            root.display()
        )));
    }
    Ok(root)
}

/// Build filters from a list of `key=value` pairs, returning errors for
/// malformed or duplicate keys.
pub(crate) fn build_filters(
    sets: &[String],
) -> anyhow::Result<std::collections::BTreeMap<String, String>> {
    set_parser::parse_set_overrides(sets)
}

/// Capture Git provenance for planning via `kiln_capture`.
///
/// Using the same implementation as the engine keeps planner and engine
/// fingerprints identical and sanitizes remote credentials. Failures are
/// classified as execution errors so they surface instead of silently
/// producing an unverified plan.
pub(crate) fn plan_git_capture(
    requested: bool,
    root: &std::path::Path,
) -> Result<Option<kiln_core::GitState>, CommandError> {
    if !requested {
        return Ok(None);
    }
    kiln_capture::capture_git(root)
        .map(Some)
        .map_err(CommandError::execution)
}

/// Capture exact Git state for every named repository in a cross-repo spec.
pub(crate) fn plan_dependency_capture(
    dependencies: &std::collections::BTreeMap<String, String>,
    root: &std::path::Path,
) -> Result<std::collections::BTreeMap<String, kiln_core::DependencyRevision>, CommandError> {
    let mut captured = std::collections::BTreeMap::new();
    for (name, declared_path) in dependencies {
        let path = std::path::PathBuf::from(declared_path);
        let resolved = if path.is_absolute() {
            path.clone()
        } else {
            root.join(&path)
        };
        let git = kiln_capture::capture_git(&resolved).map_err(CommandError::execution)?;
        if git.commit.is_none() {
            return Err(CommandError::execution(anyhow::anyhow!(
                "dependency '{name}' at {} has no commit to pin",
                resolved.display()
            )));
        }
        captured.insert(name.clone(), kiln_core::DependencyRevision { path, git });
    }
    Ok(captured)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_git_capture_skipped_when_not_requested() {
        let result = plan_git_capture(false, std::path::Path::new(".")).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn plan_git_capture_fails_outside_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let err = plan_git_capture(true, tmp.path()).unwrap_err();
        assert_eq!(
            err.kind(),
            exit::ExitKind::Execution,
            "capture failure should be an execution-class error"
        );
    }
}
