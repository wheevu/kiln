//! Seed derivation for reproducible experiment execution.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::CoreError;
use crate::hash::canonical_json_bytes;
use crate::parameter::Parameters;

/// Derivation version for seed generation.
const SEED_DERIVATION_VERSION: &str = "v1";

/// Set of seeds for a single run, covering experiment, run, fault, and workload roles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SeedSet {
    pub experiment_seed: u64,
    pub run_seed: u64,
    pub fault_seed: u64,
    pub workload_seed: u64,
}

/// Deterministically derive a `SeedSet` from the experiment seed, parameters, and repetition.
///
/// `experiment_seed` passes through unchanged. The run, fault, and workload
/// seeds are derived independently using role-separated SHA-256 inputs so
/// each role stays deterministic and distinct.
pub fn derive_seed_set(
    experiment_seed: u64,
    parameters: &Parameters,
    repetition: usize,
) -> Result<SeedSet, CoreError> {
    let canonical_params = canonical_json_bytes(parameters)?;
    let params_hex = hex::encode(&canonical_params);

    let run_seed = derive_role_seed("run", experiment_seed, &params_hex, repetition);
    let fault_seed = derive_role_seed("fault", experiment_seed, &params_hex, repetition);
    let workload_seed = derive_role_seed("workload", experiment_seed, &params_hex, repetition);

    Ok(SeedSet {
        experiment_seed,
        run_seed,
        fault_seed,
        workload_seed,
    })
}

/// Derive a single role-specific seed using a role-separated SHA-256 input.
fn derive_role_seed(role: &str, experiment_seed: u64, params_hex: &str, repetition: usize) -> u64 {
    let input = format!(
        "kiln-seed:{version}:{role}:{seed}:{params}:{rep}",
        version = SEED_DERIVATION_VERSION,
        role = role,
        seed = experiment_seed,
        params = params_hex,
        rep = repetition,
    );

    let hash = Sha256::digest(input.as_bytes());
    let mut seed_bytes = [0u8; 8];
    seed_bytes.copy_from_slice(&hash[..8]);
    u64::from_be_bytes(seed_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_set_deterministic() {
        let mut params = Parameters::new();
        params.insert(
            "size".to_string(),
            crate::parameter::ParameterValue::Integer(1024),
        );
        let a = derive_seed_set(42, &params, 0).unwrap();
        let b = derive_seed_set(42, &params, 0).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn seed_set_differs_by_repetition() {
        let mut params = Parameters::new();
        params.insert(
            "size".to_string(),
            crate::parameter::ParameterValue::Integer(1024),
        );
        let a = derive_seed_set(42, &params, 0).unwrap();
        let b = derive_seed_set(42, &params, 1).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn seed_set_differs_by_experiment_seed() {
        let mut params = Parameters::new();
        params.insert(
            "size".to_string(),
            crate::parameter::ParameterValue::Integer(1024),
        );
        let a = derive_seed_set(42, &params, 0).unwrap();
        let b = derive_seed_set(99, &params, 0).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn seed_set_unaffected_by_btreemap_insertion_order() {
        let mut params_a = Parameters::new();
        params_a.insert(
            "alpha".to_string(),
            crate::parameter::ParameterValue::Integer(1),
        );
        params_a.insert(
            "beta".to_string(),
            crate::parameter::ParameterValue::Integer(2),
        );
        params_a.insert(
            "gamma".to_string(),
            crate::parameter::ParameterValue::Integer(3),
        );

        let mut params_b = Parameters::new();
        params_b.insert(
            "gamma".to_string(),
            crate::parameter::ParameterValue::Integer(3),
        );
        params_b.insert(
            "alpha".to_string(),
            crate::parameter::ParameterValue::Integer(1),
        );
        params_b.insert(
            "beta".to_string(),
            crate::parameter::ParameterValue::Integer(2),
        );

        let a = derive_seed_set(100, &params_a, 0).unwrap();
        let b = derive_seed_set(100, &params_b, 0).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn seed_set_roles_are_distinct() {
        let mut params = Parameters::new();
        params.insert(
            "x".to_string(),
            crate::parameter::ParameterValue::Integer(1),
        );
        let seeds = derive_seed_set(42, &params, 0).unwrap();
        let seeds_vec = [
            seeds.experiment_seed,
            seeds.run_seed,
            seeds.fault_seed,
            seeds.workload_seed,
        ];
        let unique = seeds_vec.to_vec();
        assert_eq!(unique.len(), 4);
    }

    #[test]
    fn experiment_seed_passthrough() {
        let mut params = Parameters::new();
        params.insert(
            "x".to_string(),
            crate::parameter::ParameterValue::Integer(1),
        );
        let seeds = derive_seed_set(12345, &params, 0).unwrap();
        assert_eq!(seeds.experiment_seed, 12345);
    }

    #[test]
    fn experiment_seed_passthrough_zero() {
        let mut params = Parameters::new();
        params.insert(
            "x".to_string(),
            crate::parameter::ParameterValue::Integer(1),
        );
        let seeds = derive_seed_set(0, &params, 0).unwrap();
        assert_eq!(seeds.experiment_seed, 0);
    }

    #[test]
    fn roles_differ_across_repetitions() {
        let mut params = Parameters::new();
        params.insert(
            "x".to_string(),
            crate::parameter::ParameterValue::Integer(1),
        );
        let seeds_0 = derive_seed_set(42, &params, 0).unwrap();
        let seeds_1 = derive_seed_set(42, &params, 1).unwrap();
        assert_ne!(seeds_0.run_seed, seeds_1.run_seed);
        assert_ne!(seeds_0.fault_seed, seeds_1.fault_seed);
        assert_ne!(seeds_0.workload_seed, seeds_1.workload_seed);
    }

    #[test]
    fn seed_set_roundtrip_serde() {
        let seeds = SeedSet {
            experiment_seed: 111,
            run_seed: 222,
            fault_seed: 333,
            workload_seed: 444,
        };
        let json = serde_json::to_string(&seeds).unwrap();
        let parsed: SeedSet = serde_json::from_str(&json).unwrap();
        assert_eq!(seeds, parsed);
    }
}
