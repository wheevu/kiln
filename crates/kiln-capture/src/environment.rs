use std::collections::BTreeMap;
use std::fs;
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

fn read_trimmed(path: &str) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn cpuinfo_value(field: &str) -> Option<String> {
    let cpuinfo = fs::read_to_string("/proc/cpuinfo").ok()?;
    cpuinfo.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == field).then(|| value.trim().to_string())
    })
}

fn linux_container() -> Option<String> {
    if std::path::Path::new("/.dockerenv").exists() {
        return Some("docker".to_string());
    }
    let cgroup = read_trimmed("/proc/1/cgroup")?;
    ["docker", "kubepods", "containerd", "podman", "lxc"]
        .into_iter()
        .find(|marker| cgroup.contains(marker))
        .map(str::to_string)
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

    let mut extra = BTreeMap::new();
    let cpu_model = if os == "Linux" {
        cpuinfo_value("model name").or_else(|| cpuinfo_value("Hardware"))
    } else {
        cmd_output("sysctl", &["-n", "machdep.cpu.brand_string"])
            .or_else(|| cmd_output("sysctl", &["-n", "hw.model"]))
    };
    extra.insert(
        "cpu_model".to_string(),
        cpu_model.unwrap_or_else(|| "unavailable".to_string()),
    );
    extra.insert(
        "microcode".to_string(),
        cpuinfo_value("microcode").unwrap_or_else(|| "unavailable".to_string()),
    );
    extra.insert(
        "kernel_cmdline".to_string(),
        read_trimmed("/proc/cmdline").unwrap_or_else(|| "unavailable".to_string()),
    );
    extra.insert(
        "cpu_governor".to_string(),
        read_trimmed("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
            .unwrap_or_else(|| "unavailable".to_string()),
    );
    let turbo = read_trimmed("/sys/devices/system/cpu/intel_pstate/no_turbo")
        .map(|value| if value == "0" { "enabled" } else { "disabled" }.to_string())
        .or_else(|| read_trimmed("/sys/devices/system/cpu/cpufreq/boost"));
    extra.insert(
        "turbo".to_string(),
        turbo.unwrap_or_else(|| "unavailable".to_string()),
    );
    extra.insert(
        "numa_nodes".to_string(),
        read_trimmed("/sys/devices/system/node/online")
            .unwrap_or_else(|| "unavailable".to_string()),
    );
    extra.insert(
        "virtualization".to_string(),
        cmd_output("systemd-detect-virt", &[]).unwrap_or_else(|| {
            if os == "Darwin" {
                "host-or-undetected".to_string()
            } else {
                "unavailable".to_string()
            }
        }),
    );
    extra.insert(
        "container".to_string(),
        linux_container().unwrap_or_else(|| "none-detected".to_string()),
    );

    Ok(EnvironmentSnapshot {
        os,
        kernel,
        arch,
        hostname,
        logical_cpus,
        total_ram_bytes,
        load_average,
        tools,
        extra,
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
        for key in [
            "cpu_model",
            "microcode",
            "kernel_cmdline",
            "cpu_governor",
            "turbo",
            "numa_nodes",
            "virtualization",
            "container",
        ] {
            assert!(env.extra.contains_key(key), "missing {key}");
        }
    }
}
