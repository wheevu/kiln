//! Exit status and run verdict types.

use serde::{Deserialize, Serialize};

/// How a process exited.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ExitStatus {
    /// Process exited with this exit code.
    Code(i32),
    /// Process was killed by this signal.
    Signal(i32),
    /// Failed to spawn the process.
    SpawnError(String),
}

/// Final verdict for a run attempt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum RunVerdict {
    /// Run completed successfully.
    Complete,
    /// Run completed but produced invalid results.
    Failed,
    /// Run exceeded its timeout.
    TimedOut,
    /// Run process crashed.
    Crashed,
    /// Run was interrupted (e.g., SIGINT).
    Interrupted,
    /// Setup phase failed.
    FailedSetup,
    /// Warmup phase failed.
    FailedWarmup,
    /// Post-run capture failed.
    FailedCapture,
    /// Teardown phase failed.
    FailedTeardown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_status_code_roundtrip() {
        let e = ExitStatus::Code(0);
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(json, r#"{"code":0}"#);
        let parsed: ExitStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(e, parsed);
    }

    #[test]
    fn exit_status_signal_roundtrip() {
        let e = ExitStatus::Signal(9);
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(json, r#"{"signal":9}"#);
        let parsed: ExitStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(e, parsed);
    }

    #[test]
    fn exit_status_spawn_error_roundtrip() {
        let e = ExitStatus::SpawnError("permission denied".to_string());
        let json = serde_json::to_string(&e).unwrap();
        let parsed: ExitStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(e, parsed);
    }

    #[test]
    fn run_verdict_roundtrips() {
        let verdicts = vec![
            RunVerdict::Complete,
            RunVerdict::Failed,
            RunVerdict::TimedOut,
            RunVerdict::Crashed,
            RunVerdict::Interrupted,
            RunVerdict::FailedSetup,
            RunVerdict::FailedWarmup,
            RunVerdict::FailedCapture,
            RunVerdict::FailedTeardown,
        ];
        for v in verdicts {
            let json = serde_json::to_string(&v).unwrap();
            let parsed: RunVerdict = serde_json::from_str(&json).unwrap();
            assert_eq!(v, parsed);
        }
    }

    #[test]
    fn run_verdict_json_names() {
        assert_eq!(
            serde_json::to_string(&RunVerdict::Complete).unwrap(),
            "\"complete\""
        );
        assert_eq!(
            serde_json::to_string(&RunVerdict::TimedOut).unwrap(),
            "\"timed_out\""
        );
        assert_eq!(
            serde_json::to_string(&RunVerdict::FailedSetup).unwrap(),
            "\"failed_setup\""
        );
    }
}
