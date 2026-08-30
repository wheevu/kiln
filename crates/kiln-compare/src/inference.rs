//! Seeded uncertainty and distribution comparisons for noisy measurements.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Interval {
    pub estimate: f64,
    pub lower: f64,
    pub upper: f64,
    pub confidence: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PermutationReport {
    pub observed_mean_difference: f64,
    pub two_sided_p: f64,
    pub permutations: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MannWhitneyReport {
    pub u_current: f64,
    pub u_baseline: f64,
    pub rank_biserial: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegressionDirection {
    HigherIsWorse,
    LowerIsWorse,
}

#[derive(Clone, Copy)]
struct Seeded(u64);

impl Seeded {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut value = self.0;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.0 = value;
        value
    }

    fn index(&mut self, len: usize) -> usize {
        (self.next() % len as u64) as usize
    }
}

fn finite_nonempty(values: &[f64]) -> bool {
    !values.is_empty() && values.iter().all(|value| value.is_finite())
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

/// Seeded percentile bootstrap for the current minus baseline mean.
pub fn bootstrap_mean_difference(
    current: &[f64],
    baseline: &[f64],
    iterations: usize,
    seed: u64,
    confidence: f64,
) -> Option<Interval> {
    if !finite_nonempty(current)
        || !finite_nonempty(baseline)
        || iterations < 2
        || !(0.0..1.0).contains(&confidence)
    {
        return None;
    }

    let mut rng = Seeded::new(seed);
    let mut differences = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let current_mean = (0..current.len())
            .map(|_| current[rng.index(current.len())])
            .sum::<f64>()
            / current.len() as f64;
        let baseline_mean = (0..baseline.len())
            .map(|_| baseline[rng.index(baseline.len())])
            .sum::<f64>()
            / baseline.len() as f64;
        differences.push(current_mean - baseline_mean);
    }
    differences.sort_by(f64::total_cmp);
    let tail = (1.0 - confidence) / 2.0;
    let lower_index = ((iterations - 1) as f64 * tail).floor() as usize;
    let upper_index = ((iterations - 1) as f64 * (1.0 - tail)).ceil() as usize;
    Some(Interval {
        estimate: mean(current) - mean(baseline),
        lower: differences[lower_index],
        upper: differences[upper_index.min(iterations - 1)],
        confidence,
    })
}

/// Seeded two-sided permutation test for a difference in means.
pub fn permutation_test(
    current: &[f64],
    baseline: &[f64],
    permutations: usize,
    seed: u64,
) -> Option<PermutationReport> {
    if !finite_nonempty(current) || !finite_nonempty(baseline) || permutations == 0 {
        return None;
    }
    let observed = mean(current) - mean(baseline);
    let split = current.len();
    let mut pooled = Vec::with_capacity(current.len() + baseline.len());
    pooled.extend_from_slice(current);
    pooled.extend_from_slice(baseline);
    let mut rng = Seeded::new(seed);
    let mut extreme = 0usize;
    for _ in 0..permutations {
        for index in (1..pooled.len()).rev() {
            let other = rng.index(index + 1);
            pooled.swap(index, other);
        }
        let difference = mean(&pooled[..split]) - mean(&pooled[split..]);
        if difference.abs() >= observed.abs() {
            extreme += 1;
        }
    }
    Some(PermutationReport {
        observed_mean_difference: observed,
        two_sided_p: (extreme + 1) as f64 / (permutations + 1) as f64,
        permutations,
    })
}

/// Mann-Whitney U and rank-biserial effect size with average ranks for ties.
pub fn mann_whitney(current: &[f64], baseline: &[f64]) -> Option<MannWhitneyReport> {
    if !finite_nonempty(current) || !finite_nonempty(baseline) {
        return None;
    }
    let mut pooled: Vec<(f64, bool)> = current
        .iter()
        .map(|value| (*value, true))
        .chain(baseline.iter().map(|value| (*value, false)))
        .collect();
    pooled.sort_by(|left, right| left.0.total_cmp(&right.0));
    let mut current_rank_sum = 0.0;
    let mut start = 0usize;
    while start < pooled.len() {
        let mut end = start + 1;
        while end < pooled.len() && pooled[end].0 == pooled[start].0 {
            end += 1;
        }
        let average_rank = ((start + 1 + end) as f64) / 2.0;
        current_rank_sum += pooled[start..end]
            .iter()
            .filter(|(_, is_current)| *is_current)
            .count() as f64
            * average_rank;
        start = end;
    }
    let n_current = current.len() as f64;
    let n_baseline = baseline.len() as f64;
    let u_current = current_rank_sum - n_current * (n_current + 1.0) / 2.0;
    let u_baseline = n_current * n_baseline - u_current;
    Some(MannWhitneyReport {
        u_current,
        u_baseline,
        rank_biserial: 2.0 * u_current / (n_current * n_baseline) - 1.0,
    })
}

/// Mean of paired current minus baseline measurements.
pub fn paired_mean_difference(current: &[f64], baseline: &[f64]) -> Option<f64> {
    if current.len() != baseline.len() || !finite_nonempty(current) || !finite_nonempty(baseline) {
        return None;
    }
    Some(
        current
            .iter()
            .zip(baseline)
            .map(|(current, baseline)| current - baseline)
            .sum::<f64>()
            / current.len() as f64,
    )
}

/// Require both a minimum effect and an uncertainty interval wholly in the
/// harmful direction before declaring a regression.
pub fn is_regression(
    interval: Interval,
    minimum_effect: f64,
    direction: RegressionDirection,
) -> bool {
    match direction {
        RegressionDirection::HigherIsWorse => {
            interval.estimate >= minimum_effect && interval.lower > 0.0
        }
        RegressionDirection::LowerIsWorse => {
            interval.estimate <= -minimum_effect && interval.upper < 0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_is_seed_reproducible_and_separates_large_effect() {
        let first = bootstrap_mean_difference(&[10.0, 11.0, 12.0], &[1.0, 2.0, 3.0], 1000, 7, 0.95)
            .unwrap();
        let second =
            bootstrap_mean_difference(&[10.0, 11.0, 12.0], &[1.0, 2.0, 3.0], 1000, 7, 0.95)
                .unwrap();
        assert_eq!(first, second);
        assert!(first.lower > 0.0);
        assert!(is_regression(
            first,
            5.0,
            RegressionDirection::HigherIsWorse
        ));
    }

    #[test]
    fn permutation_reports_small_probability_for_separated_samples() {
        let report =
            permutation_test(&[10.0, 11.0, 12.0, 13.0], &[1.0, 2.0, 3.0, 4.0], 2000, 9).unwrap();
        assert!(report.two_sided_p < 0.05, "{report:?}");
    }

    #[test]
    fn mann_whitney_handles_ties() {
        let report = mann_whitney(&[2.0, 2.0, 3.0], &[1.0, 2.0, 2.0]).unwrap();
        assert!((report.u_current + report.u_baseline - 9.0).abs() < 1e-12);
        assert!(report.rank_biserial > 0.0);
    }

    #[test]
    fn paired_comparison_refuses_unpaired_lengths() {
        assert_eq!(paired_mean_difference(&[3.0, 5.0], &[1.0, 2.0]), Some(2.5));
        assert_eq!(paired_mean_difference(&[3.0], &[1.0, 2.0]), None);
    }
}
