use std::path::Path;

use super::ancestor;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{Kind, out};
use crate::git::worktree;
use crate::state::Cancel;

/// The commit `source` becomes on top of `head`, made in a worktree of its own.
pub(super) fn prepare(
    env: &Env,
    repo: &Path,
    source: &str,
    head: &str,
    cancel: &Cancel,
) -> Result<String> {
    let tmp = tempfile::tempdir()?;
    let path = tmp
        .path()
        .to_str()
        .ok_or_else(|| Error::Other("Invalid temporary worktree path.".into()))?;
    worktree::hookless(
        env,
        repo,
        &["worktree", "add", "--detach", "-q", "--", path, source],
    )?;
    let result = (|| {
        worktree::cancelled(cancel)?;
        if let Err(error) = worktree::hookless(
            env,
            tmp.path(),
            &[
                "-c",
                "rerere.enabled=false",
                "-c",
                "notes.rewrite.rebase=false",
                // Not `--no-update-refs`, which git before 2.38 refuses.
                "-c",
                "rebase.updateRefs=false",
                "rebase",
                "--no-autosquash",
                "--no-autostash",
                "--no-gpg-sign",
                "--rebase-merges",
                "--no-fork-point",
                head,
            ],
        ) {
            let conflicts = out(
                env,
                tmp.path(),
                &["diff", "--name-only", "--diff-filter=U"],
                Kind::Read,
            )?;
            if conflicts.is_empty() {
                return Err(error);
            }
            return Err(Error::Other(format!(
                "Rebase conflict in {}. Resolve it on the session branch and review again.",
                conflicts.lines().collect::<Vec<_>>().join(", ")
            )));
        }
        let sha = worktree::sha(env, tmp.path(), "HEAD")?;
        if !ancestor(env, repo, head, &sha)? {
            return Err(Error::Other(
                "Rebased commits do not extend the reviewed target.".into(),
            ));
        }
        Ok(sha)
    })();
    worktree::hookless(env, repo, &["worktree", "remove", "--force", "--", path])?;
    result
}
