//! ULID-backed transparent newtypes for identity.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

use crate::error::CoreError;

// Macro to generate ULID newtypes
macro_rules! ulid_newtype {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name(ulid::Ulid);

        impl $name {
            pub fn new() -> Self {
                Self(ulid::Ulid::new())
            }

            pub fn as_str(&self) -> String {
                self.0.to_string()
            }

            pub fn inner(self) -> ulid::Ulid {
                self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        impl FromStr for $name {
            type Err = CoreError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                let ulid =
                    ulid::Ulid::from_str(s).map_err(|e| CoreError::InvalidId(format!("{e}")))?;
                Ok(Self(ulid))
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0.to_string())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let s = String::deserialize(deserializer)?;
                $name::from_str(&s).map_err(serde::de::Error::custom)
            }
        }

        impl From<ulid::Ulid> for $name {
            fn from(ulid: ulid::Ulid) -> Self {
                Self(ulid)
            }
        }
    };
}

ulid_newtype!(ExperimentId);
ulid_newtype!(RunId);

/// ULID-backed newtype for run plan identity.
///
/// Provides deterministic construction from a raw `u128` value in addition
/// to random generation and string parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunPlanId(ulid::Ulid);

impl RunPlanId {
    /// Create a `RunPlanId` from a raw `u128` value.
    ///
    /// Unlike random generation, this is deterministic and useful for
    /// deriving plan IDs from a hash of the matrix cell + repetition.
    pub fn from_u128(value: u128) -> Self {
        Self(ulid::Ulid::from(value))
    }

    /// Create a `RunPlanId` from a 16-byte array (big-endian ULID encoding).
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        let value = u128::from_be_bytes(bytes);
        Self::from_u128(value)
    }

    pub fn new() -> Self {
        Self(ulid::Ulid::new())
    }

    pub fn as_str(&self) -> String {
        self.0.to_string()
    }

    pub fn inner(self) -> ulid::Ulid {
        self.0
    }
}

impl Default for RunPlanId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for RunPlanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for RunPlanId {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let ulid = ulid::Ulid::from_str(s).map_err(|e| CoreError::InvalidId(format!("{e}")))?;
        Ok(Self(ulid))
    }
}

impl Serialize for RunPlanId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}

impl<'de> Deserialize<'de> for RunPlanId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        RunPlanId::from_str(&s).map_err(serde::de::Error::custom)
    }
}

impl From<ulid::Ulid> for RunPlanId {
    fn from(ulid: ulid::Ulid) -> Self {
        Self(ulid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn experiment_id_roundtrip_string() {
        let id = ExperimentId::new();
        let s = id.to_string();
        let parsed: ExperimentId = s.parse().unwrap();
        assert_eq!(id, parsed);
    }

    #[test]
    fn run_plan_id_roundtrip_string() {
        let id = RunPlanId::new();
        let s = id.to_string();
        let parsed: RunPlanId = s.parse().unwrap();
        assert_eq!(id, parsed);
    }

    #[test]
    fn run_id_roundtrip_string() {
        let id = RunId::new();
        let s = id.to_string();
        let parsed: RunId = s.parse().unwrap();
        assert_eq!(id, parsed);
    }

    #[test]
    fn ids_roundtrip_serde() {
        let eid = ExperimentId::new();
        let rpid = RunPlanId::new();
        let rid = RunId::new();

        let json = serde_json::to_string(&eid).unwrap();
        let parsed: ExperimentId = serde_json::from_str(&json).unwrap();
        assert_eq!(eid, parsed);

        let json = serde_json::to_string(&rpid).unwrap();
        let parsed: RunPlanId = serde_json::from_str(&json).unwrap();
        assert_eq!(rpid, parsed);

        let json = serde_json::to_string(&rid).unwrap();
        let parsed: RunId = serde_json::from_str(&json).unwrap();
        assert_eq!(rid, parsed);
    }

    #[test]
    fn id_as_str_matches_display() {
        let id = ExperimentId::new();
        assert_eq!(id.as_str(), id.to_string());
    }

    #[test]
    fn invalid_id_returns_error() {
        let result: Result<ExperimentId, _> = "not-a-ulid".parse();
        assert!(result.is_err());
    }

    #[test]
    fn ids_are_distinct() {
        let a = ExperimentId::new();
        let b = ExperimentId::new();
        assert_ne!(a, b);
    }

    #[test]
    fn run_plan_id_from_u128_deterministic() {
        let a = RunPlanId::from_u128(42);
        let b = RunPlanId::from_u128(42);
        assert_eq!(a, b);
    }

    #[test]
    fn run_plan_id_from_u128_roundtrip_string() {
        let id = RunPlanId::from_u128(12345);
        let s = id.to_string();
        let parsed: RunPlanId = s.parse().unwrap();
        assert_eq!(id, parsed);
    }

    #[test]
    fn run_plan_id_from_u128_roundtrip_serde() {
        let id = RunPlanId::from_u128(999);
        let json = serde_json::to_string(&id).unwrap();
        let parsed: RunPlanId = serde_json::from_str(&json).unwrap();
        assert_eq!(id, parsed);
    }

    #[test]
    fn run_plan_id_from_bytes_deterministic() {
        let bytes = [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let a = RunPlanId::from_bytes(bytes);
        let b = RunPlanId::from_bytes(bytes);
        assert_eq!(a, b);
    }

    #[test]
    fn run_plan_id_from_bytes_matches_from_u128() {
        let val: u128 = 0x0102030405060708090A0B0C0D0E0F10;
        let bytes = val.to_be_bytes();
        let from_u128 = RunPlanId::from_u128(val);
        let from_bytes = RunPlanId::from_bytes(bytes);
        assert_eq!(from_u128, from_bytes);
    }
}
