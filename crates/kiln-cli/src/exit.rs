//! Typed command errors with stable process exit codes.
//!
//! Command handlers return `Result<(), CommandError>` so every failure is
//! classified exactly once. Diagnostics are printed a single time by `main`;
//! handlers never write their own error lines.

/// Exit-code classes for the `kiln` binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExitKind {
    /// Spec, path, filter, or other user-input error.
    SpecInput,
    /// Campaign execution or engine failure.
    Execution,
    /// Store or manifest integrity failure.
    Integrity,
    /// Working tree drifted from the frozen source fingerprint.
    SourceDrift,
    /// Unexpected internal failure; keeps the conventional exit 1.
    Internal,
}

impl ExitKind {
    pub(crate) fn exit_code(self) -> u8 {
        match self {
            Self::SpecInput => 2,
            Self::Execution => 3,
            Self::Integrity => 5,
            Self::SourceDrift => 6,
            Self::Internal => 1,
        }
    }
}

/// A classified command failure carrying the diagnostic chain.
#[derive(Debug)]
pub(crate) struct CommandError {
    kind: ExitKind,
    source: anyhow::Error,
}

impl CommandError {
    fn new(kind: ExitKind, source: impl Into<anyhow::Error>) -> Self {
        Self {
            kind,
            source: source.into(),
        }
    }

    /// Spec, path, filter, or input failure (exit 2).
    pub(crate) fn input(source: impl Into<anyhow::Error>) -> Self {
        Self::new(ExitKind::SpecInput, source)
    }

    /// Execution failure (exit 3).
    pub(crate) fn execution(source: impl Into<anyhow::Error>) -> Self {
        Self::new(ExitKind::Execution, source)
    }

    /// Integrity failure (exit 5).
    pub(crate) fn integrity(source: impl Into<anyhow::Error>) -> Self {
        Self::new(ExitKind::Integrity, source)
    }

    pub(crate) fn kind(&self) -> ExitKind {
        self.kind
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.source)
    }
}

impl std::error::Error for CommandError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.source()
    }
}

impl From<kiln_engine::EngineError> for CommandError {
    fn from(err: kiln_engine::EngineError) -> Self {
        let kind = match &err {
            kiln_engine::EngineError::SourceDrift { .. } => ExitKind::SourceDrift,
            _ => ExitKind::Execution,
        };
        Self::new(kind, err)
    }
}

impl From<anyhow::Error> for CommandError {
    fn from(err: anyhow::Error) -> Self {
        Self::new(ExitKind::Internal, err)
    }
}

impl From<std::io::Error> for CommandError {
    fn from(err: std::io::Error) -> Self {
        Self::new(ExitKind::Internal, err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_engine::EngineError;

    #[test]
    fn exit_codes_match_contract() {
        assert_eq!(ExitKind::SpecInput.exit_code(), 2);
        assert_eq!(ExitKind::Execution.exit_code(), 3);
        assert_eq!(ExitKind::Integrity.exit_code(), 5);
        assert_eq!(ExitKind::SourceDrift.exit_code(), 6);
        assert_eq!(ExitKind::Internal.exit_code(), 1);
    }

    #[test]
    fn engine_source_drift_maps_to_exit_6() {
        let err = CommandError::from(EngineError::SourceDrift {
            detail: "commit drift".into(),
        });
        assert_eq!(err.kind(), ExitKind::SourceDrift);
        assert!(err.to_string().contains("source drift"));
    }

    #[test]
    fn engine_other_errors_map_to_exit_3() {
        let err = CommandError::from(EngineError::BuildFailed);
        assert_eq!(err.kind(), ExitKind::Execution);
    }

    #[test]
    fn anyhow_errors_default_to_internal() {
        let err = CommandError::from(anyhow::anyhow!("unexpected"));
        assert_eq!(err.kind(), ExitKind::Internal);
        assert_eq!(err.to_string(), "unexpected");
    }

    #[test]
    fn helpers_classify_explicitly() {
        assert_eq!(
            CommandError::input(anyhow::anyhow!("bad spec")).kind(),
            ExitKind::SpecInput
        );
        assert_eq!(
            CommandError::integrity(anyhow::anyhow!("corrupt")).kind(),
            ExitKind::Integrity
        );
    }
}
