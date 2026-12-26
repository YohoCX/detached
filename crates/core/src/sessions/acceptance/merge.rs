use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Commit, ancestor, base_sha, clean};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::{status, worktree};
use crate::sessions::ComparisonBase;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Merge {
    NoCommits,
    AlreadyMerged,
    FastForward { head: String, tree: Option<PathBuf> },
    Rebase { head: String, tree: Option<PathBuf> },
}

pub(super) fn merge_preview(
    env: &Env,
    repo: &Path,
    commit: &Commit,
    base: &ComparisonBase,
    target: &str,
) -> Result<Merge> {
    if !commit.clean {
        return Err(Error::Other(
            "Commit or stash the session worktree's changes first.".into(),
        ));
    }
    if target == commit.branch {
        return Err(Error::Other("The worktree is on the target branch.".into()));
    }
    let head = worktree::sha(env, repo, &format!("refs/heads/{target}"))?;
    if ancestor(env, repo, &commit.sha, &head)? {
        return Ok(Merge::AlreadyMerged);
    }
    let base = base_sha(base)?;
    let ff = ancestor(env, repo, &head, &commit.sha)?;
    if !ancestor(env, repo, base, &head)? || (!ff && !ancestor(env, repo, base, &commit.sha)?) {
        return Err(Error::Other(format!(
            "{target} cannot fast-forward to this commit."
        )));
    }
    let tree = worktree::all_linked(env, repo)?
        .into_iter()
        .find(|t| t.branch.as_deref() == Some(target))
        .map(|t| t.path);
    if let Some(tree) = &tree {
        require_clean_target(env, tree, target, &head)?;
    }
    Ok(if ff {
        Merge::FastForward { head, tree }
    } else {
        Merge::Rebase { head, tree }
    })
}

pub(super) fn require_clean_target(env: &Env, tree: &Path, branch: &str, head: &str) -> Result<()> {
    let st = status::status(env, tree)?;
    let stands = st.branch.as_deref() == Some(branch) && st.head.as_deref() == Some(head);
    let why = match clean(&st) {
        true if stands => return Ok(()),
        true => "has just moved. Try again",
        false => "has changes that are not committed. Commit or stash them first",
    };
    Err(Error::Other(format!("{branch} {why}")))
}
