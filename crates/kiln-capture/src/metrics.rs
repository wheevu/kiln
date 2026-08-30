use std::path::Path;

use kiln_core::{Metric, MetricSet, MetricValue};

use crate::error::CaptureError;

/// Parse a single JSON metric value into core `MetricValue`.
fn parse_metric_value(
    name: &str,
    raw: &serde_json::Value,
) -> Result<(MetricValue, Option<String>, Option<String>), CaptureError> {
    match raw {
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Ok((MetricValue::Integer(i), None, None));
            }
            if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    return Err(CaptureError::MetricInvalidValue {
                        name: name.to_string(),
                        detail: "non-finite float".to_string(),
                    });
                }
                return Ok((MetricValue::Float(f), None, None));
            }
            Err(CaptureError::MetricInvalidValue {
                name: name.to_string(),
                detail: "numeric value not representable as i64 or f64".to_string(),
            })
        }
        serde_json::Value::Bool(b) => Ok((MetricValue::Boolean(*b), None, None)),
        serde_json::Value::String(s) => Ok((MetricValue::String(s.clone()), None, None)),
        serde_json::Value::Object(map) => {
            for key in map.keys() {
                if !matches!(key.as_str(), "value" | "unit" | "aggregation") {
                    return Err(CaptureError::MetricInvalidValue {
                        name: name.to_string(),
                        detail: format!("unknown object key '{key}'"),
                    });
                }
            }
            let value_raw = map
                .get("value")
                .ok_or_else(|| CaptureError::MetricMissingKey {
                    name: name.to_string(),
                    key: "value".to_string(),
                })?;
            let unit = optional_string(map, name, "unit")?;
            let aggregation = optional_string(map, name, "aggregation")?;
            if let Some(value) = aggregation.as_deref()
                && !valid_aggregation(value)
            {
                return Err(CaptureError::MetricInvalidValue {
                    name: name.to_string(),
                    detail: format!("unsupported aggregation '{value}'"),
                });
            }

            match value_raw {
                serde_json::Value::Number(n) => {
                    if let Some(i) = n.as_i64() {
                        return Ok((MetricValue::Integer(i), unit, aggregation));
                    }
                    if let Some(f) = n.as_f64() {
                        if !f.is_finite() {
                            return Err(CaptureError::MetricInvalidValue {
                                name: name.to_string(),
                                detail: "non-finite float in object".to_string(),
                            });
                        }
                        return Ok((MetricValue::Float(f), unit, aggregation));
                    }
                    Err(CaptureError::MetricInvalidValue {
                        name: name.to_string(),
                        detail: "numeric value not representable as i64 or f64".to_string(),
                    })
                }
                serde_json::Value::Bool(b) => Ok((MetricValue::Boolean(*b), unit, aggregation)),
                serde_json::Value::String(s) => {
                    Ok((MetricValue::String(s.clone()), unit, aggregation))
                }
                _ => Err(CaptureError::MetricInvalidValue {
                    name: name.to_string(),
                    detail: "object value must be int, float, bool, or string".to_string(),
                }),
            }
        }
        serde_json::Value::Null | serde_json::Value::Array(_) => {
            Err(CaptureError::MetricInvalidValue {
                name: name.to_string(),
                detail: "null or array not allowed".to_string(),
            })
        }
    }
}

fn optional_string(
    map: &serde_json::Map<String, serde_json::Value>,
    metric: &str,
    key: &str,
) -> Result<Option<String>, CaptureError> {
    match map.get(key) {
        None => Ok(None),
        Some(serde_json::Value::String(value)) if !value.trim().is_empty() => {
            Ok(Some(value.clone()))
        }
        Some(_) => Err(CaptureError::MetricInvalidValue {
            name: metric.to_string(),
            detail: format!("'{key}' must be a non-empty string"),
        }),
    }
}

fn valid_aggregation(value: &str) -> bool {
    matches!(
        value,
        "mean" | "median" | "sum" | "min" | "max" | "count" | "percentile"
    ) || value
        .strip_prefix('p')
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

/// Extract metrics from stdout JSON output.
///
/// Scans lines from the end, parses the last complete line that is a JSON
/// object containing a `kiln_metrics` key. Returns the core metric set.
pub fn extract_stdout_json(path: &Path) -> Result<MetricSet, CaptureError> {
    let content = std::fs::read_to_string(path).map_err(|e| CaptureError::ArtifactIo {
        path: path.to_path_buf(),
        source: e,
    })?;

    for line in content.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: serde_json::Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let obj = match parsed.as_object() {
            Some(o) => o,
            None => continue,
        };

        let metrics_obj = match obj.get("kiln_metrics") {
            Some(serde_json::Value::Object(m)) => m,
            _ => continue,
        };

        let mut result = MetricSet::new();
        for (name, raw_val) in metrics_obj {
            let (value, unit, aggregation) = parse_metric_value(name, raw_val)?;
            if result.contains_key(name) {
                return Err(CaptureError::MetricDuplicateName(name.clone()));
            }
            result.insert(
                name.clone(),
                Metric {
                    value,
                    unit,
                    aggregation,
                },
            );
        }
        return Ok(result);
    }

    Err(CaptureError::MetricMissing(path.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn write_json(path: &Path, content: &str) {
        std::fs::write(path, content).unwrap();
    }

    #[test]
    fn extracts_integer_metric() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(&f, r#"{"kiln_metrics": {"iterations": 42}}"#);

        let metrics = extract_stdout_json(&f).unwrap();
        assert_eq!(metrics["iterations"].value, MetricValue::Integer(42));
        assert!(metrics["iterations"].unit.is_none());
    }

    #[test]
    fn extracts_float_metric() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(&f, r#"{"kiln_metrics": {"throughput": 2.5}}"#);

        let metrics = extract_stdout_json(&f).unwrap();
        assert_eq!(metrics["throughput"].value, MetricValue::Float(2.5));
    }

    #[test]
    fn extracts_bool_metric() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(&f, r#"{"kiln_metrics": {"passed": true}}"#);

        let metrics = extract_stdout_json(&f).unwrap();
        assert_eq!(metrics["passed"].value, MetricValue::Boolean(true));
    }

    #[test]
    fn extracts_string_metric() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(&f, r#"{"kiln_metrics": {"compiler": "clang-18"}}"#);

        let metrics = extract_stdout_json(&f).unwrap();
        assert_eq!(
            metrics["compiler"].value,
            MetricValue::String("clang-18".to_string())
        );
    }

    #[test]
    fn extracts_object_metric_with_unit_and_aggregation() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(
            &f,
            r#"{"kiln_metrics": {"latency": {"value": 1.5, "unit": "ms", "aggregation": "p99"}}}"#,
        );

        let metrics = extract_stdout_json(&f).unwrap();
        assert_eq!(metrics["latency"].value, MetricValue::Float(1.5));
        assert_eq!(metrics["latency"].unit.as_deref(), Some("ms"));
        assert_eq!(metrics["latency"].aggregation.as_deref(), Some("p99"));
    }

    #[test]
    fn picks_last_json_line_with_kiln_metrics() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(
            &f,
            "noise\n{\"other\": true}\n{\"kiln_metrics\": {\"x\": 1}}\n",
        );

        let metrics = extract_stdout_json(&f).unwrap();
        assert_eq!(metrics["x"].value, MetricValue::Integer(1));
    }

    #[test]
    fn rejects_missing_kiln_metrics() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(&f, r#"{"foo": "bar"}"#);

        let err = extract_stdout_json(&f).unwrap_err();
        assert!(matches!(err, CaptureError::MetricMissing(_)));
    }

    #[test]
    fn rejects_null_value() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(&f, r#"{"kiln_metrics": {"bad": null}}"#);

        let err = extract_stdout_json(&f).unwrap_err();
        assert!(matches!(err, CaptureError::MetricInvalidValue { .. }));
    }

    #[test]
    fn rejects_array_value() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(&f, r#"{"kiln_metrics": {"bad": [1, 2]}}"#);

        let err = extract_stdout_json(&f).unwrap_err();
        assert!(matches!(err, CaptureError::MetricInvalidValue { .. }));
    }

    #[test]
    fn rejects_non_finite_float() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(&f, r#"{"kiln_metrics": {"bad": Infinity}}"#);

        let err = extract_stdout_json(&f);
        assert!(err.is_err());
    }

    #[test]
    fn rejects_object_metric_without_value_key() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(&f, r#"{"kiln_metrics": {"bad": {"unit": "ms"}}}"#);

        let err = extract_stdout_json(&f).unwrap_err();
        assert!(matches!(
            err,
            CaptureError::MetricMissingKey { .. } | CaptureError::MetricInvalidValue { .. }
        ));
    }

    #[test]
    fn rejects_unknown_metric_object_keys_and_aggregation() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("stdout.json");
        write_json(
            &f,
            r#"{"kiln_metrics":{"latency":{"value":1,"unit":"ms","extra":true}}}"#,
        );
        assert!(matches!(
            extract_stdout_json(&f),
            Err(CaptureError::MetricInvalidValue { .. })
        ));

        write_json(
            &f,
            r#"{"kiln_metrics":{"latency":{"value":1,"aggregation":"average-p99"}}}"#,
        );
        assert!(matches!(
            extract_stdout_json(&f),
            Err(CaptureError::MetricInvalidValue { .. })
        ));
    }
}
