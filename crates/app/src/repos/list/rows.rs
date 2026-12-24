//! What the page of repositories and its picker list, grouped by folder, and each row's state.

use std::collections::HashSet;

use detached_core::council::{fix as council_fix, tree as council_tree};
use detached_core::git::error_summary;
use detached_core::git::files::slashed;
use detached_core::sessions::Workset;
use detached_core::sessions::tasks::tree as task_tree;
use detached_core::settings;
use detached_core::types::{InProgress, RepoInfo, RepoStatus};
use gpui_kit::App;
use kernel::repo::{Outcome, Repo};
use kernel::workset::tasks::Tasks;
use kernel::workspace::Workspace;
use kit::Tone;

use crate::repos::status::CheckoutStatus;
use crate::util::{folder_name, group_repos, in_folder};

const REMOVED: &str = "removed";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Owner {
    Mission(String),
    Agent,
    Hand,
}

impl Owner {
    pub fn label(&self) -> String {
        match self {
            Self::Mission(name) => format!("a mission's: {name}"),
            Self::Agent => "an agent's".into(),
            Self::Hand => "by hand".into(),
        }
    }

    pub fn removable(&self) -> bool {
        !matches!(self, Self::Mission(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorktreeRow {
    pub path: String,
    pub main: String,
    pub name: String,
    pub owner: Owner,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Folder { path: String, added: bool },
    Other,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Group {
    pub key: String,
    pub name: String,
    pub kind: Kind,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub path: String,
    pub parent: String,
    pub name: String,
    pub solo: bool,
    pub read_only: bool,
    pub external: bool,
    pub worktrees: Vec<WorktreeRow>,
}

impl Row {
    pub fn of(repo: &RepoInfo) -> Self {
        let folder = repo.folder.trim_end_matches(['/', '\\']);
        Self {
            path: repo.path.clone(),
            parent: String::new(),
            name: folder_name(&repo.path).to_owned(),
            solo: repo.path.trim_end_matches(['/', '\\']) == folder,
            read_only: repo.read_only,
            external: false,
            worktrees: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::repos) struct Badge {
    pub tone: Tone,
    pub text: String,
    pub tip: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CheckoutState {
    pub branch: Option<Badge>,
    pub state: Option<Badge>,
    pub needs_hand: bool,
}

/// Behind its upstream and ready to fast-forward without conflicts or an in-progress op.
fn can_fast_forward(s: &RepoStatus) -> bool {
    s.behind > 0
        && s.ahead == 0
        && s.in_progress.is_none()
        && s.branch.is_some()
        && s.upstream.is_some()
        && !s.upstream_gone
        && !s.changes.iter().any(|c| c.conflicted)
}

pub(in crate::repos) fn can_pull(path: &str, cx: &App) -> bool {
    let status = Repo::get(cx, path).and_then(Repo::status);
    status.is_some_and(can_fast_forward)
}

/// What a repository waits for or what is wrong with it; None before it is read.
pub(in crate::repos) fn state_of(path: &str, cx: &App) -> Option<Badge> {
    Repo::get(cx, path)?.status.as_ref()?;
    repo_state(path, false, "", false, cx).state
}

pub(super) fn worktree_owner(
    path: &str,
    branch: Option<&str>,
    sessions: &[Workset],
    tasks: Option<&Tasks>,
    same_path: impl Fn(&str, &str) -> bool,
) -> Owner {
    for set in sessions {
        if set
            .members
            .iter()
            .any(|m| m.claims_path() && same_path(&m.path, path))
        {
            return Owner::Mission(set.name.clone());
        }
    }
    if let Some(tasks) = tasks {
        let owns = tasks.values().any(|list| {
            let runs = list
                .tasks
                .iter()
                .filter_map(|t| t.run.as_ref())
                .chain(&list.over);
            runs.into_iter()
                .any(|r| !r.tree.is_empty() && same_path(&r.tree, path))
        });
        if owns {
            return Owner::Agent;
        }
    }
    if let Some(b) = branch
        && [task_tree::PREFIX, council_tree::PREFIX, council_fix::PREFIX]
            .into_iter()
            .any(|p| b.starts_with(&format!("{p}/")))
    {
        return Owner::Agent;
    }
    let norm = slashed(path);
    if norm.contains("/trees/tasks/") || norm.contains("/trees/trusted/") {
        return Owner::Agent;
    }
    Owner::Hand
}

fn worktrees_of(
    main: &str,
    repos: &[RepoInfo],
    sessions: &[Workset],
    tasks: Option<&Tasks>,
    same_path: &impl Fn(&str, &str) -> bool,
    branch_of: &impl Fn(&str) -> Option<String>,
) -> Vec<WorktreeRow> {
    let mut trees: Vec<_> = repos
        .iter()
        .filter(|r| r.worktree_of.as_deref().is_some_and(|m| same_path(m, main)))
        .map(|r| {
            let branch = branch_of(&r.path);
            let owner = worktree_owner(&r.path, branch.as_deref(), sessions, tasks, same_path);
            let name = if r.name.is_empty() {
                folder_name(&r.path).to_owned()
            } else {
                r.name.clone()
            };
            WorktreeRow {
                path: r.path.clone(),
                main: main.to_owned(),
                name,
                owner,
            }
        })
        .collect();
    trees.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.path.cmp(&b.path))
    });
    trees
}

fn extra_groups(repos: &[RepoInfo], workspace: &settings::Workspace) -> Vec<Group> {
    let mut out = Vec::new();
    let mut seen_folders: HashSet<String> = HashSet::new();
    for folder in workspace
        .folders
        .iter()
        .map(|f| f.trim_end_matches(['/', '\\']))
    {
        if seen_folders.insert(folder.to_owned())
            && !repos.iter().any(|r| in_folder(&r.path, folder))
        {
            out.push(Group {
                key: folder.to_owned(),
                name: folder_name(folder).to_owned(),
                kind: Kind::Folder {
                    path: folder.to_owned(),
                    added: true,
                },
                rows: vec![],
            });
        }
    }

    let removed: Vec<Row> = workspace
        .excluded_repos
        .iter()
        .map(|path| Row {
            path: path.clone(),
            parent: String::new(),
            name: folder_name(path).to_owned(),
            solo: false,
            read_only: false,
            external: false,
            worktrees: vec![],
        })
        .collect();
    if !removed.is_empty() {
        out.push(Group {
            key: REMOVED.into(),
            name: "Removed".into(),
            kind: Kind::Removed,
            rows: removed,
        });
    }
    out
}

/// The groups of a workspace, with each repository's worktrees nested under it.
pub(super) fn groups(
    repos: &[RepoInfo],
    workspace: Option<&settings::Workspace>,
    sessions: &[Workset],
    tasks: Option<&Tasks>,
    same_path: impl Fn(&str, &str) -> bool,
    branch_of: impl Fn(&str) -> Option<String>,
) -> Vec<Group> {
    let Some(workspace) = workspace else {
        return vec![];
    };
    let added: HashSet<String> = workspace
        .folders
        .iter()
        .map(|f| f.trim_end_matches(['/', '\\']).to_owned())
        .collect();
    let mut mains: Vec<RepoInfo> = repos
        .iter()
        .filter(|r| r.worktree_of.is_none())
        .cloned()
        .collect();
    let mut external_mains: Vec<String> = Vec::new();
    for wt in repos.iter().filter(|r| r.worktree_of.is_some()) {
        let Some(main) = wt.worktree_of.as_deref() else {
            continue;
        };
        if !mains.iter().any(|r| same_path(&r.path, main)) {
            external_mains.push(main.to_owned());
            mains.push(RepoInfo {
                path: main.to_owned(),
                name: folder_name(main).to_owned(),
                folder: wt.folder.clone(),
                worktree_of: None,
                read_only: wt.read_only,
            });
        }
    }

    let mut groups: Vec<Group> = group_repos(&mains)
        .into_iter()
        .map(|g| {
            let kind = match g.folder {
                Some(path) => {
                    let is_added = added.contains(&path);
                    Kind::Folder {
                        path,
                        added: is_added,
                    }
                }
                None => Kind::Other,
            };
            let rows = g
                .repos
                .into_iter()
                .map(|r| {
                    let external = external_mains.iter().any(|m| same_path(m, &r.path));
                    let worktrees =
                        worktrees_of(&r.path, repos, sessions, tasks, &same_path, &branch_of);
                    Row {
                        path: r.path,
                        parent: r.parent,
                        name: r.name,
                        solo: r.solo,
                        read_only: r.read_only,
                        external,
                        worktrees,
                    }
                })
                .collect();
            Group {
                key: g.key,
                name: g.name,
                kind,
                rows,
            }
        })
        .collect();

    groups.extend(extra_groups(repos, workspace));
    groups
}

pub(super) fn matches_find(group: &str, row: &Row, find: &str) -> (bool, bool) {
    if find.is_empty() {
        return (true, false);
    }
    let repo_text = format!("{group}/{}{}", row.parent, row.name).to_lowercase();
    let repo_hit = repo_text.contains(find);
    let wt_hit = row.worktrees.iter().any(|wt| {
        wt.name.to_lowercase().contains(find)
            || wt.owner.label().to_lowercase().contains(find)
            || format!("{group}/{}/{}", row.name, wt.name)
                .to_lowercase()
                .contains(find)
    });
    (repo_hit || wt_hit, wt_hit)
}

pub(super) fn repo_state(
    path: &str,
    worktree: bool,
    name: &str,
    merged_clean: bool,
    cx: &App,
) -> CheckoutState {
    let cs = CheckoutStatus::read(path, cx);
    let repo = Repo::get(cx, path);
    let status = match cs.value() {
        Some(s) => Some(Ok(s)),
        None => repo
            .and_then(|r| r.status.as_ref())
            .and_then(|r| r.as_ref().err().map(|e| Err(e.as_str()))),
    };
    describe_status(
        status,
        repo.and_then(|r| r.outcome.as_ref()),
        repo.and_then(|r| r.auto_fetch_error.as_deref()),
        worktree,
        name,
        merged_clean,
        matches!(cs, CheckoutStatus::Offline(_)),
    )
}

pub(super) fn describe_status(
    status: Option<Result<&RepoStatus, &str>>,
    outcome: Option<&Outcome>,
    auto_fetch_error: Option<&str>,
    worktree: bool,
    name: &str,
    merged_clean: bool,
    offline: bool,
) -> CheckoutState {
    let status_err = status.and_then(Result::err);
    let outcome_err = outcome.filter(|o| !o.ok).map(|o| o.text.as_str());
    let error = status_err.or(outcome_err).or(auto_fetch_error);

    let Some(s) = status.and_then(Result::ok) else {
        let (state, needs_hand) = unloaded_badge(error, auto_fetch_error.is_some(), offline);
        return CheckoutState {
            branch: None,
            state,
            needs_hand,
        };
    };

    let branch = branch_badge(s, worktree, name);
    let conflicts = s.changes.iter().filter(|c| c.conflicted).count();
    let needs_hand = conflicts > 0
        || s.in_progress.is_some()
        || (!worktree && s.branch.is_none())
        || error.is_some();
    let state = status_badge(
        s,
        conflicts,
        error,
        auto_fetch_error.is_some(),
        worktree,
        merged_clean,
    );
    CheckoutState {
        branch,
        state,
        needs_hand,
    }
}

fn unloaded_badge(error: Option<&str>, fetch_error: bool, offline: bool) -> (Option<Badge>, bool) {
    match error {
        Some(err) => (
            Some(Badge {
                tone: Tone::Bad,
                text: if fetch_error {
                    "fetch failed".into()
                } else {
                    error_summary(err)
                },
                tip: Some(err.to_owned()),
            }),
            true,
        ),
        None if offline => (
            Some(Badge {
                tone: Tone::Dim,
                text: "Offline".into(),
                tip: None,
            }),
            false,
        ),
        None => (
            Some(Badge {
                tone: Tone::Dim,
                text: "Reading…".into(),
                tip: None,
            }),
            false,
        ),
    }
}

fn branch_badge(s: &RepoStatus, worktree: bool, name: &str) -> Option<Badge> {
    match &s.branch {
        Some(b) if worktree && (b == name || b == folder_name(name)) => None,
        Some(b) => Some(Badge {
            tone: Tone::Dim,
            text: b.clone(),
            tip: Some(b.clone()),
        }),
        None if !worktree => Some(Badge {
            tone: Tone::Waits,
            text: "no branch".into(),
            tip: Some("The main checkout is on no branch".into()),
        }),
        None => Some(Badge {
            tone: Tone::Dim,
            text: "no branch".into(),
            tip: None,
        }),
    }
}

fn status_badge(
    s: &RepoStatus,
    conflicts: usize,
    error: Option<&str>,
    fetch_error: bool,
    worktree: bool,
    merged_clean: bool,
) -> Option<Badge> {
    if matches!(s.in_progress, Some(InProgress::Rebase)) {
        let tip = (conflicts > 0).then(|| {
            let files = kit::fmt::count(conflicts, "file has", "files have");
            format!("{files} conflicts")
        });
        return Some(Badge {
            tone: Tone::Bad,
            text: "rebase stopped".into(),
            tip,
        });
    }
    if conflicts > 0 {
        let files = kit::fmt::count(conflicts, "file has", "files have");
        return Some(Badge {
            tone: Tone::Bad,
            text: "conflicts".into(),
            tip: Some(format!("{files} conflicts")),
        });
    }
    if let Some(op) = &s.in_progress {
        let text = match op {
            InProgress::Rebase => "rebase stopped",
            InProgress::Merge => "merge stopped",
            InProgress::CherryPick => "cherry-pick stopped",
            InProgress::Revert => "revert stopped",
            InProgress::Bisect => "bisect in progress",
        };
        return Some(Badge {
            tone: Tone::Bad,
            text: text.into(),
            tip: None,
        });
    }
    if let Some(err) = error {
        let text = if fetch_error {
            "fetch failed".to_owned()
        } else {
            error_summary(err)
        };
        return Some(Badge {
            tone: Tone::Bad,
            text,
            tip: Some(err.to_owned()),
        });
    }
    let mut parts = Vec::new();
    if s.behind > 0 {
        parts.push(format!("{} to pull", s.behind));
    }
    if s.ahead > 0 {
        parts.push(format!("{} to push", s.ahead));
    }
    if !s.changes.is_empty() {
        parts.push(kit::fmt::count(s.changes.len(), "change", "changes"));
    }
    if parts.is_empty() && worktree && merged_clean {
        parts.push("merged and clean".into());
    }
    if s.head.is_none() {
        parts.push("no commits yet".into());
    }
    (!parts.is_empty()).then(|| {
        let text = parts.join(", ");
        Badge {
            tone: Tone::Dim,
            tip: Some(text.clone()),
            text,
        }
    })
}

/// Whether `containing` (branches containing a worktree's HEAD) shows the branch is merged.
pub(super) fn is_merged_into(
    containing: &[String],
    wt_branch: &str,
    main_branch: Option<&str>,
    main_upstream: Option<&str>,
) -> bool {
    let targets = [
        main_branch,
        main_upstream,
        Some("main"),
        Some("master"),
        Some("origin/main"),
        Some("origin/master"),
    ];
    containing
        .iter()
        .any(|b| b != wt_branch && targets.into_iter().flatten().any(|t| b == t))
}

pub(crate) fn behind(cx: &App) -> Vec<String> {
    let w = Workspace::get(cx);
    w.repos()
        .iter()
        .filter(|r| can_pull(&r.path, cx))
        .map(|r| r.path.clone())
        .collect()
}

#[cfg(test)]
mod tests;
