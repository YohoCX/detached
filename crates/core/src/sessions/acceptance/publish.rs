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

/// Sends `sha` to `branch` of `remote`, only forward.
fn send(
    core: &AppState,
    checkout: &Path,
    sha: &str,
    remote: &str,
    branch: &str,
    job: &Job<'_>,
) -> Result<()> {
    let env = core.env();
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
    let hook = if remotes::lfs_in_play(&env, checkout, sha)? {
        crate::council::marks::require(core, checkout)?;
        "--verify"
    } else {
        "--no-verify"
    };
    let dest = format!("{sha}:refs/heads/{branch}");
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
    Ok(())
}

/// Sends the local `target` of `repo` to the branch it follows.
pub(super) fn push(core: &AppState, repo: &Path, target: &str, job: &Job<'_>) -> Result<Outcome> {
    let env = core.env();
    let local = format!("refs/heads/{target}");
    let format = "--format=%(upstream:remotename)%00%(upstream:remoteref)";
    let upstream = out(&env, repo, &["for-each-ref", format, &local], Kind::Read)?;
    let (remote, branch) = (upstream.trim().split_once('\0'))
        .and_then(|(remote, branch)| Some((remote, branch.strip_prefix("refs/heads/")?)))
        .ok_or_else(|| Error::Other(format!("{target} follows no branch on a server.")))?;
    let sha = worktree::sha(&env, repo, &local)?;
    send(core, repo, &sha, git::arg(remote)?, branch, job)?;
    Ok(Outcome::Pushed)
}

pub(super) fn publish(
    core: &AppState,
    path: &str,
    commit: &Commit,
    new: &CreateMr,
    job: &Job<'_>,
) -> Result<Outcome> {
    let env = core.env();
    let checkout = Path::new(path);
    let target = new.target_branch.as_str();
    let (remote, branch, track) = forge::push_source(core, checkout, &commit.branch, target)?;
    let remote = git::arg(&remote)?;
    send(core, checkout, &commit.sha, remote, &branch, job)?;
    let tracking = format!("refs/remotes/{remote}/{branch}");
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
        api::create_mr(core, path, new)
    };
    Ok(Outcome::Published(
        mr().map(Box::new).map_err(|e| e.to_string()),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::super::{Action, Outcome, apply, review};
    use crate::sessions::Job;
    use crate::state::Cancel;

    #[test]
    fn only_a_request_may_go_into_another_branch_than_the_reviewed_one() {
        let (sb, ws, set, _, _) = fixture();
        let mut row = review(&sb.state, &ws, &set)[0].selection().unwrap();
        row.target = Some("release".into());
        let changed = |action| {
            let job = Job {
                ws: &ws,
                id: &set.id,
                repo: &row.repo,
                cancel: &Cancel::default(),
                progress: &|_| {},
            };
            let went = apply(&sb.state, job, &row, &action);
            matches!(went, Outcome::Failed(e) if e.contains("reviewed checkout or base changed"))
        };
        let publish = Action::Publish {
            title: "Topic".into(),
            text: String::new(),
            draft: false,
        };
        assert!(changed(Action::Merge) && changed(Action::Rebase));
        assert!(!changed(publish));
    }
}
