//! Stable group key derived from the full sorted parameter map.

use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

use kiln_core::{ParameterValue, Parameters, RunRecord};

/// Stable group key built from a full sorted parameter map.
///
/// Wraps `BTreeMap<String, ParameterValue>` with total ordering and hash
/// support for use as a map key. Float parameters use bit-level total
/// ordering (safe because kiln-core validates finiteness).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GroupKey(Parameters);

impl GroupKey {
    pub fn new(params: Parameters) -> Self {
        Self(params)
    }

    pub fn inner(&self) -> &Parameters {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn canonical_string(&self) -> String {
        let mut parts = Vec::with_capacity(self.0.len());
        for (k, v) in &self.0 {
            parts.push(format!("{k}={v}"));
        }
        parts.join(",")
    }
}

impl PartialEq for GroupKey {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for GroupKey {}

impl PartialOrd for GroupKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for GroupKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.len().cmp(&other.0.len()).then_with(|| {
            self.0
                .iter()
                .zip(other.0.iter())
                .map(|((k1, v1), (k2, v2))| k1.cmp(k2).then_with(|| param_cmp(v1, v2)))
                .find(|o| *o != Ordering::Equal)
                .unwrap_or(Ordering::Equal)
        })
    }
}

impl Hash for GroupKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.len().hash(state);
        for (k, v) in &self.0 {
            k.hash(state);
            param_hash(v, state);
        }
    }
}

fn param_cmp(a: &ParameterValue, b: &ParameterValue) -> Ordering {
    match (a, b) {
        (ParameterValue::Integer(a), ParameterValue::Integer(b)) => a.cmp(b),
        (ParameterValue::Float(a), ParameterValue::Float(b)) => a.total_cmp(b),
        (ParameterValue::Bool(a), ParameterValue::Bool(b)) => a.cmp(b),
        (ParameterValue::String(a), ParameterValue::String(b)) => a.cmp(b),
        _ => discriminant_index(a).cmp(&discriminant_index(b)),
    }
}

fn param_hash<H: Hasher>(v: &ParameterValue, state: &mut H) {
    discriminant_index(v).hash(state);
    match v {
        ParameterValue::Integer(i) => i.hash(state),
        ParameterValue::Float(f) => f.to_bits().hash(state),
        ParameterValue::Bool(b) => b.hash(state),
        ParameterValue::String(s) => s.hash(state),
    }
}

fn discriminant_index(v: &ParameterValue) -> u8 {
    match v {
        ParameterValue::Integer(_) => 0,
        ParameterValue::Bool(_) => 1,
        ParameterValue::Float(_) => 2,
        ParameterValue::String(_) => 3,
    }
}

/// Group records by GroupKey.
pub fn group_records(
    records: &[RunRecord],
) -> std::collections::BTreeMap<GroupKey, Vec<&RunRecord>> {
    let mut groups: std::collections::BTreeMap<GroupKey, Vec<&RunRecord>> =
        std::collections::BTreeMap::new();
    for record in records {
        let key = GroupKey::new(record.parameters.clone());
        groups.entry(key).or_default().push(record);
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn params(pairs: &[(&str, ParameterValue)]) -> Parameters {
        let mut m = BTreeMap::new();
        for (k, v) in pairs {
            m.insert(k.to_string(), v.clone());
        }
        m
    }

    #[test]
    fn deterministic_from_different_insertion_order() {
        let p1 = params(&[
            ("z", ParameterValue::Integer(1)),
            ("a", ParameterValue::Integer(2)),
        ]);
        let p2 = params(&[
            ("a", ParameterValue::Integer(2)),
            ("z", ParameterValue::Integer(1)),
        ]);
        let k1 = GroupKey::new(p1);
        let k2 = GroupKey::new(p2);
        assert_eq!(k1, k2);
        assert_eq!(k1.cmp(&k2), Ordering::Equal);
    }

    #[test]
    fn distinguishes_different_values() {
        let k1 = GroupKey::new(params(&[("x", ParameterValue::Integer(1))]));
        let k2 = GroupKey::new(params(&[("x", ParameterValue::Integer(2))]));
        assert_ne!(k1, k2);
    }

    #[test]
    fn distinguishes_different_keys() {
        let k1 = GroupKey::new(params(&[("a", ParameterValue::Integer(1))]));
        let k2 = GroupKey::new(params(&[("b", ParameterValue::Integer(1))]));
        assert_ne!(k1, k2);
    }

    #[test]
    fn empty_maps_equal() {
        let k1 = GroupKey::new(BTreeMap::new());
        let k2 = GroupKey::new(BTreeMap::new());
        assert_eq!(k1, k2);
    }

    #[test]
    fn ordering_by_length_then_entries() {
        let k_empty = GroupKey::new(BTreeMap::new());
        let k_one = GroupKey::new(params(&[("a", ParameterValue::Integer(1))]));
        assert!(k_empty < k_one);
        let k_a1 = GroupKey::new(params(&[("a", ParameterValue::Integer(1))]));
        let k_b1 = GroupKey::new(params(&[("b", ParameterValue::Integer(1))]));
        assert!(k_a1 < k_b1);
    }

    #[test]
    fn total_ordering_for_floats() {
        let k1 = GroupKey::new(params(&[("x", ParameterValue::Float(1.0))]));
        let k2 = GroupKey::new(params(&[("x", ParameterValue::Float(2.0))]));
        assert!(k1 < k2);
    }

    #[test]
    fn hash_consistency() {
        use std::collections::hash_map::DefaultHasher;
        let k1 = GroupKey::new(params(&[
            ("a", ParameterValue::Integer(1)),
            ("b", ParameterValue::String("x".into())),
        ]));
        let k2 = k1.clone();
        let mut h1 = DefaultHasher::new();
        let mut h2 = DefaultHasher::new();
        k1.hash(&mut h1);
        k2.hash(&mut h2);
        assert_eq!(h1.finish(), h2.finish());
    }

    #[test]
    fn mixed_variant_ordering() {
        let k_int = GroupKey::new(params(&[("x", ParameterValue::Integer(1))]));
        let k_bool = GroupKey::new(params(&[("x", ParameterValue::Bool(true))]));
        let k_float = GroupKey::new(params(&[("x", ParameterValue::Float(1.0))]));
        let k_str = GroupKey::new(params(&[("x", ParameterValue::String("a".into()))]));
        assert!(k_int < k_bool);
        assert!(k_bool < k_float);
        assert!(k_float < k_str);
    }

    #[test]
    fn canonical_string_is_deterministic() {
        let k1 = GroupKey::new(params(&[
            ("z", ParameterValue::Integer(1)),
            ("a", ParameterValue::Integer(2)),
        ]));
        let k2 = GroupKey::new(params(&[
            ("a", ParameterValue::Integer(2)),
            ("z", ParameterValue::Integer(1)),
        ]));
        assert_eq!(k1.canonical_string(), k2.canonical_string());
    }

    #[test]
    fn len_and_is_empty() {
        let k = GroupKey::new(BTreeMap::new());
        assert_eq!(k.len(), 0);
        assert!(k.is_empty());
        let k = GroupKey::new(params(&[("x", ParameterValue::Integer(1))]));
        assert_eq!(k.len(), 1);
        assert!(!k.is_empty());
    }
}
