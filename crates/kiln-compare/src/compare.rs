//! Campaign alignment by exact GroupKey and metric name.

use std::collections::BTreeSet;

use crate::aggregate::{AggregateStats, aggregate_group};
use crate::group::{GroupKey, group_records};
use kiln_core::RunRecord;

/// Absolute and percentage delta between current and previous statistics.
#[derive(Debug, Clone, PartialEq)]
pub struct Delta {
    pub absolute: f64,
    /// None when previous median is zero.
    pub percent: Option<f64>,
}

impl Delta {
    pub fn from_medians(current: f64, previous: f64) -> Self {
        let absolute = current - previous;
        let percent = if previous == 0.0 {
            None
        } else {
            Some(absolute / previous.abs())
        };
        Self { absolute, percent }
    }
}

/// A single comparison row for one metric in one parameter group.
#[derive(Debug, Clone, PartialEq)]
pub struct ComparisonRow {
    pub group: GroupKey,
    pub metric: String,
    pub current: AggregateStats,
    pub previous: Option<AggregateStats>,
    pub delta: Option<Delta>,
}

/// Report from aligning two campaigns.
#[derive(Debug, Clone)]
pub struct AlignmentReport {
    pub matched: Vec<ComparisonRow>,
    pub current_only: Vec<GroupKey>,
    pub previous_only: Vec<GroupKey>,
    pub missing_metrics: Vec<(GroupKey, String, bool, bool)>,
}

/// Align two campaigns by exact GroupKey and metric name.
pub fn align_campaigns(current: &[RunRecord], previous: Option<&[RunRecord]>) -> AlignmentReport {
    let current_groups = group_records(current);
    let previous_groups = previous.map(group_records).unwrap_or_default();

    let mut matched = Vec::new();
    let mut current_only = Vec::new();
    let mut previous_only = Vec::new();
    let mut missing_metrics = Vec::new();

    for (key, cur_records) in &current_groups {
        let cur_agg = aggregate_group(cur_records);
        match previous_groups.get(key) {
            Some(prev_records) => {
                let prev_agg = aggregate_group(prev_records);
                let all_metrics: BTreeSet<&str> = cur_agg
                    .keys()
                    .chain(prev_agg.keys())
                    .map(String::as_str)
                    .collect();
                for metric_name in all_metrics {
                    let in_cur = cur_agg.contains_key(metric_name);
                    let in_prev = prev_agg.contains_key(metric_name);
                    match (cur_agg.get(metric_name), prev_agg.get(metric_name)) {
                        (Some(cur_stats), Some(prev_stats)) => {
                            let delta =
                                Some(Delta::from_medians(cur_stats.median, prev_stats.median));
                            matched.push(ComparisonRow {
                                group: key.clone(),
                                metric: metric_name.to_string(),
                                current: cur_stats.clone(),
                                previous: Some(prev_stats.clone()),
                                delta,
                            });
                        }
                        _ => {
                            missing_metrics.push((
                                key.clone(),
                                metric_name.to_string(),
                                in_cur,
                                in_prev,
                            ));
                        }
                    }
                }
            }
            None => {
                current_only.push(key.clone());
            }
        }
    }

    for key in previous_groups.keys() {
        if !current_groups.contains_key(key) {
            previous_only.push(key.clone());
        }
    }

    matched.sort_by(|a, b| a.group.cmp(&b.group).then(a.metric.cmp(&b.metric)));
    current_only.sort();
    previous_only.sort();
    missing_metrics.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));

    AlignmentReport {
        matched,
        current_only,
        previous_only,
        missing_metrics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_core::{
        EnvironmentSnapshot, ExitStatus, ExperimentId, Metric, MetricValue, ParameterValue, RunId,
        RunPlanId, RunVerdict,
    };
    use std::collections::BTreeMap;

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
        metrics: kiln_core::MetricSet,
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

    fn params(pairs: &[(&str, ParameterValue)]) -> kiln_core::Parameters {
        let mut m = BTreeMap::new();
        for (k, v) in pairs {
            m.insert(k.to_string(), v.clone());
        }
        m
    }

    fn ms(entries: &[(&str, MetricValue)]) -> kiln_core::MetricSet {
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

    #[test]
    fn matched_groups_with_delta() {
        let p = params(&[("threads", ParameterValue::Integer(4))]);
        let cur = vec![
            make_record(
                p.clone(),
                ms(&[("lat", MetricValue::Float(10.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p.clone(),
                ms(&[("lat", MetricValue::Float(12.0))]),
                RunVerdict::Complete,
            ),
        ];
        let prev = vec![
            make_record(
                p.clone(),
                ms(&[("lat", MetricValue::Float(20.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p.clone(),
                ms(&[("lat", MetricValue::Float(24.0))]),
                RunVerdict::Complete,
            ),
        ];
        let report = align_campaigns(&cur, Some(&prev));
        assert_eq!(report.matched.len(), 1);
        assert!(report.current_only.is_empty());
        assert!(report.previous_only.is_empty());
        assert!(report.missing_metrics.is_empty());
        let row = &report.matched[0];
        assert_eq!(row.metric, "lat");
        assert!((row.current.median - 11.0).abs() < 1e-12);
        assert!((row.previous.as_ref().unwrap().median - 22.0).abs() < 1e-12);
        let delta = row.delta.as_ref().unwrap();
        assert!((delta.absolute - (-11.0)).abs() < 1e-12);
        assert!((delta.percent.unwrap() - (-0.5)).abs() < 1e-12);
    }

    #[test]
    fn current_only_groups() {
        let p = params(&[("threads", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let report = align_campaigns(&cur, None);
        assert!(report.matched.is_empty());
        assert_eq!(report.current_only.len(), 1);
        assert!(report.previous_only.is_empty());
    }

    #[test]
    fn previous_only_groups() {
        let p = params(&[("threads", ParameterValue::Integer(4))]);
        let prev = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let report = align_campaigns(&[], Some(&prev));
        assert!(report.matched.is_empty());
        assert!(report.current_only.is_empty());
        assert_eq!(report.previous_only.len(), 1);
    }

    #[test]
    fn missing_metrics_in_matched_group() {
        let p = params(&[("threads", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p.clone(),
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let prev = vec![make_record(
            p.clone(),
            ms(&[("throughput", MetricValue::Float(100.0))]),
            RunVerdict::Complete,
        )];
        let report = align_campaigns(&cur, Some(&prev));
        assert!(report.matched.is_empty());
        assert_eq!(report.missing_metrics.len(), 2);
        assert!(
            report
                .missing_metrics
                .iter()
                .any(|m| m.1 == "lat" && m.2 && !m.3)
        );
        assert!(
            report
                .missing_metrics
                .iter()
                .any(|m| m.1 == "throughput" && !m.2 && m.3)
        );
    }

    #[test]
    fn excluded_failures_counted() {
        let p = params(&[("threads", ParameterValue::Integer(4))]);
        let cur = vec![
            make_record(
                p.clone(),
                ms(&[("lat", MetricValue::Float(10.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p.clone(),
                ms(&[("lat", MetricValue::Float(12.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p.clone(),
                ms(&[("lat", MetricValue::Float(0.0))]),
                RunVerdict::Failed,
            ),
        ];
        let prev = vec![make_record(
            p.clone(),
            ms(&[("lat", MetricValue::Float(20.0))]),
            RunVerdict::Complete,
        )];
        let report = align_campaigns(&cur, Some(&prev));
        assert_eq!(report.matched.len(), 1);
        let row = &report.matched[0];
        assert_eq!(row.current.total, 3);
        assert_eq!(row.current.successful, 2);
        assert_eq!(row.current.failed, 1);
        assert_eq!(row.current.count, 2);
    }

    #[test]
    fn deterministic_output_sorted() {
        let p1 = params(&[("z", ParameterValue::Integer(1))]);
        let p2 = params(&[("a", ParameterValue::Integer(1))]);
        let cur = vec![
            make_record(
                p1.clone(),
                ms(&[("m2", MetricValue::Float(1.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p1.clone(),
                ms(&[("m1", MetricValue::Float(1.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p2.clone(),
                ms(&[("m2", MetricValue::Float(1.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p2.clone(),
                ms(&[("m1", MetricValue::Float(1.0))]),
                RunVerdict::Complete,
            ),
        ];
        let prev = vec![
            make_record(
                p1.clone(),
                ms(&[
                    ("m1", MetricValue::Float(2.0)),
                    ("m2", MetricValue::Float(2.0)),
                ]),
                RunVerdict::Complete,
            ),
            make_record(
                p2.clone(),
                ms(&[
                    ("m1", MetricValue::Float(2.0)),
                    ("m2", MetricValue::Float(2.0)),
                ]),
                RunVerdict::Complete,
            ),
        ];
        let report = align_campaigns(&cur, Some(&prev));
        // Sorted by group then metric: a=,m1 | a=,m2 | z=,m1 | z=,m2
        assert!(report.matched[0].group.canonical_string().contains("a="));
        assert_eq!(report.matched[0].metric, "m1");
        assert!(report.matched[1].group.canonical_string().contains("a="));
        assert_eq!(report.matched[1].metric, "m2");
        assert!(report.matched[2].group.canonical_string().contains("z="));
        assert_eq!(report.matched[2].metric, "m1");
        assert!(report.matched[3].group.canonical_string().contains("z="));
        assert_eq!(report.matched[3].metric, "m2");
    }

    #[test]
    fn zero_previous_baseline_gives_none_percent() {
        let p = params(&[("threads", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p.clone(),
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let prev = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(0.0))]),
            RunVerdict::Complete,
        )];
        let report = align_campaigns(&cur, Some(&prev));
        assert_eq!(report.matched.len(), 1);
        let delta = report.matched[0].delta.as_ref().unwrap();
        assert!((delta.absolute - 10.0).abs() < 1e-12);
        assert!(delta.percent.is_none());
    }
}
