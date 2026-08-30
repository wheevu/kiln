use std::path::PathBuf;

use thiserror::Error;

/// Errors that can occur during runner setup or execution.
#[derive(Debug, Error)]
pub enum RunnerError {
    /// Exactly one command mode must be selected.
    #[error("set exactly one of shell command or argv")]
    InvalidCommandMode,

    /// Affinity must be set while the launch supervisor is stopped.
    #[error("CPU affinity requires a handshaken run_dir")]
    AffinityRequiresHandshake,

    /// The current platform cannot apply CPU affinity.
    #[error("CPU affinity is unsupported on {platform}")]
    AffinityUnsupported { platform: &'static str },

    /// Applying the requested logical CPU set failed.
    #[error("failed to set CPU affinity for pid {pid}: {source}")]
    SetAffinity { pid: i32, source: nix::errno::Errno },
    /// Timeout duration must be greater than zero.
    #[error("timeout must be greater than zero")]
    InvalidTimeout,

    /// Stdout output path has no parent directory.
    #[error("stdout path has no parent: {path}")]
    StdoutPathNoParent { path: PathBuf },

    /// Stderr output path has no parent directory.
    #[error("stderr path has no parent: {path}")]
    StderrPathNoParent { path: PathBuf },

    /// Working directory does not exist.
    #[error("working directory does not exist: {cwd}")]
    CwdMissing { cwd: PathBuf },

    /// Could not create output directory.
    #[error("failed to create output directory {path}: {source}")]
    CreateDir {
        path: PathBuf,
        source: std::io::Error,
    },

    /// Could not open output file for writing.
    #[error("failed to open output file {path}: {source}")]
    OpenOutput {
        path: PathBuf,
        source: std::io::Error,
    },

    /// Process spawn failed.
    #[error("failed to spawn process: {0}")]
    SpawnFailed(String),

    /// RuntimeEnv.run_dir was configured but does not exist.
    #[error("configured run_dir does not exist: {run_dir}")]
    LaunchDirMissing { run_dir: PathBuf },

    /// The launch wrapper exited before stopping itself for the handshake.
    #[error("launch wrapper for pid {pid} exited early with code {code}")]
    LauncherExitEarly { pid: i32, code: i32 },

    /// The launch wrapper died unexpectedly or reported an unexpected state.
    #[error("launch handshake failed for pid {pid}: {detail}")]
    LaunchHandshake { pid: i32, detail: String },

    /// The launch wrapper never reached its SIGSTOP checkpoint in time.
    #[error("launch handshake timed out waiting for pid {pid} to stop")]
    LaunchHandshakeTimeout { pid: i32 },

    /// launch.pid is missing, unreadable, or records an unexpected pid/token.
    #[error("invalid launch.pid at {path}: {detail}")]
    LaunchPidInvalid { path: PathBuf, detail: String },

    /// A handshaken launch was requested without the run_id needed as the
    /// launch metadata token.
    #[error("handshaken launch requires runtime_env.run_id as the launch token")]
    LaunchTokenMissing,

    /// The OnSpawn observer failed. The child was killed and reaped before
    /// being released; no user script side effects can follow.
    #[error("spawn observer failed: {source}")]
    ObserverFailed {
        #[source]
        source: Box<RunnerError>,
    },

    /// Persisting spawn metadata from the OnSpawn observer failed.
    #[error("failed to persist spawn metadata: {detail}")]
    SpawnPersistFailed { detail: String },

    /// Could not look up the child's process group.
    #[error("failed to get process group for pid {pid}: {source}")]
    GetPgid { pid: i32, source: nix::errno::Errno },

    /// Failed to send a signal to the process group.
    #[error("failed to send signal {signal} to pgid {pgid}: {source}")]
    Signal {
        signal: &'static str,
        pgid: i32,
        source: nix::errno::Errno,
    },

    /// Failed to probe whether the process group still has members.
    #[error("failed to probe process group {pgid}: {source}")]
    GroupProbe {
        pgid: i32,
        source: nix::errno::Errno,
    },

    /// Process group members survived SIGKILL beyond the wait bound.
    #[error("process group {pgid} still has members after SIGKILL")]
    GroupSurvived { pgid: i32 },

    /// Waiting on the child process failed.
    #[error("failed to wait on child pid {pid}: {source}")]
    WaitFailed { pid: i32, source: std::io::Error },
}
