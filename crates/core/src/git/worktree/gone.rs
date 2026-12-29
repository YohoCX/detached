//! What a worktree whose folder is gone still holds: its folder's name and its branch.

use std::fs;
use std::path::{Path, PathBuf};

use super::{check_destination, hookless, linked};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::locked_common;
use crate::state::AppState;

/// Renames what is left in the folder of a worktree that is gone, so that a new one fits there.
pub(crate) fn put_aside(path: &Path) -> Result<Option<PathBuf>> {
    let there = |p: &Path| fs::symlink_metadata(p).is_ok();
    // An empty folder just goes.
    if !there(path) || fs::remove_dir(path).is_ok() {
        return Ok(None);
    }
    if there(&path.join(".git")) {
        check_destination(path)?;
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let aside = (1..)
        .map(|n| match n {
            1 => path.with_file_name(format!("{name}.left")),
            n => path.with_file_name(format!("{name}.left-{n}")),
        })
        .find(|p| !there(p))
        .expect("a free name");
    fs::rename(path, &aside)
        .map_err(|e| Error::Other(format!("{} is in the way: {e}", path.display())))?;
    Ok(Some(aside))
}

/// The gone worktree that git still counts `branch` as checked out in.
pub(crate) fn gone_holder(env: &Env, repo: &Path, branch: &str) -> Result<Option<PathBuf>> {
    let trees = linked(env, repo)?.into_iter();
    let mut gone = trees.filter(|t| t.is_gone() && t.branch.as_deref() == Some(branch));
    Ok(gone.next().map(|t| t.path))
}

/// Makes git forget a worktree whose folder is gone; its branch stays.
pub(crate) fn forget(state: &AppState, repo: &Path, path: &Path) -> Result<()> {
    let (env, path) = (state.env(), path.to_string_lossy());
    locked_common(state, repo, || {
        hookless(&env, repo, &["worktree", "remove", "--", &path])
    })
}
