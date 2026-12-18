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

use std::path::{Path, PathBuf};

use crate::env::Env;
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

fn overrides_git_dir(env: &Env) -> bool {
    env.vars
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("GIT_DIR") || k.eq_ignore_ascii_case("GIT_COMMON_DIR"))
}

fn resolve_git_dir(env: &Env, repo: &Path) -> Option<PathBuf> {
    if overrides_git_dir(env) || !repo.is_absolute() {
        return None;
    }
    let dot = repo.join(".git");
    let git = if dot.is_dir() {
        dot
    } else if dot.is_file() {
        let text = std::fs::read_to_string(&dot).ok()?;
        let target = text.strip_prefix("gitdir:")?.trim();
        repo.join(target)
    } else {
        return None;
    };
    git.join("HEAD")
        .is_file()
        .then(|| crate::os::canonical(&git).ok())
        .flatten()
}

/// Absolute git directory of `repo`, reading `.git` directly when possible.
pub fn git_dir(env: &Env, repo: &Path) -> Result<PathBuf> {
    if let Some(git) = resolve_git_dir(env, repo) {
        return Ok(git);
    }
    Ok(PathBuf::from(
        runner::out(
            env,
            repo,
            &["rev-parse", "--absolute-git-dir"],
            runner::Kind::Read,
        )?
        .trim(),
    ))
}

/// Absolute common git directory of `repo`, reading `.git` and `commondir` directly when possible.
pub fn git_common_dir(env: &Env, repo: &Path) -> Result<PathBuf> {
    if let Some(git) = resolve_git_dir(env, repo) {
        let common = match std::fs::read_to_string(git.join("commondir")) {
            Ok(text) => crate::os::canonical(&git.join(text.trim())).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(git),
            Err(_) => None,
        };
        if let Some(common) = common.filter(|p| p.is_dir()) {
            return Ok(common);
        }
    }
    Ok(PathBuf::from(
        runner::out(
            env,
            repo,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            runner::Kind::Read,
        )?
        .trim(),
    ))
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

    #[test]
    fn git_dir_and_common_dir_match_rev_parse_across_repo_layouts() {
        let sb = super::testutil::Sandbox::new();
        let main = sb.clone_pair("main");
        let sub = main.join("nested");
        std::fs::create_dir(&sub).unwrap();
        let wt = sb.path("wt");
        sb.git(
            &main,
            &["worktree", "add", "-qb", "wt", wt.to_str().unwrap()],
        );
        let env = sb.state.env();
        for path in [
            main.as_path(),
            sub.as_path(),
            wt.as_path(),
            &sb.path("origin.git"),
        ] {
            let want_git = crate::os::canonical(std::path::Path::new(
                &sb.git(path, &["rev-parse", "--absolute-git-dir"]),
            ))
            .unwrap();
            let want_common = crate::os::canonical(std::path::Path::new(&sb.git(
                path,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )))
            .unwrap();
            assert_eq!(
                crate::os::canonical(&super::git_dir(&env, path).unwrap()).unwrap(),
                want_git
            );
            assert_eq!(
                crate::os::canonical(&super::git_common_dir(&env, path).unwrap()).unwrap(),
                want_common
            );
        }
        let mut overridden = env;
        overridden.vars.push((
            "git_dir".into(),
            sb.path("origin.git").display().to_string(),
        ));
        assert!(super::overrides_git_dir(&overridden));
        overridden.vars.pop();
        overridden.vars.push((
            "GIT_DIR".into(),
            sb.path("origin.git").display().to_string(),
        ));
        assert_eq!(
            crate::os::canonical(&super::git_dir(&overridden, &main).unwrap()).unwrap(),
            crate::os::canonical(&sb.path("origin.git")).unwrap()
        );
    }
}
