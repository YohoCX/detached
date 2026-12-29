//! What the page of repositories and its picker list, grouped by folder, and each row's state.

use std::collections::HashSet;

use detached_core::git::error_summary;
use detached_core::sessions::Workset;
use detached_core::settings;
use detached_core::types::{RepoInfo, RepoStatus};
use gpui_kit::App;
use kernel::repo::{Repo, SyncError};
use kernel::workset::tasks::Tasks;
use kernel::workspace::Workspace;
use kit::{Tone, fuzzy};

use crate::repos::status::{CheckoutStatus, stands};
use crate::settings::{Owner, worktree_owner};
use crate::util::{folder_name, group_repos};

const REMOVED: &str = "removed";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorktreeRow {
    pub path: String,
    pub main: String,
    pub name: String,
    pub owner: Owner,
    pub held: bool,
    pub read_only: bool,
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
                held: r.held,
                read_only: r.read_only,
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

fn extra_groups(
    repos: &[RepoInfo],
    existing: &[Group],
    workspace: &settings::Workspace,
) -> Vec<Group> {
    let mut out = Vec::new();
    let mut seen_folders: HashSet<String> = HashSet::new();
    for folder in workspace
        .folders
        .iter()
        .map(|f| f.trim_end_matches(['/', '\\']))
    {
        let has_group = existing
            .iter()
            .any(|g| matches!(&g.kind, Kind::Folder { path, .. } if path == folder));
        let is_solo = repos
            .iter()
            .any(|r| r.path.trim_end_matches(['/', '\\']) == folder);
        if seen_folders.insert(folder.to_owned()) && !has_group && !is_solo {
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
        .filter(|path| {
            workspace
                .folders
                .iter()
                .any(|f| detached_core::any_path::inside(path, f).is_some())
        })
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
                folder: wt.folder.clone(),
                read_only: wt.read_only,
                ..RepoInfo::at(main)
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

    let extra = extra_groups(repos, &groups, workspace);
    groups.extend(extra);
    groups
}

pub(super) fn matches_find(group: &str, row: &Row, find: &str) -> (bool, bool) {
    if find.is_empty() {
        return (true, false);
    }
    let repo_hit = fuzzy::among(find, &[&format!("{group}/{}{}", row.parent, row.name)]);
    let wt_hit = row.worktrees.iter().any(|wt| {
        let path = format!("{group}/{}/{}", row.name, wt.name);
        fuzzy::among(find, &[&path, &wt.owner.label()])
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
        repo.and_then(|r| r.last_sync.as_ref()),
        worktree,
        name,
        merged_clean,
        matches!(cs, CheckoutStatus::Offline(_)),
    )
}

pub(super) fn describe_status(
    status: Option<Result<&RepoStatus, &str>>,
    last_sync: Option<&SyncError>,
    worktree: bool,
    name: &str,
    merged_clean: bool,
    offline: bool,
) -> CheckoutState {
    let status_err = status.and_then(Result::err);
    let sync_err = last_sync.map(SyncError::text);
    let error = status_err.or(sync_err);
    let fetch_error = status_err.is_none() && last_sync.is_some_and(SyncError::is_auto_fetch);

    let Some(s) = status.and_then(Result::ok) else {
        let (state, needs_hand) = unloaded_badge(error, fetch_error, offline);
        return CheckoutState {
            branch: None,
            state,
            needs_hand,
        };
    };

    let branch = branch_badge(s, worktree, name);
    let needs_hand = s.changes.iter().any(|c| c.conflicted)
        || s.in_progress.is_some()
        || (!worktree && s.branch.is_none())
        || error.is_some();
    let state = status_badge(s, error, fetch_error, worktree, merged_clean);
    CheckoutState {
        branch,
        state,
        needs_hand,
    }
}

fn error_badge(err: &str, fetch_error: bool) -> Badge {
    Badge {
        tone: Tone::Bad,
        text: match fetch_error {
            true => "fetch failed".into(),
            false => error_summary(err),
        },
        tip: Some(err.to_owned()),
    }
}

fn unloaded_badge(error: Option<&str>, fetch_error: bool, offline: bool) -> (Option<Badge>, bool) {
    match error {
        Some(err) => (Some(error_badge(err, fetch_error)), true),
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
            tip: None,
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
    error: Option<&str>,
    fetch_error: bool,
    worktree: bool,
    merged_clean: bool,
) -> Option<Badge> {
    let (tone, mut words) = stands(s);
    if tone != Tone::Bad
        && let Some(err) = error
    {
        return Some(error_badge(err, fetch_error));
    }
    if worktree && merged_clean && (words.is_empty() || words == ["not pushed"]) {
        words = vec!["merged and clean".into()];
    }
    (!words.is_empty()).then(|| {
        let text = words.join(", ");
        Badge {
            tone,
            tip: Some(text.clone()),
            text,
        }
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Merged {
    Yes,
    No,
    NoCommits,
    Unknown,
}

impl Merged {
    pub(super) fn from_branches(
        containing: &[String],
        wt_branch: &str,
        main_branch: Option<&str>,
        main_upstream: Option<&str>,
    ) -> Self {
        if containing.is_empty() {
            Self::NoCommits
        } else if is_merged_into(containing, wt_branch, main_branch, main_upstream) {
            Self::Yes
        } else {
            Self::No
        }
    }
}

/// Whether `containing` (branches containing a worktree's HEAD) shows the branch is merged.
fn is_merged_into(
    containing: &[String],
    wt_branch: &str,
    main_branch: Option<&str>,
    main_upstream: Option<&str>,
) -> bool {
    let defaults = detached_core::git::compare::DEFAULT_BRANCHES;
    containing.iter().any(|b| {
        b != wt_branch
            && (Some(b.as_str()) == main_branch
                || Some(b.as_str()) == main_upstream
                || defaults
                    .iter()
                    .any(|&d| b == d || b.strip_prefix("origin/") == Some(d)))
    })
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
