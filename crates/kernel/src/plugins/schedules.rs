//! Persisted last-run times for plugin schedules so intervals carry across restarts.

use std::collections::BTreeMap;
use std::time::Duration;

use detached_core::plugins;
use gpui::App;

use super::ScheduleKey;
use crate::{clock, ui_state};

const KEY: &str = "plugins.schedules";
/// Least delay after start before a due or overdue schedule runs.
const MIN_WAIT: Duration = Duration::from_secs(plugins::MIN_SCHEDULE_SECS);

fn entry_key(key: &ScheduleKey) -> String {
    match &key.scope {
        plugins::Scope::Global => format!("global\0{}\0{}", key.plugin, key.schedule),
        plugins::Scope::Workspace(ws) => format!("ws\0{ws}\0{}\0{}", key.plugin, key.schedule),
    }
}

/// Delay before `key` runs for the first time after arming, using its last run in `ui_state`.
pub(super) fn first_wait(key: &ScheduleKey, every: Duration, cx: &App) -> Duration {
    let last = ui_state::get::<BTreeMap<String, u64>>(KEY, cx)
        .and_then(|all| all.get(&entry_key(key)).copied());
    let Some(last) = last else {
        return MIN_WAIT;
    };
    let elapsed = Duration::from_millis(clock::now(cx).saturating_sub(last));
    every.saturating_sub(elapsed).max(MIN_WAIT)
}

/// Records that `key` ran now.
pub(super) fn record_run(key: &ScheduleKey, cx: &mut App) {
    let mut all: BTreeMap<String, u64> = ui_state::get(KEY, cx).unwrap_or_default();
    all.insert(entry_key(key), clock::now(cx));
    ui_state::set(KEY, all, cx);
}
