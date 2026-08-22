//! Metric values, metrics, and metric sets.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A reference to an artifact referenced by a metric.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArtifactReference {
    pub sha256: String,
    pub media_type: String,
    pub size: u64,
}

/// A single metric value supporting multiple types.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum MetricValue {
    Integer(i64),
    Float(f64),
    Boolean(bool),
    String(String),
    HistogramArtifact(ArtifactReference),
    Artifact(ArtifactReference),
}

/// A metric with optional unit and aggregation metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Metric {
    pub value: MetricValue,
    pub unit: Option<String>,
    pub aggregation: Option<String>,
}

/// Ordered set of named metrics.
pub type MetricSet = BTreeMap<String, Metric>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_value_integer_roundtrip() {
        let v = MetricValue::Integer(42);
        let json = serde_json::to_string(&v).unwrap();
        assert_eq!(json, r#"{"integer":42}"#);
        let parsed: MetricValue = serde_json::from_str(&json).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn metric_value_float_roundtrip() {
        let v = MetricValue::Float(2.5);
        let json = serde_json::to_string(&v).unwrap();
        let parsed: MetricValue = serde_json::from_str(&json).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn metric_value_string_roundtrip() {
        let v = MetricValue::String("hello".to_string());
        let json = serde_json::to_string(&v).unwrap();
        let parsed: MetricValue = serde_json::from_str(&json).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn metric_value_histogram_artifact_roundtrip() {
        let v = MetricValue::HistogramArtifact(ArtifactReference {
            sha256: "abc123".to_string(),
            media_type: "application/octet-stream".to_string(),
            size: 1024,
        });
        let json = serde_json::to_string(&v).unwrap();
        let parsed: MetricValue = serde_json::from_str(&json).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn metric_value_artifact_roundtrip() {
        let v = MetricValue::Artifact(ArtifactReference {
            sha256: "def456".to_string(),
            media_type: "application/json".to_string(),
            size: 512,
        });
        let json = serde_json::to_string(&v).unwrap();
        let parsed: MetricValue = serde_json::from_str(&json).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn metric_roundtrip() {
        let m = Metric {
            value: MetricValue::Integer(100),
            unit: Some("bytes".to_string()),
            aggregation: Some("max".to_string()),
        };
        let json = serde_json::to_string(&m).unwrap();
        let parsed: Metric = serde_json::from_str(&json).unwrap();
        assert_eq!(m, parsed);
    }

    #[test]
    fn metric_set_roundtrip() {
        let mut ms = MetricSet::new();
        ms.insert(
            "latency".to_string(),
            Metric {
                value: MetricValue::Float(1.5),
                unit: Some("ms".to_string()),
                aggregation: None,
            },
        );
        ms.insert(
            "throughput".to_string(),
            Metric {
                value: MetricValue::Integer(1000),
                unit: Some("ops/s".to_string()),
                aggregation: Some("mean".to_string()),
            },
        );
        let json = serde_json::to_string(&ms).unwrap();
        let parsed: MetricSet = serde_json::from_str(&json).unwrap();
        assert_eq!(ms, parsed);
    }
}
