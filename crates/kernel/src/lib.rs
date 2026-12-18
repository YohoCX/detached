//! The app's live state and its exchange, as GPUI entities on the main thread. It draws nothing:
//! clippy.toml bans GPUI's elements and windows, and `forbid` keeps an `#[allow]` from lifting that.
#![forbid(clippy::disallowed_methods, clippy::disallowed_types)]

pub mod activity;
pub mod agents;
pub mod autofetch;
pub mod blocking;
pub mod calls;
pub mod chat;
pub mod council;
pub mod crash;
pub mod diff_notes;
pub mod doc;
pub mod docs;
pub mod finish;
pub mod forge;
pub mod hooks;
pub mod host;
pub mod inbox;
pub mod invalidate;
pub mod jira;
pub mod keep_awake;
pub mod nav;
pub mod places;
pub mod plugins;
pub mod ports;
pub mod proc;
pub mod pty;
pub mod remote;
pub mod repo;
pub mod resource;
pub mod secrets;
pub mod session;
pub mod settings;
pub mod sharing;
pub mod skills;
pub mod ui_state;
pub mod update;
pub mod waiting;
pub mod workset;
pub mod workspace;

use std::sync::Arc;

use detached_core::state::AppState;
use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::{Either, Shared, select};
use gpui::{App, AsyncApp, Context, Global, Task, WeakEntity};

struct Core(Arc<AppState>);

impl Global for Core {}

struct AppLifetime {
    _alive: oneshot::Sender<()>,
    closed: Shared<oneshot::Receiver<()>>,
}

impl Global for AppLifetime {}

/// Resolves once the app is dropped; `None` when `kernel::init` was not called.
pub fn app_closed(cx: &App) -> Option<Shared<oneshot::Receiver<()>>> {
    cx.try_global::<AppLifetime>()
        .map(|life| life.closed.clone())
}

/// Whether a lifetime token from `app_closed` has already closed.
pub fn is_closed(closed: &Option<Shared<oneshot::Receiver<()>>>) -> bool {
    closed
        .as_ref()
        .is_some_and(|closed| closed.clone().now_or_never().is_some())
}

/// Runs `f` on the foreground executor, stopping cleanly if the app is dropped first.
pub fn spawn(cx: &App, f: impl AsyncFnOnce(&mut AsyncApp) + 'static) -> Task<()> {
    spawn_or(cx, || (), f)
}

/// Runs `f` on the foreground executor, resolving with `or` if the app is dropped first.
pub fn spawn_or<R: 'static>(
    cx: &App,
    or: impl FnOnce() -> R + 'static,
    f: impl AsyncFnOnce(&mut AsyncApp) -> R + 'static,
) -> Task<R> {
    let closed = app_closed(cx);
    cx.spawn(async move |cx| match closed {
        Some(closed) => match select(closed, Box::pin(f(cx))).await {
            Either::Left(_) => or(),
            Either::Right((r, _)) => r,
        },
        None => f(cx).await,
    })
}

/// Like `spawn`, for an entity `Context<T>`.
pub fn spawn_entity<T: 'static>(
    cx: &Context<T>,
    f: impl AsyncFnOnce(WeakEntity<T>, &mut AsyncApp) + 'static,
) -> Task<()> {
    spawn_entity_or(cx, || (), f)
}

/// Like `spawn_or`, for an entity `Context<T>`.
pub fn spawn_entity_or<T: 'static, R: 'static>(
    cx: &Context<T>,
    or: impl FnOnce() -> R + 'static,
    f: impl AsyncFnOnce(WeakEntity<T>, &mut AsyncApp) -> R + 'static,
) -> Task<R> {
    let closed = app_closed(cx);
    cx.spawn(async move |this, cx| match closed {
        Some(closed) => match select(closed, Box::pin(f(this, cx))).await {
            Either::Left(_) => or(),
            Either::Right((r, _)) => r,
        },
        None => f(this, cx).await,
    })
}

pub fn init(core: Arc<AppState>, cx: &mut App) {
    cx.set_global(Core(core));
    let (alive, closed) = oneshot::channel();
    cx.set_global(AppLifetime {
        _alive: alive,
        closed: closed.shared(),
    });
    pty::init(cx);
    activity::init(cx);
    crash::check(cx).detach();
    settings::init(cx);
    update::init(cx);
    agents::init(cx);
    waiting::init(cx);
    keep_awake::init(cx);
    session::init(cx);
    chat::init(cx);
    inbox::init(cx);
    hooks::init(cx);
    council::live::init(cx);
    invalidate::init(cx);
    workspace::init(cx);
    autofetch::init(cx);
    plugins::init(cx);
    session::plan_loop::recover(cx);
}

/// Core's state, for the calls that go through `blocking`.
pub fn core(cx: &App) -> &Arc<AppState> {
    &cx.global::<Core>().0
}

/// The kernel over a sandbox's core, its settings and repos loaded so no job outlives the test; the
/// sandbox's directory lives as long as the result.
#[cfg(test)]
fn boot(cx: &mut gpui::TestAppContext) -> tempfile::TempDir {
    let detached_core::git::testutil::Sandbox { dir, state } =
        detached_core::git::testutil::Sandbox::new();
    cx.update(|cx| init(Arc::new(state), cx));
    wait_until(cx, |cx| settings::loaded(cx) && !invalidate::rescanning(cx));
    dir
}

/// Runs the executor, letting real time pass for the core threads, until `done` holds; the limit
/// stretches with the machine's load, which the load average shows only a minute late.
#[cfg(any(test, feature = "testutil"))]
#[track_caller]
pub fn wait_until(cx: &mut gpui::TestAppContext, done: impl Fn(&App) -> bool) {
    wait_for(cx, std::time::Duration::from_secs(30), done)
}

/// `wait_until` for what the OS's file events deliver, which a loaded machine can hold back.
#[cfg(test)]
#[track_caller]
fn wait_watched(cx: &mut gpui::TestAppContext, done: impl Fn(&App) -> bool) {
    wait_for(cx, std::time::Duration::from_secs(60), done)
}

#[cfg(any(test, feature = "testutil"))]
#[track_caller]
fn wait_for(
    cx: &mut gpui::TestAppContext,
    limit: std::time::Duration,
    done: impl Fn(&App) -> bool,
) {
    wait_on(cx, limit, done, |d| *d);
}

/// `wait_for` until `done` holds of `state`, which it returns and a timeout prints.
#[cfg(any(test, feature = "testutil"))]
#[track_caller]
fn wait_on<T: std::fmt::Debug>(
    cx: &mut gpui::TestAppContext,
    limit: std::time::Duration,
    state: impl Fn(&App) -> T,
    done: impl Fn(&T) -> bool,
) -> T {
    use std::time::{Duration, Instant};
    cx.executor().allow_parking();
    let start = Instant::now();
    let mut step = Duration::from_millis(1);
    let mut parked = false;
    loop {
        let s = cx.read(&state);
        if done(&s) {
            return s;
        }
        if !parked {
            parked = true;
            cx.run_until_parked();
            continue;
        }
        let elapsed = start.elapsed();
        if elapsed >= limit {
            let scaled = detached_core::testutil::scaled(limit);
            assert!(elapsed < scaled, "timed out after {scaled:?} at {s:?}");
        }
        let tick = cx.executor().timer(step);
        cx.foreground_executor().block_test(tick);
        step = (step * 2).min(Duration::from_millis(10));
    }
}
