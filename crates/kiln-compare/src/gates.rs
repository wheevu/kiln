//! Gate model: comparison operators, gate specs, and evaluation.

use crate::aggregate::aggregate_group;
use crate::compare::Delta;
use crate::group::{GroupKey, group_records};
use kiln_core::RunRecord;

/// Comparison operator for gate assertions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonOp {
    Ge,
    Gt,
    Le,
    Lt,
    Eq,
    Ne,
}

impl std::str::FromStr for ComparisonOp {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            ">=" => Ok(Self::Ge),
            ">" => Ok(Self::Gt),
            "<=" => Ok(Self::Le),
            "<" => Ok(Self::Lt),
            "==" => Ok(Self::Eq),
            "!=" => Ok(Self::Ne),
            _ => Err(format!("unknown comparison operator: {s}")),
        }
    }
}

impl ComparisonOp {
    pub fn compare(self, lhs: f64, rhs: f64) -> bool {
        match self {
            Self::Ge => lhs >= rhs,
            Self::Gt => lhs > rhs,
            Self::Le => lhs <= rhs,
            Self::Lt => lhs < rhs,
            Self::Eq => (lhs - rhs).abs() < f64::EPSILON,
            Self::Ne => (lhs - rhs).abs() >= f64::EPSILON,
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Ge => ">=",
            Self::Gt => ">",
            Self::Le => "<=",
            Self::Lt => "<",
            Self::Eq => "==",
            Self::Ne => "!=",
        }
    }
}

impl std::fmt::Display for ComparisonOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.symbol())
    }
}

/// A gate specification: a condition on a metric value.
#[derive(Debug, Clone)]
pub struct GateSpec {
    pub metric: String,
    pub op: ComparisonOp,
    pub value: f64,
    pub relative_to_baseline: bool,
}

/// Result of evaluating a single gate on a single parameter group.
#[derive(Debug, Clone)]
pub struct GateResult {
    pub group: GroupKey,
    pub metric: String,
    pub observed: f64,
    pub op: ComparisonOp,
    pub expected: f64,
    pub pass: bool,
    pub reason: String,
}

/// Evaluate gates against a current campaign with optional baseline.
///
/// Relative gates cover the union of current and baseline groups: a group
/// present only in the baseline has no current measurement, so its relative
/// gates fail closed instead of being silently skipped.
pub fn evaluate_gates(
    current: &[RunRecord],
    baseline: Option<&[RunRecord]>,
    gates: &[GateSpec],
) -> Vec<GateResult> {
    let current_groups = group_records(current);
    let baseline_groups = baseline.map(group_records).unwrap_or_default();

    let mut results = Vec::new();

    for (group_key, cur_records) in &current_groups {
        let cur_agg = aggregate_group(cur_records);

        for gate in gates {
            match cur_agg.get(&gate.metric) {
                Some(cur_stats) => {
                    if gate.relative_to_baseline {
                        evaluate_relative_gate(
                            group_key,
                            &gate.metric,
                            gate.op,
                            gate.value,
                            cur_stats,
                            &baseline_groups,
                            &mut results,
                        );
                    } else {
                        evaluate_absolute_gate(
                            group_key,
                            &gate.metric,
                            gate.op,
                            gate.value,
                            cur_stats,
                            &mut results,
                        );
                    }
                }
                None => {
                    results.push(GateResult {
                        group: group_key.clone(),
                        metric: gate.metric.clone(),
                        observed: f64::NAN,
                        op: gate.op,
                        expected: gate.value,
                        pass: false,
                        reason: format!("metric '{}' not found in current group", gate.metric),
                    });
                }
            }
        }
    }

    // Baseline-only groups: emit a failed result for every relative gate so
    // a dropped configuration point can never pass silently.
    for group_key in baseline_groups.keys() {
        if current_groups.contains_key(group_key) {
            continue;
        }
        for gate in gates.iter().filter(|g| g.relative_to_baseline) {
            results.push(GateResult {
                group: group_key.clone(),
                metric: gate.metric.clone(),
                observed: f64::NAN,
                op: gate.op,
                expected: gate.value,
                pass: false,
                reason: "current missing matching group".to_string(),
            });
        }
    }

    results.sort_by(|a, b| a.group.cmp(&b.group).then(a.metric.cmp(&b.metric)));
    results
}

fn evaluate_absolute_gate(
    group: &GroupKey,
    metric: &str,
    op: ComparisonOp,
    threshold: f64,
    stats: &crate::aggregate::AggregateStats,
    results: &mut Vec<GateResult>,
) {
    let observed = stats.median;
    let pass = op.compare(observed, threshold);
    results.push(GateResult {
        group: group.clone(),
        metric: metric.to_string(),
        observed,
        op,
        expected: threshold,
        pass,
        reason: if pass {
            format!("{observed} {op} {threshold}")
        } else {
            format!("{observed} failed {op} {threshold}")
        },
    });
}

fn evaluate_relative_gate(
    group: &GroupKey,
    metric: &str,
    op: ComparisonOp,
    threshold: f64,
    cur_stats: &crate::aggregate::AggregateStats,
    baseline_groups: &std::collections::BTreeMap<GroupKey, Vec<&RunRecord>>,
    results: &mut Vec<GateResult>,
) {
    match baseline_groups.get(group) {
        Some(prev_records) => {
            let prev_agg = aggregate_group(prev_records);
            match prev_agg.get(metric) {
                Some(prev_stats) => {
                    if prev_stats.median == 0.0 {
                        results.push(GateResult {
                            group: group.clone(),
                            metric: metric.to_string(),
                            observed: f64::NAN,
                            op,
                            expected: threshold,
                            pass: false,
                            reason: "baseline median is zero, percent delta undefined".to_string(),
                        });
                    } else {
                        let delta = Delta::from_medians(cur_stats.median, prev_stats.median);
                        let observed = delta.percent.unwrap_or(f64::NAN);
                        let pass = op.compare(observed, threshold);
                        results.push(GateResult {
                            group: group.clone(),
                            metric: metric.to_string(),
                            observed,
                            op,
                            expected: threshold,
                            pass,
                            reason: if pass {
                                format!("{observed} {op} {threshold}")
                            } else {
                                format!("{observed} failed {op} {threshold}")
                            },
                        });
                    }
                }
                None => {
                    results.push(GateResult {
                        group: group.clone(),
                        metric: metric.to_string(),
                        observed: f64::NAN,
                        op,
                        expected: threshold,
                        pass: false,
                        reason: format!("baseline missing metric '{}' for group", metric),
                    });
                }
            }
        }
        None => {
            results.push(GateResult {
                group: group.clone(),
                metric: metric.to_string(),
                observed: f64::NAN,
                op,
                expected: threshold,
                pass: false,
                reason: "baseline missing matching group".to_string(),
            });
        }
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
            environment: EnvironmentSnapshot {
                os: String::new(),
                kernel: None,
                arch: String::new(),
                hostname: String::new(),
                logical_cpus: None,
                total_ram_bytes: None,
                load_average: None,
                tools: BTreeMap::new(),
                extra: BTreeMap::new(),
            },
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
    fn comparison_op_parse() {
        assert_eq!(">=".parse::<ComparisonOp>(), Ok(ComparisonOp::Ge));
        assert_eq!(">".parse::<ComparisonOp>(), Ok(ComparisonOp::Gt));
        assert_eq!("<=".parse::<ComparisonOp>(), Ok(ComparisonOp::Le));
        assert_eq!("<".parse::<ComparisonOp>(), Ok(ComparisonOp::Lt));
        assert_eq!("==".parse::<ComparisonOp>(), Ok(ComparisonOp::Eq));
        assert_eq!("!=".parse::<ComparisonOp>(), Ok(ComparisonOp::Ne));
        assert!("bad".parse::<ComparisonOp>().is_err());
        assert!("".parse::<ComparisonOp>().is_err());
    }

    #[test]
    fn comparison_op_apply() {
        assert!(ComparisonOp::Ge.compare(5.0, 5.0));
        assert!(ComparisonOp::Ge.compare(6.0, 5.0));
        assert!(!ComparisonOp::Ge.compare(4.0, 5.0));
        assert!(!ComparisonOp::Gt.compare(5.0, 5.0));
        assert!(ComparisonOp::Gt.compare(6.0, 5.0));
        assert!(ComparisonOp::Le.compare(5.0, 5.0));
        assert!(ComparisonOp::Le.compare(4.0, 5.0));
        assert!(!ComparisonOp::Le.compare(6.0, 5.0));
        assert!(!ComparisonOp::Lt.compare(5.0, 5.0));
        assert!(ComparisonOp::Lt.compare(4.0, 5.0));
        assert!(ComparisonOp::Eq.compare(5.0, 5.0));
        assert!(!ComparisonOp::Eq.compare(5.0, 6.0));
        assert!(!ComparisonOp::Ne.compare(5.0, 5.0));
        assert!(ComparisonOp::Ne.compare(5.0, 6.0));
    }

    #[test]
    fn absolute_gate_passes() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Le,
            value: 20.0,
            relative_to_baseline: false,
        }];
        let results = evaluate_gates(&cur, None, &gates);
        assert_eq!(results.len(), 1);
        assert!(results[0].pass);
    }

    #[test]
    fn absolute_gate_fails() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Le,
            value: 5.0,
            relative_to_baseline: false,
        }];
        let results = evaluate_gates(&cur, None, &gates);
        assert_eq!(results.len(), 1);
        assert!(!results[0].pass);
    }

    #[test]
    fn relative_gate_passes() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p.clone(),
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let prev = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(20.0))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Ge,
            value: -1.0,
            relative_to_baseline: true,
        }];
        let results = evaluate_gates(&cur, Some(&prev), &gates);
        assert_eq!(results.len(), 1);
        assert!(results[0].pass);
        assert!((results[0].observed - (-0.5)).abs() < 1e-12);
    }

    #[test]
    fn relative_gate_fails() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p.clone(),
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let prev = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(5.0))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Lt,
            value: 0.5,
            relative_to_baseline: true,
        }];
        let results = evaluate_gates(&cur, Some(&prev), &gates);
        assert_eq!(results.len(), 1);
        assert!(!results[0].pass);
    }

    #[test]
    fn relative_gate_zero_baseline_fails() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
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
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Ge,
            value: -0.5,
            relative_to_baseline: true,
        }];
        let results = evaluate_gates(&cur, Some(&prev), &gates);
        assert_eq!(results.len(), 1);
        assert!(!results[0].pass);
        assert!(results[0].reason.contains("zero"));
    }

    #[test]
    fn relative_gate_missing_baseline_group_fails() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Ge,
            value: -0.5,
            relative_to_baseline: true,
        }];
        let results = evaluate_gates(&cur, Some(&[]), &gates);
        assert_eq!(results.len(), 1);
        assert!(!results[0].pass);
        assert!(
            results[0]
                .reason
                .contains("baseline missing matching group")
        );
    }

    #[test]
    fn relative_gate_missing_baseline_metric_fails() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p.clone(),
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let prev = vec![make_record(
            p,
            ms(&[("throughput", MetricValue::Float(100.0))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Ge,
            value: -0.5,
            relative_to_baseline: true,
        }];
        let results = evaluate_gates(&cur, Some(&prev), &gates);
        assert_eq!(results.len(), 1);
        assert!(!results[0].pass);
        assert!(results[0].reason.contains("baseline missing metric"));
    }

    #[test]
    fn empty_current_nonempty_baseline_relative_gate_fails() {
        // Regression: baseline-only groups must produce failed gate results
        // instead of disappearing from the report.
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let prev = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(20.0))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Ge,
            value: -0.5,
            relative_to_baseline: true,
        }];
        let results = evaluate_gates(&[], Some(&prev), &gates);
        assert_eq!(results.len(), 1, "baseline-only group must be reported");
        assert!(!results[0].pass);
        assert_eq!(results[0].group.canonical_string(), "t=4");
        assert_eq!(results[0].metric, "lat");
        assert!(results[0].reason.contains("current missing matching group"));
    }

    #[test]
    fn baseline_only_groups_emit_results_for_each_relative_gate() {
        let p1 = params(&[("t", ParameterValue::Integer(4))]);
        let p2 = params(&[("t", ParameterValue::Integer(8))]);
        // Current keeps only t=4; t=8 exists solely in the baseline.
        let cur = vec![make_record(
            p1.clone(),
            ms(&[
                ("lat", MetricValue::Float(10.0)),
                ("thr", MetricValue::Float(100.0)),
            ]),
            RunVerdict::Complete,
        )];
        let prev = vec![
            make_record(
                p1.clone(),
                ms(&[("lat", MetricValue::Float(20.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p2,
                ms(&[("lat", MetricValue::Float(30.0))]),
                RunVerdict::Complete,
            ),
        ];
        let gates = vec![
            GateSpec {
                metric: "lat".into(),
                op: ComparisonOp::Ge,
                value: -0.4,
                relative_to_baseline: true,
            },
            GateSpec {
                metric: "lat".into(),
                op: ComparisonOp::Le,
                value: 100.0,
                relative_to_baseline: false,
            },
        ];
        let results = evaluate_gates(&cur, Some(&prev), &gates);

        // t=4: one relative + one absolute. t=8 (baseline-only): exactly the
        // relative gate fails; absolute gates do not fire without current data.
        assert_eq!(results.len(), 3);
        let baseline_only: Vec<&GateResult> = results
            .iter()
            .filter(|r| r.group.canonical_string() == "t=8")
            .collect();
        assert_eq!(baseline_only.len(), 1);
        assert!(!baseline_only[0].pass);
        assert!(
            baseline_only[0]
                .reason
                .contains("current missing matching group")
        );
        // The surviving current group still evaluates normally: its relative
        // delta is -50%, below the -40% floor, while the absolute holds.
        let kept_relative = results
            .iter()
            .find(|r| r.group.canonical_string() == "t=4" && r.metric == "lat")
            .unwrap();
        assert!(!kept_relative.pass);
        assert!((kept_relative.observed - (-0.5)).abs() < 1e-12);
    }

    #[test]
    fn empty_current_nonempty_baseline_mixed_gate_kinds() {
        // Absolute gates are assertions about current measurements; they
        // stay silent for baseline-only groups.
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let prev = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(20.0))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Le,
            value: 100.0,
            relative_to_baseline: false,
        }];
        let results = evaluate_gates(&[], Some(&prev), &gates);
        assert!(
            results.is_empty(),
            "absolute gates must not fire on baseline-only groups"
        );
    }

    #[test]
    fn missing_metric_in_current_fails() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p,
            ms(&[("throughput", MetricValue::Float(100.0))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Le,
            value: 20.0,
            relative_to_baseline: false,
        }];
        let results = evaluate_gates(&cur, None, &gates);
        assert_eq!(results.len(), 1);
        assert!(!results[0].pass);
        assert!(results[0].reason.contains("not found"));
    }

    #[test]
    fn evaluate_gates_multiple_groups() {
        let p1 = params(&[("t", ParameterValue::Integer(2))]);
        let p2 = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![
            make_record(
                p1,
                ms(&[("lat", MetricValue::Float(5.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p2,
                ms(&[("lat", MetricValue::Float(15.0))]),
                RunVerdict::Complete,
            ),
        ];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Le,
            value: 10.0,
            relative_to_baseline: false,
        }];
        let results = evaluate_gates(&cur, None, &gates);
        assert_eq!(results.len(), 2);
        assert!(results.iter().any(|r| r.pass));
        assert!(results.iter().any(|r| !r.pass));
    }

    #[test]
    fn results_sorted_by_group_then_metric() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p,
            ms(&[("lat", MetricValue::Float(10.0))]),
            RunVerdict::Complete,
        )];
        let gates = vec![
            GateSpec {
                metric: "z_metric".into(),
                op: ComparisonOp::Le,
                value: 20.0,
                relative_to_baseline: false,
            },
            GateSpec {
                metric: "a_metric".into(),
                op: ComparisonOp::Le,
                value: 20.0,
                relative_to_baseline: false,
            },
        ];
        let results = evaluate_gates(&cur, None, &gates);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].metric, "a_metric");
        assert_eq!(results[1].metric, "z_metric");
    }

    #[test]
    fn integer_metric_through_gate() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p,
            ms(&[("count", MetricValue::Integer(100))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "count".into(),
            op: ComparisonOp::Ge,
            value: 50.0,
            relative_to_baseline: false,
        }];
        let results = evaluate_gates(&cur, None, &gates);
        assert_eq!(results.len(), 1);
        assert!(results[0].pass);
        assert!((results[0].observed - 100.0).abs() < 1e-12);
    }

    #[test]
    fn nonnumeric_metric_not_in_gates() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![make_record(
            p,
            ms(&[("label", MetricValue::String("fast".into()))]),
            RunVerdict::Complete,
        )];
        let gates = vec![GateSpec {
            metric: "label".into(),
            op: ComparisonOp::Eq,
            value: 0.0,
            relative_to_baseline: false,
        }];
        let results = evaluate_gates(&cur, None, &gates);
        assert_eq!(results.len(), 1);
        assert!(!results[0].pass);
        assert!(results[0].reason.contains("not found"));
    }

    #[test]
    fn failed_runs_excluded_from_gate_check() {
        let p = params(&[("t", ParameterValue::Integer(4))]);
        let cur = vec![
            make_record(
                p.clone(),
                ms(&[("lat", MetricValue::Float(10.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p.clone(),
                ms(&[("lat", MetricValue::Float(20.0))]),
                RunVerdict::Complete,
            ),
            make_record(
                p,
                ms(&[("lat", MetricValue::Float(100.0))]),
                RunVerdict::Failed,
            ),
        ];
        let gates = vec![GateSpec {
            metric: "lat".into(),
            op: ComparisonOp::Le,
            value: 20.0,
            relative_to_baseline: false,
        }];
        let results = evaluate_gates(&cur, None, &gates);
        assert_eq!(results.len(), 1);
        assert!(results[0].pass);
        assert!((results[0].observed - 15.0).abs() < 1e-12);
    }
}
