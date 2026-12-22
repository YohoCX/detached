//! Sending the session's commits to their server.

use std::path::Path;

use super::{Commit, Outcome};
use crate::error::{Error, Result};
use crate::git::runner::{Kind, out};
use crate::git::{self, remotes, worktree};
use crate::sessions::Job;
use crate::state::AppState;
use crate::types::CreateMr;
use crate::{api, forge};

pub(super) fn publish(
    core: &AppState,
    path: &str,
    commit: &Commit,
    target: &str,
    title: &str,
    job: &Job<'_>,
) -> Result<Outcome> {
    let env = core.env();
    let checkout = Path::new(path);
    let (remote, branch, track) = forge::push_source(core, checkout, &commit.branch, target)?;
    let remote = git::arg(&remote)?;
    let urls = out(
        &env,
        checkout,
        &["remote", "get-url", "--push", "--all", remote],
        Kind::Read,
    )?;
    if urls.lines().count() != 1 {
        return Err(Error::Other(
            "The source remote must have one push URL.".into(),
        ));
    }
    let hook = if remotes::lfs_in_play(&env, checkout, &commit.sha)? {
        if !crate::council::marks::checkout(core, checkout)?.trusted {
            return Err(Error::Other(
                "Trust this checkout before running its Git LFS push hook.".into(),
            ));
        }
        "--verify"
    } else {
        "--no-verify"
    };
    let tracking = format!("refs/remotes/{remote}/{branch}");
    let dest = format!("{}:refs/heads/{branch}", commit.sha);
    worktree::cancelled(job.cancel)?;
    remotes::network(
        core,
        checkout,
        &[
            "push",
            hook,
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            remote,
            &dest,
        ],
        Some(remote),
        job.cancel,
        job.progress,
    )?;
    let mr = || {
        worktree::cancelled(job.cancel)?;
        if track {
            worktree::hookless(
                &env,
                checkout,
                &["branch", "--set-upstream-to", &tracking, &commit.branch],
            )?;
        }
        if worktree::sha(&env, checkout, "HEAD")? != commit.sha
            || forge::push_source(core, checkout, &commit.branch, target)?
                != (remote.into(), branch, false)
        {
            return Err(Error::Other(
                "The checked-out commit or its push branch changed.".into(),
            ));
        }
        if let Some(mr) = api::current_mr(core, path)? {
            return if mr.target_branch == target {
                Ok(mr)
            } else {
                Err(Error::Other(format!(
                    "An MR for this branch already targets {}.",
                    mr.target_branch
                )))
            };
        }
        worktree::cancelled(job.cancel)?;
        api::create_mr(
            core,
            path,
            &CreateMr {
                title: title.into(),
                description: String::new(),
                target_branch: target.into(),
                draft: false,
            },
        )
    };
    Ok(Outcome::Published(
        mr().map(Box::new).map_err(|e| e.to_string()),
    ))
}
