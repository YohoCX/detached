use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::settings::Settings;
use crate::state::AppState;

/// Where a repository's finished work goes. `Main` is the owner's permission to move the local main
/// branch; nothing is pushed by it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Goes {
    #[default]
    MergeRequest,
    Main,
}

impl Goes {
    /// Main checkout -> where its work goes; a repository without one opens merge requests.
    pub const BLOCK: &str = "workGoes";

    pub fn of(settings: &Settings, repo: &str) -> Self {
        let saved: BTreeMap<String, Self> = settings.block(Self::BLOCK).unwrap_or_default();
        saved.get(repo).copied().unwrap_or_default()
    }

    pub fn set(self, core: &AppState, repo: String) -> Result<Settings> {
        core.change_block(Self::BLOCK, |saved: &mut BTreeMap<String, Self>| {
            match self {
                Self::MergeRequest => saved.remove(&repo),
                Self::Main => saved.insert(repo, self),
            };
        })
    }
}
