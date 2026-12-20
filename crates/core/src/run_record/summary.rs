use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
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

    pub(super) fn delete_session(
        &self,
        session: &str,
        removed_ids: &mut BTreeSet<String>,
    ) -> Result<()> {
        delete_summaries_in(&self.dir, session, Some(&self.repo_path), removed_ids)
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

pub(super) fn delete_session_summaries(
    core: &AppState,
    session: &str,
    removed_ids: &mut BTreeSet<String>,
) -> Result<()> {
    delete_summaries_in(&dir(core)?, session, None, removed_ids)
}

fn delete_summaries_in(
    dir: &Path,
    session: &str,
    repo_path: Option<&str>,
    removed_ids: &mut BTreeSet<String>,
) -> Result<()> {
    #[derive(Deserialize)]
    struct SummaryMeta {
        #[serde(default)]
        repo_path: String,
        turn: TurnMeta,
    }
    #[derive(Deserialize)]
    struct TurnMeta {
        id: String,
        session: String,
    }
    store::no_links(dir)?;
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "json") || !entry.file_type()?.is_file() {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<SummaryMeta>(&bytes) else {
            continue;
        };
        let matches = meta.turn.session == session
            && repo_path
                .is_none_or(|rp| meta.repo_path == rp || removed_ids.contains(&meta.turn.id));
        if matches {
            match fs::remove_file(&path) {
                Ok(()) => {
                    removed_ids.insert(meta.turn.id);
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(())
}
