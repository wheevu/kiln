use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

use crate::error::CaptureError;

/// SHA-256 of bytes, lowercase hex.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// SHA-256 of file contents (streamed), lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String, CaptureError> {
    let mut file = std::fs::File::open(path).map_err(|e| CaptureError::ArtifactIo {
        path: path.to_path_buf(),
        source: e,
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf).map_err(|e| CaptureError::ArtifactIo {
            path: path.to_path_buf(),
            source: e,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}
