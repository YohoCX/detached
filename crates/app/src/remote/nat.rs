use std::collections::BTreeMap;

use detached_core::settings::remote_nat::{self, NatMappings, SavedNatMapping};
use detached_core::state::AppState;
use detached_remote::{EndpointId, Link, SavedMapping};
use futures::{Stream, StreamExt};
use gpui_kit::{App, Task};
use kernel::{blocking, core};

pub(super) fn load(state: &AppState) -> BTreeMap<EndpointId, SavedMapping> {
    to_remote(remote_nat::load_pruning(state, remote_nat::unix_now()))
}

pub(super) fn attach(link: &Link, saved: BTreeMap<EndpointId, SavedMapping>, cx: &mut App) {
    link.seed_nat_mappings(saved);
    persist(link.watch_nat_mappings(), cx).detach();
}

fn persist(
    updates: impl Stream<Item = BTreeMap<EndpointId, SavedMapping>> + 'static,
    cx: &mut App,
) -> Task<()> {
    let mut updates = Box::pin(updates);
    let state = core(cx).clone();
    kernel::spawn(cx, async move |cx| {
        while let Some(next) = updates.next().await {
            let state = state.clone();
            let mappings = to_core(next);
            let save = cx.update(|cx| {
                blocking::run(cx, move || {
                    remote_nat::save(&state, mappings, remote_nat::unix_now())
                })
            });
            _ = save.await;
        }
    })
}

fn to_remote(saved: NatMappings) -> BTreeMap<EndpointId, SavedMapping> {
    saved
        .into_iter()
        .filter_map(|(id, mapping)| {
            Some((
                id.parse().ok()?,
                SavedMapping {
                    addr: mapping.addr,
                    saved_at: mapping.saved_at,
                },
            ))
        })
        .collect()
}

fn to_core(saved: BTreeMap<EndpointId, SavedMapping>) -> NatMappings {
    saved
        .into_iter()
        .map(|(id, mapping)| {
            (
                id.to_string(),
                SavedNatMapping {
                    addr: mapping.addr,
                    saved_at: mapping.saved_at,
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddrV4};
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use detached_core::settings::Settings;
    use detached_remote::SecretKey;
    use gpui_kit::TestAppContext;

    use super::*;

    #[test]
    fn load_reads_valid_mappings_and_prunes_expired_ones() {
        let sb = Sandbox::new();
        let now = remote_nat::unix_now();
        let fresh_id = SecretKey::generate().public();
        let expired_id = SecretKey::generate().public();
        let fresh = SavedNatMapping {
            addr: SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 10), 42_000),
            saved_at: now.saturating_sub(60),
        };
        let expired = SavedNatMapping {
            addr: SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 11), 42_001),
            saved_at: now.saturating_sub(remote_nat::TTL_SECS),
        };
        sb.state
            .set_block(
                remote_nat::BLOCK,
                BTreeMap::from([
                    (fresh_id.to_string(), fresh),
                    (expired_id.to_string(), expired),
                    ("not-a-valid-endpoint".to_string(), fresh),
                ]),
            )
            .unwrap();

        let loaded = load(&sb.state);
        assert_eq!(
            loaded,
            BTreeMap::from([(
                fresh_id,
                SavedMapping {
                    addr: fresh.addr,
                    saved_at: fresh.saved_at,
                },
            )])
        );
        let disk = Settings::load(&sb.state.config_dir)
            .block::<NatMappings>(remote_nat::BLOCK)
            .unwrap();
        assert!(!disk.contains_key(&expired_id.to_string()));
        assert_eq!(
            to_core(loaded),
            BTreeMap::from([(fresh_id.to_string(), fresh)])
        );
    }

    #[gpui_kit::test]
    fn persist_writes_and_clears_remote_nat_in_settings(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let Sandbox { dir: _dir, state } = Sandbox::new();
        let config_dir = state.config_dir.clone();
        cx.update(|cx| kernel::init(Arc::new(state), cx));

        let host = SecretKey::generate().public();
        let mapping = SavedMapping {
            addr: SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 20), 43_210),
            saved_at: remote_nat::unix_now(),
        };
        let (tx, rx) = futures::channel::mpsc::unbounded();
        let task = cx.update(|cx| persist(rx, cx));
        tx.unbounded_send(BTreeMap::from([(host, mapping)]))
            .unwrap();
        drop(tx);
        cx.foreground_executor().block_test(task);

        let disk = Settings::load(&config_dir)
            .block::<NatMappings>(remote_nat::BLOCK)
            .unwrap();
        assert_eq!(
            disk,
            BTreeMap::from([(
                host.to_string(),
                SavedNatMapping {
                    addr: mapping.addr,
                    saved_at: mapping.saved_at,
                },
            )])
        );

        let (tx, rx) = futures::channel::mpsc::unbounded();
        let task = cx.update(|cx| persist(rx, cx));
        tx.unbounded_send(BTreeMap::new()).unwrap();
        drop(tx);
        cx.foreground_executor().block_test(task);

        assert!(
            !Settings::load(&config_dir)
                .other
                .contains_key(remote_nat::BLOCK)
        );
    }
}
