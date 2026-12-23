//! What the page of repositories lists, group by group, and what it says about each.

use std::collections::HashSet;

use detached_core::git::files::slashed;
use detached_core::settings;
use detached_core::types::{InProgress, RepoInfo, RepoStatus};
use kernel::repo::Repo;
use kit::Tone;

use crate::util::{folder_name, in_folder};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    /// An added folder; its path.
    Folder(String),
    /// Repositories added one by one, which stand in the same folder.
    Single,
    ReadOnly,
    /// Taken off the list.
    Removed,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Group {
    pub key: String,
    pub name: String,
    pub kind: Kind,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub path: String,
    /// The folders between the group and the repository, with a `/` after them.
    pub under: String,
    pub name: String,
    pub worktree: bool,
    /// It was added by itself, so its folder goes with it.
    pub solo: bool,
    pub read_only: bool,
}

impl Row {
    pub fn of(repo: &RepoInfo) -> Self {
        Self::new(repo, repo.folder.trim_end_matches(['/', '\\']))
    }

    fn new(repo: &RepoInfo, folder: &str) -> Self {
        let name = folder_name(&repo.path).to_owned();
        let between = repo.path.strip_prefix(folder).unwrap_or_default();
        let between = between.trim_start_matches(['/', '\\']);
        Row {
            under: slashed(between.strip_suffix(&name).unwrap_or_default()),
            name,
            worktree: repo.worktree_of.is_some(),
            solo: repo.path == folder,
            read_only: repo.read_only,
            path: repo.path.clone(),
        }
    }
}

const READ_ONLY: &str = "read-only-repos";
const REMOVED: &str = "removed";

/// The groups of a workspace; `find` keeps the rows with it in the group's name or the path.
pub(super) fn groups(
    repos: &[RepoInfo],
    workspace: Option<&settings::Workspace>,
    find: &str,
) -> Vec<Group> {
    let Some(workspace) = workspace else {
        return vec![];
    };
    let mut groups: Vec<Group> = vec![];
    let mut seen = HashSet::new();
    let folders = workspace.folders.iter();
    for folder in folders.map(|f| f.trim_end_matches(['/', '\\'])) {
        if !seen.insert(folder) {
            continue;
        }
        let inside: Vec<_> = repos
            .iter()
            .filter(|r| in_folder(&r.path, folder) && !under_main(r, repos))
            .collect();
        let rows = inside.iter().filter(|r| !r.read_only);
        let rows: Vec<_> = rows
            .flat_map(|r| with_worktrees(r, repos, folder))
            .collect();
        if matches!(inside[..], [r] if r.path == folder) {
            let at = parent(folder);
            match groups.iter_mut().find(|g| g.key == at) {
                Some(group) => group.rows.extend(rows),
                None if rows.is_empty() => {}
                None => groups.push(Group {
                    key: at.into(),
                    name: folder_name(at).into(),
                    kind: Kind::Single,
                    rows,
                }),
            }
        } else if inside.is_empty() || !rows.is_empty() {
            let group = Group {
                key: folder.into(),
                name: folder_name(folder).into(),
                kind: Kind::Folder(folder.into()),
                rows,
            };
            match groups.iter_mut().find(|g| g.key == folder) {
                Some(single) => {
                    let more = std::mem::replace(single, group).rows;
                    single.rows.extend(more);
                }
                None => groups.push(group),
            }
        }
    }
    let read_only = repos
        .iter()
        .filter(|r| r.read_only && r.worktree_of.is_none());
    let read_only = read_only.map(|r| Row {
        solo: r.path == r.folder.trim_end_matches(['/', '\\']),
        under: String::new(),
        ..Row::new(r, parent(&r.path))
    });
    let removed = workspace.excluded_repos.iter().map(|path| Row {
        path: path.clone(),
        under: String::new(),
        name: folder_name(path).into(),
        worktree: false,
        solo: false,
        read_only: false,
    });
    groups.extend([
        Group {
            key: READ_ONLY.into(),
            name: "Read only".into(),
            kind: Kind::ReadOnly,
            rows: read_only.collect(),
        },
        Group {
            key: REMOVED.into(),
            name: "Removed".into(),
            kind: Kind::Removed,
            rows: removed.collect(),
        },
    ]);
    let find = find.trim().to_lowercase();
    groups.retain_mut(|group| {
        let name = group.name.to_lowercase();
        group.rows.retain(|r| {
            let path = format!("{name}/{}{}", r.under, r.name).to_lowercase();
            path.contains(&find)
        });
        let folder = matches!(group.kind, Kind::Folder(_)) && find.is_empty();
        folder || !group.rows.is_empty()
    });
    groups
}

/// Whether it is a worktree of a listed repository, whose row it stands under.
fn under_main(repo: &RepoInfo, repos: &[RepoInfo]) -> bool {
    (repo.worktree_of.as_ref()).is_some_and(|main| repos.iter().any(|r| r.path == *main))
}

fn with_worktrees(repo: &RepoInfo, repos: &[RepoInfo], folder: &str) -> Vec<Row> {
    let of = |r: &&RepoInfo| r.worktree_of.as_ref() == Some(&repo.path);
    let worktrees = repos.iter().filter(of).map(|r| Row {
        under: format!("{}/", folder_name(&repo.path)),
        solo: false,
        ..Row::new(r, parent(&r.path))
    });
    [Row::new(repo, folder)]
        .into_iter()
        .chain(worktrees)
        .collect()
}

fn parent(path: &str) -> &str {
    path[..path.len() - folder_name(path).len()].trim_end_matches(['/', '\\'])
}

/// What is wrong with a repository, in words; nothing when all is well.
pub(super) fn trouble(repo: &Repo) -> Option<(Tone, String)> {
    let status = match repo.status.as_ref()? {
        Ok(status) => status,
        Err(error) => return Some((Tone::Bad, error.clone())),
    };
    let failed = repo.outcome.as_ref().filter(|o| !o.ok).map(|o| &o.text);
    in_status(status).or_else(|| {
        let error = failed.or(repo.auto_fetch_error.as_ref())?;
        Some((Tone::Bad, error.clone()))
    })
}

fn in_status(s: &RepoStatus) -> Option<(Tone, String)> {
    let conflicts = s.changes.iter().filter(|c| c.conflicted).count();
    let half = s.in_progress.as_ref().map(|p| match p {
        InProgress::Merge => "A merge is not finished",
        InProgress::Rebase => "A rebase is not finished",
        InProgress::CherryPick => "A cherry-pick is not finished",
        InProgress::Revert => "A revert is not finished",
        InProgress::Bisect => "A bisect is not finished",
    });
    if conflicts > 0 {
        let files = kit::fmt::count(conflicts, "file has", "files have");
        return Some((Tone::Bad, format!("{files} conflicts")));
    }
    if let Some(half) = half {
        return Some((Tone::Waits, half.into()));
    }
    if s.branch.is_none() {
        let at = s.head.as_deref().map_or("", |h| kit::fmt::short_sha(h, 8));
        return Some((Tone::Waits, format!("On no branch, at {at}")));
    }
    if s.upstream_gone {
        return Some((Tone::Waits, "Its branch is gone from the server".into()));
    }
    (s.ahead > 0 && s.behind > 0).then(|| {
        let text = "This branch and the server's both have new commits";
        (Tone::Waits, text.into())
    })
}

/// Commits to push and to pull, in arrows and in words.
pub(super) fn ahead_behind(s: &RepoStatus) -> (String, String) {
    let parts = [("↑", s.ahead, "to push"), ("↓", s.behind, "to pull")];
    let some = parts.into_iter().filter(|(_, n, _)| *n > 0);
    let (arrows, words): (Vec<_>, Vec<_>) = some
        .map(|(arrow, n, to)| {
            let commits = kit::fmt::count(n as usize, "commit", "commits");
            (format!("{arrow}{n}"), format!("{commits} {to}"))
        })
        .unzip();
    (arrows.join(" "), words.join(", "))
}

#[cfg(test)]
mod tests {
    use detached_core::types::FileChange;

    use super::*;

    fn repo(path: &str) -> RepoInfo {
        RepoInfo {
            path: path.into(),
            name: folder_name(path).into(),
            folder: "/code".into(),
            worktree_of: None,
            read_only: false,
        }
    }

    fn workspace(folders: &[&str]) -> settings::Workspace {
        settings::Workspace {
            folders: folders.iter().map(|f| f.to_string()).collect(),
            ..settings::Workspace::default()
        }
    }

    fn drawn(groups: &[Group]) -> Vec<String> {
        let rows = |g: &Group| {
            let rows = g.rows.iter().map(|r| format!("  {}{}", r.under, r.name));
            [g.name.clone()].into_iter().chain(rows).collect::<Vec<_>>()
        };
        groups.iter().flat_map(rows).collect()
    }

    #[test]
    fn a_folder_lists_its_repositories_with_their_worktrees_under_them() {
        let worktree = RepoInfo {
            worktree_of: Some("/code/shop".into()),
            ..repo("/trees/shop-fix")
        };
        let repos = [repo("/code/shop"), repo("/code/team/api"), worktree];
        let groups = groups(&repos, Some(&workspace(&["/code/", "/code"])), "");
        let want = ["code", "  shop", "  shop/shop-fix", "  team/api"];
        assert_eq!(drawn(&groups), want);
        assert!(groups[0].rows[1].worktree);
    }

    #[test]
    fn repositories_added_one_by_one_stand_by_the_folder_they_are_in() {
        let repos = [repo("/code/a"), repo("/code/b"), repo("/else/c")];
        let added = workspace(&["/code/a", "/else/c", "/code/b"]);
        let groups = groups(&repos, Some(&added), "");
        assert_eq!(drawn(&groups), ["code", "  a", "  b", "else", "  c"]);
        assert!(groups.iter().all(|g| g.kind == Kind::Single));
        assert!(groups[0].rows.iter().all(|r| r.solo));
    }

    #[test]
    fn read_only_and_removed_ones_come_last_and_an_empty_folder_stays() {
        let docs = RepoInfo {
            read_only: true,
            ..repo("/code/docs")
        };
        let mut added = workspace(&["/code", "/empty"]);
        added.excluded_repos = vec!["/code/old".into()];
        let repos = [repo("/code/a"), docs];
        let want = [
            "code",
            "  a",
            "empty",
            "Read only",
            "  docs",
            "Removed",
            "  old",
        ];
        assert_eq!(drawn(&groups(&repos, Some(&added), "")), want);
        assert_eq!(
            drawn(&groups(&repos, Some(&added), " DOC")),
            ["Read only", "  docs"]
        );
        assert_eq!(
            drawn(&groups(&repos, Some(&added), "code/")),
            ["code", "  a"]
        );
    }

    fn status() -> RepoStatus {
        RepoStatus {
            branch: Some("main".into()),
            head: Some("0123456789".into()),
            upstream: Some("origin/main".into()),
            upstream_gone: false,
            ahead: 0,
            behind: 0,
            changes: vec![],
            last_commit: None,
            in_progress: None,
        }
    }

    #[test]
    fn trouble_is_said_in_words_and_the_worst_of_it() {
        let said = |s: RepoStatus| in_status(&s).map(|(_, text)| text);
        assert_eq!(said(status()), None);
        assert_eq!(
            said(RepoStatus {
                behind: 3,
                ..status()
            }),
            None
        );
        let detached = RepoStatus {
            branch: None,
            ..status()
        };
        assert_eq!(said(detached).unwrap(), "On no branch, at 01234567");
        let conflict = RepoStatus {
            in_progress: Some(InProgress::Merge),
            changes: vec![FileChange {
                path: "a".into(),
                orig_path: None,
                index: 'U',
                worktree: 'U',
                conflicted: true,
            }],
            ..status()
        };
        assert_eq!(said(conflict).unwrap(), "1 file has conflicts");
        let apart = RepoStatus {
            ahead: 1,
            behind: 2,
            ..status()
        };
        assert!(said(apart).unwrap().starts_with("This branch and"));
        let (arrows, words) = ahead_behind(&RepoStatus {
            ahead: 1,
            behind: 2,
            ..status()
        });
        assert_eq!(arrows, "↑1 ↓2");
        assert_eq!(words, "1 commit to push, 2 commits to pull");
    }
}
