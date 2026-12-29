use std::path::Path;

use serde::{Deserialize, Serialize};

use super::base::target_branch;
use super::{ComparisonBase, Member, MemberState, Stage, Workset, provision};
use crate::council::marks;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{Kind, Opts, run};
use crate::git::{self, compare, status, worktree};
use crate::processes::{Unusable, gate};
use crate::state::AppState;
use crate::types::{CreateMr, MergeRequest, RepoStatus};

pub mod draft;
mod merge;
mod publish;
mod rebase;
pub mod stray;

pub use merge::Merge;
use merge::{PlanInput, plan_merge, require_clean_target};

#[derive(Debug, Serialize, Deserialize)]
pub struct Row {
    pub repo: String,
    pub checkout: String,
    pub base: ComparisonBase,
    pub commit: std::result::Result<Commit, String>,
    pub gate: std::result::Result<gate::Status, Unusable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_log: Option<String>,
    pub target: std::result::Result<String, String>,
    /// How many commits of the target it does not have; none from an older host, which did not count.
    #[serde(default)]
    pub behind: Option<std::result::Result<u32, String>>,
    pub merge: std::result::Result<Merge, String>,
    pub staged: std::result::Result<Option<draft::Staged>, String>,
    /// The commits are in the target branch, here or as its server last had it.
    #[serde(default)]
    pub merged: bool,
    /// It stands on no branch, with files or commits that are nowhere else.
    #[serde(default)]
    pub loose: bool,
    /// Why its check may not run here.
    #[serde(default)]
    pub barred: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub branch: String,
    pub sha: String,
    pub ahead: std::result::Result<u32, String>,
    pub clean: bool,
}

impl Row {
    fn gated(&self) -> bool {
        matches!(
            self.gate,
            Ok(gate::Status::Unconfigured | gate::Status::Passed)
        )
    }

    pub fn can_publish(&self) -> bool {
        let ahead = |c: &Commit| matches!(c.ahead, Ok(n) if n > 0);
        self.target.is_ok() && self.commit.as_ref().is_ok_and(ahead)
    }

    pub fn can_merge(&self) -> bool {
        self.gated() && matches!(self.merge, Ok(Merge::FastForward { .. }))
    }

    pub fn can_rebase(&self) -> bool {
        self.gated() && matches!(self.merge, Ok(Merge::Rebase { .. }))
    }

    pub fn can_check(&self) -> bool {
        matches!(
            self.gate,
            Ok(gate::Status::Needed | gate::Status::Passed | gate::Status::Failed(_))
        ) && self.commit.as_ref().is_ok_and(|c| c.clean)
    }

    pub fn selection(&self) -> Option<Selection> {
        Some(Selection {
            repo: self.repo.clone(),
            checkout: self.checkout.clone(),
            base: self.base.clone(),
            commit: self.commit.as_ref().ok()?.clone(),
            target: self.target.as_ref().ok().cloned(),
            merge: self.merge.as_ref().ok().cloned(),
        })
    }
}

fn clean(st: &RepoStatus) -> bool {
    st.changes.is_empty() && st.in_progress.is_none()
}

pub fn review(core: &AppState, workspace: &str, set: &Workset) -> Vec<Row> {
    let members = set.members.iter();
    members.map(|m| row(core, workspace, m)).collect()
}

fn row(core: &AppState, workspace: &str, member: &Member) -> Row {
    let env = core.env();
    let (repo, checkout) = (Path::new(&member.repo), Path::new(&member.path));
    let base = match member.base_here(&env) {
        ComparisonBase::Selected {
            reference,
            sha: Err(_),
        } => ComparisonBase::Unavailable(if reference.starts_with("origin/") {
            "No base: the repo has no default branch".into()
        } else {
            format!("No base: {reference} is missing")
        }),
        base => base,
    };
    let (mut staged, mut all_trees, mut base_merge) = (Ok(None), None, None);
    let mut committed = || -> Result<Commit> {
        if member.state != MemberState::Ready || member.stage != Stage::Ready {
            return Err(Error::Other(member.state.label().into()));
        }
        all_trees = worktree::all_linked(&env, repo).ok();
        let (tree, _) = provision::checkout_in(core, member, all_trees.as_deref())
            .ok_or_else(|| Error::Other("The session worktree is missing or has moved.".into()))?;
        let st = status::summary(&env, checkout)?;
        let clean = clean(&st);
        let branch = st
            .branch
            .filter(|b| Some(b) == member.branch.as_ref())
            .ok_or_else(|| Error::Other("Check out the session branch first.".into()))?;
        let sha = st
            .head
            .filter(|h| h == &tree.head)
            .ok_or_else(|| Error::Other("The checkout's head changed.".into()))?;
        let ahead = base_sha(&base)
            .and_then(|base| compare::with_base(&env, checkout, Some(base)))
            .map(|c| {
                base_merge = Some(c.merge_base);
                c.ahead
            })
            .map_err(|e| e.to_string());
        staged = draft::staged(&env, checkout, &st.changes, &sha).map_err(|e| e.to_string());
        Ok(Commit {
            branch,
            sha,
            ahead,
            clean,
        })
    };
    let commit = committed().map_err(|e| e.to_string());
    let target = target_branch(&env, repo, &base).map_err(|e| e.to_string());
    let stray = match &commit {
        Err(_) if member.state == MemberState::Ready => stray::on_no_branch(&env, checkout),
        _ => None,
    };
    let (gate, gate_log) = match &commit {
        Ok(c) => match gate::status_with_log(core, (workspace, checkout), &c.branch, &c.sha) {
            Ok((status, log_id)) => (Ok(status), log_id),
            Err(why) => (Err(why), None),
        },
        Err(why) => (Err(why.clone().into()), None),
    };
    let plan = plan_merge(PlanInput {
        env: &env,
        member,
        base: &base,
        commit: &commit,
        target: &target,
        stray: stray.as_ref(),
        trees: all_trees.as_deref(),
        base_merge: base_merge.as_deref(),
    });
    Row {
        repo: member.repo.clone(),
        checkout: member.path.clone(),
        base,
        commit,
        gate,
        gate_log,
        target,
        behind: Some(plan.behind),
        merge: plan.merge,
        staged,
        merged: plan.merged,
        loose: plan.loose,
        barred: marks::require_in(core, checkout, all_trees.as_deref())
            .err()
            .map(|e| e.to_string()),
    }
}

fn base_sha(base: &ComparisonBase) -> Result<&str> {
    match base {
        ComparisonBase::Selected { sha, .. } => sha.as_deref().map_err(|e| Error::Other(e.clone())),
        ComparisonBase::Unavailable(e) => Err(Error::Other(e.clone())),
    }
}

pub(super) fn ancestor(env: &Env, repo: &Path, first: &str, second: &str) -> Result<bool> {
    let args = ["merge-base", "--is-ancestor", first, second];
    let found = run(env, repo, &args, Kind::Read, Opts::default())?;
    match found.code {
        1 => Ok(false),
        _ => found.ok().map(|_| true),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub repo: String,
    pub checkout: String,
    base: ComparisonBase,
    pub commit: Commit,
    pub target: Option<String>,
    merge: Option<Merge>,
}

impl Selection {
    pub fn target_checkout(&self) -> Option<&str> {
        match &self.merge {
            Some(
                Merge::FastForward {
                    tree: Some(tree), ..
                }
                | Merge::Rebase {
                    tree: Some(tree), ..
                },
            ) => tree.to_str(),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Check,
    Merge,
    Rebase,
    Publish {
        title: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        draft: bool,
    },
    /// The local target branch, which holds the work, goes to its server.
    Push,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    Checked { passed: bool, summary: String },
    Merged,
    Rebased { sha: String },
    Published(std::result::Result<Box<MergeRequest>, String>),
    Pushed,
    Failed(String),
}

pub fn apply(
    core: &AppState,
    job: super::Job<'_>,
    selection: &Selection,
    action: &Action,
) -> Outcome {
    apply_row(core, job, selection, action).unwrap_or_else(|e| Outcome::Failed(e.to_string()))
}

pub fn apply_row(
    core: &AppState,
    job: super::Job<'_>,
    expected: &Selection,
    action: &Action,
) -> Result<Outcome> {
    enum Next<'a> {
        Done(Outcome),
        Check,
        Publish(Commit, CreateMr),
        Push(&'a Path, String),
    }
    let err = |s: &str| Error::Other(s.into());
    let member = {
        let _sessions = super::lock(core)?;
        worktree::cancelled(job.cancel)?;
        let set = provision::load(&provision::path(core, job.ws, job.id)?)?;
        let visible = set.visible();
        let ok = |m: &Member| {
            visible && m.repo == job.repo && m.repo == expected.repo && m.path == expected.checkout
        };
        let member = set.members.into_iter().find(ok);
        let member =
            member.ok_or_else(|| err("This checkout is no longer in the open session."))?;
        provision::repository(core, job.ws, &member.repo)?;
        member
    };
    let (repo, checkout) = (Path::new(&member.repo), Path::new(&member.path));
    crate::knowledge::require_writable(core, repo)?;
    if repo == checkout {
        return Err(err("The session has no separate worktree."));
    }
    let next = git::locked_pair(core, repo, checkout, || {
        worktree::cancelled(job.cancel)?;
        let row = row(core, job.ws, &member);
        let current = row
            .selection()
            .ok_or_else(|| Error::Other(row.commit.as_ref().err().cloned().unwrap_or_default()))?;
        if current.base != expected.base
            || current.commit != expected.commit
            // A request may go into another branch than the one the work began at.
            || current.target != expected.target && !matches!(action, Action::Publish { .. })
        {
            return Err(err(
                "The reviewed checkout or base changed. Review it again.",
            ));
        }
        worktree::cancelled(job.cancel)?;
        match action {
            Action::Check if row.can_check() => Ok(Next::Check),
            Action::Merge | Action::Rebase if row.gated() => {
                let merge = row.merge.map_err(Error::Other)?;
                if Some(&merge) != expected.merge.as_ref() {
                    return Err(err("The merge target changed. Review it again."));
                }
                accept(core, &member, expected, action, merge, &job).map(Next::Done)
            }
            Action::Publish { title, text, draft } if row.can_publish() => {
                let mr = publish::request(title, text, *draft, expected.target.as_deref())?;
                Ok(Next::Publish(current.commit, mr))
            }
            Action::Push if row.merge == Ok(Merge::AlreadyMerged) => current
                .target
                .map(|target| Next::Push(repo, target))
                .ok_or_else(|| err("No target branch.")),
            Action::Push => Ok(Next::Push(checkout, current.commit.branch)),
            _ => Err(Error::Other(
                row.gate.err().map(String::from).unwrap_or_else(|| {
                    "The gate or checkout readiness changed. Review this repository again.".into()
                }),
            )),
        }
    })?;
    match next {
        Next::Done(outcome) => Ok(outcome),
        Next::Check => {
            let r = gate::run_for_review(core, (job.ws, checkout).into(), job.cancel)?;
            Ok(Outcome::Checked {
                passed: r.exit_code == Some(0),
                summary: r.summary,
            })
        }
        Next::Publish(commit, mr) => publish::publish(core, &member.path, &commit, &mr, &job),
        Next::Push(at, branch) => publish::push(core, at, &branch, &job),
    }
}

fn accept(
    core: &AppState,
    member: &Member,
    expected: &Selection,
    action: &Action,
    merge: Merge,
    job: &super::Job<'_>,
) -> Result<Outcome> {
    let env = core.env();
    let repo = Path::new(&member.repo);
    crate::knowledge::require_writable(core, repo)?;
    let checkout = Path::new(&member.path);
    let target = expected
        .target
        .as_deref()
        .ok_or_else(|| Error::Other("No merge target.".into()))?;
    let source = &expected.commit;
    let (head, tree, sha) = match (action, merge) {
        (Action::Merge, Merge::FastForward { head, tree }) => (head, tree, source.sha.clone()),
        (Action::Rebase, Merge::Rebase { head, tree }) => {
            (job.progress)("Rebasing session commits");
            let sha = rebase::prepare(&env, repo, &source.sha, &head, job.cancel)?;
            (job.progress)("Rebase prepared");
            (head, tree, sha)
        }
        _ => {
            return Err(Error::Other(
                "The target is ineligible for this action.".into(),
            ));
        }
    };
    let apply = || {
        worktree::cancelled(job.cancel)?;
        if *action == Action::Rebase {
            let reviewed = row(core, job.ws, member);
            if !reviewed.can_rebase() || reviewed.selection().as_ref() != Some(expected) {
                return Err(Error::Other(
                    "The reviewed checkout or target changed. Review it again.".into(),
                ));
            }
            worktree::cancelled(job.cancel)?;
            worktree::hookless(
                &env,
                checkout,
                &[
                    "checkout",
                    "--no-overwrite-ignore",
                    "-B",
                    &source.branch,
                    &sha,
                ],
            )?;
            let rebased = row(core, job.ws, member);
            let there = |c: &Commit| c.clean && c.sha == sha;
            if !rebased.commit.as_ref().is_ok_and(there) || rebased.target.as_deref() != Ok(target)
            {
                return Err(Error::Other(
                    "The rebased checkout changed. Review it again.".into(),
                ));
            }
            match &rebased.merge {
                Ok(Merge::AlreadyMerged) if sha == head => return Ok(Outcome::Merged),
                Ok(Merge::FastForward {
                    head: current,
                    tree: path,
                }) if *current == head && *path == tree => {}
                Err(e) => return Err(Error::Other(e.clone())),
                _ => {
                    return Err(Error::Other(
                        "The merge target changed. Review it again.".into(),
                    ));
                }
            }
            if !rebased.gated() {
                return Ok(Outcome::Rebased { sha });
            }
        } else {
            if let Some(tree) = &tree {
                require_clean_target(&env, tree, target, &head)?;
            }
            worktree::cancelled(job.cancel)?;
        }
        // Once the session branch moves, finish the fast-forward even if cancelled.
        if let Some(tree) = &tree {
            worktree::hookless(
                &env,
                tree,
                &[
                    "-c",
                    "merge.autostash=false",
                    "merge",
                    "--ff-only",
                    "--no-overwrite-ignore",
                    "-q",
                    &sha,
                ],
            )?;
        } else {
            worktree::hookless(
                &env,
                repo,
                &[
                    "update-ref",
                    "-m",
                    "detached: accept session",
                    &format!("refs/heads/{target}"),
                    &sha,
                    &head,
                ],
            )?;
        }
        Ok(Outcome::Merged)
    };
    // Compared as the lock map keys them, or Windows' spellings of one repo lock it twice.
    let real = |p: &Path| crate::os::canonical(p).unwrap_or_else(|_| p.into());
    match tree.as_deref() {
        Some(path) if real(path) != real(repo) && real(path) != real(checkout) => {
            git::locked(core, path, apply)
        }
        _ => apply(),
    }
}

#[cfg(test)]
mod tests;
