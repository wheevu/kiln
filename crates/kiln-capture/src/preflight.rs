use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{CaptureError, capture_environment};

/// Checks recorded before a campaign can execute.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PreflightReport {
    pub schema: String,
    pub available_disk_bytes: u64,
    pub required_disk_bytes: u64,
    pub logical_cpus: Option<usize>,
    pub requested_cpu_sets: Vec<Vec<usize>>,
    pub environment: kiln_core::EnvironmentSnapshot,
}

/// Verify the campaign root, free space, and requested logical CPU IDs.
pub fn run_preflight(
    root: &Path,
    required_disk_bytes: u64,
    cpu_sets: &[Vec<usize>],
) -> Result<PreflightReport, CaptureError> {
    if !root.is_dir() {
        return Err(CaptureError::PreflightRoot(root.to_path_buf()));
    }

    tempfile::Builder::new()
        .prefix(".kiln-preflight-")
        .tempfile_in(root)
        .map_err(|source| CaptureError::PreflightWrite {
            path: root.to_path_buf(),
            source,
        })?;

    let available_disk_bytes =
        fs2::available_space(root).map_err(|source| CaptureError::PreflightWrite {
            path: root.to_path_buf(),
            source,
        })?;
    if available_disk_bytes < required_disk_bytes {
        return Err(CaptureError::PreflightDisk {
            path: root.to_path_buf(),
            available: available_disk_bytes,
            required: required_disk_bytes,
        });
    }

    let environment = capture_environment()?;
    let logical_cpus = environment.logical_cpus;
    if let Some(count) = logical_cpus {
        let count = count as usize;
        for cpu in cpu_sets.iter().flatten() {
            if *cpu >= count {
                return Err(CaptureError::PreflightCpu {
                    cpu: *cpu,
                    logical_cpus: count,
                });
            }
        }
    }

    Ok(PreflightReport {
        schema: "kiln/preflight/v1".to_string(),
        available_disk_bytes,
        required_disk_bytes,
        logical_cpus,
        requested_cpu_sets: cpu_sets.to_vec(),
        environment,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_environment_and_disk_space() {
        let temp = tempfile::tempdir().unwrap();
        let report = run_preflight(temp.path(), 1, &[]).unwrap();
        assert_eq!(report.schema, "kiln/preflight/v1");
        assert!(report.available_disk_bytes > 0);
        assert!(!report.environment.os.is_empty());
    }

    #[test]
    fn rejects_impossible_disk_requirement() {
        let temp = tempfile::tempdir().unwrap();
        let error = run_preflight(temp.path(), u64::MAX, &[]).unwrap_err();
        assert!(matches!(error, CaptureError::PreflightDisk { .. }));
    }
}
