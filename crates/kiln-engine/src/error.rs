//! Engine error types wrapping all downstream errors.

use std::path::PathBuf;

/// Errors that can occur during engine operations.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("parallel run worker panicked")]
    WorkerPanicked,
    /// Store error.
    #[error("store error: {0}")]
    Store(#[from] kiln_store::StoreError),

    /// Runner error.
    #[error("runner error: {0}")]
    Runner(#[from] kiln_runner::RunnerError),

    /// Capture error.
    #[error("capture error: {0}")]
    Capture(#[from] kiln_capture::CaptureError),

    /// Core domain error.
    #[error("core error: {0}")]
    Core(#[from] kiln_core::CoreError),

    /// JSON serialization/deserialization error.
    #[error("json error at {path}: {source}")]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },

    /// IO error.
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },

    /// Duration overflow: runner u128 ns cannot fit in core u64.
    #[error("duration overflow: {0} ns exceeds u64::MAX")]
    DurationOverflow(u128),

    /// Source drift detected: current source does not match frozen fingerprint.
    #[error("source drift detected: {detail}")]
    SourceDrift { detail: String },

    /// Campaign build failed.
    #[error("campaign build failed")]
    BuildFailed,

    /// An interrupt attempt's process group may still be alive.
    #[error("cannot resume: run {run_id} has process_group_id {pgid} that may still be alive")]
    InterruptProcessAlive { run_id: String, pgid: i32 },

    /// Recovery metadata disagrees or cannot safely identify an attempt.
    #[error("invalid recovery metadata for run {run_id}: {detail}")]
    RecoveryMetadata { run_id: String, detail: String },
}
