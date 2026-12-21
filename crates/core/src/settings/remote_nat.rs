use std::collections::BTreeMap;
use std::net::SocketAddrV4;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::state::AppState;

pub const BLOCK: &str = "remote_nat";
pub const TTL_SECS: u64 = 24 * 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedNatMapping {
    pub addr: SocketAddrV4,
    pub saved_at: u64,
}

impl SavedNatMapping {
    pub fn is_expired(&self, now: u64) -> bool {
        now.saturating_sub(self.saved_at) >= TTL_SECS
    }
}

pub type NatMappings = BTreeMap<String, SavedNatMapping>;

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn load_pruning(state: &AppState, now: u64) -> NatMappings {
    let Some(mut mappings) = state.get_settings().block::<NatMappings>(BLOCK) else {
        return NatMappings::new();
    };
    let before = mappings.len();
    mappings.retain(|_, mapping| !mapping.is_expired(now));
    if mappings.len() != before {
        let _ = save(state, mappings.clone(), now);
    }
    mappings
}

pub fn save(state: &AppState, mut mappings: NatMappings, now: u64) -> Result<()> {
    mappings.retain(|_, mapping| !mapping.is_expired(now));
    if mappings.is_empty() && !state.get_settings().other.contains_key(BLOCK) {
        return Ok(());
    }
    state
        .update(|settings| {
            if mappings.is_empty() {
                settings.other.remove(BLOCK);
            } else {
                settings
                    .other
                    .insert(BLOCK.into(), serde_json::to_value(&mappings)?);
            }
            Ok(())
        })
        .map(drop)
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::super::Settings;
    use super::*;
    use crate::git::testutil::Sandbox;

    fn entry(port: u16, saved_at: u64) -> SavedNatMapping {
        SavedNatMapping {
            addr: SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), port),
            saved_at,
        }
    }

    #[test]
    fn nat_mappings_round_trip_expire_after_a_day_and_clear_when_empty() {
        let sb = Sandbox::new();
        let now = 1_800_000_000;
        let fresh = entry(40_000, now - (TTL_SECS - 1));
        let expired = entry(40_001, now - TTL_SECS);
        sb.state.set_block("future_key", "keep").unwrap();

        save(
            &sb.state,
            BTreeMap::from([("fresh".into(), fresh), ("expired".into(), expired)]),
            now,
        )
        .unwrap();

        assert_eq!(
            load_pruning(&sb.state, now),
            BTreeMap::from([("fresh".into(), fresh)])
        );
        let disk = Settings::load(&sb.state.config_dir);
        assert_eq!(
            disk.block::<NatMappings>(BLOCK),
            Some(BTreeMap::from([("fresh".into(), fresh)]))
        );
        assert_eq!(disk.block::<String>("future_key").as_deref(), Some("keep"));

        assert!(load_pruning(&sb.state, now + 1).is_empty());
        let after = Settings::load(&sb.state.config_dir);
        assert!(!after.other.contains_key(BLOCK));
        assert_eq!(after.block::<String>("future_key").as_deref(), Some("keep"));

        let rev = sb.state.revision();
        save(&sb.state, BTreeMap::new(), now + 1).unwrap();
        assert_eq!(
            sb.state.revision(),
            rev,
            "empty save is a no-op when absent"
        );
    }

    #[test]
    fn malformed_remote_nat_block_is_reported() {
        let sb = Sandbox::new();
        sb.state.set_block(BLOCK, "not-a-map").unwrap();
        assert!(
            Settings::load(&sb.state.config_dir)
                .invalid_blocks()
                .contains(&BLOCK)
        );
    }
}
