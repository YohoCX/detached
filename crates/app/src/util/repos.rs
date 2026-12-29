//! Grouping repositories by product folder and naming collisions without repeating unique folders.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

use detached_core::any_path;
use detached_core::git::discovery::tell_apart;
use detached_core::types::RepoInfo;
use gpui_kit::App;
use kernel::calls::ScopeId;
use kernel::workspace::Workspace;

use super::{folder_name, in_folder};

const OTHER_FOLDERS: &str = "other-folders";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoGroup {
    pub key: String,
    pub name: String,
    pub folder: Option<String>,
    pub repos: Vec<GroupedRepo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupedRepo {
    pub path: String,
    pub logical_path: String,
    pub name: String,
    /// Dim parent prefix with trailing `/` when another repository shares `name`.
    pub parent: String,
    pub read_only: bool,
    pub solo: bool,
}

/// Groups repositories by their deepest common folder with two or more; the rest go to
/// `Other folders` at the end.
pub fn group_repos(repos: &[RepoInfo]) -> Vec<RepoGroup> {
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

    disambiguate_all(&mut groups);
    for group in &mut groups {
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

/// Folder label beside a repository's short name when another repository in `repos` shares that
/// short name; absent when the short name is unique.
pub fn repo_folders(repos: &[RepoInfo]) -> HashMap<String, String> {
    let mut by_short: HashMap<String, Vec<usize>> = HashMap::new();
    let logical: Vec<&str> = repos
        .iter()
        .map(|r| {
            r.worktree_of
                .as_deref()
                .unwrap_or(&r.path)
                .trim_end_matches(['/', '\\'])
        })
        .collect();
    for (i, path) in logical.iter().enumerate() {
        by_short
            .entry(folder_name(path).to_lowercase())
            .or_default()
            .push(i);
    }
    let mut out = HashMap::new();
    for indices in by_short.into_values() {
        let distinct: BTreeSet<&str> = indices.iter().map(|&i| logical[i]).collect();
        if distinct.len() < 2 {
            continue;
        }
        let mut depths = vec![1usize; indices.len()];
        loop {
            let labels: Vec<String> = indices
                .iter()
                .zip(&depths)
                .map(|(&i, &d)| parent_segments(logical[i], d))
                .collect();
            let mut counts: HashMap<String, usize> = HashMap::new();
            for l in &labels {
                *counts.entry(l.to_lowercase()).or_default() += 1;
            }
            let mut climbed = false;
            for (slot, (&i, label)) in indices.iter().zip(&labels).enumerate() {
                if counts.get(&label.to_lowercase()).copied().unwrap_or(0) > 1 {
                    let next = parent_segments(logical[i], depths[slot] + 1);
                    if next != *label {
                        depths[slot] += 1;
                        climbed = true;
                    }
                }
            }
            if !climbed {
                for (&i, label) in indices.iter().zip(labels) {
                    if !label.is_empty() {
                        out.insert(repos[i].path.clone(), label);
                    }
                }
                break;
            }
        }
    }
    out
}

/// The names of `(scope, path)` pairs, told apart across scopes.
pub fn names_of<'a>(
    repos: impl Iterator<Item = (&'a ScopeId, &'a str)>,
    cx: &App,
) -> HashMap<(ScopeId, String), String> {
    let w = Workspace::get(cx);
    let mut seen = HashSet::new();
    let mut scopes = Vec::new();
    let mut infos = Vec::new();
    for (scope, path) in repos {
        if seen.insert((scope, path)) {
            scopes.push(scope.clone());
            infos.push(RepoInfo {
                name: w.name_of_in(scope, path).into(),
                ..RepoInfo::at(path)
            });
        }
    }
    tell_apart(&mut infos);
    scopes
        .into_iter()
        .zip(infos)
        .map(|(scope, r)| ((scope, r.path), r.name))
        .collect()
}

/// The names of `repos` by their paths; those of a workspace that is not open are told apart here.
pub fn names_in<'a>(
    scope: &ScopeId,
    repos: impl Iterator<Item = &'a str>,
    cx: &App,
) -> HashMap<String, String> {
    names_of(repos.map(|path| (scope, path)), cx)
        .into_iter()
        .map(|((_, path), name)| (path, name))
        .collect()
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
    let mut depths = vec![0usize; groups.len()];
    loop {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for g in groups.iter() {
            *counts.entry(g.name.to_lowercase()).or_default() += 1;
        }
        let mut climbed = false;
        for (i, g) in groups.iter_mut().enumerate() {
            if counts.get(&g.name.to_lowercase()).copied().unwrap_or(0) > 1 {
                let prefix = parent_segments(&g.key, depths[i] + 1);
                if !prefix.is_empty() {
                    let next = format!("{prefix}/{}", folder_name(&g.key));
                    if next != g.name {
                        g.name = next;
                        depths[i] += 1;
                        climbed = true;
                    }
                }
            }
        }
        if !climbed {
            break;
        }
    }
}

fn disambiguate_all(groups: &mut [RepoGroup]) {
    let mut all_counts: HashMap<String, usize> = HashMap::new();
    for g in groups.iter() {
        for item in &g.repos {
            *all_counts.entry(item.name.to_lowercase()).or_default() += 1;
        }
    }
    for group in groups {
        disambiguate_items(group, &all_counts);
    }
}

fn disambiguate_items(group: &mut RepoGroup, all_counts: &HashMap<String, usize>) {
    let mut local_counts: HashMap<String, usize> = HashMap::new();
    for item in &group.repos {
        *local_counts.entry(item.name.to_lowercase()).or_default() += 1;
    }
    let mut depths = vec![0usize; group.repos.len()];
    for (i, item) in group.repos.iter_mut().enumerate() {
        let key = item.name.to_lowercase();
        let shared = |counts: &HashMap<String, usize>| counts.get(&key).is_some_and(|n| *n > 1);
        // The head of the group tells apart only what lies right in its folder.
        let under_head = group.folder.as_deref() == Some(parent(&item.logical_path));
        let needs_parent = match under_head {
            true => shared(&local_counts),
            false => shared(all_counts),
        };
        if !needs_parent {
            continue;
        }
        let prefix = match &group.folder {
            Some(folder) => {
                let rel = any_path::inside_slashed(&item.logical_path, folder).unwrap_or_default();
                let between = rel
                    .strip_suffix(&item.name)
                    .unwrap_or_default()
                    .trim_end_matches('/');
                if !between.is_empty() {
                    format!("{between}/")
                } else {
                    depths[i] = 1;
                    parent_prefix(&item.logical_path, 1)
                }
            }
            None => {
                depths[i] = 1;
                parent_prefix(&item.logical_path, 1)
            }
        };
        item.parent = prefix;
    }
    loop {
        let mut shown: HashMap<String, usize> = HashMap::new();
        for item in &group.repos {
            let full = format!("{}{}", item.parent, item.name).to_lowercase();
            *shown.entry(full).or_default() += 1;
        }
        let mut climbed = false;
        for (i, item) in group.repos.iter_mut().enumerate() {
            let full = format!("{}{}", item.parent, item.name).to_lowercase();
            if shown.get(&full).copied().unwrap_or(0) > 1 {
                let next_depth = depths[i] + 1;
                let next = parent_prefix(&item.logical_path, next_depth);
                if next != item.parent {
                    item.parent = next;
                    depths[i] = next_depth;
                    climbed = true;
                }
            }
        }
        if !climbed {
            break;
        }
    }
}

fn parent_prefix(path: &str, count: usize) -> String {
    let segs = parent_segments(path, count);
    if segs.is_empty() {
        String::new()
    } else {
        format!("{segs}/")
    }
}

fn parent_segments(path: &str, count: usize) -> String {
    let mut parts = Vec::new();
    let mut cur = parent(path);
    for _ in 0..count {
        if is_root(cur) {
            break;
        }
        parts.push(folder_name(cur));
        cur = parent(cur);
    }
    parts.reverse();
    parts.join("/")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(path: &str, folder: &str) -> RepoInfo {
        RepoInfo {
            path: path.into(),
            name: folder_name(path).into(),
            folder: folder.into(),
            worktree_of: None,
            read_only: false,
            held: false,
        }
    }

    #[test]
    fn groups_by_last_common_folder_with_two_or_more_and_puts_rest_under_other_folders() {
        let repos = [
            repo("/ws/acme/api", "/ws"),
            repo("/ws/acme/web", "/ws"),
            repo("/ws/acme/infra", "/ws"),
            repo("/ws/tools/cli", "/ws"),
            repo("/ws/tools/fmt", "/ws"),
            repo("/else/notes", "/else/notes"),
        ];
        let grouped = group_repos(&repos);
        let summary: Vec<(&str, Vec<String>)> = grouped
            .iter()
            .map(|g| {
                (
                    g.name.as_str(),
                    g.repos
                        .iter()
                        .map(|r| format!("{}{}", r.parent, r.name))
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("acme", vec!["api".into(), "infra".into(), "web".into()]),
                ("tools", vec!["cli".into(), "fmt".into()]),
                ("Other folders", vec!["notes".into()]),
            ]
        );
    }

    #[test]
    fn two_repos_of_the_same_name_are_never_shown_alike() {
        let two_groups = [
            repo("/ws/acme/api", "/ws"),
            repo("/ws/acme/web", "/ws"),
            repo("/ws/beta/api", "/ws"),
            repo("/ws/beta/web", "/ws"),
        ];
        let grouped = group_repos(&two_groups);
        assert_eq!(grouped[0].name, "acme");
        assert_eq!(grouped[0].repos[0].parent, "");
        assert_eq!(grouped[0].repos[0].name, "api");
        assert_eq!(grouped[1].name, "beta");
        assert_eq!(grouped[1].repos[0].parent, "");
        assert_eq!(grouped[1].repos[0].name, "api");

        // One deeper than its group's folder says where it is.
        let deeper = [
            repo("/ws/billing/api", "/ws"),
            repo("/ws/docs", "/ws"),
            repo("/ws/desk/api", "/ws"),
            repo("/ws/desk/web", "/ws"),
        ];
        let grouped = group_repos(&deeper);
        let shown =
            |g: usize| format!("{}{}", grouped[g].repos[0].parent, grouped[g].repos[0].name);
        assert_eq!([shown(0), shown(1)], ["api", "billing/api"]);

        // A lone repo in Other folders sharing a name with a grouped repo shows its parent.
        let mixed = [
            repo("/ws/acme/api", "/ws"),
            repo("/ws/acme/web", "/ws"),
            repo("/solo/api", "/solo/api"),
        ];
        let grouped = group_repos(&mixed);
        assert_eq!(grouped[0].name, "acme");
        assert_eq!(grouped[0].repos[0].parent, "");
        assert_eq!(grouped[1].name, "Other folders");
        assert_eq!(grouped[1].repos[0].parent, "solo/");

        // Two repos with the same short name inside one group show their intermediate parent.
        let one_group = [
            repo("/ws/acme/v1/api", "/ws"),
            repo("/ws/acme/v2/api", "/ws"),
            repo("/solo-a/tool", "/solo-a/tool"),
            repo("/solo-b/tool", "/solo-b/tool"),
        ];
        let grouped = group_repos(&one_group);
        assert_eq!(grouped[0].name, "acme");
        let names: Vec<_> = grouped[0]
            .repos
            .iter()
            .map(|r| format!("{}{}", r.parent, r.name))
            .collect();
        assert_eq!(names, ["v1/api", "v2/api"]);
        assert_eq!(grouped[1].name, "Other folders");
        let others: Vec<_> = grouped[1]
            .repos
            .iter()
            .map(|r| format!("{}{}", r.parent, r.name))
            .collect();
        assert_eq!(others, ["solo-a/tool", "solo-b/tool"]);

        // Two repos with the same immediate parent climb until distinct.
        let deep = [
            repo("/a/v1/api", "/a/v1/api"),
            repo("/b/v1/api", "/b/v1/api"),
        ];
        let grouped = group_repos(&deep);
        let names: Vec<_> = grouped[0]
            .repos
            .iter()
            .map(|r| format!("{}{}", r.parent, r.name))
            .collect();
        assert_eq!(names, ["a/v1/api", "b/v1/api"]);
    }

    #[test]
    fn solo_repos_in_same_folder_share_a_group() {
        let repos = [
            repo("/code/a", "/code/a"),
            repo("/code/b", "/code/b"),
            repo("/else/c", "/else/c"),
        ];
        let grouped = group_repos(&repos);
        assert_eq!(grouped[0].name, "code");
        assert!(grouped[0].repos.iter().all(|r| r.solo));
        assert_eq!(grouped[1].name, "Other folders");
        assert_eq!(grouped[1].repos[0].name, "c");
    }

    #[test]
    fn repo_folders_returns_only_colliding_names_and_climbs_when_parents_match() {
        let repos = [
            repo("/ws/acme/api", "/ws/acme"),
            repo("/ws/beta/api", "/ws/beta"),
            repo("/ws/acme/web", "/ws/acme"),
            repo("/a/v1/svc", "/a/v1/svc"),
            repo("/b/v1/svc", "/b/v1/svc"),
        ];
        let folders = repo_folders(&repos);
        assert_eq!(
            folders.get("/ws/acme/api").map(String::as_str),
            Some("acme")
        );
        assert_eq!(
            folders.get("/ws/beta/api").map(String::as_str),
            Some("beta")
        );
        assert_eq!(folders.get("/ws/acme/web"), None);
        assert_eq!(folders.get("/a/v1/svc").map(String::as_str), Some("a/v1"));
        assert_eq!(folders.get("/b/v1/svc").map(String::as_str), Some("b/v1"));
    }
}
