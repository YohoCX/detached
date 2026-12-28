//! How many workers and Council participants the agents may have at work.

use serde::{Deserialize, Serialize};

use crate::adapters::{self, CouncilStart};
use crate::council::marks::{self, Council};
use crate::error::Result;
use crate::settings::Settings;
use crate::state::AppState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkLimit {
    NoLimit,
    Most(usize),
    None,
}

impl WorkLimit {
    pub fn read(settings: &Settings) -> Self {
        let agents: adapters::Config = settings.block(adapters::BLOCK).unwrap_or_default();
        if agents.council == CouncilStart::Never {
            return Self::None;
        }
        let council: Council = settings.block(marks::BLOCK).unwrap_or_default();
        council.cap.map_or(Self::NoLimit, Self::Most)
    }

    pub fn save(self, core: &AppState) -> Result<()> {
        core.update(|s| {
            let mut agents: adapters::Config = s.block(adapters::BLOCK).unwrap_or_default();
            agents.council = match self {
                Self::None => CouncilStart::Never,
                _ => CouncilStart::Free,
            };
            let agents = serde_json::to_value(agents)?;
            s.other.insert(adapters::BLOCK.into(), agents);
            match self {
                Self::None => Ok(()),
                Self::NoLimit => marks::change_in(s, |council| council.cap = None),
                Self::Most(n) => marks::change_in(s, |council| council.cap = Some(n)),
            }
        })
        .map(drop)
    }
}
