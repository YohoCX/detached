//! Deleting sessions: clean worktrees and merged branches first, then the record.

use super::acceptance::ancestor;
use super::*;
use crate::logger;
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
    /// Merged nowhere here, but the server has all of it.
    #[serde(default)]
    pub pushed: bool,
    #[serde(default)]
    pub ignored: usize,
    /// `Cleanup::goes`; none from an older host.
    #[serde(default)]
    pub goes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: String,
    pub name: String,
    pub rows: Vec<Row>,
    /// What its chats wrote into their own folders.
    #[serde(default)]
    pub files: Vec<String>,
    /// How many worktrees of its tasks are there.
    #[serde(default)]
    pub tasks: usize,
}

impl Plan {
    /// A worktree that stays keeps the record and its chats.
    pub fn keeps_record(&self) -> bool {
        self.rows.iter().any(|r| matches!(r.tree, Tree::Kept(_)))
    }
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
    } else {
        let files = match c.changes + c.untracked {
            1 => "1 changed file".into(),
            n => format!("{n} changed files"),
        };
        match c.ignored.len() {
            0 => files,
            1 => format!("{files}, 1 ignored path"),
            n => format!("{files}, {n} ignored paths"),
        }
    }
}

/// Merged the way `git branch -d` reads it, into its upstream, else the checkout's HEAD; and
/// whether only the upstream holds it.
fn merged(core: &AppState, repo: &str, branch: &str) -> (bool, bool) {
    let (env, repo) = (core.env(), Path::new(repo));
    let held = |by: &str| ancestor(&env, repo, &format!("refs/heads/{branch}"), by);
    let here = held("HEAD").unwrap_or(false);
    match held(&format!("{branch}@{{upstream}}")) {
        Ok(there) => (there, there && !here),
        Err(_) => (here, false),
    }
}

/// How many files of the chats are named.
const NAMED: usize = 100;

/// The files under `dir`, by their paths in it; hidden ones are the agents' own.
fn files(dir: &Path) -> Vec<String> {
    let (mut found, mut left) = (vec![], vec![dir.to_path_buf()]);
    while let Some(at) = left.pop() {
        for entry in fs::read_dir(&at).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                left.push(entry.path());
            } else if let Ok(path) = entry.path().strip_prefix(dir) {
                // The first part is the chat's id.
                let path: PathBuf = path.iter().skip(1).collect();
                found.push(path.display().to_string());
            }
            if found.len() == NAMED {
                return found;
            }
        }
    }
    found.sort();
    found
}

pub fn delete_preview(core: &AppState, ws: &str, ids: &[String]) -> Result<Vec<Plan>> {
    ids.iter()
        .map(|id| {
            let set = get(core, ws, id)?;
            let mut trees: HashMap<_, _> = cleanup_preview(core, ws, id)?
                .into_iter()
                .map(|(m, c)| (m.repo, c))
                .collect();
            let rows = set
                .members
                .iter()
                .map(|m| {
                    let cleanup = trees.remove(&m.repo);
                    let goes = (cleanup.as_ref()).and_then(|c| c.as_ref().ok()?.goes());
                    let (tree, ignored) = match cleanup {
                        None => (Tree::Gone, 0),
                        Some(Ok(c)) if c.clean() => (Tree::Clean, c.ignored.len()),
                        Some(Ok(c)) => (Tree::Kept(dirty(&c)), c.ignored.len()),
                        Some(Err(_)) if !present(Path::new(&m.path)) => (Tree::Gone, 0),
                        Some(Err(e)) => (Tree::Kept(e.to_string()), 0),
                    };
                    let branch = m.branch.as_ref();
                    let (merged, pushed) =
                        branch.map_or((false, false), |b| merged(core, &m.repo, b));
                    Row {
                        repo: m.repo.clone(),
                        branch: m.branch.clone(),
                        tree,
                        merged,
                        pushed,
                        ignored,
                        goes,
                    }
                })
                .collect();
            Ok(Plan {
                files: chat_root(core, ws, &set.id).map_or(vec![], |dir| files(&dir)),
                tasks: tasks::tree::count(core, ws, &set.id).unwrap_or(0),
                id: set.id,
                name: set.name,
                rows,
            })
        })
        .collect()
}

/// Archives a live one, removes the clean worktrees, those of the tasks unless the mission stays, then
/// the merged branches whose worktree is gone; returns what is left.
pub fn delete_checkouts(core: &AppState, ws: &str, id: &str, cancel: &Cancel) -> Result<Plan> {
    worktree::cancelled(cancel)?;
    if get(core, ws, id)?.archived.is_none() {
        archive(core, ws, id)?;
    }
    provision::release_all_gone(core, ws, id)?;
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
    if !plan.keeps_record() {
        tasks::tree::remove_all(core, ws, id, None)?;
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

/// Leaves the mission's line in the ledger, then removes the manifest and what sits beside it. What
/// was finished stays in the workspace's `work-history.json`.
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
        // A damaged history does not hold the mission.
        let _ = finish::forget(core, ws, id);
        ledger::leave(core, ws, &set)?;
        if let Some(dir) = manifest.parent() {
            fs::remove_dir_all(dir)?;
        }
        logger::info("mission", format!("{} is deleted", provision::told(&set)));
    }
    let folders: Vec<_> = chat_root(core, ws, id).into_iter().collect();
    let _ = crate::chat_index::archive_session(core, ws, id, &folders);
    Ok(())
}
