use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

/// Optional runtime environment values injected into the child process.
#[derive(Debug, Clone, Default)]
pub struct RuntimeEnv {
    pub run_id: Option<String>,
    pub run_dir: Option<PathBuf>,
}

/// A request to execute a command via `/bin/sh -c`.
#[derive(Debug, Clone)]
pub struct ExecutionRequest {
    /// The command string to execute.
    pub command: String,

    /// Exact executable and arguments. Empty means `command` runs through `/bin/sh -c`.
    pub argv: Vec<String>,

    /// Linux logical CPUs assigned before the handshaken command is released.
    pub cpu_affinity: Vec<usize>,

    /// Working directory for the child process.
    pub cwd: PathBuf,

    /// Environment variables to set (inherited env plus these overrides).
    pub env: HashMap<String, String>,

    /// Path to stream stdout to. Parent directories are created and the file is truncated.
    pub stdout_path: PathBuf,

    /// Path to stream stderr to. Parent directories are created and the file is truncated.
    pub stderr_path: PathBuf,

    /// Maximum duration the process may run. Must be greater than zero.
    pub timeout: Duration,

    /// Grace period after SIGTERM before SIGKILL is sent.
    pub termination_grace: Duration,

    /// Optional runtime environment values (KILN_RUN_ID, KILN_RUN_DIR).
    pub runtime_env: Option<RuntimeEnv>,
}
