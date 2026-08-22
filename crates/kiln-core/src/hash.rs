//! Canonical JSON serialization and SHA-256 hashing.

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::CoreError;

/// Serialize a value to genuinely recursive canonical JSON bytes.
///
/// First serializes to `serde_json::Value`, then recursively rebuilds
/// objects with keys sorted lexicographically. This ensures canonical
/// ordering regardless of how the original value serializes its keys
/// (e.g. `HashMap`, custom `Serialize` impls, struct field order).
/// Rejects non-finite float values.
pub fn canonical_json_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>, CoreError> {
    let val = serde_json::to_value(value)
        .map_err(|e| CoreError::CanonicalSerialization(e.to_string()))?;
    let canonical = canonicalize_value(val)?;
    let bytes = serde_json::to_vec(&canonical)
        .map_err(|e| CoreError::CanonicalSerialization(e.to_string()))?;
    Ok(bytes)
}

/// Recursively canonicalize a `serde_json::Value`.
///
/// Objects get their keys sorted. Arrays and primitives pass through.
/// Rejects non-finite floats encountered at any depth.
fn canonicalize_value(val: serde_json::Value) -> Result<serde_json::Value, CoreError> {
    match val {
        serde_json::Value::Object(map) => {
            let mut pairs: Vec<(String, serde_json::Value)> = map.into_iter().collect();
            pairs.sort_by(|a, b| a.0.cmp(&b.0));
            let mut sorted = serde_json::Map::with_capacity(pairs.len());
            for (k, v) in pairs {
                sorted.insert(k, canonicalize_value(v)?);
            }
            Ok(serde_json::Value::Object(sorted))
        }
        serde_json::Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for v in arr {
                out.push(canonicalize_value(v)?);
            }
            Ok(serde_json::Value::Array(out))
        }
        serde_json::Value::Number(n) => {
            if let Some(f) = n.as_f64()
                && !f.is_finite()
            {
                return Err(CoreError::CanonicalSerialization(format!(
                    "non-finite float: {f}"
                )));
            }
            Ok(serde_json::Value::Number(n))
        }
        other => Ok(other),
    }
}

/// Compute SHA-256 of the canonical JSON representation.
///
/// Returns the hex-encoded digest string.
pub fn sha256_canonical<T: Serialize>(value: &T) -> Result<String, CoreError> {
    let bytes = canonical_json_bytes(value)?;
    let hash = Sha256::digest(&bytes);
    Ok(hex::encode(hash))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Serialize;
    use std::collections::BTreeMap;

    #[test]
    fn canonical_json_bytes_basic() {
        #[derive(Serialize)]
        struct Simple {
            b: i32,
            a: i32,
        }

        let s = Simple { b: 2, a: 1 };
        let bytes = canonical_json_bytes(&s).unwrap();
        let json = String::from_utf8(bytes).unwrap();
        // Recursive canonicalization sorts struct fields too
        let a_pos = json.find("\"a\"").unwrap();
        let b_pos = json.find("\"b\"").unwrap();
        assert!(a_pos < b_pos);
    }

    #[test]
    fn canonical_json_btreemap_sorted() {
        let mut map = BTreeMap::new();
        map.insert("zebra".to_string(), 1);
        map.insert("alpha".to_string(), 2);
        map.insert("middle".to_string(), 3);

        let bytes = canonical_json_bytes(&map).unwrap();
        let json = String::from_utf8(bytes).unwrap();

        let alpha_pos = json.find("\"alpha\"").unwrap();
        let middle_pos = json.find("\"middle\"").unwrap();
        let zebra_pos = json.find("\"zebra\"").unwrap();
        assert!(alpha_pos < middle_pos);
        assert!(middle_pos < zebra_pos);
    }

    #[test]
    fn sha256_canonical_independent_of_map_insertion_order() {
        let mut map_a = BTreeMap::new();
        map_a.insert("c".to_string(), 3);
        map_a.insert("a".to_string(), 1);
        map_a.insert("b".to_string(), 2);

        let mut map_b = BTreeMap::new();
        map_b.insert("a".to_string(), 1);
        map_b.insert("b".to_string(), 2);
        map_b.insert("c".to_string(), 3);

        let hash_a = sha256_canonical(&map_a).unwrap();
        let hash_b = sha256_canonical(&map_b).unwrap();
        assert_eq!(hash_a, hash_b);
    }

    #[test]
    fn sha256_canonical_different_values_different_hashes() {
        let mut map_a = BTreeMap::new();
        map_a.insert("x".to_string(), 1);

        let mut map_b = BTreeMap::new();
        map_b.insert("x".to_string(), 2);

        let hash_a = sha256_canonical(&map_a).unwrap();
        let hash_b = sha256_canonical(&map_b).unwrap();
        assert_ne!(hash_a, hash_b);
    }

    #[test]
    fn sha256_canonical_is_hex_string() {
        let hash = sha256_canonical(&"test").unwrap();
        assert_eq!(hash.len(), 64);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn canonical_json_nested_btreemap() {
        let mut inner = BTreeMap::new();
        inner.insert("z".to_string(), 1);
        inner.insert("a".to_string(), 2);

        let mut outer = BTreeMap::new();
        outer.insert("nested".to_string(), inner);

        let bytes = canonical_json_bytes(&outer).unwrap();
        let json = String::from_utf8(bytes).unwrap();

        let a_pos = json.find("\"a\"").unwrap();
        let z_pos = json.find("\"z\"").unwrap();
        assert!(a_pos < z_pos);
    }

    #[test]
    fn canonical_json_hashmap_sorted() {
        use std::collections::HashMap;

        let mut map_a = HashMap::new();
        map_a.insert("delta".to_string(), 4);
        map_a.insert("bravo".to_string(), 2);
        map_a.insert("alpha".to_string(), 1);
        map_a.insert("charlie".to_string(), 3);

        let mut map_b = HashMap::new();
        map_b.insert("alpha".to_string(), 1);
        map_b.insert("charlie".to_string(), 3);
        map_b.insert("delta".to_string(), 4);
        map_b.insert("bravo".to_string(), 2);

        let hash_a = sha256_canonical(&map_a).unwrap();
        let hash_b = sha256_canonical(&map_b).unwrap();
        assert_eq!(
            hash_a, hash_b,
            "hash must be independent of HashMap insertion order"
        );

        let bytes = canonical_json_bytes(&map_a).unwrap();
        let json = String::from_utf8(bytes).unwrap();
        let a = json.find("\"alpha\"").unwrap();
        let b = json.find("\"bravo\"").unwrap();
        let c = json.find("\"charlie\"").unwrap();
        let d = json.find("\"delta\"").unwrap();
        assert!(a < b);
        assert!(b < c);
        assert!(c < d);
    }

    #[test]
    fn canonical_json_custom_serialize_map() {
        /// A type that serializes as a map with non-deterministic key order
        /// via a custom Serialize impl that emits keys in reverse.
        struct ReverseMap {
            entries: Vec<(String, i32)>,
        }

        impl Serialize for ReverseMap {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(self.entries.len()))?;
                for (k, v) in self.entries.iter().rev() {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }

        let reverse = ReverseMap {
            entries: vec![
                ("x".to_string(), 1),
                ("a".to_string(), 2),
                ("m".to_string(), 3),
            ],
        };

        let bytes = canonical_json_bytes(&reverse).unwrap();
        let json = String::from_utf8(bytes.clone()).unwrap();

        let a_pos = json.find("\"a\"").unwrap();
        let m_pos = json.find("\"m\"").unwrap();
        let x_pos = json.find("\"x\"").unwrap();
        assert!(
            a_pos < m_pos,
            "keys must be sorted regardless of serialize order"
        );
        assert!(m_pos < x_pos);

        // Same value serialized as BTreeMap must produce identical bytes
        let mut btree = BTreeMap::new();
        btree.insert("x".to_string(), 1);
        btree.insert("a".to_string(), 2);
        btree.insert("m".to_string(), 3);
        let bytes_btree = canonical_json_bytes(&btree).unwrap();
        assert_eq!(bytes, bytes_btree);
    }

    #[test]
    fn canonical_json_nested_struct_keys_sorted() {
        #[derive(Serialize)]
        struct Inner {
            z_field: i32,
            a_field: i32,
        }

        #[derive(Serialize)]
        struct Outer {
            z_top: Inner,
            a_top: Inner,
        }

        let outer = Outer {
            a_top: Inner {
                z_field: 1,
                a_field: 2,
            },
            z_top: Inner {
                z_field: 3,
                a_field: 4,
            },
        };

        let bytes = canonical_json_bytes(&outer).unwrap();
        let json = String::from_utf8(bytes).unwrap();

        let a_top_pos = json.find("\"a_top\"").unwrap();
        let z_top_pos = json.find("\"z_top\"").unwrap();
        assert!(a_top_pos < z_top_pos);
    }
}
