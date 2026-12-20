use std::sync::Arc;

use detached_core::adapters::{self, Provider};
use detached_core::council::mode;
use detached_core::state::AppState;
#[cfg(test)]
use gpui::App;

use super::Live;

pub(super) type Reach = Arc<dyn Fn(&'static Provider) -> bool + Send + Sync>;

pub(super) fn default_reach(core: Arc<AppState>) -> Reach {
    Arc::new(move |provider| provider.reachable(&core))
}

#[cfg(test)]
pub(crate) fn set_reach(cx: &mut App, reach: impl Fn() -> bool + Send + Sync + 'static) {
    cx.global_mut::<super::Councils>().reach = Arc::new(move |_| reach());
}

#[cfg(test)]
pub(crate) fn set_reach_for(
    cx: &mut App,
    reach: impl Fn(&'static Provider) -> bool + Send + Sync + 'static,
) {
    cx.global_mut::<super::Councils>().reach = Arc::new(reach);
}

/// Providers to reprobe while offline: the ones that went down, or the active participants'
/// providers when offline was entered without recording one.
pub(super) fn probe_providers(
    offline: &[&'static Provider],
    live: &[Live],
) -> Vec<&'static Provider> {
    if !offline.is_empty() {
        return offline.to_vec();
    }
    let mut out: Vec<&'static Provider> = Vec::new();
    for participant in live {
        let (provider, _) = mode::provider(&participant.model);
        if !out.iter().any(|p| p.id == provider.id) {
            out.push(provider);
        }
    }
    if out.is_empty() {
        out.push(adapters::default_provider());
    }
    out
}

pub(super) fn offline_since(ms: i64) -> String {
    let t = detached_core::os::local(ms / 1000);
    format!(
        "network unreachable since {:02}:{:02}, paused",
        t.tm_hour, t.tm_min
    )
}
