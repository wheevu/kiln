//! Command template and resolved command types.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// A command template with script, working directory, timeout, and environment.
///
/// Brace placeholders in `script` are resolved during planning.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CommandTemplate {
    pub script: String,
    /// Exact executable and arguments. Empty means `script` runs through the shell.
    #[serde(default)]
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub timeout_ms: u64,
    pub env: BTreeMap<String, String>,
}

/// A fully resolved command ready for execution.
///
/// All placeholders have been substituted. Runtime environment variables
/// (KILN_RUN_ID, KILN_RUN_DIR) are injected by the runner, not stored here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedCommand {
    pub script: String,
    /// Exact executable and arguments. Empty means `script` runs through the shell.
    #[serde(default)]
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub timeout_ms: u64,
    pub env: BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_template_roundtrip() {
        let cmd = CommandTemplate {
            script: "make bench".to_string(),
            argv: vec![],
            cwd: PathBuf::from("/tmp/build"),
            timeout_ms: 30_000,
            env: BTreeMap::from([
                ("CC".to_string(), "clang".to_string()),
                ("OPT_LEVEL".to_string(), "3".to_string()),
            ]),
        };
        let json = serde_json::to_string(&cmd).unwrap();
        let parsed: CommandTemplate = serde_json::from_str(&json).unwrap();
        assert_eq!(cmd, parsed);
    }

    #[test]
    fn resolved_command_roundtrip() {
        let cmd = ResolvedCommand {
            script: "cargo test".to_string(),
            argv: vec![],
            cwd: PathBuf::from("."),
            timeout_ms: 60_000,
            env: BTreeMap::new(),
        };
        let json = serde_json::to_string(&cmd).unwrap();
        let parsed: ResolvedCommand = serde_json::from_str(&json).unwrap();
        assert_eq!(cmd, parsed);
    }

    #[test]
    fn resolved_command_no_brace_placeholders() {
        let cmd = ResolvedCommand {
            script: "echo hello".to_string(),
            argv: vec![],
            cwd: PathBuf::from("/"),
            timeout_ms: 1000,
            env: BTreeMap::new(),
        };
        // Script contains no braces - this is intentional
        assert!(!cmd.script.contains('{'));
    }
}
