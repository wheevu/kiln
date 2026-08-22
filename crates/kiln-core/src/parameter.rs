//! Parameter values and parameter maps.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// A single parameter value.
///
/// Supports integer, float, boolean, and string variants.
/// Float values must be finite (not NaN or infinity).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum ParameterValue {
    Integer(i64),
    Float(f64),
    Bool(bool),
    String(String),
}

impl ParameterValue {
    /// Returns `Err` if this is a non-finite float.
    pub fn validate(&self) -> Result<(), crate::error::CoreError> {
        match self {
            Self::Float(f) if !f.is_finite() => Err(crate::error::CoreError::NonFiniteFloat(*f)),
            _ => Ok(()),
        }
    }

    /// Create a float value with finite validation.
    pub fn float(value: f64) -> Result<Self, crate::error::CoreError> {
        if !value.is_finite() {
            return Err(crate::error::CoreError::NonFiniteFloat(value));
        }
        Ok(Self::Float(value))
    }

    /// Returns the value formatted for shell substitution.
    pub fn to_shell_string(&self) -> String {
        match self {
            Self::Integer(n) => n.to_string(),
            Self::Float(f) => {
                if f.fract() == 0.0 && f.is_finite() {
                    format!("{f:.1}")
                } else {
                    f.to_string()
                }
            }
            Self::Bool(b) => b.to_string(),
            Self::String(s) => s.clone(),
        }
    }
}

impl fmt::Display for ParameterValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Integer(n) => write!(f, "{n}"),
            Self::Float(n) => write!(f, "{n}"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::String(s) => write!(f, "{s}"),
        }
    }
}

/// Ordered parameter map.
pub type Parameters = BTreeMap<String, ParameterValue>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_value_integer_roundtrip() {
        let v = ParameterValue::Integer(42);
        let json = serde_json::to_string(&v).unwrap();
        assert_eq!(json, "42");
        let parsed: ParameterValue = serde_json::from_str(&json).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn parameter_value_float_roundtrip() {
        let v = ParameterValue::float(2.5).unwrap();
        let json = serde_json::to_string(&v).unwrap();
        assert_eq!(json, "2.5");
        let parsed: ParameterValue = serde_json::from_str(&json).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn parameter_value_bool_roundtrip() {
        let v = ParameterValue::Bool(true);
        let json = serde_json::to_string(&v).unwrap();
        assert_eq!(json, "true");
        let parsed: ParameterValue = serde_json::from_str(&json).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn parameter_value_string_roundtrip() {
        let v = ParameterValue::String("hello".to_string());
        let json = serde_json::to_string(&v).unwrap();
        assert_eq!(json, "\"hello\"");
        let parsed: ParameterValue = serde_json::from_str(&json).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn parameter_value_rejects_nan() {
        let result = ParameterValue::float(f64::NAN);
        assert!(result.is_err());
    }

    #[test]
    fn parameter_value_rejects_infinity() {
        let result = ParameterValue::float(f64::INFINITY);
        assert!(result.is_err());
    }

    #[test]
    fn parameter_value_validate_catches_nan() {
        // Direct construction bypasses the constructor check
        let v = ParameterValue::Float(f64::NAN);
        assert!(v.validate().is_err());
    }

    #[test]
    fn parameter_value_display() {
        assert_eq!(ParameterValue::Integer(5).to_string(), "5");
        assert_eq!(ParameterValue::Bool(true).to_string(), "true");
        assert_eq!(ParameterValue::String("hi".to_string()).to_string(), "hi");
    }

    #[test]
    fn parameter_value_shell_string() {
        assert_eq!(ParameterValue::Integer(5).to_shell_string(), "5");
        assert_eq!(ParameterValue::Bool(true).to_shell_string(), "true");
        assert_eq!(
            ParameterValue::String("hi".to_string()).to_shell_string(),
            "hi"
        );
    }

    #[test]
    fn parameters_map_roundtrip() {
        let mut params = Parameters::new();
        params.insert("size".to_string(), ParameterValue::Integer(1024));
        params.insert("ratio".to_string(), ParameterValue::float(0.5).unwrap());
        params.insert("verbose".to_string(), ParameterValue::Bool(false));
        params.insert(
            "name".to_string(),
            ParameterValue::String("test".to_string()),
        );

        let json = serde_json::to_string(&params).unwrap();
        let parsed: Parameters = serde_json::from_str(&json).unwrap();
        assert_eq!(params, parsed);
    }
}
