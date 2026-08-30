use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::Digest;

use kiln_core::GitState;

use crate::error::CaptureError;
use crate::hash;

/// Run a git command and return stdout without text normalization.
fn git_output_bytes(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, CaptureError> {
    let cmd_str = format!("git {}", args.join(" "));
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| CaptureError::GitCommand {
            command: cmd_str.clone(),
            stderr: e.to_string(),
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        return Err(CaptureError::GitCommand {
            command: cmd_str,
            stderr,
        });
    }

    Ok(output.stdout)
}

/// Run a git command in the given directory and return trimmed UTF-8 stdout.
fn git_output(cwd: &Path, args: &[&str]) -> Result<String, CaptureError> {
    let cmd_str = format!("git {}", args.join(" "));
    String::from_utf8(git_output_bytes(cwd, args)?)
        .map(|s| s.trim().to_string())
        .map_err(|e| CaptureError::GitCommand {
            command: cmd_str,
            stderr: format!("non-UTF-8 output: {e}"),
        })
}

/// Run a git command, returning None on failure (command error or non-UTF-8).
fn git_output_opt(cwd: &Path, args: &[&str]) -> Option<String> {
    git_output(cwd, args).ok()
}

/// Remove embedded credentials from a remote URL.
/// SSH-style URLs (git@host:path) that can't be parsed are returned as-is
/// since they don't embed credentials in the userinfo component.
fn sanitize_remote_url(raw: &str) -> Option<String> {
    let parsed = match url::Url::parse(raw) {
        Ok(u) => u,
        Err(_) => return Some(raw.to_string()),
    };
    if parsed.username().is_empty() && parsed.password().is_none() {
        return Some(raw.to_string());
    }
    let mut sanitized = parsed.clone();
    let _ = sanitized.set_username("");
    let _ = sanitized.set_password(None);
    Some(sanitized.to_string())
}

/// Fingerprint untracked files deterministically.
///
/// The hash covers, for every path in `rels` (sorted, relative to `root`):
/// the length-prefixed relative path, then either a symlink marker plus the
/// length-prefixed link target bytes (never following the link), or a file
/// marker plus the length-prefixed content size and the streamed content.
/// Paths and contents are folded into the digest only; nothing is stored.
fn untracked_fingerprint(root: &Path, rels: &[String]) -> Result<String, CaptureError> {
    let mut hasher = sha2::Sha256::new();
    for rel in rels {
        let abs = root.join(rel);
        let meta = fs::symlink_metadata(&abs).map_err(|e| CaptureError::UntrackedIo {
            path: abs.clone(),
            source: e,
        })?;

        hasher.update((rel.len() as u64).to_be_bytes());
        hasher.update(rel.as_bytes());

        if meta.file_type().is_symlink() {
            let target = fs::read_link(&abs).map_err(|e| CaptureError::UntrackedIo {
                path: abs.clone(),
                source: e,
            })?;
            let target_bytes = target.as_os_str().as_encoded_bytes();
            hasher.update(b"L");
            hasher.update((target_bytes.len() as u64).to_be_bytes());
            hasher.update(target_bytes);
        } else {
            hasher.update(b"F");
            hasher.update(meta.len().to_be_bytes());

            let mut file = fs::File::open(&abs).map_err(|e| CaptureError::UntrackedIo {
                path: abs.clone(),
                source: e,
            })?;
            let mut buf = [0u8; 8192];
            loop {
                let n = file.read(&mut buf).map_err(|e| CaptureError::UntrackedIo {
                    path: abs.clone(),
                    source: e,
                })?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
        }
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Capture git provenance from the working directory.
///
/// Does not modify git state. Returns explicit errors on failures.
/// A repo with no commit returns `commit: None` and `branch: None`.
pub fn capture_git(cwd: &Path) -> Result<GitState, CaptureError> {
    // 1. Repository root
    let root_str = git_output(cwd, &["rev-parse", "--show-toplevel"])?;
    let repository_root = PathBuf::from(root_str);

    // 2. HEAD commit (fails if no commit yet)
    let commit = git_output_opt(&repository_root, &["rev-parse", "HEAD"]);

    // 3. Branch (fails if detached or no commit)
    let branch = git_output_opt(&repository_root, &["symbolic-ref", "--short", "HEAD"]);

    // 4. Remote URL, sanitized
    let remote_url = git_output_opt(&repository_root, &["remote", "get-url", "origin"])
        .and_then(|raw| sanitize_remote_url(&raw));

    // 5. Untracked files: raw NUL-separated listing so whitespace in names is
    // preserved. Kiln-owned `.kiln` output never contributes to source state.
    // individually (no directory collapsing) and hashed deterministically.
    let untracked_raw = git_output_bytes(
        &repository_root,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )?;
    let mut untracked = Vec::new();
    for raw_path in untracked_raw
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        let path =
            String::from_utf8(raw_path.to_vec()).map_err(|error| CaptureError::GitCommand {
                command: "git ls-files -z --others --exclude-standard".to_string(),
                stderr: format!("non-UTF-8 path: {error}"),
            })?;
        if path != ".kiln" && !path.starts_with(".kiln/") {
            untracked.push(path);
        }
    }
    untracked.sort();
    let untracked_count = untracked.len() as u64;
    let untracked_sha256 = if untracked.is_empty() {
        None
    } else {
        Some(untracked_fingerprint(&repository_root, &untracked)?)
    };

    // 6. Diff hash: exact bytes from `git diff --binary HEAD`.
    let tracked_diff = if commit.is_some() {
        git_output_bytes(&repository_root, &["diff", "--binary", "HEAD"]).ok()
    } else {
        None
    };
    let tracked_diff_sha256 = tracked_diff
        .as_ref()
        .filter(|diff| !diff.is_empty())
        .map(|diff| hash::sha256_bytes(diff));
    let dirty = tracked_diff_sha256.is_some() || !untracked.is_empty();

    // 7. Submodule status hash
    let submodule_status =
        git_output_opt(&repository_root, &["submodule", "status", "--recursive"]);
    let submodule_state_sha256 = submodule_status
        .as_ref()
        .map(|status| hash::sha256_bytes(status.as_bytes()));
    let submodules = submodule_status
        .as_deref()
        .map(parse_submodules)
        .unwrap_or_default();
    let worktree_state_sha256 =
        git_output_opt(&repository_root, &["worktree", "list", "--porcelain"])
            .map(|state| hash::sha256_bytes(state.as_bytes()));

    Ok(GitState {
        repository_root,
        remote_url,
        commit,
        branch,
        dirty,
        tracked_diff_sha256,
        untracked_count,
        untracked_sha256,
        submodule_state_sha256,
        submodules,
        worktree_state_sha256,
    })
}

fn parse_submodules(status: &str) -> BTreeMap<String, String> {
    status
        .lines()
        .filter_map(|line| {
            let mut fields = line
                .trim_start_matches([' ', '-', '+', 'U'])
                .split_whitespace();
            let commit = fields.next()?;
            let path = fields.next()?;
            Some((path.to_string(), commit.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn git_init() -> TempDir {
        let tmp = TempDir::new().unwrap();
        Command::new("git")
            .args(["init", tmp.path().to_str().unwrap()])
            .output()
            .unwrap();
        tmp
    }

    fn git_commit(tmp: &TempDir, msg: &str) {
        let p = tmp.path();
        Command::new("git")
            .args(["add", "."])
            .current_dir(p)
            .output()
            .unwrap();
        Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@test.com",
                "commit",
                "-m",
                msg,
            ])
            .current_dir(p)
            .output()
            .unwrap();
    }

    #[test]
    fn clean_repo() {
        let tmp = git_init();
        std::fs::write(tmp.path().join("file.txt"), "hello").unwrap();
        git_commit(&tmp, "init");

        let state = capture_git(tmp.path()).unwrap();
        assert!(state.repository_root.exists());
        assert!(state.commit.is_some());
        assert!(state.branch.is_some());
        assert!(!state.dirty);
        assert_eq!(state.untracked_count, 0);
        assert!(state.untracked_sha256.is_none());
        assert!(state.tracked_diff_sha256.is_none());
    }

    #[test]
    fn dirty_repo() {
        let tmp = git_init();
        std::fs::write(tmp.path().join("file.txt"), "hello").unwrap();
        git_commit(&tmp, "init");

        // Modify tracked file
        std::fs::write(tmp.path().join("file.txt"), "changed").unwrap();

        let state = capture_git(tmp.path()).unwrap();
        assert!(state.dirty);
        assert!(state.tracked_diff_sha256.is_some());
    }

    #[test]
    fn untracked_count() {
        let tmp = git_init();
        std::fs::write(tmp.path().join("file.txt"), "hello").unwrap();
        git_commit(&tmp, "init");

        // Add untracked files
        std::fs::write(tmp.path().join("a.txt"), "a").unwrap();
        std::fs::write(tmp.path().join("b.txt"), "b").unwrap();

        let state = capture_git(tmp.path()).unwrap();
        assert_eq!(state.untracked_count, 2);
    }

    #[test]
    fn untracked_fingerprint_is_deterministic_and_content_bound() {
        let tmp = git_init();
        std::fs::write(tmp.path().join("file.txt"), "hello").unwrap();
        git_commit(&tmp, "init");

        std::fs::write(tmp.path().join("a.txt"), "version-1").unwrap();

        let first = capture_git(tmp.path()).unwrap();
        let Some(h1a) = first.untracked_sha256.clone() else {
            panic!("untracked file must produce a fingerprint");
        };
        let c1 = first.untracked_count;
        assert_eq!(c1, 1);

        // Same state again: identical fingerprint.
        let second = capture_git(tmp.path()).unwrap();
        assert_eq!(second.untracked_sha256.as_deref(), Some(h1a.as_str()));

        // Content changes while the count stays the same: fingerprint moves.
        std::fs::write(tmp.path().join("a.txt"), "version-2").unwrap();
        let third = capture_git(tmp.path()).unwrap();
        assert_eq!(third.untracked_count, c1, "count must not change");
        assert_ne!(third.untracked_sha256.as_deref(), Some(h1a.as_str()));

        // Adding a file with the same content as another must still differ
        // from a single-file tree: paths are folded into the hash.
        std::fs::write(tmp.path().join("b.txt"), "version-2").unwrap();
        let fourth = capture_git(tmp.path()).unwrap();
        assert_eq!(fourth.untracked_count, 2);
        assert_ne!(fourth.untracked_sha256, third.untracked_sha256);
    }

    #[test]
    fn untracked_names_with_leading_spaces_remain_distinct() {
        let tmp = git_init();
        std::fs::write(tmp.path().join("tracked.txt"), "tracked").unwrap();
        git_commit(&tmp, "init");
        std::fs::write(tmp.path().join(" a"), "leading").unwrap();
        std::fs::write(tmp.path().join("a"), "plain").unwrap();

        let before = capture_git(tmp.path()).unwrap();
        assert_eq!(before.untracked_count, 2);
        std::fs::write(tmp.path().join(" a"), "changed").unwrap();
        let after = capture_git(tmp.path()).unwrap();

        assert_eq!(after.untracked_count, 2);
        assert_ne!(before.untracked_sha256, after.untracked_sha256);
    }

    #[test]
    fn kiln_output_is_excluded_from_source_fingerprint() {
        let tmp = git_init();
        std::fs::write(tmp.path().join("tracked.txt"), "tracked").unwrap();
        git_commit(&tmp, "init");
        let before = capture_git(tmp.path()).unwrap();

        std::fs::create_dir_all(tmp.path().join(".kiln/experiments/example")).unwrap();
        std::fs::write(tmp.path().join(".kiln/experiments/example/plan.json"), "{}").unwrap();
        let after = capture_git(tmp.path()).unwrap();

        assert_eq!(before.dirty, after.dirty);
        assert_eq!(before.untracked_count, after.untracked_count);
        assert_eq!(before.untracked_sha256, after.untracked_sha256);
    }

    #[cfg(unix)]
    #[test]
    fn untracked_symlink_hashes_target_bytes_without_following() {
        let tmp = git_init();
        std::fs::write(tmp.path().join("file.txt"), "hello").unwrap();

        // Targets are tracked, so their content lives under
        // tracked_diff_sha256 and cannot pollute the untracked fingerprint.
        let target_a = tmp.path().join("target-a.txt");
        std::fs::write(&target_a, "shared content").unwrap();
        let target_b = tmp.path().join("target-b.txt");
        std::fs::write(&target_b, "shared content").unwrap();
        Command::new("git")
            .args(["add", "."])
            .current_dir(tmp.path())
            .output()
            .unwrap();
        Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@test.com",
                "commit",
                "-m",
                "targets",
            ])
            .current_dir(tmp.path())
            .output()
            .unwrap();

        // The only untracked entry is the symlink itself.
        let link = tmp.path().join("link.txt");
        std::os::unix::fs::symlink("target-a.txt", &link).unwrap();

        let state = capture_git(tmp.path()).unwrap();
        assert_eq!(state.untracked_count, 1);
        let h1 = state
            .untracked_sha256
            .expect("symlink must be fingerprinted");

        // Changing the TARGET'S content must not move the hash: only the
        // link's own target bytes are hashed, never through the link.
        std::fs::write(&target_a, "rewritten content").unwrap();
        let after_content_change = capture_git(tmp.path()).unwrap();
        assert_eq!(
            after_content_change.untracked_sha256.as_deref(),
            Some(h1.as_str()),
            "fingerprint must not depend on symlink target content"
        );

        // Retargeting the link changes the hashed target bytes.
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("target-b.txt", &link).unwrap();
        let retargeted = capture_git(tmp.path()).unwrap();
        assert_ne!(retargeted.untracked_sha256.as_deref(), Some(h1.as_str()));
    }

    #[test]
    fn credential_redaction() {
        let good = sanitize_remote_url("https://user:secret@github.com/r.git");
        assert_eq!(good.as_deref(), Some("https://github.com/r.git"));

        let clean = sanitize_remote_url("https://github.com/r.git");
        assert_eq!(clean.as_deref(), Some("https://github.com/r.git"));

        let ssh = sanitize_remote_url("git@github.com:user/repo.git");
        assert_eq!(ssh.as_deref(), Some("git@github.com:user/repo.git"));
    }

    #[test]
    fn no_commit_repo() {
        let tmp = git_init();
        let state = capture_git(tmp.path()).unwrap();
        assert!(state.commit.is_none());
        // branch may or may not be set depending on git version;
        // the key invariant is no panic and commit is None.
        assert!(!state.dirty);
    }
}
