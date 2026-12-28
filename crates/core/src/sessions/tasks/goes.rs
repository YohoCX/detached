use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::settings::Settings;
use crate::settings::repo_defaults::{self, At, ExceptionEdit};
use crate::state::AppState;

/// Where a repository's finished work goes. `Main` is the owner's permission to move the local main
/// branch; nothing is pushed by it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Goes {
    #[default]
    MergeRequest,
    Main,
}

impl Goes {
    /// Main checkout -> where its work goes; a repository without one opens merge requests.
    pub const BLOCK: &str = "workGoes";

    pub(crate) fn forget(settings: &mut Settings, repo: &str) -> Result<()> {
        if let Some(mut saved) = settings.block::<BTreeMap<String, Self>>(Self::BLOCK)
            && saved.remove(repo).is_some()
        {
            let saved = serde_json::to_value(saved)?;
            settings.other.insert(Self::BLOCK.into(), saved);
        }
        Ok(())
    }

    pub fn of<'a>(settings: &Settings, repo: impl Into<At<'a>>) -> Self {
        let repo = repo.into();
        if let Some(own) = repo_defaults::effective_at(settings, repo) {
            return own.work_goes.value;
        }
        let saved: BTreeMap<PathBuf, Self> = settings.block(Self::BLOCK).unwrap_or_default();
        saved.get(repo.path).copied().unwrap_or_default()
    }

    pub fn set(self, core: &AppState, repo: String) -> Result<Settings> {
        if let Some((ws, repo)) = repo_defaults::place(&core.get_settings(), Path::new(&repo)) {
            let edit = ExceptionEdit::WorkGoes(Some(self));
            return repo_defaults::edit_exception(core, &ws, &repo, edit);
        }
        core.change_block(Self::BLOCK, |saved: &mut BTreeMap<String, Self>| {
            match self {
                Self::MergeRequest => saved.remove(&repo),
                Self::Main => saved.insert(repo, self),
            };
        })
    }
}
