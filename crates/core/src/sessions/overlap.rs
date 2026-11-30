use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::env::Env;
use crate::error::Result;
use crate::git::{diff, log, status, worktree};
use crate::state::AppState;
use crate::types::Side;

use super::{ComparisonBase, Member, read_worksets, real};

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Overlap {
    pub repo: String,
    pub session: String,
    pub paths: Vec<String>,
}

pub fn overlaps(core: &AppState, session: &str, repos: &[String]) -> Result<Vec<Overlap>> {
    if repos.is_empty() {
        return Ok(vec![]);
    }
    let attached = repos.iter().map(|r| real(Path::new(r))).collect();
    let listing = read_worksets(core, None, attached, false)?;
    let Some(current) = listing.sets.iter().find(|s| s.id == session && s.visible()) else {
        return Ok(vec![]);
    };
    let key = |m: &Member| real(Path::new(&m.repo));
    let mut targets: HashMap<_, _> = current
        .members
        .iter()
        .filter(|m| m.claims_path() && m.state.usable())
        .map(|m| (key(m), (m, None)))
        .collect();
    let env = core.env();
    let mut warnings = vec![];
    for other in listing
        .sets
        .iter()
        .filter(|s| s.id != session && s.visible())
    {
        for member in other
            .members
            .iter()
            .filter(|m| m.claims_path() && m.state.usable())
        {
            let Some((target, paths)) = targets.get_mut(&key(member)) else {
                continue;
            };
            let paths = paths.get_or_insert_with(|| changes(&env, target));
            if paths.is_empty() {
                continue;
            }
            let peer = changes(&env, member);
            let mut paths: Vec<_> = paths.intersection(&peer).cloned().collect();
            if !paths.is_empty() {
                paths.sort();
                warnings.push(Overlap {
                    repo: target.repo.clone(),
                    session: other.name.clone(),
                    paths,
                });
            }
        }
    }
    warnings.sort();
    Ok(warnings)
}

fn changes(env: &Env, member: &Member) -> HashSet<String> {
    let path = Path::new(&member.path);
    let Ok(mut status) = status::status(env, path) else {
        return HashSet::new();
    };
    if let Some(head) = status.head {
        let repo = Path::new(&member.repo);
        let base = match member.base_ref() {
            ComparisonBase::Selected { sha: Ok(sha), .. } => Some(sha),
            ComparisonBase::Selected { reference, .. } if reference == "origin/HEAD" => {
                diff::default_base(env, repo)
                    .and_then(|base| worktree::sha(env, repo, &base))
                    .ok()
            }
            _ => None,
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
    status
        .changes
        .into_iter()
        .flat_map(|c| c.orig_path.into_iter().chain([c.path]))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::sessions::{adopt, archive};

    #[test]
    fn shared_paths_include_commits_edits_and_both_ends_of_a_rename() {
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
        assert_eq!(
            overlaps(&sb.state, &left.id, &repos).unwrap(),
            [Overlap {
                repo: left.members[0].repo.clone(),
                session: "Right".into(),
                paths: ["both.txt", "f", "new name", "scratch.txt"]
                    .map(String::from)
                    .into(),
            }]
        );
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
}
