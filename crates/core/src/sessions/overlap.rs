use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::env::Env;
use crate::error::Result;
pub use crate::git::merge_tree::Conflict;
use crate::git::{diff, log, merge_tree, status};
use crate::state::AppState;
use crate::types::Side;

use super::{ComparisonBase, Member, Placed, read_worksets, real};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Overlap {
    pub repo: String,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub paths: Vec<String>,
    /// Exact colliding files and 1-based hunk lines from `git merge-tree --write-tree`.
    #[serde(default)]
    pub conflicts: Vec<Conflict>,
    /// Suggested merge order for sessions touching this repository (cleanest first).
    #[serde(default)]
    pub merge_order: Vec<String>,
}

/// What a mission touched, each with its name before the mission: a rename has both names here.
type Paths = HashMap<String, String>;

struct MemberInfo {
    head: Option<String>,
    dirty: bool,
    paths: Paths,
}

struct Entry<'a> {
    of: &'a Placed,
    member: &'a Member,
    head: Option<String>,
    dirty: bool,
    paths: Paths,
    rev: Option<String>,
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
    let attached = repos.iter().map(|r| real(Path::new(r))).collect();
    let (sets, _) = read_worksets(core, None, attached, false)?;
    let Some(current) = (sets.iter()).find(|(_, s)| s.id == session && s.visible()) else {
        return Ok(vec![]);
    };
    let key = |m: &Member| real(Path::new(&m.repo));
    let mut by_repo: HashMap<PathBuf, Vec<(&Placed, &Member)>> = HashMap::new();
    for m in (current.1)
        .members
        .iter()
        .filter(|m| m.claims_path() && m.state.usable())
    {
        by_repo.entry(key(m)).or_default().push((current, m));
    }
    for other in (sets.iter()).filter(|(_, s)| s.id != session && s.visible()) {
        for m in (other.1)
            .members
            .iter()
            .filter(|m| m.claims_path() && m.state.usable())
        {
            if let Some(group) = by_repo.get_mut(&key(m)) {
                group.push((other, m));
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

fn repo_overlaps(env: &Env, members: &[(&Placed, &Member)], warnings: &mut Vec<Overlap>) {
    let Some((current, current_member)) = members.first().copied() else {
        return;
    };
    let current_info = inspect_member(env, current_member);
    if current_info.paths.is_empty() {
        return;
    }
    let mut active = vec![Entry {
        of: current,
        member: current_member,
        head: current_info.head,
        dirty: current_info.dirty,
        paths: current_info.paths,
        rev: None,
    }];
    for &(of, member) in &members[1..] {
        let info = inspect_member(env, member);
        if !info.paths.is_empty() {
            active.push(Entry {
                of,
                member,
                head: info.head,
                dirty: info.dirty,
                paths: info.paths,
                rev: None,
            });
        }
    }
    let shares = |e: &Entry| (active.iter()).any(|o| !std::ptr::eq(o, e) && meet(e, o));
    let shared: Vec<bool> = active.iter().map(shares).collect();
    if !shared[0] {
        return;
    }

    let repo = Path::new(&current_member.repo);
    let mut temp = merge_tree::TempObjects::new(env, repo).ok();
    for (entry, _) in active.iter_mut().zip(shared).filter(|(_, shared)| *shared) {
        entry.rev = match (&entry.head, entry.dirty, temp.as_mut()) {
            (Some(head), false, Some(_)) => Some(head.clone()),
            (Some(head), true, Some(t)) => t
                .snapshot_worktree(Path::new(&entry.member.path), head)
                .ok(),
            _ => None,
        };
    }

    let n = active.len();
    let mut hunks = vec![vec![0usize; n]; n];
    let mut vs_current = Vec::new();
    for j in 1..n {
        let check = check_pair(temp.as_ref(), repo, &active[0], &active[j]);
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
    for i in 1..n {
        for j in (i + 1)..n {
            let weight = check_pair(temp.as_ref(), repo, &active[i], &active[j]).weight();
            hunks[i][j] = weight;
            hunks[j][i] = weight;
        }
    }

    let names: Vec<&str> = active.iter().map(|e| &*e.of.1.name).collect();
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
        let (workspace, set) = active[j].of;
        warnings.push(Overlap {
            repo: current_member.repo.clone(),
            session: set.name.clone(),
            session_id: Some(set.id.clone()),
            workspace: Some(workspace.clone()),
            paths,
            conflicts,
            merge_order: order.clone(),
        });
    }
}

/// Whether the path or a folder it is in is among them: a file may stand in the place of a folder.
fn under(path: &str, paths: &Paths) -> bool {
    let mut up = Path::new(path).ancestors().filter_map(Path::to_str);
    up.any(|p| paths.contains_key(p))
}

/// The paths of both missions that are in each other's way.
fn met<'a>(a: &'a Entry, b: &'a Entry) -> impl Iterator<Item = &'a String> {
    let ours = a.paths.keys().filter(|path| under(path, &b.paths));
    ours.chain(b.paths.keys().filter(|path| under(path, &a.paths)))
}

fn meet(a: &Entry, b: &Entry) -> bool {
    met(a, b).next().is_some()
}

fn check_pair(
    temp: Option<&merge_tree::TempObjects>,
    repo: &Path,
    a: &Entry<'_>,
    b: &Entry<'_>,
) -> PairCheck {
    if !meet(a, b) {
        return PairCheck::Clean;
    }
    if let (Some(t), Some(ra), Some(rb)) = (temp, a.rev.as_deref(), b.rev.as_deref()) {
        if ra == rb {
            return PairCheck::Clean;
        }
        if let Ok(mut res) = t.check(repo, ra, rb) {
            if res.clean {
                return PairCheck::Clean;
            }
            if !res.conflicts.is_empty() {
                // One of the two may only stand on a newer main.
                let met: Vec<_> = met(a, b).map(Path::new).collect();
                let both = |p: &String| met.iter().any(|met| met.starts_with(p));
                res.conflicts.retain_mut(|c| {
                    // Git moves a file out of the way of a folder to `name~commit`.
                    for rev in [ra, rb] {
                        if let Some(name) = c.path.strip_suffix(&format!("~{rev}")) {
                            c.path = name.into();
                        }
                    }
                    let before = a.paths.get(&c.path).or(b.paths.get(&c.path));
                    both(&c.path) || before.is_some_and(both)
                });
                return match res.conflicts.is_empty() {
                    true => PairCheck::Clean,
                    false => PairCheck::Conflicts(res.conflicts),
                };
            }
        }
    }
    let shared: BTreeSet<_> = met(a, b).cloned().collect();
    PairCheck::Fallback(shared.into_iter().collect())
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

fn inspect_member(env: &Env, member: &Member) -> MemberInfo {
    let path = Path::new(&member.path);
    let empty = || MemberInfo {
        head: None,
        dirty: false,
        paths: Paths::new(),
    };
    if !path.is_dir() {
        return empty();
    }
    let Ok(mut status) = status::status(env, path) else {
        return empty();
    };
    let dirty = !status.changes.is_empty();
    let head = status.head.clone();
    if let Some(head) = status.head {
        let base = match member.base_here(env) {
            ComparisonBase::Selected { sha, .. } => sha.ok(),
            ComparisonBase::Unavailable(_) => None,
        };
        let rev = base
            .and_then(|base| log::merge_base(env, path, &base, &head).ok())
            .or_else(|| log::merge_base(env, path, &member.base_sha, &head).ok());
        if let Some(rev) = rev
            && let Ok(committed) =
                diff::list_changes(env, path, &Side::Rev { rev }, &Side::Rev { rev: head })
        {
            status.changes.extend(committed);
        }
    }
    let paths = status
        .changes
        .into_iter()
        .flat_map(|c| {
            let before = c.orig_path.unwrap_or_else(|| c.path.clone());
            [(before.clone(), before.clone()), (c.path, before)]
        })
        .collect();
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
                session_id: Some(conflict.id.clone()),
                workspace: Some(ws.clone()),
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
                session_id: Some(alpha.id.clone()),
                workspace: Some(ws.clone()),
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
    fn a_file_in_the_place_of_the_others_folder_overlaps() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let repos = [repo.display().to_string()];
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        (sb.state.add_folder(Some(ws.clone()), repos[0].clone())).unwrap();
        let make = |branch: &str, file: &str| {
            let path = sb.path(branch);
            let dest = path.to_str().unwrap();
            sb.git(&repo, &["worktree", "add", "-qb", branch, dest]);
            fs::create_dir_all(path.join(file).parent().unwrap()).unwrap();
            sb.commit(&path, file, branch, "work");
            adopt(&sb.state, &ws, branch, &[dest.to_owned()]).unwrap()
        };
        let file = make("file", "notes");
        let folder = make("folder", "notes/today.txt");
        for session in [&file, &folder] {
            let rows = overlaps(&sb.state, &session.id, &repos).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].paths, ["notes"]);
        }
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
    fn a_mission_on_a_newer_main_is_not_told_of_what_main_changed() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        for file in ["a.txt", "b.txt"] {
            sb.commit(&repo, file, &file_with_edits(&[]), file);
        }
        let repos = [repo.display().to_string()];
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repos[0].clone())
            .unwrap();
        let mission = |name: &str| {
            let dir = sb.path(name);
            let at = dir.to_str().unwrap();
            sb.git(&repo, &["worktree", "add", "-qb", name, at]);
            let set = adopt(&sb.state, &ws, name, &[at.into()]).unwrap();
            (dir, set.id)
        };
        let (old, _) = mission("old");
        for file in ["a.txt", "b.txt"] {
            sb.commit(&old, file, &file_with_edits(&[(2, "old")]), "old");
        }
        sb.commit(&repo, "a.txt", &file_with_edits(&[(2, "main")]), "main");
        sb.git(&repo, &["push", "-q", "origin", "main"]);

        let (new, id) = mission("new");
        let told = || overlaps(&sb.state, &id, &repos).unwrap();
        fs::write(new.join("c.txt"), "c").unwrap();
        assert!(told().is_empty());
        sb.git(&new, &["mv", "b.txt", "moved.txt"]);
        sb.commit(&new, "moved.txt", &file_with_edits(&[(2, "new")]), "new");
        let told = told();
        assert_eq!(told.len(), 1);
        let paths = &told[0].paths;
        assert!(!paths.contains(&"a.txt".into()), "{paths:?}");
        assert!(!paths.is_empty());
    }
}
