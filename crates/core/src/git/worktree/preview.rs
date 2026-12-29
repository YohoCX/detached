use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Recipe, all_linked, prepare, sha, start};
use crate::error::{Error, Result};
use crate::git::files::folder_name;
use crate::git::runner::{Kind, out};
use crate::state::AppState;

#[derive(Debug, Serialize, Deserialize)]
pub struct Preview {
    pub path: PathBuf,
    pub decision: String,
    pub recipe: Recipe,
    pub bases: Vec<String>,
    pub new_branch: bool,
}

pub(super) const NEW: &str = "New branch from ";

impl Preview {
    /// What a new branch goes from.
    pub fn from(&self) -> Option<&str> {
        self.decision.strip_prefix(NEW)
    }
}

pub fn preview(
    state: &AppState,
    repo: &Path,
    folder: &Path,
    branch: &str,
    base: Option<&str>,
) -> Result<Preview> {
    let (path, recipe) = prepare(state, repo, repo, folder, branch)?;
    preview_at(state, repo, path, branch, base, recipe)
}

pub(crate) fn preview_at(
    state: &AppState,
    repo: &Path,
    path: PathBuf,
    branch: &str,
    base: Option<&str>,
    recipe: Recipe,
) -> Result<Preview> {
    let env = state.env();
    let (start, new_branch, decision) = start(&env, repo, branch, base, &recipe)?;
    if let Some(tree) = all_linked(&env, repo)?
        .into_iter()
        .find(|t| t.branch.as_deref() == Some(branch) && !t.is_gone())
    {
        return Err(Error::Other(format!(
            "{branch} is already checked out at {}. Pick another branch name.",
            tree.path.display()
        )));
    }
    if new_branch {
        let name = folder_name(repo.to_str().unwrap_or_default());
        sha(&env, repo, &start).map_err(|e| match start.as_str() {
            "HEAD" => Error::Other(format!("{name} has no commits to start from yet")),
            _ => e,
        })?;
    }
    let bases = out(
        &env,
        repo,
        &["for-each-ref", "--format=%(refname)", "refs/remotes/origin"],
        Kind::Read,
    )?
    .lines()
    .filter(|r| *r != "refs/remotes/origin/HEAD")
    .map(String::from)
    .collect();
    Ok(Preview {
        path,
        decision,
        recipe,
        bases,
        new_branch,
    })
}
