use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{Candidate, owned, present, real, registration, require_workspace};
use crate::council::{fix, run};
use crate::error::Result;
use crate::git::worktree;
use crate::state::AppState;
use crate::types::RepoInfo;

pub fn candidates(core: &AppState, workspace: &str) -> Result<Vec<Candidate>> {
    candidates_in(core, workspace, None, None, true)
}

pub fn repo_candidates(core: &AppState, workspace: &str, repo: &Path) -> Result<Vec<Candidate>> {
    candidates_in(core, workspace, Some(repo), None, false)
}

pub(super) fn candidates_for(
    core: &AppState,
    workspace: &str,
    selected: Option<&HashSet<PathBuf>>,
) -> Result<Vec<Candidate>> {
    candidates_in(core, workspace, None, selected, false)
}

fn candidates_in(
    core: &AppState,
    workspace: &str,
    only_repo: Option<&Path>,
    selected: Option<&HashSet<PathBuf>>,
    counts: bool,
) -> Result<Vec<Candidate>> {
    let env = core.env();
    let owned = owned(core, None)?;
    let council_trees = real(&core.data_dir.join("trees"));
    let target = only_repo.map(real);
    let repos = core.main_repos_of(&require_workspace(core, workspace)?);
    let mut rows = vec![];
    let mut seen = HashSet::new();
    for RepoInfo {
        path,
        name,
        folder,
        read_only,
        ..
    } in repos.iter().filter(|r| r.worktree_of.is_none())
    {
        let repo = Path::new(path);
        let key = real(repo);
        if target.as_ref().is_some_and(|t| *t != key) || !seen.insert(key) {
            continue;
        }
        let Ok(trees) = worktree::linked(&env, repo) else {
            continue;
        };
        let trees: Vec<_> = trees
            .into_iter()
            .filter(|t| selected.is_none_or(|s| s.contains(&real(&t.path))))
            .collect();
        if trees.is_empty() {
            continue;
        }
        let common = real(&run::common(core, repo)?);
        let records = fix::worktrees(&common);
        let managed = real(&worktree::root(&core.data_dir, repo, Path::new(folder)));
        for tree in trees {
            let actual = real(&tree.path);
            let registration = (tree.prunable.is_none() && present(&actual))
                .then(|| registration(&env, &common, &actual))
                .flatten();
            let valid = registration.is_some();
            let refusal = if *read_only {
                Some("Read-only knowledge base repository".into())
            } else if actual.starts_with(&council_trees) {
                Some("A Council run's worktree".into())
            } else if let Err(error) = &records {
                Some(format!("Could not read Council records: {error}"))
            } else if records
                .as_ref()
                .is_ok_and(|(fixes, _)| fixes.contains(&actual))
            {
                Some("A Fix's worktree: it stays its Fix's".into())
            } else if records
                .as_ref()
                .is_ok_and(|(_, kept)| tree.branch.as_ref().is_some_and(|b| kept.contains(b)))
            {
                Some("A Council run's worktree".into())
            } else if let Some(owner) = owned
                .get(&actual)
                .or_else(|| registration.as_ref().and_then(|r| owned.get(r)))
            {
                Some(format!("Owned by {owner}"))
            } else if !present(&actual) || tree.prunable.is_some() {
                Some("Its folder is gone".into())
            } else if !valid {
                Some("Its checkout does not match Git's registration".into())
            } else if tree.locked.is_some() {
                Some("Locked".into())
            } else if tree.branch.is_none() {
                Some("Detached HEAD".into())
            } else {
                None
            };
            let changes = if counts && refusal.is_none() {
                crate::git::status::status(&env, &tree.path)
                    .ok()
                    .map(|s| s.changes.len())
            } else {
                None
            };
            rows.push(Candidate {
                repo: path.clone(),
                name: name.clone(),
                path: actual.to_string_lossy().into_owned(),
                branch: tree.branch,
                refusal,
                changes,
                outside_root: !actual.starts_with(&managed),
                head: tree.head,
                registration,
            });
        }
    }
    Ok(rows)
}
