use std::collections::HashMap;
use std::fs::OpenOptions;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use nix::sys::signal::{self, Signal};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::{Pid, getpgid};
use wait_timeout::ChildExt;

use crate::error::RunnerError;
use crate::request::ExecutionRequest;
use crate::result::{ExecutionResult, Outcome};

/// Trait for anything that can execute a request.
pub trait Runner {
    fn execute(&self, request: &ExecutionRequest) -> Result<ExecutionResult, RunnerError>;
}

/// Callback invoked after the child is spawned, receiving (pid, pgid).
///
/// Persistence through this callback is mandatory: returning `Err` aborts
/// the execution. The runner kills and reaps the freshly spawned process
/// group (still SIGSTOPped in handshaken mode), scrubs any launch metadata,
/// and propagates the error, so no user command can ever run unobserved.
pub trait OnSpawn {
    fn on_spawn(&self, pid: i32, pgid: i32) -> Result<(), RunnerError>;
}

/// A no-op `OnSpawn` implementation.
struct NoopOnSpawn;

impl OnSpawn for NoopOnSpawn {
    fn on_spawn(&self, _pid: i32, _pgid: i32) -> Result<(), RunnerError> {
        Ok(())
    }
}

/// Launch handshake supervisor wrapper.
///
/// The wrapper writes `"<pid> <token>"` to the launch.pid path given as `$1`
/// (atomic via temp file + rename), raises SIGSTOP on itself, and only after
/// the parent's SIGCONT runs `/bin/sh -c "$2"` as a child process, staying
/// alive as its supervisor until the script exits and propagating its exit
/// status. The token (`$3`, the runtime run_id) therefore remains in the
/// supervisor's command-line arguments for the whole execution, which lets
/// crash recovery later confirm that a live process at the recorded PID
/// really belongs to this attempt. The script is never interpolated into the
/// wrapper text, so its content cannot alter control flow.
///
/// Because the user script runs as a child of the supervisor rather than via
/// exec, a script death by signal surfaces as exit status 128+signal instead
/// of a signal death of the direct child.
const LAUNCH_WRAPPER: &str = "\
kiln_pid=$$
if [ -d \"$1\" ]; then exit 96; fi
kiln_tmp=\"$1.tmp.$kiln_pid\"
printf '%s %s\\n' \"$kiln_pid\" \"$3\" > \"$kiln_tmp\" || exit 97
mv -f \"$kiln_tmp\" \"$1\" || exit 98
kill -s STOP \"$kiln_pid\" || exit 99
/bin/sh -c \"$2\"
exit $?";

/// Launch handshake for an exact argv command.
///
/// `$1` is the launch path, `$2` is the run token, and the remaining
/// positional parameters are the executable and its arguments.
const LAUNCH_WRAPPER_ARGV: &str = "\
kiln_pid=$$
if [ -d \"$1\" ]; then exit 96; fi
kiln_tmp=\"$1.tmp.$kiln_pid\"
printf '%s %s\\n' \"$kiln_pid\" \"$2\" > \"$kiln_tmp\" || exit 97
mv -f \"$kiln_tmp\" \"$1\" || exit 98
kill -s STOP \"$kiln_pid\" || exit 99
shift 2
\"$@\"
exit $?";

/// How long the parent waits for the wrapper to reach its SIGSTOP checkpoint.
const LAUNCH_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Poll interval while waiting for the wrapper to stop itself.
const LAUNCH_HANDSHAKE_POLL: Duration = Duration::from_millis(2);

/// Whether this request uses the launch handshake.
#[derive(Debug, Clone)]
enum LaunchMode {
    /// Spawn the command shell directly (no run_dir configured).
    Direct,
    /// Spawn the handshake supervisor; launch.pid (`pid token`) lives here.
    Handshaken {
        launch_pid_path: PathBuf,
        token: String,
    },
}

impl LaunchMode {
    fn from_request(request: &ExecutionRequest) -> Result<Self, RunnerError> {
        match &request.runtime_env {
            None => Ok(Self::Direct),
            Some(rt) => match &rt.run_dir {
                None => Ok(Self::Direct),
                Some(run_dir) => {
                    if !run_dir.is_dir() {
                        return Err(RunnerError::LaunchDirMissing {
                            run_dir: run_dir.clone(),
                        });
                    }
                    let token = rt.run_id.clone().ok_or(RunnerError::LaunchTokenMissing)?;
                    Ok(Self::Handshaken {
                        launch_pid_path: run_dir.join("launch.pid"),
                        token,
                    })
                }
            },
        }
    }
}

/// Native runner that spawns processes via `/bin/sh -c` in new process groups.
///
/// When `RuntimeEnv.run_dir` is set, execution goes through a launch
/// handshake: a small supervisor is spawned in a new process group, writes
/// `pid token` durably to `<run_dir>/launch.pid`, and SIGSTOPs itself. Only
/// after the observer has persisted the PID/PGID does the parent SIGCONT the
/// group, at which point the supervisor runs the user script as a child and
/// stays alive with the token in its command line. A user script can
/// therefore never produce side effects before its identity is durably
/// observable, closing the window where a crash between spawn and
/// persistence would leave an unidentifiable running process.
pub struct NativeRunner;

impl NativeRunner {
    pub fn new() -> Self {
        Self
    }

    /// Execute a request with an observer notified after spawn.
    ///
    /// With the launch handshake, the observer runs while the child is still
    /// SIGSTOPped, before any user command has executed.
    pub fn execute_with_observer<O: OnSpawn>(
        &self,
        request: &ExecutionRequest,
        observer: &O,
    ) -> Result<ExecutionResult, RunnerError> {
        validate_request(request)?;
        prepare_output_dirs(request)?;
        let launch_mode = LaunchMode::from_request(request)?;

        let direct_timing = matches!(launch_mode, LaunchMode::Direct)
            .then(|| (time::OffsetDateTime::now_utc(), Instant::now()));

        let stdout_file = open_output(&request.stdout_path)?;
        let stderr_file = open_output(&request.stderr_path)?;

        let mut cmd = match (&launch_mode, request.argv.first()) {
            (LaunchMode::Direct, Some(program)) => Command::new(program),
            _ => Command::new("/bin/sh"),
        };
        cmd.current_dir(&request.cwd)
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file))
            .process_group(0); // new process group

        match &launch_mode {
            LaunchMode::Direct => {
                if request.argv.is_empty() {
                    cmd.arg("-c").arg(&request.command);
                } else {
                    cmd.args(&request.argv[1..]);
                }
            }
            LaunchMode::Handshaken {
                launch_pid_path,
                token,
            } => {
                if request.argv.is_empty() {
                    // The script travels as positional parameter `$2`, quoted
                    // at use site, so its content cannot inject wrapper syntax.
                    cmd.arg("-c")
                        .arg(LAUNCH_WRAPPER)
                        .arg("kiln-launcher")
                        .arg(launch_pid_path)
                        .arg(&request.command)
                        .arg(token);
                } else {
                    // The wrapper shell performs only the launch handshake.
                    // It invokes the target with `"$@"`, preserving argv exactly.
                    cmd.arg("-c")
                        .arg(LAUNCH_WRAPPER_ARGV)
                        .arg("kiln-launcher")
                        .arg(launch_pid_path)
                        .arg(token)
                        .args(&request.argv);
                }
            }
        }

        // Build merged environment.
        let mut env: HashMap<String, String> = std::env::vars().collect();
        for (k, v) in &request.env {
            env.insert(k.clone(), v.clone());
        }
        if let Some(ref rt) = request.runtime_env {
            if let Some(ref id) = rt.run_id {
                env.insert("KILN_RUN_ID".into(), id.clone());
            }
            if let Some(ref dir) = rt.run_dir {
                env.insert("KILN_RUN_DIR".into(), dir.to_string_lossy().into_owned());
            }
        }
        // Clear and re-set so only our merged env is present.
        cmd.env_clear();
        for (k, v) in &env {
            cmd.env(k, v);
        }

        let display_command = if request.argv.is_empty() {
            request.command.clone()
        } else {
            format!("{:?}", request.argv)
        };
        let mut child = cmd
            .spawn()
            .map_err(|e| RunnerError::SpawnFailed(format!("{display_command}: {e}")))?;

        let pid = child.id() as i32;
        let pgid = getpgid(Some(Pid::from_raw(pid)))
            .map(|p| p.as_raw())
            .map_err(|e| RunnerError::GetPgid { pid, source: e })?;

        let launch_pid_path = match &launch_mode {
            LaunchMode::Direct => None,
            LaunchMode::Handshaken {
                launch_pid_path,
                token,
            } => {
                // The wrapper must be SIGSTOPped with its pid and token
                // durably written before the observer (and therefore
                // persistence) runs, and before SIGCONT lets the user script
                // execute. Any handshake failure kills and reaps the stopped
                // supervisor: it must never be left parked or leaked.
                if let Err(e) = await_launcher_stopped(pid)
                    .and_then(|()| validate_launch_pid_file(launch_pid_path, pid, token))
                    .and_then(|()| apply_cpu_affinity(pid, &request.cpu_affinity))
                {
                    let _ = signal_group(pgid, Signal::SIGKILL);
                    let _ = child.wait();
                    return Err(e);
                }
                Some(launch_pid_path.clone())
            }
        };

        if let Err(source) = observer.on_spawn(pid, pgid) {
            // Observer persistence is mandatory. The handshaken group is
            // still SIGSTOPped and direct-mode children have barely started:
            // kill and reap either way, scrub the launch metadata, and never
            // release the script unobserved.
            let _ = signal_group(pgid, Signal::SIGKILL);
            let _ = child.wait();
            if let Some(path) = &launch_pid_path {
                let _ = std::fs::remove_file(path);
            }
            return Err(RunnerError::ObserverFailed {
                source: Box::new(source),
            });
        }

        let handshaken_timing = if matches!(launch_mode, LaunchMode::Handshaken { .. }) {
            Some((time::OffsetDateTime::now_utc(), Instant::now()))
        } else {
            None
        };

        if let LaunchMode::Handshaken { .. } = &launch_mode {
            // Persistence had its chance; release the stopped process group.
            // If release fails, the group is killed and reaped but the launch
            // metadata stays behind for crash recovery to resolve.
            if let Err(e) = signal_group(pgid, Signal::SIGCONT) {
                let _ = signal_group(pgid, Signal::SIGKILL);
                let _ = child.wait();
                return Err(e);
            }
        }

        let (started_at, wall_start) = direct_timing.or(handshaken_timing).ok_or_else(|| {
            RunnerError::SpawnFailed("missing execution timing state".to_string())
        })?;

        // Wait with timeout.
        let outcome = wait_with_timeout(
            &mut child,
            pid,
            pgid,
            request.timeout,
            request.termination_grace,
        )?;

        // The attempt is over and the group reaped, but the launch metadata
        // is deliberately retained: the engine removes it only after the
        // final RunRecord and terminal status are committed. Failures before
        // that point therefore always leave recoverable metadata.

        let duration_ns = wall_start.elapsed().as_nanos();

        Ok(ExecutionResult {
            started_at,
            duration_ns,
            pid,
            process_group_id: pgid,
            outcome,
        })
    }
}

/// Block until the wrapper child reports its SIGSTOP checkpoint.
///
/// Uses `waitpid(WUNTRACED | WNOHANG)` so an early exit is detected instead
/// of blocking forever, bounded by [`LAUNCH_HANDSHAKE_TIMEOUT`].
fn await_launcher_stopped(pid: i32) -> Result<(), RunnerError> {
    let deadline = Instant::now() + LAUNCH_HANDSHAKE_TIMEOUT;
    loop {
        match waitpid(
            Pid::from_raw(pid),
            Some(WaitPidFlag::WNOHANG | WaitPidFlag::WUNTRACED),
        ) {
            Ok(WaitStatus::Stopped(_, Signal::SIGSTOP)) => return Ok(()),
            Ok(WaitStatus::Exited(_, code)) => {
                return Err(RunnerError::LauncherExitEarly { pid, code });
            }
            Ok(WaitStatus::Signaled(_, signal, core_dumped)) => {
                return Err(RunnerError::LaunchHandshake {
                    pid,
                    detail: format!("killed by {signal:?} (core dumped: {core_dumped})"),
                });
            }
            Ok(WaitStatus::StillAlive) => {}
            Ok(other) => {
                return Err(RunnerError::LaunchHandshake {
                    pid,
                    detail: format!("unexpected wait status {other:?}"),
                });
            }
            Err(nix::errno::Errno::EINTR) => {}
            Err(source) => {
                return Err(RunnerError::LaunchHandshake {
                    pid,
                    detail: source.to_string(),
                });
            }
        }
        if Instant::now() >= deadline {
            return Err(RunnerError::LaunchHandshakeTimeout { pid });
        }
        std::thread::sleep(LAUNCH_HANDSHAKE_POLL);
    }
}

/// Verify launch.pid exists and records exactly `"<pid> <token>"`.
fn validate_launch_pid_file(path: &Path, pid: i32, token: &str) -> Result<(), RunnerError> {
    let text = std::fs::read_to_string(path).map_err(|e| RunnerError::LaunchPidInvalid {
        path: path.to_path_buf(),
        detail: e.to_string(),
    })?;
    let invalid = |detail: String| RunnerError::LaunchPidInvalid {
        path: path.to_path_buf(),
        detail,
    };
    let (pid_field, token_field) = text
        .trim()
        .split_once(' ')
        .ok_or_else(|| invalid(format!("missing token in {text:?}")))?;
    let recorded: i32 = pid_field
        .parse()
        .map_err(|_| invalid(format!("non-integer pid in {text:?}")))?;
    if recorded != pid {
        return Err(invalid(format!("records pid {recorded}, expected {pid}")));
    }
    if token_field != token {
        return Err(invalid(format!(
            "records token {token_field:?}, expected {token:?}"
        )));
    }
    Ok(())
}

impl Default for NativeRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl Runner for NativeRunner {
    fn execute(&self, request: &ExecutionRequest) -> Result<ExecutionResult, RunnerError> {
        self.execute_with_observer(request, &NoopOnSpawn)
    }
}

fn validate_request(req: &ExecutionRequest) -> Result<(), RunnerError> {
    if req.command.is_empty() == req.argv.is_empty() {
        return Err(RunnerError::InvalidCommandMode);
    }
    if !req.cpu_affinity.is_empty()
        && req
            .runtime_env
            .as_ref()
            .and_then(|rt| rt.run_dir.as_ref())
            .is_none()
    {
        return Err(RunnerError::AffinityRequiresHandshake);
    }
    if req.timeout.is_zero() {
        return Err(RunnerError::InvalidTimeout);
    }
    if req.stdout_path.parent().is_none() {
        return Err(RunnerError::StdoutPathNoParent {
            path: req.stdout_path.clone(),
        });
    }
    if req.stderr_path.parent().is_none() {
        return Err(RunnerError::StderrPathNoParent {
            path: req.stderr_path.clone(),
        });
    }
    if !req.cwd.exists() {
        return Err(RunnerError::CwdMissing {
            cwd: req.cwd.clone(),
        });
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn apply_cpu_affinity(pid: i32, cpus: &[usize]) -> Result<(), RunnerError> {
    if cpus.is_empty() {
        return Ok(());
    }
    let mut set = nix::sched::CpuSet::new();
    for cpu in cpus {
        set.set(*cpu)
            .map_err(|source| RunnerError::SetAffinity { pid, source })?;
    }
    nix::sched::sched_setaffinity(Pid::from_raw(pid), &set)
        .map_err(|source| RunnerError::SetAffinity { pid, source })
}

#[cfg(not(target_os = "linux"))]
fn apply_cpu_affinity(_pid: i32, cpus: &[usize]) -> Result<(), RunnerError> {
    if cpus.is_empty() {
        Ok(())
    } else {
        Err(RunnerError::AffinityUnsupported {
            platform: std::env::consts::OS,
        })
    }
}

fn prepare_output_dirs(req: &ExecutionRequest) -> Result<(), RunnerError> {
    for path in [&req.stdout_path, &req.stderr_path] {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && !parent.exists()
        {
            std::fs::create_dir_all(parent).map_err(|e| RunnerError::CreateDir {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
    }
    Ok(())
}

fn open_output(path: &Path) -> Result<std::fs::File, RunnerError> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|e| RunnerError::OpenOutput {
            path: path.to_path_buf(),
            source: e,
        })
}

/// Wait for the child process to finish, enforcing a timeout.
///
/// On timeout: SIGTERM the process group, wait the grace interval,
/// then SIGKILL and reap. Before reporting `TimedOut`, the group is
/// probed so that descendants which survived the shell's exit during
/// the grace window are SIGKILLed too, with a bounded wait for the
/// group to disappear.
fn wait_with_timeout(
    child: &mut std::process::Child,
    pid: i32,
    pgid: i32,
    timeout: Duration,
    grace: Duration,
) -> Result<Outcome, RunnerError> {
    // Wait up to `timeout` for the child to finish.
    match child
        .wait_timeout(timeout)
        .map_err(|e| RunnerError::WaitFailed { pid, source: e })?
    {
        Some(status) => Ok(extract_outcome(status)),
        None => {
            // Timeout expired. Send SIGTERM to the process group.
            signal_group(pgid, Signal::SIGTERM)?;

            // Wait up to grace period for clean exit.
            match child
                .wait_timeout(grace)
                .map_err(|e| RunnerError::WaitFailed { pid, source: e })?
            {
                Some(_status) => {
                    // Child exited within the grace period after SIGTERM,
                    // but backgrounded descendants may still be alive.
                    kill_surviving_group(pgid)?;
                    Ok(Outcome::TimedOut)
                }
                None => {
                    // Still alive after grace period. Send SIGKILL.
                    signal_group(pgid, Signal::SIGKILL)?;

                    // Reap the child. Use blocking wait since SIGKILL is guaranteed
                    // to terminate the process.
                    reap_child(child, pid)?;

                    // Descendants may also linger past the direct child;
                    // guarantee the whole group is gone before returning.
                    kill_surviving_group(pgid)?;

                    Ok(Outcome::TimedOut)
                }
            }
        }
    }
}

/// Bound for waiting until a SIGKILLed process group disappears.
const GROUP_KILL_WAIT: Duration = Duration::from_secs(5);
/// Interval between liveness probes while waiting for group disappearance.
const GROUP_PROBE_INTERVAL: Duration = Duration::from_millis(5);

/// Probe whether any process is still a member of `pgid`.
///
/// Uses `kill(-pgid, 0)` (signal 0 performs permission/existence checks
/// only). The group counts as alive on success and on EPERM (members
/// exist but cannot be signaled); only ESRCH proves it is gone. Note
/// that zombies still count as members until reaped by init/launchd,
/// which bounds how fast this can observe an empty group.
fn group_has_members(pgid: i32) -> Result<bool, RunnerError> {
    match signal::kill(Pid::from_raw(-pgid), None::<Signal>) {
        Ok(()) => Ok(true),
        Err(nix::errno::Errno::EPERM) => Ok(true),
        Err(nix::errno::Errno::ESRCH) => Ok(false),
        Err(source) => Err(RunnerError::GroupProbe { pgid, source }),
    }
}

/// If any member of the child's process group survives, SIGKILL the
/// group and wait, bounded, until it disappears.
///
/// The pgid equals the pid of our own already-exited child (we created
/// the group via `process_group(0)`), and probing happens immediately
/// after exit observation, keeping the PID-reuse window minimal. No
/// unrelated group is ever signaled: signaling only follows a positive
/// probe of this exact pgid.
fn kill_surviving_group(pgid: i32) -> Result<(), RunnerError> {
    if !group_has_members(pgid)? {
        return Ok(());
    }

    signal_group(pgid, Signal::SIGKILL)?;

    let deadline = Instant::now() + GROUP_KILL_WAIT;
    loop {
        if !group_has_members(pgid)? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(RunnerError::GroupSurvived { pgid });
        }
        std::thread::sleep(GROUP_PROBE_INTERVAL);
    }
}

fn signal_group(pgid: i32, sig: Signal) -> Result<(), RunnerError> {
    let pgid_pid = Pid::from_raw(pgid);
    let sig_name: &'static str = match sig {
        Signal::SIGTERM => "SIGTERM",
        Signal::SIGKILL => "SIGKILL",
        Signal::SIGINT => "SIGINT",
        Signal::SIGHUP => "SIGHUP",
        Signal::SIGCONT => "SIGCONT",
        _ => "unknown",
    };
    signal::killpg(pgid_pid, sig).map_err(|e| RunnerError::Signal {
        signal: sig_name,
        pgid,
        source: e,
    })
}

fn reap_child(child: &mut std::process::Child, pid: i32) -> Result<(), RunnerError> {
    // Loop to reap in case of extra children leaked into the group.
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {
                // Not yet reaped. Block on waitpid for our direct child.
                match waitpid(Pid::from_raw(pid), Some(WaitPidFlag::WNOHANG)) {
                    Ok(WaitStatus::StillAlive) => {
                        // Brief yield and retry.
                        std::thread::yield_now();
                    }
                    Ok(_) => return Ok(()),
                    Err(nix::errno::Errno::ECHILD) => return Ok(()),
                    Err(e) => {
                        return Err(RunnerError::WaitFailed {
                            pid,
                            source: std::io::Error::other(format!("{e}")),
                        });
                    }
                }
            }
            Err(e) => {
                return Err(RunnerError::WaitFailed { pid, source: e });
            }
        }
    }
}

fn extract_outcome(status: std::process::ExitStatus) -> Outcome {
    if let Some(code) = status.code() {
        Outcome::Exited(code)
    } else if let Some(signal) = status.signal() {
        Outcome::Signaled(signal)
    } else {
        // Fallback: treat as exited with 1.
        Outcome::Exited(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::RuntimeEnv;
    use std::collections::HashMap;
    use std::fs;
    use std::time::Duration;
    use tempfile::TempDir;

    fn make_request(tmp: &TempDir, command: &str) -> ExecutionRequest {
        ExecutionRequest {
            command: command.to_string(),
            argv: vec![],
            cpu_affinity: vec![],
            cwd: tmp.path().to_path_buf(),
            env: HashMap::new(),
            stdout_path: tmp.path().join("stdout.log"),
            stderr_path: tmp.path().join("stderr.log"),
            timeout: Duration::from_secs(10),
            termination_grace: Duration::from_secs(2),
            runtime_env: None,
        }
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn success_exits_zero() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let req = make_request(&tmp, "echo hello");
        let result = runner.execute(&req).unwrap();

        assert_eq!(result.outcome, Outcome::Exited(0));
        assert!(result.pid > 0);
        assert!(result.process_group_id > 0);
        assert!(result.duration_ns > 0);
        assert_eq!(read(&req.stdout_path), "hello\n");
    }

    #[test]
    fn exact_argv_does_not_invoke_user_input_as_shell_syntax() {
        let tmp = TempDir::new().unwrap();
        let marker = tmp.path().join("must-not-exist");
        let mut request = make_request(&tmp, "unused");
        request.command.clear();
        request.argv = vec![
            "printf".to_string(),
            "%s".to_string(),
            format!("$(touch {})", marker.display()),
        ];

        let result = NativeRunner::new().execute(&request).unwrap();
        assert_eq!(result.outcome, Outcome::Exited(0));
        assert_eq!(read(&request.stdout_path), request.argv[2]);
        assert!(!marker.exists());
    }

    #[test]
    fn stderr_captured() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let req = make_request(&tmp, "echo oops >&2");
        let result = runner.execute(&req).unwrap();

        assert_eq!(result.outcome, Outcome::Exited(0));
        assert_eq!(read(&req.stderr_path), "oops\n");
    }

    #[test]
    fn nonzero_exit_code() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let req = make_request(&tmp, "exit 42");
        let result = runner.execute(&req).unwrap();

        assert_eq!(result.outcome, Outcome::Exited(42));
    }

    #[test]
    fn path_with_spaces() {
        let tmp = TempDir::new().unwrap();
        let sub = tmp.path().join("a b c");
        fs::create_dir_all(&sub).unwrap();
        let runner = NativeRunner::new();
        let req = ExecutionRequest {
            command: "pwd".to_string(),
            argv: vec![],
            cpu_affinity: vec![],
            cwd: sub.clone(),
            env: HashMap::new(),
            stdout_path: sub.join("out.log"),
            stderr_path: sub.join("err.log"),
            timeout: Duration::from_secs(5),
            termination_grace: Duration::from_secs(1),
            runtime_env: None,
        };
        let result = runner.execute(&req).unwrap();
        assert_eq!(result.outcome, Outcome::Exited(0));
        let stdout = read(&req.stdout_path);
        // The output should contain the path with spaces.
        assert!(stdout.contains("a b c"), "got: {stdout}");
    }

    #[test]
    fn environment_injection() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let mut req = make_request(&tmp, "echo $MY_VAR");
        req.env.insert("MY_VAR".to_string(), "injected".to_string());
        let result = runner.execute(&req).unwrap();

        assert_eq!(result.outcome, Outcome::Exited(0));
        assert_eq!(read(&req.stdout_path), "injected\n");
    }

    #[test]
    fn runtime_env_kiln_run_id() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let mut req = make_request(&tmp, "echo $KILN_RUN_ID");
        req.runtime_env = Some(RuntimeEnv {
            run_id: Some("run-abc".to_string()),
            run_dir: None,
        });
        let result = runner.execute(&req).unwrap();

        assert_eq!(result.outcome, Outcome::Exited(0));
        assert_eq!(read(&req.stdout_path), "run-abc\n");
    }

    #[test]
    fn runtime_env_kiln_run_dir() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let mut req = make_request(&tmp, "echo $KILN_RUN_DIR");
        req.runtime_env = Some(RuntimeEnv {
            run_id: Some("run-dir".to_string()),
            run_dir: Some(tmp.path().to_path_buf()),
        });
        let result = runner.execute(&req).unwrap();

        assert_eq!(result.outcome, Outcome::Exited(0));
        assert_eq!(read(&req.stdout_path).trim(), tmp.path().to_string_lossy());
    }

    #[test]
    fn timeout_terminates_process() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let mut req = make_request(&tmp, "sleep 60");
        req.timeout = Duration::from_millis(200);
        req.termination_grace = Duration::from_millis(200);

        let result = runner.execute(&req).unwrap();
        assert_eq!(result.outcome, Outcome::TimedOut);
    }

    #[test]
    fn descendant_surviving_grace_exit_is_killed() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();

        // The outer shell traps SIGTERM and exits immediately when the
        // group is signaled, while a backgrounded descendant ignores
        // SIGTERM and keeps looping. The descendant's pid is recorded
        // so the test can independently verify it is dead afterwards.
        let pid_file = tmp.path().join("descendant.pid");
        let command = format!(
            "trap 'exit 0' TERM; {{ trap '' TERM; while :; do sleep 0.1; done; }} & \
             echo $! > '{}'; wait",
            pid_file.display()
        );

        let mut req = make_request(&tmp, &command);
        req.timeout = Duration::from_millis(250);
        req.termination_grace = Duration::from_millis(600);

        let result = runner.execute(&req).unwrap();
        assert_eq!(result.outcome, Outcome::TimedOut);

        // The descendant must have registered itself before the timeout
        // fired; retry briefly to stay robust on slow machines.
        let deadline = Instant::now() + Duration::from_secs(3);
        let pid = loop {
            if let Ok(text) = fs::read_to_string(&pid_file)
                && let Ok(pid) = text.trim().parse::<i32>()
            {
                break pid;
            }
            assert!(
                Instant::now() < deadline,
                "descendant never wrote its pid to {}",
                pid_file.display()
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_ne!(pid, 0);
        assert_ne!(pid, result.pid, "pid file must record the descendant");

        // Hard assertion: the descendant is actually dead, not merely
        // quiet. kill(pid, 0) returns ESRCH only once it is gone
        // (zombies still answer until reaped, hence the poll).
        let gone_by = Instant::now() + Duration::from_secs(5);
        loop {
            match signal::kill(Pid::from_raw(pid), None::<Signal>) {
                Err(nix::errno::Errno::ESRCH) => break,
                Ok(()) | Err(_) => {
                    assert!(
                        Instant::now() < gone_by,
                        "descendant {pid} survived the timed-out run"
                    );
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }

    #[test]
    fn group_probe_reports_missing_group() {
        // A pgid far above any realistic pid_max must not exist.
        let phantom = i32::MAX - 1;
        assert!(!group_has_members(phantom).unwrap());
    }

    #[test]
    fn large_output_streams_to_files() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        // Generate ~1 MiB of output.
        let req = make_request(
            &tmp,
            "dd if=/dev/urandom bs=1024 count=1024 2>/dev/null | base64",
        );
        let result = runner.execute(&req).unwrap();
        assert_eq!(result.outcome, Outcome::Exited(0));

        let meta = fs::metadata(&req.stdout_path).unwrap();
        assert!(
            meta.len() > 100_000,
            "expected large output, got {} bytes",
            meta.len()
        );
    }

    #[test]
    fn stderr_with_large_output() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let req = make_request(
            &tmp,
            "for i in $(seq 1 5000); do echo \"line $i\" >&2; done",
        );
        let result = runner.execute(&req).unwrap();
        assert_eq!(result.outcome, Outcome::Exited(0));

        let meta = fs::metadata(&req.stderr_path).unwrap();
        assert!(
            meta.len() > 0,
            "stderr should have content, got {} bytes",
            meta.len()
        );
    }

    #[test]
    fn zero_timeout_rejected() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let mut req = make_request(&tmp, "echo hi");
        req.timeout = Duration::ZERO;

        let err = runner.execute(&req).unwrap_err();
        assert!(matches!(err, RunnerError::InvalidTimeout));
    }

    #[test]
    fn missing_cwd_rejected() {
        let runner = NativeRunner::new();
        let req = ExecutionRequest {
            command: "echo hi".to_string(),
            argv: vec![],
            cpu_affinity: vec![],
            cwd: "/nonexistent/path/xyz".into(),
            env: HashMap::new(),
            stdout_path: "/tmp/kiln_test_stdout".into(),
            stderr_path: "/tmp/kiln_test_stderr".into(),
            timeout: Duration::from_secs(5),
            termination_grace: Duration::from_secs(1),
            runtime_env: None,
        };

        let err = runner.execute(&req).unwrap_err();
        assert!(matches!(err, RunnerError::CwdMissing { .. }));
    }

    #[test]
    fn creates_output_parent_directories() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let req = ExecutionRequest {
            command: "echo ok".to_string(),
            argv: vec![],
            cpu_affinity: vec![],
            cwd: tmp.path().to_path_buf(),
            env: HashMap::new(),
            stdout_path: tmp.path().join("deep").join("nested").join("stdout.log"),
            stderr_path: tmp.path().join("deep").join("nested").join("stderr.log"),
            timeout: Duration::from_secs(5),
            termination_grace: Duration::from_secs(1),
            runtime_env: None,
        };

        let result = runner.execute(&req).unwrap();
        assert_eq!(result.outcome, Outcome::Exited(0));
        assert_eq!(read(&req.stdout_path), "ok\n");
    }

    struct TestObserver {
        observed_pid: std::sync::atomic::AtomicI32,
        observed_pgid: std::sync::atomic::AtomicI32,
    }

    impl TestObserver {
        fn new() -> Self {
            Self {
                observed_pid: std::sync::atomic::AtomicI32::new(0),
                observed_pgid: std::sync::atomic::AtomicI32::new(0),
            }
        }

        fn pid(&self) -> i32 {
            self.observed_pid.load(std::sync::atomic::Ordering::Relaxed)
        }

        fn pgid(&self) -> i32 {
            self.observed_pgid
                .load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    impl OnSpawn for TestObserver {
        fn on_spawn(&self, pid: i32, pgid: i32) -> Result<(), RunnerError> {
            self.observed_pid
                .store(pid, std::sync::atomic::Ordering::Relaxed);
            self.observed_pgid
                .store(pgid, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        }
    }

    #[test]
    fn on_spawn_callback_receives_pid_and_pgid() {
        let tmp = TempDir::new().unwrap();
        let runner = NativeRunner::new();
        let req = make_request(&tmp, "echo hi");
        let observer = TestObserver::new();

        let result = runner.execute_with_observer(&req, &observer).unwrap();
        assert_eq!(result.outcome, Outcome::Exited(0));
        assert_eq!(observer.pid(), result.pid);
        assert_eq!(observer.pgid(), result.process_group_id);
        // pgid should equal pid since we used process_group(0).
        assert_eq!(result.pid, result.process_group_id);
    }

    // -------------------------------------------------------------------
    // Launch handshake
    // -------------------------------------------------------------------

    /// Observer that records whether the script's side effect already
    /// happened at the moment it is invoked.
    struct HandshakeObserver {
        marker_path: PathBuf,
        launch_pid_path: PathBuf,
        marker_seen_during_spawn: std::sync::atomic::AtomicBool,
        launch_pid_seen_during_spawn: std::sync::atomic::AtomicBool,
        recorded_pid_matches: std::sync::atomic::AtomicBool,
    }

    impl HandshakeObserver {
        fn new(marker_path: PathBuf, launch_pid_path: PathBuf) -> Self {
            Self {
                marker_path,
                launch_pid_path,
                marker_seen_during_spawn: std::sync::atomic::AtomicBool::new(false),
                launch_pid_seen_during_spawn: std::sync::atomic::AtomicBool::new(false),
                recorded_pid_matches: std::sync::atomic::AtomicBool::new(false),
            }
        }
    }

    impl OnSpawn for HandshakeObserver {
        fn on_spawn(&self, pid: i32, _pgid: i32) -> Result<(), RunnerError> {
            self.marker_seen_during_spawn.store(
                self.marker_path.exists(),
                std::sync::atomic::Ordering::Relaxed,
            );
            self.launch_pid_seen_during_spawn.store(
                self.launch_pid_path.is_file(),
                std::sync::atomic::Ordering::Relaxed,
            );
            if let Ok(text) = std::fs::read_to_string(&self.launch_pid_path)
                && text
                    .split_whitespace()
                    .next()
                    .and_then(|part| part.parse().ok())
                    == Some(pid)
            {
                self.recorded_pid_matches
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            Ok(())
        }
    }

    struct RejectObserver;

    impl OnSpawn for RejectObserver {
        fn on_spawn(&self, _pid: i32, _pgid: i32) -> Result<(), RunnerError> {
            Err(RunnerError::SpawnPersistFailed {
                detail: "injected persistence failure".to_string(),
            })
        }
    }

    fn handshaken_request(tmp: &TempDir, command: &str) -> ExecutionRequest {
        ExecutionRequest {
            command: command.to_string(),
            argv: vec![],
            cpu_affinity: vec![],
            cwd: tmp.path().to_path_buf(),
            env: HashMap::new(),
            stdout_path: tmp.path().join("stdout.log"),
            stderr_path: tmp.path().join("stderr.log"),
            timeout: Duration::from_secs(10),
            termination_grace: Duration::from_secs(2),
            runtime_env: Some(RuntimeEnv {
                run_id: Some("run-handshake".to_string()),
                run_dir: Some(tmp.path().to_path_buf()),
            }),
        }
    }

    #[test]
    fn observer_failure_prevents_script_execution() {
        let tmp = TempDir::new().unwrap();
        let marker = tmp.path().join("must-not-exist");
        let request = handshaken_request(
            &tmp,
            &format!("printf side-effect > '{}'", marker.display()),
        );

        let error = NativeRunner::new()
            .execute_with_observer(&request, &RejectObserver)
            .unwrap_err();

        assert!(matches!(error, RunnerError::ObserverFailed { .. }));
        assert!(!marker.exists());
        assert!(!tmp.path().join("launch.pid").exists());
    }

    #[test]
    fn handshaken_exact_argv_preserves_argument_boundaries() {
        let tmp = TempDir::new().unwrap();
        let mut request = handshaken_request(&tmp, "unused");
        request.command.clear();
        request.argv = vec![
            "printf".to_string(),
            "[%s]".to_string(),
            "space and $shell".to_string(),
        ];

        let result = NativeRunner::new()
            .execute_with_observer(&request, &NoopOnSpawn)
            .unwrap();
        assert_eq!(result.outcome, Outcome::Exited(0));
        assert_eq!(read(&request.stdout_path), "[space and $shell]");
    }

    #[test]
    fn handshake_script_cannot_run_before_observer_returns() {
        let tmp = TempDir::new().unwrap();
        let marker = tmp.path().join("marker.txt");
        let launch_pid_path = tmp.path().join("launch.pid");
        let observer = HandshakeObserver::new(marker.clone(), launch_pid_path.clone());

        let result = NativeRunner::new()
            .execute_with_observer(
                &handshaken_request(&tmp, "echo started > marker.txt"),
                &observer,
            )
            .unwrap();
        assert_eq!(result.outcome, Outcome::Exited(0));

        // During on_spawn the script had not executed...
        assert!(
            !observer
                .marker_seen_during_spawn
                .load(std::sync::atomic::Ordering::Relaxed),
            "script side effect happened before the observer"
        );
        // ...launch.pid was durably observable...
        assert!(
            observer
                .launch_pid_seen_during_spawn
                .load(std::sync::atomic::Ordering::Relaxed),
            "launch.pid missing while the child was stopped"
        );
        assert!(
            observer
                .recorded_pid_matches
                .load(std::sync::atomic::Ordering::Relaxed),
            "launch.pid did not record the wrapper pid"
        );

        // ...and only after the full execution does the side effect exist.
        assert_eq!(
            fs::read_to_string(&marker).unwrap().trim(),
            "started",
            "script must have executed exactly once"
        );
        // Launch metadata is deliberately retained after a normal reap:
        // the engine removes it only after committing the run record.
        assert!(
            launch_pid_path.exists(),
            "launch.pid did not survive the reap"
        );
    }

    #[test]
    fn handshake_timeout_still_enforced_and_retains_launch_pid() {
        let tmp = TempDir::new().unwrap();
        let launch_pid_path = tmp.path().join("launch.pid");
        let mut req = handshaken_request(&tmp, "sleep 60");
        req.timeout = Duration::from_millis(200);
        req.termination_grace = Duration::from_millis(200);

        let result = NativeRunner::new().execute(&req).unwrap();
        assert_eq!(result.outcome, Outcome::TimedOut);
        assert!(
            launch_pid_path.exists(),
            "launch.pid did not survive a timeout reap"
        );
    }

    #[test]
    fn handshake_rejects_missing_run_dir() {
        let tmp = TempDir::new().unwrap();
        let mut req = make_request(&tmp, "echo hi");
        req.runtime_env = Some(RuntimeEnv {
            run_id: None,
            run_dir: Some(tmp.path().join("does-not-exist")),
        });

        let err = NativeRunner::new().execute(&req).unwrap_err();
        assert!(matches!(err, RunnerError::LaunchDirMissing { .. }));
    }

    #[test]
    fn handshake_wrapper_failure_surfaces_instead_of_running_script() {
        let tmp = TempDir::new().unwrap();
        let run_dir = tmp.path().join("run");
        fs::create_dir_all(&run_dir).unwrap();

        let marker = run_dir.join("marker.txt");
        let mut req = handshaken_request(&tmp, "echo started > marker.txt");
        req.cwd = run_dir.clone();
        req.stdout_path = run_dir.join("stdout.log");
        req.stderr_path = run_dir.join("stderr.log");
        req.runtime_env = Some(RuntimeEnv {
            run_id: Some("run-handshake".to_string()),
            run_dir: Some(run_dir.clone()),
        });

        // A directory parked at launch.pid: the wrapper's atomic rename
        // cannot replace it, so the wrapper must exit (code 98) before ever
        // execing the user script. Works for root and non-root alike.
        let launch_pid = run_dir.join("launch.pid");
        fs::create_dir_all(&launch_pid).unwrap();

        let err = NativeRunner::new().execute(&req).unwrap_err();

        match err {
            RunnerError::LauncherExitEarly { code, .. } => {
                assert_eq!(code, 96, "wrapper exit code for blocked launch.pid path");
            }
            other => panic!("expected LauncherExitEarly, got {other:?}"),
        }
        // The script never ran.
        assert!(!marker.exists());
    }
}
