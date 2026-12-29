use std::collections::BTreeMap;

use detached_core::error::Result;
use gpui::{App, AsyncApp};

use super::{Authority, FILE, Stored, serial};
use crate::blocking;

pub(super) fn merge(live_seen: &BTreeMap<String, i64>, stored: &mut Stored) -> bool {
    let mut changed = false;
    for (id, &ts) in live_seen {
        if stored.paired.contains_key(id) && stored.last_seen.get(id) != Some(&ts) {
            stored.last_seen.insert(id.clone(), ts);
            changed = true;
        }
    }
    changed
}

pub(super) async fn write(cx: &AsyncApp, next: &mut Stored) -> Result<std::io::Result<()>> {
    let save = cx.update(|cx| {
        merge(&cx.global::<Authority>().live_seen, next);
        let (path, stored) = (crate::core(cx).data_dir.join(FILE), next.clone());
        blocking::run(cx, move || stored.save(&path))
    });
    save.await
}

/// Writes updated `last_seen` times when a paired machine goes, without bumping the roster revision.
pub(super) fn persist(cx: &mut App, endpoint: &str) {
    let should = cx.try_global::<Authority>().is_some_and(|state| {
        !state.online.contains_key(endpoint)
            && state
                .stored
                .as_ref()
                .is_some_and(|s| s.paired.contains_key(endpoint))
    });
    if !should {
        return;
    }
    let serial = serial(cx);
    crate::spawn(cx, async move |cx| {
        let _guard = serial.lock().await;
        let next = cx.update(|cx| {
            let state = cx.try_global::<Authority>()?;
            let mut next = state.stored.clone()?;
            merge(&state.live_seen, &mut next).then_some(next)
        });
        let Some(mut next) = next else {
            return;
        };
        if write(cx, &mut next).await.is_ok() {
            cx.update(|cx| {
                if let Some(stored) = cx.global_mut::<Authority>().stored.as_mut() {
                    for (id, ts) in next.last_seen {
                        if stored.paired.contains_key(&id) {
                            stored.last_seen.insert(id, ts);
                        }
                    }
                }
            });
        }
    })
    .detach();
}
