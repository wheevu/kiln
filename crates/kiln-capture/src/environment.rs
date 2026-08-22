use std::collections::BTreeMap;
use std::process::Command;

use kiln_core::EnvironmentSnapshot;

use crate::error::CaptureError;

/// Run a command, return trimmed stdout on success, None on failure.
fn cmd_output(cmd: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(cmd).args(args).output().ok()?;
    if output.status.success() {
        String::from_utf8(output.stdout)
            .ok()
            .map(|s| s.trim().to_string())
    } else {
        None
    }
}

/// Capture the runtime environment (macOS / Linux).
pub fn capture_environment() -> Result<EnvironmentSnapshot, CaptureError> {
    let os = cmd_output("uname", &["-s"]).unwrap_or_default();
    let kernel = cmd_output("uname", &["-r"]);
    let arch = cmd_output("uname", &["-m"]).unwrap_or_default();
    let hostname = cmd_output("hostname", &[]).unwrap_or_default();

    // Logical CPU count
    let logical_cpus = cmd_output("sysctl", &["-n", "hw.ncpu"])
        .or_else(|| cmd_output("nproc", &[]))
        .and_then(|s| s.parse().ok());

    // Total RAM in bytes
    let total_ram_bytes = cmd_output("sysctl", &["-n", "hw.memsize"])
        .and_then(|s| s.parse().ok())
        .or_else(|| {
            cmd_output("grep", &["MemTotal", "/proc/meminfo"]).and_then(|line| {
                line.split_whitespace()
                    .nth(1)?
                    .parse::<u64>()
                    .ok()
                    .map(|kb| kb * 1024)
            })
        });

    // Load average [1, 5, 15]
    let load_average = cmd_output("sysctl", &["-n", "vm.loadavg"])
        .or_else(|| cmd_output("cat", &["/proc/loadavg"]))
        .and_then(|s| {
            let vals: Vec<f64> = s
                .split_whitespace()
                .filter_map(|t| t.parse().ok())
                .collect();
            if vals.len() >= 3 {
                Some([vals[0], vals[1], vals[2]])
            } else {
                None
            }
        });

    // Tool versions: first line of --version, or "unavailable"
    let tool_specs: &[(&str, &[&str])] = &[
        ("git", &["git", "--version"]),
        ("rustc", &["rustc", "--version"]),
        ("cargo", &["cargo", "--version"]),
        ("cmake", &["cmake", "--version"]),
        ("clang", &["clang", "--version"]),
        ("gcc", &["gcc", "--version"]),
        ("nvcc", &["nvcc", "--version"]),
    ];

    let tools: BTreeMap<String, String> = tool_specs
        .iter()
        .map(|(name, cmd)| {
            let version =
                cmd_output(cmd[0], &cmd[1..]).unwrap_or_else(|| "unavailable".to_string());
            (name.to_string(), version)
        })
        .collect();

    Ok(EnvironmentSnapshot {
        os,
        kernel,
        arch,
        hostname,
        logical_cpus,
        total_ram_bytes,
        load_average,
        tools,
        extra: BTreeMap::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimum_fields_present() {
        let env = capture_environment().unwrap();
        assert!(!env.os.is_empty());
        assert!(env.kernel.is_some());
        assert!(!env.arch.is_empty());
        assert!(!env.hostname.is_empty());
        // At least git should be present and not "unavailable"
        assert!(env.tools.contains_key("git"));
        let git_val = &env.tools["git"];
        assert_ne!(git_val, "unavailable");
        // Tools for rustc/cargo present (may be unavailable in CI)
        assert!(env.tools.contains_key("rustc"));
        assert!(env.tools.contains_key("cargo"));
        // Optional numeric fields should be populated on real machines
        assert!(env.logical_cpus.is_some());
    }
}
