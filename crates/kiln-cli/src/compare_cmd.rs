use crate::args::{CompareArgs, GlobalArgs, OutputFormat};
use crate::exit::CommandError;
use crate::{output, resolve_root};
use kiln_core::{ExperimentId, RunRecord};
use kiln_store::Store;
use serde::Serialize;

/// Row cap for human-readable tables only.
///
/// Machine-readable JSON output always contains every row; humans get a
/// truncation notice pointing at `--format json`.
const MAX_HUMAN_ROWS: usize = 100;

#[derive(Serialize)]
struct CompareOutput {
    previous_experiment: String,
    current_experiment: String,
    rows: Vec<CompareRow>,
    current_only: Vec<String>,
    previous_only: Vec<String>,
    missing_metrics: Vec<MissingMetric>,
}

#[derive(Serialize)]
struct CompareRow {
    group: String,
    metric: String,
    previous_median: Option<f64>,
    current_median: Option<f64>,
    delta: Option<f64>,
    delta_percent: Option<String>,
}

#[derive(Serialize)]
struct MissingMetric {
    group: String,
    metric: String,
    in_current: bool,
    in_previous: bool,
}

pub fn execute(global: &GlobalArgs, args: CompareArgs) -> Result<(), CommandError> {
    let root = resolve_root(global)?;

    let previous_id: ExperimentId = args
        .previous
        .parse()
        .map_err(|e| CommandError::input(anyhow::anyhow!("invalid previous experiment ID: {e}")))?;
    let current_id: ExperimentId = args
        .current
        .parse()
        .map_err(|e| CommandError::input(anyhow::anyhow!("invalid current experiment ID: {e}")))?;

    let store = Store::new(&root);

    let previous_records = read_all_run_records(&store, &previous_id.to_string())?;
    let current_records = read_all_run_records(&store, &current_id.to_string())?;

    let report = kiln_compare::align_campaigns(
        &current_records,
        if previous_records.is_empty() {
            None
        } else {
            Some(&previous_records)
        },
    );

    // The full row set is built unconditionally; only the human renderer
    // applies the display cap.
    let rows: Vec<CompareRow> = report
        .matched
        .iter()
        .map(|r| {
            let delta_percent = r
                .delta
                .as_ref()
                .and_then(|d| d.percent)
                .map(|p| format!("{:+.2}%", p * 100.0));
            CompareRow {
                group: r.group.canonical_string(),
                metric: r.metric.clone(),
                previous_median: r.previous.as_ref().map(|s| s.median),
                current_median: Some(r.current.median),
                delta: r.delta.as_ref().map(|d| d.absolute),
                delta_percent,
            }
        })
        .collect();

    let missing: Vec<MissingMetric> = report
        .missing_metrics
        .iter()
        .map(|(group, metric, in_cur, in_prev)| MissingMetric {
            group: group.canonical_string(),
            metric: metric.clone(),
            in_current: *in_cur,
            in_previous: *in_prev,
        })
        .collect();

    let output = CompareOutput {
        previous_experiment: previous_id.to_string(),
        current_experiment: current_id.to_string(),
        rows,
        current_only: report
            .current_only
            .iter()
            .map(|k| k.canonical_string())
            .collect(),
        previous_only: report
            .previous_only
            .iter()
            .map(|k| k.canonical_string())
            .collect(),
        missing_metrics: missing,
    };

    let mut stdout = std::io::stdout();
    match global.format {
        OutputFormat::Human => {
            print_human_table(&mut stdout, &output)?;
        }
        OutputFormat::Json => {
            output::print_result(&mut stdout, global.format, &output)?;
        }
    }
    Ok(())
}

fn print_human_table(
    stdout: &mut impl std::io::Write,
    output: &CompareOutput,
) -> std::io::Result<()> {
    writeln!(
        stdout,
        "comparing {} -> {}",
        output.previous_experiment, output.current_experiment
    )?;
    writeln!(stdout)?;

    let total_rows = output.rows.len();
    let shown_rows = &output.rows[..total_rows.min(MAX_HUMAN_ROWS)];

    if shown_rows.is_empty() {
        writeln!(stdout, "(no matched metrics)")?;
    } else {
        writeln!(
            stdout,
            "{:<20} {:<16} {:>12} {:>12} {:>12} {:>10}",
            "group", "metric", "previous", "current", "delta", "percent"
        )?;
        writeln!(stdout, "{}", "-".repeat(82))?;
        for row in shown_rows {
            let prev = row
                .previous_median
                .map(|v| format!("{v:.4}"))
                .unwrap_or_else(|| "-".into());
            let curr = row
                .current_median
                .map(|v| format!("{v:.4}"))
                .unwrap_or_else(|| "-".into());
            let delta = row
                .delta
                .map(|v| format!("{v:+.4}"))
                .unwrap_or_else(|| "-".into());
            let pct = row.delta_percent.clone().unwrap_or_else(|| "-".into());

            // Truncate group to fit the column without splitting characters.
            let group = if total_rows > 1 && row.group.chars().count() > 18 {
                truncate_label(&row.group, 15)
            } else {
                row.group.clone()
            };

            writeln!(
                stdout,
                "{group:<20} {:<16} {prev:>12} {curr:>12} {delta:>12} {pct:>10}",
                row.metric
            )?;
        }
    }

    if total_rows > MAX_HUMAN_ROWS {
        writeln!(stdout)?;
        writeln!(
            stdout,
            "truncated: showing {} of {} rows; use --format json for the complete output",
            shown_rows.len(),
            total_rows
        )?;
    }

    if !output.current_only.is_empty() {
        writeln!(stdout)?;
        writeln!(stdout, "current-only groups:")?;
        for g in &output.current_only {
            writeln!(stdout, "  {g}")?;
        }
    }

    if !output.previous_only.is_empty() {
        writeln!(stdout)?;
        writeln!(stdout, "previous-only groups:")?;
        for g in &output.previous_only {
            writeln!(stdout, "  {g}")?;
        }
    }

    if !output.missing_metrics.is_empty() {
        writeln!(stdout)?;
        writeln!(stdout, "missing metrics:")?;
        for m in &output.missing_metrics {
            let side = match (m.in_current, m.in_previous) {
                (true, false) => "current only",
                (false, true) => "previous only",
                _ => "?",
            };
            writeln!(stdout, "  {}/{} ({})", m.group, m.metric, side)?;
        }
    }

    Ok(())
}

/// Truncate a label to at most `max_chars` characters plus an ellipsis,
/// never splitting a multi-byte character.
fn truncate_label(label: &str, max_chars: usize) -> String {
    if label.chars().count() <= max_chars {
        return label.to_string();
    }
    let mut truncated: String = label.chars().take(max_chars).collect();
    truncated.push_str("...");
    truncated
}

/// Read all run records for an experiment by scanning its runs directory.
fn read_all_run_records(
    store: &Store,
    experiment_id: &str,
) -> Result<Vec<RunRecord>, std::io::Error> {
    let runs_dir = store.runs_dir(experiment_id);
    let mut records = Vec::new();

    if !runs_dir.exists() {
        return Ok(records);
    }

    for entry in std::fs::read_dir(&runs_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let run_file = entry.path().join("run.json");
        if run_file.exists() {
            let bytes = std::fs::read(&run_file)?;
            let record: RunRecord = serde_json::from_slice(&bytes).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("invalid run record {}: {e}", run_file.display()),
                )
            })?;
            records.push(record);
        }
    }

    records.sort_by_key(|a| a.run_id.to_string());
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_row(group: &str, metric: &str) -> CompareRow {
        CompareRow {
            group: group.into(),
            metric: metric.into(),
            previous_median: Some(10.0),
            current_median: Some(8.0),
            delta: Some(-2.0),
            delta_percent: Some("-20.00%".into()),
        }
    }

    fn sample_output(row_count: usize) -> CompareOutput {
        CompareOutput {
            previous_experiment: "aaa".into(),
            current_experiment: "bbb".into(),
            rows: (0..row_count)
                .map(|i| sample_row(&format!("t={}", i % 4), &format!("m{i:03}")))
                .collect(),
            current_only: vec![],
            previous_only: vec![],
            missing_metrics: vec![],
        }
    }

    #[test]
    fn percent_formatting_positive() {
        // +50.00% means current is 50% higher than previous.
        let pct = format!("{:+.2}%", 0.5 * 100.0);
        assert_eq!(pct, "+50.00%");
    }

    #[test]
    fn percent_formatting_negative() {
        let pct = format!("{:+.2}%", -0.25 * 100.0);
        assert_eq!(pct, "-25.00%");
    }

    #[test]
    fn percent_formatting_zero() {
        let pct = format!("{:+.2}%", 0.0);
        assert_eq!(pct, "+0.00%");
    }

    #[test]
    fn compare_row_serializes_to_json() {
        let row = sample_row("threads=4", "latency");
        let json = serde_json::to_value(&row).unwrap();
        assert_eq!(json["group"], "threads=4");
        assert_eq!(json["metric"], "latency");
        assert_eq!(json["previous_median"], 10.0);
        assert_eq!(json["current_median"], 8.0);
        assert_eq!(json["delta"], -2.0);
        assert_eq!(json["delta_percent"], "-20.00%");
    }

    #[test]
    fn json_output_contains_all_rows_beyond_100() {
        let output = sample_output(150);
        let json = serde_json::to_string_pretty(&output).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();

        let rows = parsed["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 150, "JSON must carry every row, uncapped");
        assert_eq!(rows[99]["metric"], "m099");
        assert_eq!(rows[100]["metric"], "m100");
        assert_eq!(rows[149]["metric"], "m149");
        assert!(
            parsed.get("truncated").is_none(),
            "machine output must not carry a truncation flag"
        );
    }

    #[test]
    fn human_output_caps_at_100_with_notice() {
        let output = sample_output(150);
        let mut buf: Vec<u8> = Vec::new();
        print_human_table(&mut buf, &output).unwrap();
        let text = String::from_utf8(buf).unwrap();

        assert!(text.contains("truncated:"), "notice must be explicit");
        assert!(text.contains("showing 100 of 150 rows"));
        assert!(text.contains("m099"), "row 100 should be present");
        assert!(!text.contains("m100"), "row 101 must not be rendered");
        assert!(!text.contains("m149"));
    }

    #[test]
    fn human_output_under_cap_has_no_notice() {
        let output = sample_output(3);
        let mut buf: Vec<u8> = Vec::new();
        print_human_table(&mut buf, &output).unwrap();
        let text = String::from_utf8(buf).unwrap();

        assert!(!text.contains("truncated"));
        assert!(text.contains("m000") && text.contains("m001") && text.contains("m002"));
    }

    #[test]
    fn unicode_group_labels_render_without_panic() {
        // Each CJK char is 3 bytes in UTF-8; byte slicing used to panic here.
        let long_cjk = "スレッド=日本語ラベルはとても長いので切り詰められます";
        let output = CompareOutput {
            previous_experiment: "aaa".into(),
            current_experiment: "bbb".into(),
            rows: vec![sample_row(long_cjk, "lat"), sample_row("threads=4", "lat")],
            current_only: vec![],
            previous_only: vec![],
            missing_metrics: vec![],
        };

        let mut buf: Vec<u8> = Vec::new();
        print_human_table(&mut buf, &output).unwrap();
        let text = String::from_utf8(buf).expect("output must remain valid UTF-8");

        let expected_prefix: String = long_cjk.chars().take(15).chain("...".chars()).collect();
        assert!(text.contains(&expected_prefix));
        // JSON path round-trips the full label untouched.
        let json = serde_json::to_string(&output).unwrap();
        assert!(json.contains(long_cjk));
    }

    #[test]
    fn truncate_label_ascii_passthrough() {
        assert_eq!(truncate_label("threads=4", 15), "threads=4");
        assert_eq!(truncate_label("", 15), "");
    }

    #[test]
    fn truncate_label_cuts_on_char_boundaries() {
        let label = "あいうえおかきくけこさしすせそ"; // 15 chars
        assert_eq!(truncate_label(label, 15), label);
        let cut = truncate_label(label, 10);
        assert_eq!(cut, format!("{}...", "あいうえおかきくけこ"));
        assert_eq!(cut.chars().count(), 13);
        assert!(cut.is_char_boundary(cut.len() - 3));
    }

    #[test]
    fn compare_output_json_valid() {
        let output = CompareOutput {
            previous_experiment: "aaa".into(),
            current_experiment: "bbb".into(),
            rows: vec![sample_row("x=1", "m")],
            current_only: vec![],
            previous_only: vec![],
            missing_metrics: vec![],
        };
        let json = serde_json::to_string_pretty(&output).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["rows"].as_array().unwrap().len(), 1);
    }
}
