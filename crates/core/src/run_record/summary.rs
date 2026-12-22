use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{TurnRecord, check_id};
use crate::error::Result;
use crate::state::AppState;
use crate::store::{self, RepoStore};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TurnSummary {
    pub repo_path: String,
    pub repo_name: String,
    pub turn: TurnRecord,
}

pub(crate) struct Mirror {
    dir: PathBuf,
    repo_path: String,
    repo_name: String,
}

impl Mirror {
    pub(super) fn for_repo(core: &AppState, repo: &RepoStore) -> Result<Self> {
        let common = repo.local.parent();
        let main = if common.and_then(Path::file_name) == Some(OsStr::new(".git")) {
            common.and_then(Path::parent).unwrap_or(&repo.repo)
        } else {
            &repo.repo
        };
        let (repo_path, repo_name) = match_workspace_repo(core, main).unwrap_or_else(|| {
            let path = main.display().to_string();
            let name = main
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            (path, name)
        });
        Ok(Self {
            dir: dir(core)?,
            repo_path,
            repo_name,
        })
    }

    pub(super) fn save(&self, turn: &TurnRecord) -> Result<()> {
        check_id(&turn.id)?;
        let path = self.dir.join(format!("run-{}.json", turn.id));
        store::no_links(&path)?;
        fs::create_dir_all(&self.dir)?;
        let summary = TurnSummary {
            repo_path: self.repo_path.clone(),
            repo_name: self.repo_name.clone(),
            turn: turn.clone(),
        };
        store::atomic(&path, &serde_json::to_vec(&summary)?)
    }
}

fn match_workspace_repo(core: &AppState, main: &Path) -> Option<(String, String)> {
    let mut repos = core.all_repos();
    repos.sort_by_key(|r| r.worktree_of.is_some());
    for r in repos {
        if crate::os::canonical(Path::new(&r.path)).is_ok_and(|p| p == main) {
            return Some((r.path, r.name));
        }
    }
    None
}

pub(crate) fn dir(core: &AppState) -> Result<PathBuf> {
    Ok(store::real_root(&core.data_dir)?.join("runs").join("usage"))
}
