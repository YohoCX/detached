use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use crate::capped::CapMap;
use crate::env::Env;
use crate::error::Result;
pub use crate::git::merge_tree::Conflict;
use crate::git::{diff, merge_tree, status};
use crate::state::AppState;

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
    let sets = read_worksets(core, shared)?;
    let Some(current) = sets.iter().find(|(_, s)| s.id == session && s.visible()) else {
        return Ok(vec![]);
    };
    let mut by_repo: HashMap<PathBuf, Vec<(&Placed, &Member)>> = HashMap::new();
    for m in current
        .1
        .members
        .iter()
        .filter(|m| m.claims_path() && m.state.usable())
    {
        by_repo.entry(key(m)).or_default().push((current, m));
    }
    for other in sets.iter().filter(|(_, s)| s.id != session && s.visible()) {
        for m in other
            .1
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
    let entry = |of, member, info: MemberInfo| Entry {
        of,
        member,
        head: info.head,
        dirty: info.dirty,
        paths: info.paths,
        rev: None,
    };
    let mut active = vec![entry(current, current_member, current_info)];
    for &(of, member) in &members[1..] {
        let info = inspect_member(env, member);
        if !info.paths.is_empty() {
            active.push(entry(of, member, info));
        }
    }
    if !active[1..].iter().any(|o| meet(&active[0], o)) {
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
    if !meet(&active[i], &active[j]) {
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

fn is_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

type BranchDiffCache = CapMap<(String, String), Vec<(String, String)>, 512>;

fn path_pairs(c: crate::types::FileChange) -> [(String, String); 2] {
    let before = c.orig_path.unwrap_or_else(|| c.path.clone());
    [(before.clone(), before.clone()), (c.path, before)]
}

fn branch_paths(env: &Env, repo: &Path, base: &str, head: &str) -> Result<Vec<(String, String)>> {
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
    let paths: Vec<_> = diff::list_branch_changes(env, repo, base, head)?
        .into_iter()
        .flat_map(path_pairs)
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
        paths: Paths::new(),
    };
    if !path.is_dir() {
        return empty();
    }
    let Ok(status) = status::summary(env, path) else {
        return empty();
    };
    let dirty = !status.changes.is_empty();
    let head = status.head.clone();
    let mut paths: Paths = status.changes.into_iter().flat_map(path_pairs).collect();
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
mod tests;
