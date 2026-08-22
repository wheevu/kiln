use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("git command `{command}` failed: {stderr}")]
    GitCommand { command: String, stderr: String },

    #[error("not a git repository: {0}")]
    GitNotRepository(PathBuf),

    #[error("no kiln_metrics found in {0}")]
    MetricMissing(PathBuf),

    #[error("metric line is not a JSON object: {detail}")]
    MetricNotObject { detail: String },

    #[error("metric '{name}' missing required key '{key}'")]
    MetricMissingKey { name: String, key: String },

    #[error("metric '{name}' has invalid value: {detail}")]
    MetricInvalidValue { name: String, detail: String },

    #[error("duplicate metric name: {0}")]
    MetricDuplicateName(String),

    #[error("source not found: {0}")]
    ArtifactSourceNotFound(PathBuf),

    #[error("source is not a regular file: {0}")]
    ArtifactNotFile(PathBuf),

    #[error("source is a symlink (rejected): {0}")]
    ArtifactSymlink(PathBuf),

    #[error("destination path component is not a directory: {0}")]
    ArtifactNotDirectory(PathBuf),

    #[error("path escapes allowed root: {0}")]
    ArtifactTraversal(PathBuf),

    #[error("destination already exists: {0}")]
    ArtifactDestinationExists(PathBuf),

    #[error("I/O error for {path}: {source}")]
    ArtifactIo {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("I/O error hashing untracked file {path}: {source}")]
    UntrackedIo {
        path: PathBuf,
        source: std::io::Error,
    },
}
