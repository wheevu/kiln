//! Subprocess tests for the `kiln` binary exit-code contract.
//!
//! Contract: spec/path/filter/input failures exit 2, a campaign that
//! finishes with failed runs exits 3, integrity failures exit 5, and
//! source drift exits 6.

use std::path::Path;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_kiln");

fn run_kiln(root: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .expect("kiln binary should launch")
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// `plan` with a missing spec file: path failure exits 2 with a diagnostic
/// on stderr and no machine output on stdout.
#[test]
fn plan_missing_spec_exits_2() {
    let tmp = tempfile::tempdir().unwrap();
    let output = run_kiln(tmp.path(), &["plan", "missing.toml"]);

    assert_eq!(
        output.status.code(),
        Some(2),
        "missing spec must exit 2; stderr: {}",
        stderr_text(&output)
    );
    assert!(
        stderr_text(&output).contains("failed to read spec"),
        "diagnostic should name the unreadable spec"
    );
    assert!(
        stdout_text(&output).trim().is_empty(),
        "stdout must stay clean on failure"
    );
}

/// `--root` pointing at a missing directory is user input: every command
/// must classify it as exit 2, not internal exit 1.
#[test]
fn plan_missing_root_exits_2() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("does-not-exist");
    let output = run_kiln(&missing, &["plan", "anything.toml"]);

    assert_eq!(
        output.status.code(),
        Some(2),
        "missing --root must exit 2; stderr: {}",
        stderr_text(&output)
    );
    assert!(
        stderr_text(&output).contains("root path is not a directory"),
        "diagnostic should name the invalid root"
    );
    assert!(
        stdout_text(&output).trim().is_empty(),
        "stdout must stay clean on failure"
    );
}

/// A campaign that runs to completion but has a failed run exits 3 after
/// still printing the machine-readable result.
#[test]
fn run_failed_campaign_exits_3() {
    let tmp = tempfile::tempdir().unwrap();
    let spec_path = tmp.path().join("failing.toml");
    std::fs::write(
        &spec_path,
        r#"schema = 1
name = "exit-code-fixture"

[run]
command = "exit 3"
warmup = 0
repetitions = 1

[capture]
git = false
"#,
    )
    .unwrap();

    let output = run_kiln(tmp.path(), &["run", "failing.toml"]);

    assert_eq!(
        output.status.code(),
        Some(3),
        "failed campaign must exit 3; stderr: {}",
        stderr_text(&output)
    );
    let stdout = stdout_text(&output);
    assert!(
        stdout.contains("0/1 runs completed") || stdout.contains("\"failed_runs\": 1"),
        "result should still be reported on stdout, got: {stdout}"
    );
    assert!(
        stderr_text(&output).contains("failed"),
        "diagnostic should mention the failure"
    );
}

/// Verifying a campaign that does not exist is an integrity failure: exit 5.
#[test]
fn verify_unknown_experiment_exits_5() {
    let tmp = tempfile::tempdir().unwrap();
    // Valid ULID shape, but no campaign directory under the fresh root.
    let output = run_kiln(tmp.path(), &["verify", "01ARZ3NDEKTSV4RRFFQ69G5FAV"]);

    assert_eq!(
        output.status.code(),
        Some(5),
        "unknown experiment verification must exit 5; stderr: {}",
        stderr_text(&output)
    );
}

/// An invalid experiment ID is a user-input failure: exit 2.
#[test]
fn verify_invalid_experiment_id_exits_2() {
    let tmp = tempfile::tempdir().unwrap();
    let output = run_kiln(tmp.path(), &["verify", "not-a-ulid"]);

    assert_eq!(
        output.status.code(),
        Some(2),
        "invalid ID must exit 2; stderr: {}",
        stderr_text(&output)
    );
}

/// A successful campaign still exits 0 and keeps stdout machine-readable.
#[test]
fn run_successful_campaign_exits_0() {
    let tmp = tempfile::tempdir().unwrap();
    let spec_path = tmp.path().join("passing.toml");
    std::fs::write(
        &spec_path,
        r#"schema = 1
name = "exit-code-ok-fixture"

[run]
command = "true"
warmup = 0
repetitions = 1

[capture]
git = false
"#,
    )
    .unwrap();

    let output = run_kiln(tmp.path(), &["run", "passing.toml"]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "successful campaign must exit 0; stderr: {}",
        stderr_text(&output)
    );
    assert!(stdout_text(&output).contains("1/1 runs completed"));
}
