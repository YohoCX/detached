//! What becomes of a tree when its run ends.

use std::path::Path;

use super::super::record::Event;
use super::remove;
use crate::env::Env;
use crate::error::Result;
use crate::git::runner::{Kind, out};
use crate::git::{locked, worktree};
use crate::state::AppState;

/// What a run's end leaves of a finder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Left {
    /// No commits and no changes: worktree and branch removed.
    Nothing,
    /// Commits and a clean tree: the branch kept.
    Branch,
    /// Work that is not on the branch: the worktree and the branch kept.
    Dirty,
}

/// A finder's tree at the run's end, against the subject's `sha`.
pub fn finish(core: &AppState, repo: &Path, path: &Path, branch: &str, sha: &str) -> Result<Left> {
    let env = core.env();
    if ahead(&env, path, branch)? {
        return Ok(Left::Dirty);
    }
    let tip = worktree::sha(&env, path, &format!("refs/heads/{branch}"))?;
    remove(core, repo, path)?;
    if tip != sha {
        return Ok(Left::Branch);
    }
    locked(core, repo, || {
        worktree::hookless(&env, repo, &["branch", "-D", branch])
    })?;
    Ok(Left::Nothing)
}

/// `finish`, as the event that says what stays; a tree that cannot be read stays as it is.
pub fn leave(
    core: &AppState,
    repo: &Path,
    (path, participant): (&Path, &str),
    branch: &str,
    sha: &str,
) -> Option<Event> {
    let left = finish(core, repo, path, branch, sha).unwrap_or_else(|e| {
        crate::logger::warn("council", format!("{branch} stays: {e}"));
        Left::Dirty
    });
    (left != Left::Nothing).then(|| Event::Kept {
        participant: participant.into(),
        branch: branch.into(),
        dirty: left == Left::Dirty,
    })
}

/// Whether a finder's tree has edits, or commits on a detached HEAD, that its branch does not.
pub(super) fn ahead(env: &Env, tree: &Path, branch: &str) -> Result<bool> {
    let read = |args: &[&str]| out(env, tree, args, Kind::Read);
    let branch = format!("refs/heads/{branch}");
    let edits = read(&["status", "--porcelain", "--untracked-files=all"])?;
    Ok(!edits.trim().is_empty()
        || read(&["rev-list", "--count", "HEAD", "--not", &branch])?.trim() != "0")
}
