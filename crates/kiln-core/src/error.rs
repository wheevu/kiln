//! Core error types.

use std::fmt;

/// Errors that can occur in kiln-core operations.
#[derive(Debug, Clone)]
pub enum CoreError {
    /// Invalid ID string (not a valid ULID).
    InvalidId(String),
    /// Non-finite float value where finite is required.
    NonFiniteFloat(f64),
    /// Canonical JSON serialization failed.
    CanonicalSerialization(String),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId(msg) => write!(f, "invalid id: {msg}"),
            Self::NonFiniteFloat(v) => write!(f, "non-finite float value: {v}"),
            Self::CanonicalSerialization(msg) => {
                write!(f, "canonical serialization failed: {msg}")
            }
        }
    }
}

impl std::error::Error for CoreError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_error_display() {
        let e = CoreError::InvalidId("bad".to_string());
        assert_eq!(e.to_string(), "invalid id: bad");

        let e = CoreError::NonFiniteFloat(f64::NAN);
        assert!(e.to_string().contains("non-finite"));

        let e = CoreError::CanonicalSerialization("oops".to_string());
        assert!(e.to_string().contains("canonical serialization"));
    }

    #[test]
    fn core_error_is_error() {
        let e = CoreError::InvalidId("test".to_string());
        let _: &dyn std::error::Error = &e;
    }
}
