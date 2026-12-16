use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{ComparisonBase, Member, MemberState, Stage, Workset, provision};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{Kind, Opts, out, run};
use crate::git::{self, diff, remotes, status, worktree};
use crate::processes::gate;
use crate::state::{AppState, Cancel};
use crate::types::{CreateMr, MergeRequest, RepoStatus};
use crate::{api, forge};

pub mod draft;

#[derive(Debug, Serialize, Deserialize)]
pub struct Row {
    pub repo: String,
    pub checkout: String,
    pub base: ComparisonBase,
    pub commit: std::result::Result<Commit, String>,
    pub gate: std::result::Result<gate::Status, String>,
    pub target: std::result::Result<String, String>,
    pub merge: std::result::Result<Merge, String>,
    pub staged: std::result::Result<Option<draft::Staged>, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub branch: String,
    pub sha: String,
    pub ahead: std::result::Result<u32, String>,
    pub clean: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Merge {
    NoCommits,
    AlreadyMerged,
    FastForward { head: String, tree: Option<PathBuf> },
    Rebase { head: String, tree: Option<PathBuf> },
}

impl Row {
    fn gated(&self) -> bool {
        matches!(
            self.gate,
            Ok(gate::Status::Unconfigured | gate::Status::Passed)
        )
    }

    pub fn can_publish(&self) -> bool {
        self.target.is_ok()
            && self
                .commit
                .as_ref()
                .is_ok_and(|c| matches!(c.ahead, Ok(n) if n > 0))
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

pub fn review(core: &AppState, set: &Workset) -> Vec<Row> {
    set.members.iter().map(|member| row(core, member)).collect()
}

fn row(core: &AppState, member: &Member) -> Row {
    let env = core.env();
    let (repo, checkout) = (Path::new(&member.repo), Path::new(&member.path));
    let base = match member.base_ref() {
        ComparisonBase::Selected {
            reference,
            sha: Err(_),
        } => ComparisonBase::Unavailable(if reference.starts_with("origin/") {
            "No base: the repo has no upstream".into()
        } else {
            format!("No base: {reference} is missing")
        }),
        base => base,
    };
    let mut staged = Ok(None);
    let mut committed = || -> Result<Commit> {
        if member.state != MemberState::Ready || member.stage != Stage::Ready {
            return Err(Error::Other(member.state.label().into()));
        }
        let (tree, _) = provision::checkout(core, member)
            .ok_or_else(|| Error::Other("The session worktree is missing or has moved.".into()))?;
        let st = status::status(&env, checkout)?;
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
            .and_then(|sha| diff::compare_base(&env, checkout, Some(sha)))
            .map(|c| c.ahead)
            .map_err(|e| e.to_string());
        if worktree::sha(&env, checkout, "HEAD")? != sha {
            return Err(Error::Other("The checkout's head changed.".into()));
        }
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
    let gate = commit
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|c| gate::status(core, checkout, &c.branch, &c.sha).map_err(|e| e.to_string()));
    let merge = commit.as_ref().map_err(Clone::clone).and_then(|c| {
        if *c.ahead.as_ref()? == 0 && c.clean {
            return Ok(Merge::NoCommits);
        }
        let target = target.as_ref()?;
        merge_preview(&env, repo, c, &base, target).map_err(|e| e.to_string())
    });
    Row {
        repo: member.repo.clone(),
        checkout: member.path.clone(),
        base,
        commit,
        gate,
        target,
        merge,
        staged,
    }
}

fn base_sha(base: &ComparisonBase) -> Result<&str> {
    match base {
        ComparisonBase::Selected { sha, .. } => sha.as_deref().map_err(|e| Error::Other(e.clone())),
        ComparisonBase::Unavailable(e) => Err(Error::Other(e.clone())),
    }
}

fn target_branch(env: &Env, repo: &Path, base: &ComparisonBase) -> Result<String> {
    let reference = match base {
        ComparisonBase::Selected { reference, .. } => reference,
        ComparisonBase::Unavailable(e) => return Err(Error::Other(e.clone())),
    };
    let resolve = |reference: &str| {
        out(
            env,
            repo,
            &[
                "rev-parse",
                "--symbolic-full-name",
                "--verify",
                "--end-of-options",
                reference,
            ],
            Kind::Read,
        )
    };
    let resolved = resolve(&format!("refs/remotes/{reference}")).or_else(|_| resolve(reference))?;
    let full = if resolved.trim_end().ends_with("/HEAD") {
        out(
            env,
            repo,
            &["symbolic-ref", "-q", resolved.trim()],
            Kind::Read,
        )?
    } else {
        resolved
    };
    let name = full.trim();
    let branch = name.strip_prefix("refs/heads/").or_else(|| {
        name.strip_prefix("refs/remotes/")?
            .split_once('/')
            .map(|(_, branch)| branch)
    });
    branch
        .filter(|b| !b.is_empty() && *b != "HEAD")
        .map(String::from)
        .ok_or_else(|| Error::Other("The saved base does not name a target branch.".into()))
}

pub(super) fn ancestor(env: &Env, repo: &Path, first: &str, second: &str) -> Result<bool> {
    let found = run(
        env,
        repo,
        &["merge-base", "--is-ancestor", first, second],
        Kind::Read,
        Opts::default(),
    )?;
    if found.code == 1 {
        Ok(false)
    } else {
        found.ok().map(|_| true)
    }
}

fn merge_preview(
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

fn require_clean_target(env: &Env, tree: &Path, branch: &str, head: &str) -> Result<()> {
    let st = status::status(env, tree)?;
    if !clean(&st) || st.branch.as_deref() != Some(branch) || st.head.as_deref() != Some(head) {
        return Err(Error::Other(format!(
            "{branch}'s checkout has changes or has moved."
        )));
    }
    Ok(())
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
    Publish { title: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    Checked { passed: bool, summary: String },
    Merged,
    Rebased { sha: String },
    Published(std::result::Result<Box<MergeRequest>, String>),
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

fn apply_row(
    core: &AppState,
    job: super::Job<'_>,
    expected: &Selection,
    action: &Action,
) -> Result<Outcome> {
    let sessions = super::lock(core)?;
    worktree::cancelled(job.cancel)?;
    let set = provision::load(&provision::path(core, job.ws, job.id)?)?;
    let member = set
        .members
        .iter()
        .find(|m| {
            m.repo == job.repo
                && m.repo == expected.repo
                && m.path == expected.checkout
                && set.visible()
        })
        .ok_or_else(|| Error::Other("This checkout is no longer in the open session.".into()))?;
    provision::repository(core, job.ws, &member.repo)?;
    let repo = Path::new(&member.repo);
    crate::knowledge::require_writable(core, repo)?;
    let checkout = Path::new(&member.path);
    if repo == checkout {
        return Err(Error::Other("The session has no separate worktree.".into()));
    }
    git::locked(core, repo, || {
        git::locked(core, checkout, || {
            worktree::cancelled(job.cancel)?;
            let row = row(core, member);
            let current = row.selection().ok_or_else(|| {
                Error::Other(row.commit.as_ref().err().cloned().unwrap_or_default())
            })?;
            if current.base != expected.base
                || current.commit != expected.commit
                || current.target != expected.target
            {
                return Err(Error::Other(
                    "The reviewed checkout or base changed. Review it again.".into(),
                ));
            }
            worktree::cancelled(job.cancel)?;
            match action {
                Action::Check if row.can_check() => {
                    drop(sessions);
                    let report = gate::run_for_review(core, checkout, job.cancel)?;
                    Ok(Outcome::Checked {
                        passed: report.exit_code == Some(0),
                        summary: report.summary,
                    })
                }
                Action::Merge | Action::Rebase if row.gated() => {
                    let merge = row.merge.map_err(Error::Other)?;
                    if Some(&merge) != expected.merge.as_ref() {
                        return Err(Error::Other(
                            "The merge target changed. Review it again.".into(),
                        ));
                    }
                    accept(core, member, expected, action, merge, &job)
                }
                Action::Publish { title } if row.can_publish() => {
                    drop(sessions);
                    let target = current
                        .target
                        .as_deref()
                        .ok_or_else(|| Error::Other("No MR target.".into()))?;
                    publish(core, &member.path, &current.commit, target, title, &job)
                }
                _ => Err(Error::Other(row.gate.err().unwrap_or_else(|| {
                    "The gate or checkout readiness changed. Review this repository again.".into()
                }))),
            }
        })
    })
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
            let sha = prepare_rebase(&env, repo, &source.sha, &head, job.cancel)?;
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
            let reviewed = row(core, member);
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
            let rebased = row(core, member);
            if !rebased
                .commit
                .as_ref()
                .is_ok_and(|c| c.clean && c.sha == sha)
                || rebased.target.as_deref() != Ok(target)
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

fn prepare_rebase(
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
                "rebase",
                "--no-update-refs",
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

fn publish(
    core: &AppState,
    path: &str,
    commit: &Commit,
    target: &str,
    title: &str,
    job: &super::Job<'_>,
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

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::processes::{self, Definition};
    use crate::sessions;
    use crate::sessions::Job;

    fn fixture() -> (Sandbox, String, Workset, PathBuf, PathBuf) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api").canonicalize().unwrap();
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        let tree = sb.path("topic");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
        );
        let set = sessions::adopt(&sb.state, &ws, "Topic", &[tree.display().to_string()]).unwrap();
        (sb, ws, set, repo, tree)
    }

    fn perform(sb: &Sandbox, ws: &str, id: &str, row: &Selection, action: Action) -> Outcome {
        let job = Job {
            ws,
            id,
            repo: &row.repo,
            cancel: &Cancel::default(),
            progress: &|_| {},
        };
        apply(&sb.state, job, row, &action)
    }

    #[test]
    fn a_repo_without_an_upstream_has_no_base() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api").canonicalize().unwrap();
        sb.git(&repo, &["remote", "remove", "origin"]);
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        let tree = sb.path("topic");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
        );
        let set = sessions::adopt(&sb.state, &ws, "Topic", &[tree.display().to_string()]).unwrap();
        let row = review(&sb.state, &set).pop().unwrap();
        let no_base = "No base: the repo has no upstream";
        assert!(matches!(&row.base, ComparisonBase::Unavailable(e) if e == no_base));
        assert_eq!(row.target, Err(no_base.into()));
        assert_eq!(row.merge, Err(no_base.into()));
    }

    #[test]
    fn merges_only_the_reviewed_commit_and_refreshes_the_result() {
        let (sb, ws, set, repo, tree) = fixture();
        let base = sb.git(&repo, &["rev-parse", "HEAD"]);
        sb.commit(&tree, "first", "one", "first");
        let preview = review(&sb.state, &set).pop().unwrap();
        assert_eq!(base_sha(&preview.base).unwrap(), base);
        assert_eq!(preview.target.as_deref(), Ok("main"));
        assert!(preview.can_merge());

        let second = sb.commit(&tree, "second", "two", "second");
        let old = preview.selection().unwrap();
        assert!(
            matches!(perform(&sb, &ws, &set.id, &old, Action::Merge), Outcome::Failed(e)
            if e.contains("reviewed checkout or base changed"))
        );
        assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), base);

        sb.git(&repo, &["update-ref", "refs/remotes/origin/main", &second]);
        let preview = review(&sb.state, &set).pop().unwrap();
        assert_eq!(preview.commit.as_ref().unwrap().ahead, Ok(2));
        assert!(matches!(
            perform(
                &sb,
                &ws,
                &set.id,
                &preview.selection().unwrap(),
                Action::Merge
            ),
            Outcome::Merged
        ));
        assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), second);
        assert_eq!(sb.git(&sb.path("origin.git"), &["rev-parse", "main"]), base);
        assert_eq!(review(&sb.state, &set)[0].merge, Ok(Merge::AlreadyMerged));
    }

    #[test]
    fn ordinary_accept_refuses_dirty_and_diverged_targets() {
        let (sb, ws, set, repo, tree) = fixture();
        sb.commit(&tree, "topic", "topic", "topic");
        let preview = review(&sb.state, &set).pop().unwrap().selection().unwrap();
        fs::write(repo.join("draft"), "keep").unwrap();
        assert!(matches!(
            perform(&sb, &ws, &set.id, &preview, Action::Merge),
            Outcome::Failed(_)
        ));
        assert_eq!(fs::read_to_string(repo.join("draft")).unwrap(), "keep");
        fs::remove_file(repo.join("draft")).unwrap();
        let diverged = sb.commit(&repo, "main", "main", "main advanced");
        let preview = review(&sb.state, &set).pop().unwrap();
        assert!(!preview.can_merge() && preview.can_rebase());
        assert!(matches!(
            perform(
                &sb,
                &ws,
                &set.id,
                &preview.selection().unwrap(),
                Action::Merge
            ),
            Outcome::Failed(_)
        ));
        assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), diverged);
    }

    fn parallel(path: &str) -> (Sandbox, String, Workset, PathBuf, PathBuf, String) {
        let (sb, ws, first, repo, first_tree) = fixture();
        let tree = sb.path("second");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "second", tree.to_str().unwrap()],
        );
        let second =
            sessions::adopt(&sb.state, &ws, "Second", &[tree.display().to_string()]).unwrap();
        let head = sb.commit(&first_tree, "f", "first session", "first");
        sb.commit(&tree, path, "second session", "second");
        let preview = review(&sb.state, &first)[0].selection().unwrap();
        assert_eq!(
            perform(&sb, &ws, &first.id, &preview, Action::Merge),
            Outcome::Merged
        );
        (sb, ws, second, repo, tree, head)
    }

    #[test]
    fn rebase_accepts_a_second_session_on_the_reviewed_target() {
        let (sb, ws, set, repo, tree, head) = parallel("extra");
        let row = review(&sb.state, &set).pop().unwrap();
        assert!(row.can_rebase() && !row.can_merge());
        sb.git(&repo, &["branch", "keep", "second"]);
        sb.git(&repo, &["config", "rebase.updateRefs", "true"]);
        let selected = row.selection().unwrap();
        assert_eq!(
            perform(&sb, &ws, &set.id, &selected, Action::Rebase),
            Outcome::Merged
        );
        assert_eq!(sb.git(&repo, &["rev-parse", "HEAD^"]), head);
        assert_eq!(sb.git(&repo, &["rev-parse", "keep"]), selected.commit.sha);
        assert_eq!(
            sb.git(&repo, &["rev-parse", "HEAD"]),
            sb.git(&tree, &["rev-parse", "HEAD"])
        );
        assert_eq!(review(&sb.state, &set)[0].merge, Ok(Merge::AlreadyMerged));
        for checkout in [&tree, &repo] {
            assert_eq!(
                fs::read_to_string(checkout.join("f")).unwrap(),
                "first session"
            );
            assert_eq!(
                fs::read_to_string(checkout.join("extra")).unwrap(),
                "second session"
            );
            assert!(sb.git(checkout, &["status", "--porcelain"]).is_empty());
        }
    }

    #[test]
    fn rebase_updates_an_unchecked_target_without_switching_the_main_checkout() {
        let (sb, ws, set, repo, tree, head) = parallel("extra");
        sb.git(&repo, &["checkout", "--detach", "-q"]);
        fs::write(repo.join("draft"), "keep").unwrap();
        let selected = review(&sb.state, &set)[0].selection().unwrap();
        assert_eq!(
            perform(&sb, &ws, &set.id, &selected, Action::Rebase),
            Outcome::Merged
        );
        assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), head);
        assert_eq!(
            sb.git(&repo, &["rev-parse", "main"]),
            sb.git(&tree, &["rev-parse", "HEAD"])
        );
        assert_eq!(fs::read_to_string(repo.join("draft")).unwrap(), "keep");
    }

    #[test]
    fn a_conflicting_second_session_leaves_both_checkouts_clean() {
        let (sb, ws, set, repo, tree, head) = parallel("f");
        let selected = review(&sb.state, &set)[0].selection().unwrap();
        let trees = sb.git(&repo, &["worktree", "list", "--porcelain"]);
        assert!(
            matches!(perform(&sb, &ws, &set.id, &selected, Action::Rebase), Outcome::Failed(e) if e.contains("Rebase conflict in f."))
        );
        assert_eq!(sb.git(&repo, &["worktree", "list", "--porcelain"]), trees);
        assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), head);
        assert_eq!(sb.git(&tree, &["rev-parse", "HEAD"]), selected.commit.sha);
        assert!(review(&sb.state, &set)[0].can_rebase());
        assert_eq!(fs::read_to_string(repo.join("f")).unwrap(), "first session");
        assert_eq!(
            fs::read_to_string(tree.join("f")).unwrap(),
            "second session"
        );
    }

    #[test]
    fn cancel_and_edits_during_preparation_discard_the_rebase() {
        let (sb, ws, set, repo, tree, head) = parallel("extra");
        let selected = review(&sb.state, &set)[0].selection().unwrap();
        let trees = sb.git(&repo, &["worktree", "list", "--porcelain"]);
        for edit in [None, Some(&tree), Some(&repo)] {
            let cancel = Cancel::default();
            let progress = |message: &str| {
                if message == "Rebase prepared" {
                    if let Some(path) = edit {
                        fs::write(path.join("draft"), "keep").unwrap();
                        sb.git(path, &["add", "draft"]);
                    } else {
                        cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            };
            let job = Job {
                ws: &ws,
                id: &set.id,
                repo: &selected.repo,
                cancel: &cancel,
                progress: &progress,
            };
            assert!(matches!(
                apply(&sb.state, job, &selected, &Action::Rebase),
                Outcome::Failed(_)
            ));
            assert_eq!(sb.git(&repo, &["worktree", "list", "--porcelain"]), trees);
            assert_eq!(sb.git(&tree, &["rev-parse", "HEAD"]), selected.commit.sha);
            assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), head);
            if let Some(path) = edit {
                assert!(!review(&sb.state, &set)[0].can_rebase());
                assert_eq!(fs::read_to_string(path.join("draft")).unwrap(), "keep");
                assert_eq!(sb.git(path, &["show", ":draft"]), "keep");
                sb.git(path, &["rm", "-f", "--", "draft"]);
            }
        }
        sb.commit(&repo, "new", "later", "advanced");
        assert!(
            matches!(perform(&sb, &ws, &set.id, &selected, Action::Rebase), Outcome::Failed(e) if e.contains("target changed"))
        );
        assert_eq!(sb.git(&tree, &["rev-parse", "HEAD"]), selected.commit.sha);
    }

    #[test]
    fn a_rebased_commit_needs_its_own_gate_and_acceptance() {
        let (sb, ws, set, repo, tree, head) = parallel("extra");
        crate::council::marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        processes::save(
            &sb.state,
            &tree,
            &Definition {
                name: gate::NAME.into(),
                command: "exit 0".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let row = review(&sb.state, &set).pop().unwrap();
        assert!(!row.can_rebase());
        let selected = row.selection().unwrap();
        assert!(matches!(
            perform(&sb, &ws, &set.id, &selected, Action::Rebase),
            Outcome::Failed(_)
        ));
        assert!(matches!(
            perform(&sb, &ws, &set.id, &selected, Action::Check),
            Outcome::Checked { passed: true, .. }
        ));
        assert!(matches!(
            perform(&sb, &ws, &set.id, &selected, Action::Rebase),
            Outcome::Rebased { .. }
        ));
        assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), head);
        let row = review(&sb.state, &set).pop().unwrap();
        assert_eq!(row.gate, Ok(gate::Status::Needed));
        let rebased = row.selection().unwrap();
        assert_ne!(selected.commit.sha, rebased.commit.sha);
        assert!(matches!(
            perform(&sb, &ws, &set.id, &rebased, Action::Check),
            Outcome::Checked { passed: true, .. }
        ));
        assert_eq!(
            perform(&sb, &ws, &set.id, &rebased, Action::Merge),
            Outcome::Merged
        );
        assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), rebased.commit.sha);
    }

    #[test]
    fn a_changed_head_or_definition_needs_a_new_check() {
        let (sb, ws, set, repo, tree) = fixture();
        crate::council::marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        sb.commit(&tree, "topic", "topic", "topic");
        let mut def = Definition {
            name: gate::NAME.into(),
            command: "exit 0".into(),
            ..Default::default()
        };
        processes::save(&sb.state, &tree, &def).unwrap();
        let preview = review(&sb.state, &set).pop().unwrap();
        assert_eq!(preview.gate, Ok(gate::Status::Needed));
        assert!(!preview.can_merge());
        let selected = preview.selection().unwrap();
        assert!(matches!(
            perform(&sb, &ws, &set.id, &selected, Action::Merge),
            Outcome::Failed(_)
        ));
        assert!(matches!(
            perform(&sb, &ws, &set.id, &selected, Action::Check),
            Outcome::Checked { passed: true, .. }
        ));
        assert!(review(&sb.state, &set)[0].can_merge());

        def.command = "echo error && exit 1".into();
        processes::save(&sb.state, &tree, &def).unwrap();
        assert_eq!(review(&sb.state, &set)[0].gate, Ok(gate::Status::Needed));
        assert!(matches!(
            perform(&sb, &ws, &set.id, &selected, Action::Check),
            Outcome::Checked { passed: false, .. }
        ));
        assert!(
            matches!(&review(&sb.state, &set)[0].gate, Ok(gate::Status::Failed(e)) if e.contains("error"))
        );

        sb.commit(&tree, "another", "another", "more work");
        assert_eq!(review(&sb.state, &set)[0].gate, Ok(gate::Status::Needed));
    }
}
