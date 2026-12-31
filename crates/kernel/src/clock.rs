//! The wall clock, for waits of hours: GPUI's timers stand still while the machine sleeps.

use std::time::Duration;

use detached_core::os;
use gpui::{App, AsyncApp};

/// How soon a wait sees that the machine slept through it.
const LOOK: Duration = Duration::from_secs(60);
pub(crate) const DAY: Duration = Duration::from_secs(24 * 60 * 60);
pub(crate) const RETRY_FIRST: Duration = Duration::from_secs(10 * 60);
pub(crate) const RETRY_LATER: Duration = Duration::from_secs(60 * 60);

/// How far a test moved the clock, in ms.
#[cfg(test)]
struct Moved(u64);

#[cfg(test)]
impl gpui::Global for Moved {}

/// A fixed wall-clock timestamp pinned by a test, in ms since the epoch.
#[cfg(any(test, feature = "testutil"))]
struct Pinned(u64);

#[cfg(any(test, feature = "testutil"))]
impl gpui::Global for Pinned {}

/// Milliseconds since the epoch.
pub fn now(_cx: &App) -> u64 {
    #[cfg(any(test, feature = "testutil"))]
    if let Some(at) = _cx.try_global::<Pinned>() {
        return at.0;
    }
    #[cfg(test)]
    let moved = _cx.try_global::<Moved>().map_or(0, |moved| moved.0);
    #[cfg(not(test))]
    let moved = 0;
    os::now_ms() + moved
}

/// Pins the wall clock to `ms` since the epoch.
#[cfg(any(test, feature = "testutil"))]
pub fn set(cx: &mut App, ms: u64) {
    cx.set_global(Pinned(ms));
}

/// Waits until `at`, in ms since the epoch.
pub(crate) async fn until(at: u64, cx: &AsyncApp) {
    loop {
        let left = at.saturating_sub(cx.update(|cx| now(cx)));
        if left == 0 {
            return;
        }
        let step = Duration::from_millis(left).min(LOOK);
        cx.background_executor().timer(step).await;
    }
}

/// Runs `check` now, daily on success, and after `RETRY_FIRST` then `RETRY_LATER` on failure.
pub(crate) fn daily(cx: &mut App, mut check: impl FnMut(&mut App) -> gpui::Task<bool> + 'static) {
    crate::spawn(cx, async move |cx| {
        let mut failures = 0u32;
        loop {
            let wait = if cx.update(&mut check).await {
                failures = 0;
                DAY
            } else {
                failures = failures.saturating_add(1);
                if failures == 1 {
                    RETRY_FIRST
                } else {
                    RETRY_LATER
                }
            };
            let at = cx.update(|cx| now(cx).saturating_add(wait.as_millis() as u64));
            until(at, cx).await;
        }
    })
    .detach();
}

/// The machine sleeps for `time`.
#[cfg(test)]
pub(crate) fn sleep(cx: &mut App, time: Duration) {
    let by = time.as_millis() as u64;
    if let Some(at) = cx.try_global::<Pinned>().map(|p| p.0) {
        cx.set_global(Pinned(at + by));
        return;
    }
    let moved = cx.try_global::<Moved>().map_or(0, |moved| moved.0);
    cx.set_global(Moved(moved + by));
}

/// `time` goes by with the machine awake.
#[cfg(test)]
pub(crate) fn pass(cx: &mut gpui::TestAppContext, time: Duration) {
    let step = Duration::from_secs(10);
    let mut left = time;
    while !left.is_zero() {
        let now = left.min(step);
        cx.update(|cx| sleep(cx, now));
        cx.executor().advance_clock(now);
        left -= now;
    }
}
