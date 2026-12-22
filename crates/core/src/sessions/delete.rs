//! Deleting archived sessions: clean worktrees and merged branches first, then the record.

use super::acceptance::ancestor;
use super::*;
use crate::git::runner::{Kind, Opts, run};
use crate::state::Cancel;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tree {
    Gone,
    Clean,
    Kept(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub repo: String,
    pub branch: Option<String>,
    pub tree: Tree,
    pub merged: bool,
    #[serde(default)]
    pub ignored: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: String,
    pub name: String,
    pub rows: Vec<Row>,
}

impl Plan {
    /// A worktree that stays keeps the record and its chats.
    pub fn keeps_record(&self) -> bool {
        self.rows.iter().any(|r| matches!(r.tree, Tree::Kept(_)))
    }
}

/// The archived sessions archived at least `days` days before `now` (seconds).
pub fn older_than(sets: &[Workset], days: i64, now: i64) -> Vec<String> {
    let cutoff = now - days * 86_400;
    sets.iter()
        .filter(|s| s.archived.is_some_and(|at| at <= cutoff))
        .map(|s| s.id.clone())
        .collect()
}

fn dirty(c: &worktree::Cleanup) -> String {
    if c.locked {
        "locked".into()
    } else if c.detached {
        "detached HEAD".into()
    } else if c.submodules {
        "has submodules".into()
    } else if !c.ignored_repos.is_empty() {
        format!("ignored repositories ({})", c.ignored_repos.join(", "))
    } else if c.ignored.is_empty() {
        format!("{} changed files", c.changes + c.untracked)
    } else {
        format!(
            "{} changed files, {} ignored paths",
            c.changes + c.untracked,
            c.ignored.len()
        )
    }
}

/// Merged the way `git branch -d` reads it: into its upstream, else the checkout's HEAD.
fn merged(core: &AppState, repo: &str, branch: &str) -> bool {
    let env = core.env();
    let repo = Path::new(repo);
    let upstream = format!("{branch}@{{upstream}}");
    let base = match run(
        &env,
        repo,
        &["rev-parse", "-q", "--verify", &upstream],
        Kind::Read,
        Opts::default(),
    ) {
        Ok(o) if o.code == 0 => upstream,
        _ => "HEAD".into(),
    };
    ancestor(&env, repo, &format!("refs/heads/{branch}"), &base).unwrap_or(false)
}

pub fn delete_preview(core: &AppState, ws: &str, ids: &[String]) -> Result<Vec<Plan>> {
    ids.iter()
        .map(|id| {
            let set = get(core, ws, id)?;
            if set.archived.is_none() {
                return Err(Error::Other(
                    "Only an archived session can be deleted".into(),
                ));
            }
            let mut trees: HashMap<_, _> = cleanup_preview(core, ws, id)?
                .into_iter()
                .map(|(m, c)| (m.repo, c))
                .collect();
            let rows = set
                .members
                .iter()
                .map(|m| {
                    let (tree, ignored) = match trees.remove(&m.repo) {
                        None => (Tree::Gone, 0),
                        Some(Ok(c)) if c.clean() => (Tree::Clean, c.ignored.len()),
                        Some(Ok(c)) => (Tree::Kept(dirty(&c)), c.ignored.len()),
                        Some(Err(_)) if checkout(core, m).is_none() => (Tree::Gone, 0),
                        Some(Err(e)) => (Tree::Kept(e.to_string()), 0),
                    };
                    Row {
                        repo: m.repo.clone(),
                        branch: m.branch.clone(),
                        tree,
                        merged: m.branch.as_ref().is_some_and(|b| merged(core, &m.repo, b)),
                        ignored,
                    }
                })
                .collect();
            Ok(Plan {
                id: set.id,
                name: set.name,
                rows,
            })
        })
        .collect()
}

/// Removes the clean worktrees, then the merged branches whose worktree is gone; returns what is left.
pub fn delete_checkouts(core: &AppState, ws: &str, id: &str, cancel: &Cancel) -> Result<Plan> {
    worktree::cancelled(cancel)?;
    super::tasks::tree::remove_all(core, ws, id)?;
    let plan = delete_preview(core, ws, &[id.into()])?.remove(0);
    for row in plan.rows.iter().filter(|r| r.tree == Tree::Clean) {
        worktree::cancelled(cancel)?;
        let job = Job {
            ws,
            id,
            repo: &row.repo,
            cancel,
            progress: &|_| {},
        };
        remove(core, job, false, false)?;
        worktree::cancelled(cancel)?;
    }
    for row in plan.rows.iter().filter(|r| r.merged) {
        worktree::cancelled(cancel)?;
        if let (Some(branch), false) = (&row.branch, matches!(row.tree, Tree::Kept(_))) {
            // A branch still checked out refuses, and stays.
            let _ = crate::api::delete_branch(core, &row.repo, branch, false);
        }
    }
    worktree::cancelled(cancel)?;
    Ok(delete_preview(core, ws, &[id.into()])?.remove(0))
}

/// Leaves the mission's line in the ledger, then removes the manifest and what sits beside it; `work-history.json` is the workspace's and stays.
pub fn delete_record(core: &AppState, ws: &str, id: &str) -> Result<()> {
    {
        let _guard = lock(core)?;
        let manifest = path(core, ws, id)?;
        let set = load(&manifest)?;
        if set.archived.is_none()
            || set.members.iter().any(|m| {
                holds_claim(core, &manifest, m)
                    || core.session_op_busy(&manifest, Path::new(&m.repo))
            })
        {
            return Err(Error::Other("The session still holds a worktree".into()));
        }
        ledger::leave(core, ws, &set)?;
        if let Some(dir) = manifest.parent() {
            fs::remove_dir_all(dir)?;
        }
    }
    let folders: Vec<_> = chat_root(core, ws, id).into_iter().collect();
    let _ = crate::chat_index::archive_session(core, ws, id, &folders);
    Ok(())
}
