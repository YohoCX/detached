use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use crate::capped::CapMap;
use crate::env::Env;
use crate::error::Result;
pub use crate::git::merge_tree::Conflict;
use crate::git::{diff, merge_tree, status};
use crate::state::AppState;

use super::{ComparisonBase, Member, read_worksets, real};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Overlap {
    pub repo: String,
    pub session: String,
    pub paths: Vec<String>,
    /// Exact colliding files and 1-based hunk lines from `git merge-tree --write-tree`.
    #[serde(default)]
    pub conflicts: Vec<Conflict>,
    /// Suggested merge order for sessions touching this repository (cleanest first).
    #[serde(default)]
    pub merge_order: Vec<String>,
}

struct MemberInfo {
    head: Option<String>,
    dirty: bool,
    paths: HashSet<String>,
}

struct Entry<'a> {
    session_name: &'a str,
    member: &'a Member,
    head: Option<String>,
    dirty: bool,
    paths: HashSet<String>,
    rev: Option<Option<String>>,
}

enum PairCheck {
    Clean,
    Conflicts(Vec<Conflict>),
    Fallback(Vec<String>),
}

impl PairCheck {
    fn weight(&self) -> usize {
        match self {
            Self::Clean => 0,
            Self::Conflicts(cs) => cs.iter().map(Conflict::hunks).sum(),
            Self::Fallback(ps) => ps.len(),
        }
    }
}

pub fn overlaps(core: &AppState, session: &str, repos: &[String]) -> Result<Vec<Overlap>> {
    if repos.is_empty() {
        return Ok(vec![]);
    }
    let attached: HashSet<PathBuf> = repos.iter().map(|r| real(Path::new(r))).collect();
    let key = |m: &Member| real(Path::new(&m.repo));
    let mut problems = vec![];
    let manifests = super::collect_manifests(core, &mut problems)?;
    let Some((_, current)) = manifests
        .iter()
        .find(|(_, s)| s.id == session && s.visible())
    else {
        return Ok(vec![]);
    };
    let mine: HashSet<PathBuf> = current
        .members
        .iter()
        .filter(|m| m.claims_path())
        .map(key)
        .filter(|r| attached.contains(r))
        .collect();
    let shared: HashSet<PathBuf> = manifests
        .iter()
        .filter(|(_, s)| s.id != session && s.visible())
        .flat_map(|(_, s)| &s.members)
        .filter(|m| m.claims_path())
        .map(key)
        .filter(|r| mine.contains(r))
        .collect();
    if shared.is_empty() {
        return Ok(vec![]);
    }
    let listing = read_worksets(core, shared)?;
    let Some(current) = listing.sets.iter().find(|s| s.id == session && s.visible()) else {
        return Ok(vec![]);
    };
    let mut by_repo: HashMap<PathBuf, Vec<(&str, &Member)>> = HashMap::new();
    for m in current
        .members
        .iter()
        .filter(|m| m.claims_path() && m.state.usable())
    {
        by_repo.entry(key(m)).or_default().push((&current.name, m));
    }
    for other in listing
        .sets
        .iter()
        .filter(|s| s.id != session && s.visible())
    {
        for m in other
            .members
            .iter()
            .filter(|m| m.claims_path() && m.state.usable())
        {
            if let Some(group) = by_repo.get_mut(&key(m)) {
                group.push((&other.name, m));
            }
        }
    }
    let env = core.env();
    let mut warnings = vec![];
    for members in by_repo.values() {
        if members.len() >= 2 {
            repo_overlaps(&env, members, &mut warnings);
        }
    }
    warnings.sort();
    Ok(warnings)
}

fn repo_overlaps(env: &Env, members: &[(&str, &Member)], warnings: &mut Vec<Overlap>) {
    let Some((current_name, current_member)) = members.first().copied() else {
        return;
    };
    let current_info = inspect_member(env, current_member);
    if current_info.paths.is_empty() {
        return;
    }
    let entry = |session_name, member, info: MemberInfo| Entry {
        session_name,
        member,
        head: info.head,
        dirty: info.dirty,
        paths: info.paths,
        rev: None,
    };
    let mut active = vec![entry(current_name, current_member, current_info)];
    for &(name, member) in &members[1..] {
        let info = inspect_member(env, member);
        if !info.paths.is_empty() {
            active.push(entry(name, member, info));
        }
    }
    if active.len() < 2 {
        return;
    }

    let repo = Path::new(&current_member.repo);
    let mut temp: Option<Option<merge_tree::TempObjects>> = None;
    let n = active.len();
    let mut hunks = vec![vec![0usize; n]; n];
    let mut vs_current = Vec::new();
    for j in 1..n {
        let check = check_pair(env, repo, &mut temp, &mut active, 0, j);
        let weight = check.weight();
        if weight > 0 {
            hunks[0][j] = weight;
            hunks[j][0] = weight;
            vs_current.push((j, check));
        }
    }
    if vs_current.is_empty() {
        return;
    }
    let clashing: Vec<usize> = vs_current.iter().map(|&(j, _)| j).collect();
    for (a, &i) in clashing.iter().enumerate() {
        for &j in &clashing[a + 1..] {
            let weight = check_pair(env, repo, &mut temp, &mut active, i, j).weight();
            hunks[i][j] = weight;
            hunks[j][i] = weight;
        }
    }

    let names: Vec<&str> = active.iter().map(|e| e.session_name).collect();
    let order = suggest_merge_order(&names, &hunks);
    for (j, check) in vs_current {
        let (paths, conflicts) = match check {
            PairCheck::Conflicts(conflicts) => {
                let paths = conflicts.iter().map(|c| c.path.clone()).collect();
                (paths, conflicts)
            }
            PairCheck::Fallback(paths) => (paths, vec![]),
            PairCheck::Clean => continue,
        };
        warnings.push(Overlap {
            repo: current_member.repo.clone(),
            session: active[j].session_name.to_owned(),
            paths,
            conflicts,
            merge_order: order.clone(),
        });
    }
}

fn paths_may_conflict(a: &HashSet<String>, b: &HashSet<String>) -> bool {
    let (small, big) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if small.iter().any(|p| big.contains(p)) {
        return true;
    }
    let prefix = |set: &HashSet<String>, other: &HashSet<String>| {
        set.iter()
            .any(|p| p.match_indices('/').any(|(i, _)| other.contains(&p[..i])))
    };
    prefix(a, b) || prefix(b, a)
}

fn ensure_rev(
    env: &Env,
    repo: &Path,
    temp: &mut Option<Option<merge_tree::TempObjects>>,
    entry: &mut Entry<'_>,
) {
    if entry.rev.is_some() {
        return;
    }
    let temp = temp.get_or_insert_with(|| merge_tree::TempObjects::new(env, repo).ok());
    entry.rev = Some(match (&entry.head, entry.dirty, temp.as_mut()) {
        (Some(head), false, Some(_)) => Some(head.clone()),
        (Some(head), true, Some(t)) => t
            .snapshot_worktree(Path::new(&entry.member.path), head)
            .ok(),
        _ => None,
    });
}

fn check_pair(
    env: &Env,
    repo: &Path,
    temp: &mut Option<Option<merge_tree::TempObjects>>,
    active: &mut [Entry<'_>],
    i: usize,
    j: usize,
) -> PairCheck {
    if !paths_may_conflict(&active[i].paths, &active[j].paths) {
        return PairCheck::Clean;
    }
    ensure_rev(env, repo, temp, &mut active[i]);
    ensure_rev(env, repo, temp, &mut active[j]);
    let (a, b) = (&active[i], &active[j]);
    if let (Some(Some(t)), Some(Some(ra)), Some(Some(rb))) =
        (temp.as_ref(), a.rev.as_ref(), b.rev.as_ref())
    {
        if ra == rb {
            return PairCheck::Clean;
        }
        if let Ok(res) = t.check(repo, ra, rb) {
            if res.clean {
                return PairCheck::Clean;
            }
            if !res.conflicts.is_empty() {
                return PairCheck::Conflicts(res.conflicts);
            }
        }
    }
    let mut shared: Vec<String> = a.paths.intersection(&b.paths).cloned().collect();
    shared.sort();
    if shared.is_empty() {
        PairCheck::Clean
    } else {
        PairCheck::Fallback(shared)
    }
}

/// Orders branches to land conflict-free ones first and push high-conflict hubs to the end.
pub fn suggest_merge_order(names: &[&str], hunks: &[Vec<usize>]) -> Vec<String> {
    let n = names.len();
    let total_peers: Vec<usize> = hunks
        .iter()
        .enumerate()
        .map(|(i, row)| {
            row.iter()
                .enumerate()
                .filter(|&(j, &w)| j != i && w > 0)
                .count()
        })
        .collect();
    let total_hunks: Vec<usize> = hunks
        .iter()
        .enumerate()
        .map(|(i, row)| {
            row.iter()
                .enumerate()
                .filter(|&(j, _)| j != i)
                .map(|(_, &w)| w)
                .sum()
        })
        .collect();
    let mut remaining: Vec<usize> = (0..n).collect();
    let mut ordered = Vec::with_capacity(n);
    while !remaining.is_empty() {
        let best_pos = remaining
            .iter()
            .enumerate()
            .min_by_key(|&(_, &i)| {
                let with_ordered = ordered.iter().filter(|&&m| hunks[i][m] > 0).count();
                let hunks_with_ordered: usize = ordered.iter().map(|&m| hunks[i][m]).sum();
                (
                    with_ordered,
                    hunks_with_ordered,
                    total_peers[i],
                    total_hunks[i],
                    names[i],
                )
            })
            .map(|(pos, _)| pos);
        let Some(pos) = best_pos else {
            break;
        };
        ordered.push(remaining.remove(pos));
    }
    ordered.into_iter().map(|i| names[i].to_owned()).collect()
}

fn is_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

type BranchDiffCache = CapMap<(String, String), Vec<String>, 512>;

fn branch_paths(env: &Env, repo: &Path, base: &str, head: &str) -> Result<Vec<String>> {
    static CACHE: LazyLock<Mutex<BranchDiffCache>> = LazyLock::new(Default::default);
    if base == head {
        return Ok(vec![]);
    }
    let key = (is_sha(base) && is_sha(head)).then(|| (base.to_owned(), head.to_owned()));
    if let Some(key) = &key
        && let Some(paths) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(key)
    {
        return Ok(paths.clone());
    }
    let paths: Vec<String> = diff::list_branch_changes(env, repo, base, head)?
        .into_iter()
        .flat_map(|c| c.orig_path.into_iter().chain([c.path]))
        .collect();
    if let Some(key) = key {
        CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, paths.clone());
    }
    Ok(paths)
}

fn inspect_member(env: &Env, member: &Member) -> MemberInfo {
    let path = Path::new(&member.path);
    let empty = || MemberInfo {
        head: None,
        dirty: false,
        paths: HashSet::new(),
    };
    if !path.is_dir() {
        return empty();
    }
    let Ok(status) = status::summary(env, path) else {
        return empty();
    };
    let dirty = !status.changes.is_empty();
    let head = status.head.clone();
    let mut paths: HashSet<String> = status
        .changes
        .into_iter()
        .flat_map(|c| c.orig_path.into_iter().chain([c.path]))
        .collect();
    if let Some(head) = &head {
        let base = match member.base_here(env) {
            ComparisonBase::Selected { sha, .. } => sha.ok(),
            ComparisonBase::Unavailable(_) => None,
        };
        let committed = base
            .and_then(|base| branch_paths(env, path, &base, head).ok())
            .or_else(|| branch_paths(env, path, &member.base_sha, head).ok());
        if let Some(committed) = committed {
            paths.extend(committed);
        }
    }
    MemberInfo { head, dirty, paths }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::sessions::{adopt, archive};

    fn file_with_edits(edits: &[(usize, &str)]) -> String {
        let mut lines: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
        for &(line, value) in edits {
            lines[line - 1] = value.into();
        }
        format!("{}\n", lines.join("\n"))
    }

    #[test]
    fn sandbox_three_branches_clean_same_file_and_real_conflict() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        sb.commit(&repo, "shared.txt", &file_with_edits(&[]), "base");
        sb.git(&repo, &["push", "-q", "origin", "main"]);
        let repos = [repo.display().to_string()];
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repos[0].clone())
            .unwrap();

        let make = |branch: &str| {
            let path = sb.path(branch);
            sb.git(
                &repo,
                &["worktree", "add", "-qb", branch, path.to_str().unwrap()],
            );
            path
        };
        let alpha_dir = make("alpha");
        let clean_dir = make("clean");
        let same_dir = make("same-file");
        let conflict_dir = make("conflict");

        sb.commit(
            &alpha_dir,
            "shared.txt",
            &file_with_edits(&[(2, "line 2 alpha")]),
            "alpha",
        );
        sb.commit(&clean_dir, "other.txt", "clean\n", "clean");
        sb.commit(
            &same_dir,
            "shared.txt",
            &file_with_edits(&[(19, "line 19 same")]),
            "same",
        );
        sb.commit(
            &conflict_dir,
            "shared.txt",
            &file_with_edits(&[(2, "line 2 conflict")]),
            "conflict",
        );

        let adopt_dir = |name: &str, path: &Path| {
            adopt(&sb.state, &ws, name, &[path.display().to_string()]).unwrap()
        };
        let alpha = adopt_dir("Alpha", &alpha_dir);
        let clean = adopt_dir("Clean", &clean_dir);
        let same = adopt_dir("SameFile", &same_dir);
        let conflict = adopt_dir("Conflict", &conflict_dir);

        // Clean and same-file branches merge cleanly against every peer.
        assert!(overlaps(&sb.state, &clean.id, &repos).unwrap().is_empty());
        assert!(overlaps(&sb.state, &same.id, &repos).unwrap().is_empty());

        // Alpha reports only the real hunk conflict with Conflict, not Clean or SameFile.
        assert_eq!(
            overlaps(&sb.state, &alpha.id, &repos).unwrap(),
            [Overlap {
                repo: alpha.members[0].repo.clone(),
                session: "Conflict".into(),
                paths: vec!["shared.txt".into()],
                conflicts: vec![Conflict {
                    path: "shared.txt".into(),
                    lines: vec![2],
                }],
                merge_order: vec![
                    "Clean".into(),
                    "SameFile".into(),
                    "Alpha".into(),
                    "Conflict".into(),
                ],
            }]
        );
        assert_eq!(
            overlaps(&sb.state, &conflict.id, &repos).unwrap(),
            [Overlap {
                repo: conflict.members[0].repo.clone(),
                session: "Alpha".into(),
                paths: vec!["shared.txt".into()],
                conflicts: vec![Conflict {
                    path: "shared.txt".into(),
                    lines: vec![2],
                }],
                merge_order: vec![
                    "Clean".into(),
                    "SameFile".into(),
                    "Alpha".into(),
                    "Conflict".into(),
                ],
            }]
        );
    }

    #[test]
    fn merge_order_places_non_conflicting_leaves_before_a_conflict_hub() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        sb.commit(&repo, "shared.txt", &file_with_edits(&[]), "base");
        sb.git(&repo, &["push", "-q", "origin", "main"]);
        let repos = [repo.display().to_string()];
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repos[0].clone())
            .unwrap();

        let make = |branch: &str| {
            let path = sb.path(branch);
            sb.git(
                &repo,
                &["worktree", "add", "-qb", branch, path.to_str().unwrap()],
            );
            path
        };
        let hub_dir = make("hub");
        let leaf_a_dir = make("leaf-a");
        let leaf_b_dir = make("leaf-b");

        sb.commit(
            &hub_dir,
            "shared.txt",
            &file_with_edits(&[(2, "line 2 hub"), (19, "line 19 hub")]),
            "hub",
        );
        sb.commit(
            &leaf_a_dir,
            "shared.txt",
            &file_with_edits(&[(2, "line 2 leaf a")]),
            "leaf a",
        );
        sb.commit(
            &leaf_b_dir,
            "shared.txt",
            &file_with_edits(&[(19, "line 19 leaf b")]),
            "leaf b",
        );

        let adopt_dir = |name: &str, path: &Path| {
            adopt(&sb.state, &ws, name, &[path.display().to_string()]).unwrap()
        };
        let hub = adopt_dir("Hub", &hub_dir);
        let _leaf_a = adopt_dir("LeafA", &leaf_a_dir);
        let _leaf_b = adopt_dir("LeafB", &leaf_b_dir);

        let rows = overlaps(&sb.state, &hub.id, &repos).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].session, "LeafA");
        assert_eq!(
            rows[0].conflicts,
            [Conflict {
                path: "shared.txt".into(),
                lines: vec![2],
            }]
        );
        assert_eq!(rows[1].session, "LeafB");
        assert_eq!(
            rows[1].conflicts,
            [Conflict {
                path: "shared.txt".into(),
                lines: vec![19],
            }]
        );
        assert_eq!(rows[0].merge_order, ["LeafA", "LeafB", "Hub"]);
        assert_eq!(rows[1].merge_order, ["LeafA", "LeafB", "Hub"]);
    }

    #[test]
    fn conflicts_include_commits_uncommitted_edits_and_renames_and_drop_on_archive() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let repos = [repo.display().to_string()];
        let checkout = |workspace: &str, branch: &str| {
            let ws = sb.state.save_workspace(workspace.into(), None).unwrap();
            sb.state
                .add_folder(Some(ws.clone()), repos[0].clone())
                .unwrap();
            let path = sb.path(branch);
            let dest = path.to_str().unwrap();
            sb.git(&repo, &["worktree", "add", "-qb", branch, dest]);
            (ws, path)
        };
        let (ws, left) = checkout("Office", "left");
        let (other_ws, right) = checkout("Home", "right");
        sb.git(&left, &["mv", "f", "new name"]);
        sb.git(&left, &["commit", "-qm", "rename"]);
        sb.commit(&left, "both.txt", "left\n", "left");
        sb.commit(&right, "both.txt", "right\n", "right");
        fs::write(right.join("f"), "staged").unwrap();
        sb.git(&right, &["add", "f"]);
        fs::write(right.join("new name"), "untracked").unwrap();
        for path in [&left, &right] {
            fs::write(path.join("scratch.txt"), "untracked").unwrap();
        }
        let upstream = sb.commit(&repo, "upstream.txt", "upstream\n", "upstream");
        sb.git(
            &repo,
            &["update-ref", "refs/remotes/origin/main", &upstream],
        );

        let adopt = |ws: &str, name: &str, path: &Path| {
            adopt(&sb.state, ws, name, &[path.display().to_string()]).unwrap()
        };
        let left = adopt(&ws, "Left", &left);
        let right = adopt(&other_ws, "Right", &right);
        let left_head = sb.git(Path::new(&left.members[0].path), &["rev-parse", "HEAD"]);
        sb.git(
            &repo,
            &["update-ref", "refs/remotes/origin/main", &left_head],
        );

        let rows = overlaps(&sb.state, &left.id, &repos).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].repo, left.members[0].repo);
        assert_eq!(rows[0].session, "Right");
        assert!(rows[0].conflicts.contains(&Conflict {
            path: "both.txt".into(),
            lines: vec![1],
        }));
        assert!(rows[0].conflicts.iter().any(|c| c.path == "new name"));
        assert!(!rows[0].paths.iter().any(|p| p == "scratch.txt"));
        assert_eq!(rows[0].merge_order, ["Left", "Right"]);

        archive(&sb.state, &other_ws, &right.id).unwrap();
        assert!(overlaps(&sb.state, &left.id, &repos).unwrap().is_empty());
    }

    #[test]
    fn matching_paths_in_separate_repositories_do_not_overlap() {
        let sb = Sandbox::new();
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        let make = |name: &str| {
            let repo = sb.clone_pair(name);
            sb.state
                .add_folder(Some(ws.clone()), repo.display().to_string())
                .unwrap();
            let path = sb.path(&format!("{name}-topic"));
            let dest = path.to_str().unwrap();
            sb.git(&repo, &["worktree", "add", "-qb", "topic", dest]);
            fs::write(path.join("f"), name).unwrap();
            adopt(&sb.state, &ws, name, &[path.display().to_string()]).unwrap()
        };
        let left = make("api");
        let right = make("web");
        let repos = [left.members[0].repo.clone(), right.members[0].repo.clone()];
        assert!(overlaps(&sb.state, &left.id, &repos).unwrap().is_empty());
    }

    #[test]
    fn overlaps_skips_merge_tree_for_non_conflicting_peers() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        sb.commit(&repo, "shared.txt", &file_with_edits(&[]), "base");
        sb.git(&repo, &["push", "-q", "origin", "main"]);
        let repos = [repo.display().to_string()];
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repos[0].clone())
            .unwrap();

        let make = |name: &str, file: &str, content: &str| {
            let path = sb.path(name);
            sb.git(
                &repo,
                &["worktree", "add", "-qb", name, path.to_str().unwrap()],
            );
            sb.commit(&path, file, content, name);
            adopt(&sb.state, &ws, name, &[path.display().to_string()]).unwrap()
        };
        let current = make("Current", "shared.txt", &file_with_edits(&[(2, "cur")]));
        make("Clash1", "shared.txt", &file_with_edits(&[(2, "c1")]));
        make("Clash2", "shared.txt", &file_with_edits(&[(2, "c2")]));
        for i in 0..7 {
            let name = format!("Peer{i}");
            make(&name, &format!("peer-{i}.txt"), &format!("{name}\n"));
        }

        let trace = sb.path("git.trace");
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("GIT_TRACE".into(), trace.display().to_string()));
        let rows = overlaps(&sb.state, &current.id, &repos).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].merge_order.len(), 10);
        assert_eq!(
            rows[0].merge_order[..7],
            [
                "Peer0", "Peer1", "Peer2", "Peer3", "Peer4", "Peer5", "Peer6"
            ]
        );
        let ran = fs::read_to_string(&trace).unwrap_or_default();
        let merges = ran
            .lines()
            .filter(|l| l.contains("built-in: git merge-tree"))
            .count();
        assert!(merges <= 3, "{merges} merge-tree runs:\n{ran}");
    }

    #[test]
    fn overlaps_runs_no_git_when_no_peer_shares_the_repo() {
        let sb = Sandbox::new();
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        let make = |repo: &Path, name: &str| {
            let path = sb.path(name);
            sb.git(
                repo,
                &["worktree", "add", "-qb", name, path.to_str().unwrap()],
            );
            adopt(&sb.state, &ws, name, &[path.display().to_string()]).unwrap()
        };
        let api = sb.clone_pair("api");
        let web = sb.clone_pair("web");
        let repos = [api.display().to_string(), web.display().to_string()];
        for repo in &repos {
            sb.state.add_folder(Some(ws.clone()), repo.clone()).unwrap();
        }
        let solo = make(&api, "solo");
        let _other = make(&web, "other");
        let old = make(&api, "old");
        archive(&sb.state, &ws, &old.id).unwrap();

        let trace = sb.path("git.trace");
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("GIT_TRACE".into(), trace.display().to_string()));
        assert!(overlaps(&sb.state, &solo.id, &repos).unwrap().is_empty());
        let ran = fs::read_to_string(&trace).unwrap_or_default();
        assert!(
            !ran.contains("built-in: "),
            "overlaps ran git without a peer:\n{ran}"
        );
    }
}
