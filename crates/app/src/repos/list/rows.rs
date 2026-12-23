//! What the page of repositories and its picker list, grouped by folder, and each row's state.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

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
use kit::Tone;

use crate::repos::status::CheckoutStatus;
use crate::util::{folder_name, in_folder};

const OTHER_FOLDERS: &str = "other-folders";
const READ_ONLY: &str = "read-only-repos";
const REMOVED: &str = "removed";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::repos) struct RepoGroup {
    pub key: String,
    pub name: String,
    pub folder: Option<String>,
    pub repos: Vec<GroupedRepo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::repos) struct GroupedRepo {
    pub path: String,
    pub logical_path: String,
    pub name: String,
    /// Dim parent prefix with trailing `/` when another repository in the group shares `name`.
    pub parent: String,
    pub read_only: bool,
    pub solo: bool,
}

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
    ReadOnly,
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
            worktrees: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Badge {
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

/// Groups repositories by their deepest common folder with two or more; the rest go to
/// `Other folders` at the end.
pub(in crate::repos) fn group_repos(repos: &[RepoInfo]) -> Vec<RepoGroup> {
    let logical: Vec<&str> = repos
        .iter()
        .map(|r| {
            r.worktree_of
                .as_deref()
                .unwrap_or(&r.path)
                .trim_end_matches(['/', '\\'])
        })
        .collect();
    let candidates: Vec<Vec<String>> = repos
        .iter()
        .zip(&logical)
        .map(|(r, path)| candidate_folders(path, r.folder.trim_end_matches(['/', '\\'])))
        .collect();

    let mut folders: Vec<String> = candidates
        .iter()
        .flatten()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    folders.sort_by(|a, b| Reverse(depth(a)).cmp(&Reverse(depth(b))).then(a.cmp(b)));

    let mut assigned = vec![false; repos.len()];
    let mut groups = Vec::new();
    for dir in folders {
        let members: Vec<usize> = (0..repos.len())
            .filter(|&i| !assigned[i] && candidates[i].iter().any(|c| c == &dir))
            .collect();
        if members.len() >= 2 {
            for &i in &members {
                assigned[i] = true;
            }
            groups.push(RepoGroup {
                name: folder_name(&dir).to_owned(),
                key: dir.clone(),
                folder: Some(dir),
                repos: members
                    .into_iter()
                    .map(|i| grouped_item(&repos[i], logical[i]))
                    .collect(),
            });
        }
    }

    disambiguate_groups(&mut groups);
    groups.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.key.cmp(&b.key))
    });

    let rest: Vec<GroupedRepo> = (0..repos.len())
        .filter(|&i| !assigned[i])
        .map(|i| grouped_item(&repos[i], logical[i]))
        .collect();
    if !rest.is_empty() {
        groups.push(RepoGroup {
            key: OTHER_FOLDERS.into(),
            name: "Other folders".into(),
            folder: None,
            repos: rest,
        });
    }

    for group in &mut groups {
        disambiguate_items(group);
        group.repos.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.parent.to_lowercase().cmp(&b.parent.to_lowercase()))
                .then(a.path.cmp(&b.path))
        });
    }
    groups
}

fn grouped_item(repo: &RepoInfo, logical: &str) -> GroupedRepo {
    let folder = repo.folder.trim_end_matches(['/', '\\']);
    GroupedRepo {
        path: repo.path.clone(),
        logical_path: logical.to_owned(),
        name: folder_name(logical).to_owned(),
        parent: String::new(),
        read_only: repo.read_only,
        solo: repo.path.trim_end_matches(['/', '\\']) == folder,
    }
}

fn candidate_folders(path: &str, added_root: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = parent(path);
    while !is_root(cur) {
        out.push(cur.to_owned());
        if cur == added_root || !in_folder(cur, added_root) {
            break;
        }
        cur = parent(cur);
    }
    out
}

fn disambiguate_groups(groups: &mut [RepoGroup]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for g in groups.iter() {
        *counts.entry(g.name.to_lowercase()).or_default() += 1;
    }
    for g in groups.iter_mut() {
        if counts.get(&g.name.to_lowercase()).copied().unwrap_or(0) > 1 {
            let up = parent(&g.key);
            if !is_root(up) {
                g.name = format!("{}/{}", folder_name(up), g.name);
            }
        }
    }
}

fn disambiguate_items(group: &mut RepoGroup) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for item in &group.repos {
        *counts.entry(item.name.to_lowercase()).or_default() += 1;
    }
    for item in &mut group.repos {
        if counts.get(&item.name.to_lowercase()).copied().unwrap_or(0) <= 1 {
            continue;
        }
        let prefix = match &group.folder {
            Some(folder) => {
                let rel = item
                    .logical_path
                    .strip_prefix(folder.as_str())
                    .unwrap_or_default()
                    .trim_start_matches(['/', '\\']);
                let between = rel
                    .strip_suffix(&item.name)
                    .unwrap_or_default()
                    .trim_end_matches(['/', '\\']);
                if !between.is_empty() {
                    format!("{}/", slashed(between))
                } else {
                    parent_prefix(&item.logical_path)
                }
            }
            None => parent_prefix(&item.logical_path),
        };
        item.parent = prefix;
    }
}

fn parent_prefix(path: &str) -> String {
    let up = parent(path);
    if is_root(up) {
        String::new()
    } else {
        format!("{}/", folder_name(up))
    }
}

fn depth(path: &str) -> usize {
    path.split(['/', '\\']).filter(|s| !s.is_empty()).count()
}

fn is_root(path: &str) -> bool {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.is_empty() || (trimmed.len() == 2 && trimmed.as_bytes()[1] == b':')
}

fn parent(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let name = folder_name(trimmed);
    trimmed[..trimmed.len() - name.len()].trim_end_matches(['/', '\\'])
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
        .filter(|r| r.worktree_of.as_deref() == Some(main))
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

    let read_only: Vec<Row> = repos
        .iter()
        .filter(|r| r.read_only && r.worktree_of.is_none())
        .map(Row::of)
        .collect();
    if !read_only.is_empty() {
        out.push(Group {
            key: READ_ONLY.into(),
            name: "Read only".into(),
            kind: Kind::ReadOnly,
            rows: read_only,
        });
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
    let mains: Vec<RepoInfo> = repos
        .iter()
        .filter(|r| !r.read_only && r.worktree_of.is_none())
        .cloned()
        .collect();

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
                    let worktrees =
                        worktrees_of(&r.path, repos, sessions, tasks, &same_path, &branch_of);
                    Row {
                        path: r.path,
                        parent: r.parent,
                        name: r.name,
                        solo: r.solo,
                        read_only: r.read_only,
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

#[cfg(test)]
mod tests;
