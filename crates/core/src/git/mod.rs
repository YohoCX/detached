pub mod branches;
pub mod checkout;
#[cfg(all(test, unix))]
mod cred_tests;
pub mod diff;
pub mod discovery;
pub mod files;
pub mod graph;
pub mod log;
pub mod patch;
pub mod pull;
pub mod remotes;
pub mod runner;
pub mod snapshot;
pub mod status;
#[cfg(any(test, feature = "testutil"))]
pub mod testutil;
pub mod worktree;

use std::path::Path;

use crate::error::Result;
use crate::state::AppState;

pub const ALLOW_PROTOCOL: &str = "GIT_ALLOW_PROTOCOL";

/// Rejects a leading `-`, which git would read as an option (`git branch -D`).
pub fn arg(s: &str) -> Result<&str> {
    if s.is_empty() || s.starts_with('-') {
        return Err(crate::error::Error::Other(format!("invalid name: {s:?}")));
    }
    Ok(s)
}

pub fn locked<T>(state: &AppState, repo: &Path, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let lock = state.locks.get(repo);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

pub fn error_summary(stderr: &str) -> String {
    for line in stderr.lines().map(str::trim) {
        let line = ["fatal: ", "error: "]
            .into_iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .unwrap_or(line);
        let lower = line.to_ascii_lowercase();
        if lower.contains("authentication failed") {
            return "authentication failed".into();
        }
        if lower.contains("does not appear to be a git repository")
            || lower.contains("could not read from remote repository")
            || lower.starts_with("unable to access ")
            || lower.contains("could not resolve host")
            || (lower.starts_with("repository ") && lower.ends_with(" not found"))
        {
            return "the remote is unreachable".into();
        }
        if !line.is_empty()
            && !line.starts_with("hint:")
            && !line.starts_with("remote:")
            && !line.contains("://")
            && !line
                .split(|c: char| c.is_whitespace() || "'\"(`[=<".contains(c))
                .any(|part| {
                    part.starts_with('/')
                        || part.starts_with('\\')
                        || matches!(part.as_bytes(), [_, b':', b'/' | b'\\', ..])
                })
        {
            return line.chars().take(160).collect();
        }
    }
    "See Events for details".into()
}

#[cfg(test)]
mod tests {
    use super::error_summary;

    #[test]
    fn git_error_summaries_skip_paths_and_keep_the_reason() {
        assert_eq!(
            error_summary(
                "fatal: '/private/tmp/bare/repo.git' does not appear to be a git repository"
            ),
            "the remote is unreachable"
        );
        assert_eq!(
            error_summary("error: hook at /tmp/checkout hook failed\nfatal: permission denied"),
            "permission denied"
        );
    }
}
