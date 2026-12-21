use std::collections::BTreeMap;
use std::net::SocketAddrV4;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iroh::EndpointId;

use super::Mapping;

const NAT_MAPPING_TTL: Duration = Duration::from_secs(24 * 60 * 60);
pub(super) const REFRESH_AFTER: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedMapping {
    pub addr: SocketAddrV4,
    pub saved_at: u64,
}

impl SavedMapping {
    pub fn is_expired(&self, now: u64) -> bool {
        now.saturating_sub(self.saved_at) >= NAT_MAPPING_TTL.as_secs()
    }
}

pub(super) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(super) fn extract_saved(
    known: &BTreeMap<EndpointId, Mapping>,
    now: u64,
) -> BTreeMap<EndpointId, SavedMapping> {
    known
        .iter()
        .filter_map(|(&host, mapping)| {
            let saved = mapping.saved()?;
            (!saved.is_expired(now)).then_some((host, saved))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use futures::{StreamExt, poll};

    use super::*;
    use crate::link::prediction::{Prediction, Sample, initial_windows};

    fn addr(port: u16) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), port)
    }

    fn window_ranges(known: Option<Mapping>, sample: Sample) -> Vec<(u16, u16)> {
        initial_windows(known, sample)
            .map(|window| (*window.ports.start(), *window.ports.end()))
            .collect()
    }

    #[test]
    fn saved_mapping_starts_the_first_window_after_restart_and_expires_after_a_day() {
        let host = iroh::SecretKey::generate().public();
        let t0 = 1_800_000_000;
        let day = NAT_MAPPING_TTL.as_secs();

        let before_restart = Prediction::default();
        before_restart.record_observed(host, addr(20_000), t0);
        let saved = before_restart.saved_mappings_at(t0);
        assert_eq!(
            saved.get(&host),
            Some(&SavedMapping {
                addr: addr(20_000),
                saved_at: t0,
            })
        );

        let after_restart = Prediction::default();
        after_restart.seed_at(saved.clone(), t0 + day - 1);
        // A fresh dial sample must not overwrite a valid saved mapping.
        after_restart.sampled_at(host, addr(60_000), t0 + day - 1);
        let known = after_restart.lookup_remembered(host, t0 + day - 1);
        assert_eq!(
            known,
            Some(Mapping::Observed {
                addr: addr(20_000),
                saved_at: t0,
            })
        );
        assert_eq!(
            window_ranges(known, Sample::Before(addr(60_000))),
            [(19_996, 20_016), (60_001, 60_064)]
        );

        // Once a day has passed, lookup expires the mapping and falls back to the fresh sample.
        assert_eq!(after_restart.lookup_remembered(host, t0 + day), None);
        assert!(after_restart.saved_mappings_at(t0 + day).is_empty());
        assert_eq!(
            window_ranges(None, Sample::Before(addr(60_000))),
            [(60_001, 60_064)]
        );

        // Seeding with an already-expired mapping ignores it.
        let stale_restart = Prediction::default();
        stale_restart.seed_at(saved, t0 + day);
        assert!(stale_restart.remembered.borrow().is_empty());
        stale_restart.sampled_at(host, addr(60_000), t0 + day);
        assert_eq!(
            stale_restart.remembered.borrow().get(&host).copied(),
            Some(Mapping::Sampled(addr(60_000)))
        );
    }

    #[tokio::test]
    async fn failed_saved_mapping_expires_and_only_observed_changes_persist() {
        let host = iroh::SecretKey::generate().public();
        let other = iroh::SecretKey::generate().public();
        let now = unix_now();
        let initial = SavedMapping {
            addr: addr(20_000),
            saved_at: now,
        };
        let prediction = Prediction::default();
        prediction.seed_at(BTreeMap::from([(host, initial)]), now);
        let mut updates = Box::pin(prediction.watch_saved());

        // Sampled mappings stay in memory only and never emit persistence updates.
        prediction.sampled_at(other, addr(50_000), now);
        assert!(poll!(updates.next()).is_pending());

        // Failing the remembered window expires it and emits the removal.
        let failed = Mapping::Observed {
            addr: initial.addr,
            saved_at: initial.saved_at,
        };
        prediction.expire_failed(host, failed);
        assert_eq!(updates.next().await, Some(BTreeMap::new()));
        assert!(prediction.saved_mappings_at(now).is_empty());

        // Recording a new working mapping emits it; a stale failure does not clear it.
        prediction.record_observed(host, addr(21_000), now);
        let updated = updates.next().await.unwrap();
        assert_eq!(updated.get(&host).map(|m| m.addr), Some(addr(21_000)));
        prediction.expire_failed(host, failed);
        assert!(poll!(updates.next()).is_pending());

        // Repeated observations within the refresh window do not churn saves; after it they do.
        prediction.record_observed(host, addr(21_000), now + 60);
        assert!(poll!(updates.next()).is_pending());
        prediction.record_observed(host, addr(21_000), now + REFRESH_AFTER.as_secs());
        let refreshed = updates.next().await.unwrap();
        assert_eq!(
            refreshed.get(&host),
            Some(&SavedMapping {
                addr: addr(21_000),
                saved_at: now + REFRESH_AFTER.as_secs(),
            })
        );
    }
}
