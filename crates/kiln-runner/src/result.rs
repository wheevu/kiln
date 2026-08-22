/// The outcome of a process execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Process exited with the given status code.
    Exited(i32),

    /// Process was killed by the given signal number.
    Signaled(i32),

    /// Process exceeded its timeout and was terminated.
    TimedOut,
}

/// The result of a successful process execution.
#[derive(Debug, Clone)]
pub struct ExecutionResult {
    /// RFC 3339 timestamp when the process was spawned.
    pub started_at: time::OffsetDateTime,

    /// Wall-clock duration of the execution in nanoseconds.
    pub duration_ns: u128,

    /// PID of the spawned child process.
    pub pid: i32,

    /// Process group ID of the child process.
    pub process_group_id: i32,

    /// How the process terminated.
    pub outcome: Outcome,
}
