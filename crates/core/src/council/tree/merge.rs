use std::path::{Path, PathBuf};

use super::{PREFIX, ahead, remove, trusted_root};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{self, Kind, Opts, out};
use crate::git::{locked, locked_pair, worktree};
use crate::state::AppState;

/// Fast-forwards the local branch `subject` to the finder's `branch`, with hooks off: refused when
/// the subject's worktree is dirty, the finder's holds more than the branch, or it is not a
/// fast-forward. Nothing is pushed.
pub fn merge(core: &AppState, repo: &Path, subject: &str, branch: &str) -> Result<()> {
    let env = core.env();
    if let Some(tree) = tree_of(core, &env, repo, branch)?.filter(|t| t.exists())
        && ahead(&env, &tree, branch)?
    {
        return Err(Error::Other(format!(
            "Some work in {} is not on its branch {branch}. Commit it there first.",
            tree.display()
        )));
    }
    merge_at(core, repo, subject, branch, None)
}

pub(in crate::council) fn merge_at(
    core: &AppState,
    repo: &Path,
    subject: &str,
    branch: &str,
    head: Option<&str>,
) -> Result<()> {
    merge_with(core, repo, subject, branch, head, || {})
}

fn merge_with(
    core: &AppState,
    repo: &Path,
    subject: &str,
    branch: &str,
    head: Option<&str>,
    on_tree_lock: impl FnOnce(),
) -> Result<()> {
    crate::knowledge::require_writable(core, repo)?;
    let env = core.env();
    let mut on_tree_lock = Some(on_tree_lock);
    for _ in 0..4 {
        let checked_out = checkout_of(&env, repo, subject)?;
        let target = checked_out.as_deref().unwrap_or(repo);
        let merged = locked_pair(core, repo, target, || {
            let current = checkout_of(&env, repo, subject)?;
            if current.as_deref().map(crate::os::real)
                != checked_out.as_deref().map(crate::os::real)
            {
                return Ok(false);
            }
            let to = out(
                &env,
                repo,
                &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
                Kind::Read,
            )?;
            let from = out(
                &env,
                repo,
                &["rev-parse", "--verify", &format!("refs/heads/{subject}")],
                Kind::Read,
            )?;
            let (to, from) = (to.trim(), from.trim());
            if head.is_some_and(|head| head != to) {
                return Err(Error::Other(
                    "The Fix commit changed. Review it again.".into(),
                ));
            }
            let ff = runner::run(
                &env,
                repo,
                &["merge-base", "--is-ancestor", from, to],
                Kind::Read,
                Opts::default(),
            )?;
            if ff.code != 0 {
                return Err(Error::Other(format!(
                    "{branch} is not a fast-forward of {subject}: merge it with git"
                )));
            }
            match &current {
                Some(tree) => {
                    if let Some(hook) = on_tree_lock.take() {
                        hook();
                    }
                    let st = out(&env, tree, &["status", "--porcelain"], Kind::Read)?;
                    if !st.trim().is_empty() {
                        return Err(Error::Other(format!(
                            "{subject}'s worktree has changes: commit or stash them first"
                        )));
                    }
                    worktree::hookless(&env, tree, &["merge", "--ff-only", "-q", to])?;
                }
                None => {
                    let r = format!("refs/heads/{subject}");
                    worktree::hookless(
                        &env,
                        repo,
                        &["update-ref", "-m", "detached: merge finder", &r, to, from],
                    )?;
                }
            }
            Ok(true)
        })?;
        if merged {
            return Ok(());
        }
    }
    Err(Error::Other(format!(
        "{subject}'s checkout changed while merging. Try again."
    )))
}

/// The worktree that has `branch` checked out.
fn checkout_of(env: &Env, repo: &Path, branch: &str) -> Result<Option<PathBuf>> {
    let trees = crate::git::worktree::all_linked(env, repo)?;
    let tree = trees
        .into_iter()
        .find(|t| t.branch.as_deref() == Some(branch));
    Ok(tree.map(|t| t.path))
}

/// The worktree of a kept finder branch, also when its HEAD has left the branch.
fn tree_of(core: &AppState, env: &Env, repo: &Path, branch: &str) -> Result<Option<PathBuf>> {
    let own = branch
        .strip_prefix(PREFIX)
        .and_then(|b| b.strip_prefix('/')?.split_once('/'))
        .map(|(run, who)| crate::os::real(&trusted_root(core, run).join("finders").join(who)));
    let trees = crate::git::worktree::all_linked(env, repo)?;
    let tree = trees.into_iter().find(|t| {
        t.branch.as_deref() == Some(branch) || own.as_ref() == Some(&crate::os::real(&t.path))
    });
    Ok(tree.map(|t| t.path))
}

/// Deletes a kept finder branch and its worktree, if it kept one.
pub fn discard(core: &AppState, repo: &Path, branch: &str) -> Result<()> {
    crate::knowledge::require_writable(core, repo)?;
    let env = core.env();
    if let Some(tree) = tree_of(core, &env, repo, branch)? {
        remove(core, repo, &tree)?;
    }
    locked(core, repo, || {
        worktree::hookless(&env, repo, &["branch", "-D", branch])
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::council::tree::finder;
    use crate::git::testutil::Sandbox;

    fn repo(sb: &Sandbox) -> PathBuf {
        let repo = sb.path("r");
        fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "a.txt", "a\n", "init");
        repo
    }

    #[test]
    fn a_dirty_subject_worktree_refuses_the_merge() {
        let sb = Sandbox::new();
        let repo = repo(&sb);
        let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
        let (tree, b) = finder(&sb.state, &repo, "run", "w", &sha).unwrap();
        sb.commit(&tree, "b.txt", "b\n", "work");
        fs::write(repo.join("a.txt"), "changed").unwrap();
        assert!(
            merge(&sb.state, &repo, "main", &b)
                .unwrap_err()
                .to_string()
                .contains("changes")
        );
    }

    #[test]
    fn merge_locks_linked_subject_worktree_and_handles_same_worktree() {
        let sb = Sandbox::new();
        let main = repo(&sb);
        let default_branch = sb.git(&main, &["branch", "--show-current"]);
        let linked = sb.path("linked");
        sb.git(
            &main,
            &[
                "worktree",
                "add",
                "-qb",
                "subject",
                linked.to_str().unwrap(),
            ],
        );
        sb.git(&main, &["switch", "-qc", "finder", "subject"]);
        sb.commit(&main, "fix.txt", "fixed\n", "fix");
        let tip = sb.git(&main, &["rev-parse", "HEAD"]);
        sb.git(&main, &["switch", "-q", &default_branch]);

        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let (state, main_ref) = (&sb.state, &main);
        std::thread::scope(|s| {
            let merging = s.spawn(move || {
                merge_with(state, main_ref, "subject", "finder", None, || {
                    entered_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                })
                .unwrap();
            });
            entered.recv().unwrap();
            assert!(sb.state.locks.get(&main).try_lock().is_err());
            assert!(sb.state.locks.get(&linked).try_lock().is_err());
            drop(release);
            merging.join().unwrap();
        });
        assert_eq!(sb.git(&linked, &["rev-parse", "HEAD"]), tip);

        merge(&sb.state, &main, &default_branch, "finder").unwrap();
        assert_eq!(sb.git(&main, &["rev-parse", "HEAD"]), tip);

        sb.git(&linked, &["switch", "-qc", "finder2", &default_branch]);
        sb.commit(&linked, "fix2.txt", "fixed2\n", "fix2");
        let tip2 = sb.git(&linked, &["rev-parse", "HEAD"]);
        sb.git(&linked, &["switch", "-q", "subject"]);
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let (state, linked_ref, branch_ref) = (&sb.state, &linked, default_branch.as_str());
        std::thread::scope(|s| {
            let merging = s.spawn(move || {
                merge_with(state, linked_ref, branch_ref, "finder2", None, || {
                    entered_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                })
                .unwrap();
            });
            entered.recv().unwrap();
            assert!(sb.state.locks.get(&main).try_lock().is_err());
            assert!(sb.state.locks.get(&linked).try_lock().is_err());
            drop(release);
            merging.join().unwrap();
        });
        assert_eq!(sb.git(&main, &["rev-parse", "HEAD"]), tip2);
    }
}
