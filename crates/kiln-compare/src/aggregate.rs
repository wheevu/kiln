//! Numeric aggregation statistics for metric values.

use kiln_core::{MetricSet, MetricValue, RunRecord, RunVerdict};

/// Aggregated statistics for a single numeric metric across a parameter group.
///
/// All computed values use f64. Integer metric values are promoted to f64.
/// This tradeoff gives uniform statistics at the cost of 53-bit precision
/// for large integers (sufficient for metric aggregation in v0.1).
#[derive(Debug, Clone, PartialEq)]
pub struct AggregateStats {
    pub total: usize,
    pub successful: usize,
    pub failed: usize,
    pub count: usize,
    pub median: f64,
    /// Arithmetic mean across runs. `None` for run-level percentile metrics,
    /// because averaging percentiles is not a valid pooled percentile.
    pub mean: Option<f64>,
    pub min: f64,
    pub max: f64,
    pub stddev: f64,
    pub mad: f64,
}

impl AggregateStats {
    /// Compute statistics from a pre-collected slice of finite f64 values.
    pub fn from_values(values: &[f64]) -> Option<Self> {
        if values.is_empty() {
            return None;
        }
        let count = values.len();
        let mut sorted = values.to_vec();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let median = median_of_sorted(&sorted);
        let sum: f64 = sorted.iter().sum();
        let mean = sum / count as f64;
        let min = sorted[0];
        let max = sorted[count - 1];
        let stddev = sample_stddev(&sorted, mean);
        let mad = median_absolute_deviation(&sorted, median);
        Some(Self {
            total: count,
            successful: count,
            failed: 0,
            count,
            median,
            mean: Some(mean),
            min,
            max,
            stddev,
            mad,
        })
    }

    /// Build AggregateStats from RunRecords for a given metric name.
    pub fn from_records(records: &[&RunRecord], metric_name: &str) -> Option<Self> {
        if records.is_empty() {
            return None;
        }
        let total = records.len();
        let mut values = Vec::new();
        let mut successful = 0usize;
        let mut percentile_metric = false;
        for record in records {
            if record.verdict != RunVerdict::Complete {
                continue;
            }
            if let Some(numeric) = extract_numeric(&record.metrics, metric_name) {
                values.push(numeric);
                successful += 1;
                percentile_metric |= record
                    .metrics
                    .get(metric_name)
                    .and_then(|metric| metric.aggregation.as_deref())
                    .is_some_and(is_percentile_aggregation);
            }
        }
        if values.is_empty() {
            return None;
        }
        let count = values.len();
        values.sort_by(|a, b| a.total_cmp(b));
        let median = median_of_sorted(&values);
        let sum: f64 = values.iter().sum();
        let mean = sum / count as f64;
        let min = values[0];
        let max = values[count - 1];
        let stddev = sample_stddev(&values, mean);
        let mad = median_absolute_deviation(&values, median);
        Some(Self {
            total,
            successful,
            failed: total - successful,
            count,
            median,
            mean: (!percentile_metric).then_some(mean),
            min,
            max,
            stddev,
            mad,
        })
    }
}

fn is_percentile_aggregation(value: &str) -> bool {
    let normalized = value.trim().to_ascii_lowercase();
    normalized == "percentile"
        || normalized
            .strip_prefix('p')
            .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

fn extract_numeric(metrics: &MetricSet, name: &str) -> Option<f64> {
    let metric = metrics.get(name)?;
    match &metric.value {
        MetricValue::Integer(i) => Some(*i as f64),
        MetricValue::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

fn median_of_sorted(sorted: &[f64]) -> f64 {
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    }
}

fn sample_stddev(sorted: &[f64], mean: f64) -> f64 {
    let n = sorted.len();
    if n <= 1 {
        return 0.0;
    }
    let ss: f64 = sorted.iter().map(|x| (x - mean).powi(2)).sum();
    (ss / (n - 1) as f64).sqrt()
}

fn median_absolute_deviation(sorted: &[f64], med: f64) -> f64 {
    let mut deviations: Vec<f64> = sorted.iter().map(|x| (x - med).abs()).collect();
    deviations.sort_by(|a, b| a.total_cmp(b));
    median_of_sorted(&deviations)
}

/// Aggregate all numeric metrics for a group of records.
pub fn aggregate_group(
    records: &[&RunRecord],
) -> std::collections::BTreeMap<String, AggregateStats> {
    let mut metric_names = std::collections::BTreeSet::new();
    for record in records {
        if record.verdict == RunVerdict::Complete {
            for name in record.metrics.keys() {
                metric_names.insert(name.clone());
            }
        }
    }
    let mut result = std::collections::BTreeMap::new();
    for name in &metric_names {
        if let Some(stats) = AggregateStats::from_records(records, name) {
            result.insert(name.clone(), stats);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_core::{
        EnvironmentSnapshot, ExitStatus, ExperimentId, Metric, MetricValue, ParameterValue, RunId,
        RunPlanId,
    };
    use std::collections::BTreeMap;

    fn ms(entries: &[(&str, MetricValue)]) -> MetricSet {
        let mut m = BTreeMap::new();
        for (name, val) in entries {
            m.insert(
                name.to_string(),
                Metric {
                    value: val.clone(),
                    unit: None,
                    aggregation: None,
                },
            );
        }
        m
    }

    fn empty_env() -> EnvironmentSnapshot {
        EnvironmentSnapshot {
            os: String::new(),
            kernel: None,
            arch: String::new(),
            hostname: String::new(),
            logical_cpus: None,
            total_ram_bytes: None,
            load_average: None,
            tools: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }

    fn make_record(
        params: kiln_core::Parameters,
        metrics: MetricSet,
        verdict: RunVerdict,
    ) -> RunRecord {
        RunRecord {
            run_id: RunId::new(),
            run_plan_id: RunPlanId::new(),
            experiment_id: ExperimentId::new(),
            parameters: params,
            repetition: 0,
            seeds: kiln_core::SeedSet {
                experiment_seed: 0,
                run_seed: 0,
                fault_seed: 0,
                workload_seed: 0,
            },
            started_at: String::new(),
            duration_ns: 0,
            exit_status: ExitStatus::Code(0),
            environment: empty_env(),
            metrics,
            artifacts: BTreeMap::new(),
            verdict,
            stage_errors: Vec::new(),
        }
    }

    #[test]
    fn from_values_odd_count_median() {
        let stats = AggregateStats::from_values(&[3.0, 1.0, 2.0]).unwrap();
        assert_eq!(stats.count, 3);
        assert!((stats.median - 2.0).abs() < 1e-12);
        assert!((stats.mean.unwrap() - 2.0).abs() < 1e-12);
        assert!((stats.min - 1.0).abs() < 1e-12);
        assert!((stats.max - 3.0).abs() < 1e-12);
    }

    #[test]
    fn from_values_even_count_median() {
        let stats = AggregateStats::from_values(&[4.0, 1.0, 3.0, 2.0]).unwrap();
        assert!((stats.median - 2.5).abs() < 1e-12);
    }

    #[test]
    fn from_values_single() {
        let stats = AggregateStats::from_values(&[42.0]).unwrap();
        assert_eq!(stats.count, 1);
        assert!((stats.median - 42.0).abs() < 1e-12);
        assert!((stats.mean.unwrap() - 42.0).abs() < 1e-12);
        assert!((stats.stddev).abs() < 1e-12);
        assert!((stats.mad).abs() < 1e-12);
    }

    #[test]
    fn from_values_two_samples_stddev() {
        let stats = AggregateStats::from_values(&[2.0, 4.0]).unwrap();
        assert!((stats.mean.unwrap() - 3.0).abs() < 1e-12);
        assert!((stats.stddev - 2.0_f64.sqrt()).abs() < 1e-12);
    }

    #[test]
    fn from_values_mad_computed() {
        let stats = AggregateStats::from_values(&[1.0, 2.0, 3.0, 4.0, 5.0]).unwrap();
        assert!((stats.mad - 1.0).abs() < 1e-12);
    }

    #[test]
    fn from_values_empty_returns_none() {
        assert!(AggregateStats::from_values(&[]).is_none());
    }

    #[test]
    fn from_values_negative_numbers() {
        let stats = AggregateStats::from_values(&[-5.0, -3.0, -1.0, 1.0, 3.0]).unwrap();
        assert!((stats.median - (-1.0)).abs() < 1e-12);
        assert!((stats.mean.unwrap() - (-1.0)).abs() < 1e-12);
        assert!((stats.min - (-5.0)).abs() < 1e-12);
        assert!((stats.max - 3.0).abs() < 1e-12);
    }

    #[test]
    fn from_records_excludes_non_complete() {
        let mut params = BTreeMap::new();
        params.insert("x".to_string(), ParameterValue::Integer(1));
        let metrics = ms(&[("lat", MetricValue::Float(10.0))]);
        let r1 = make_record(params.clone(), metrics.clone(), RunVerdict::Complete);
        let r2 = make_record(params, metrics, RunVerdict::Failed);
        let stats = AggregateStats::from_records(&[&r1, &r2], "lat").unwrap();
        assert_eq!(stats.total, 2);
        assert_eq!(stats.successful, 1);
        assert_eq!(stats.failed, 1);
        assert_eq!(stats.count, 1);
        assert!((stats.median - 10.0).abs() < 1e-12);
    }

    #[test]
    fn run_level_percentiles_refuse_arithmetic_mean() {
        let params = BTreeMap::new();
        let metric = Metric {
            value: MetricValue::Float(10.0),
            unit: Some("us".to_string()),
            aggregation: Some("p99".to_string()),
        };
        let first = make_record(
            params.clone(),
            BTreeMap::from([("latency".to_string(), metric.clone())]),
            RunVerdict::Complete,
        );
        let second = make_record(
            params,
            BTreeMap::from([(
                "latency".to_string(),
                Metric {
                    value: MetricValue::Float(20.0),
                    ..metric
                },
            )]),
            RunVerdict::Complete,
        );

        let stats = AggregateStats::from_records(&[&first, &second], "latency").unwrap();
        assert_eq!(stats.median, 15.0);
        assert_eq!(stats.mean, None);
    }

    #[test]
    fn from_records_skips_non_numeric_metrics() {
        let mut params = BTreeMap::new();
        params.insert("x".to_string(), ParameterValue::Integer(1));
        let r = make_record(
            params.clone(),
            ms(&[("num", MetricValue::Integer(5))]),
            RunVerdict::Complete,
        );
        let stats = AggregateStats::from_records(&[&r], "num").unwrap();
        assert!((stats.median - 5.0).abs() < 1e-12);

        let r2 = make_record(
            params,
            ms(&[("text", MetricValue::String("hello".into()))]),
            RunVerdict::Complete,
        );
        assert!(AggregateStats::from_records(&[&r2], "text").is_none());
    }

    #[test]
    fn from_records_rejects_non_finite() {
        let mut params = BTreeMap::new();
        params.insert("x".to_string(), ParameterValue::Integer(1));
        let r = make_record(
            params,
            ms(&[("bad", MetricValue::Float(f64::NAN))]),
            RunVerdict::Complete,
        );
        assert!(AggregateStats::from_records(&[&r], "bad").is_none());
    }

    #[test]
    fn from_values_ten_samples() {
        let stats =
            AggregateStats::from_values(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0])
                .unwrap();
        assert_eq!(stats.count, 10);
        assert!((stats.median - 5.5).abs() < 1e-12);
        assert!((stats.mean.unwrap() - 5.5).abs() < 1e-12);
        assert!((stats.min - 1.0).abs() < 1e-12);
        assert!((stats.max - 10.0).abs() < 1e-12);
    }
}
