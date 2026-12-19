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
pub mod retention;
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

use std::pin::pin;
use std::sync::Arc;

use detached_core::error::Error;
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

/// Tracks whether the owning `App` is still alive; never closes if `kernel::init` was not called.
#[derive(Clone)]
pub struct Lifetime(Option<Shared<oneshot::Receiver<()>>>);

impl Lifetime {
    pub fn of(cx: &App) -> Self {
        Self(
            cx.try_global::<AppLifetime>()
                .map(|life| life.closed.clone()),
        )
    }

    pub fn is_closed(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|closed| closed.clone().now_or_never().is_some())
    }

    pub async fn guard<R>(self, fut: impl Future<Output = R>, or: impl FnOnce() -> R) -> R {
        match self.0 {
            Some(closed) => match select(closed, pin!(fut)).await {
                Either::Left(_) => or(),
                Either::Right((r, _)) => r,
            },
            None => fut.await,
        }
    }
}

/// Fallback error for tasks stopped because the app closed.
pub fn app_closed() -> Error {
    Error::Other("app closed".into())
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
    let life = Lifetime::of(cx);
    cx.spawn(async move |cx| life.guard(f(cx), or).await)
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
    let life = Lifetime::of(cx);
    cx.spawn(async move |this, cx| life.guard(f(this, cx), or).await)
}

pub fn init(core: Arc<AppState>, cx: &mut App) {
    cx.set_global(Core(core));
    if !cx.has_global::<AppLifetime>() {
        let (alive, closed) = oneshot::channel();
        cx.set_global(AppLifetime {
            _alive: alive,
            closed: closed.shared(),
        });
    }
    pty::init(cx);
    proc::init(cx);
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
    retention::init(cx);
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::time::Duration;

    use futures::channel::oneshot;
    use gpui::{AppContext, TestAppContext};

    use super::*;

    fn bump(counts: &Cell<[usize; 2]>, slot: usize) {
        let mut n = counts.get();
        n[slot] += 1;
        counts.set(n);
    }

    #[gpui::test]
    fn spawn_runs_without_app_lifetime(cx: &mut TestAppContext) {
        let ran = Rc::new(Cell::new(false));
        let flag = ran.clone();
        let task = cx.update(|cx| {
            spawn(cx, async move |_| {
                flag.set(true);
            })
        });
        cx.foreground_executor().block_test(task);
        assert!(ran.get());
    }

    #[gpui::test]
    fn a_second_init_keeps_tasks_spawned_before_it(cx: &mut TestAppContext) {
        let _dir = boot(cx);
        let (tx, rx) = oneshot::channel::<u32>();
        let task = cx.update(|cx| spawn_or(cx, || 0, async move |_| rx.await.unwrap_or(0)));
        let state = cx.read(|cx| core(cx).clone());
        cx.update(|cx| init(state, cx));
        tx.send(7).unwrap();
        assert_eq!(cx.foreground_executor().block_test(task), 7);
    }

    #[gpui::test]
    fn dropping_app_cancels_in_flight_spawned_tasks_without_panicking(cx: &mut TestAppContext) {
        let mut secondary = cx.new_app();
        let _dir = boot(&mut secondary);

        let limit = detached_core::testutil::scaled(Duration::from_secs(10));
        let (ready_tx, ready_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let (ready2_tx, ready2_rx) = mpsc::channel();
        let (go2_tx, go2_rx) = mpsc::channel();
        let (done2_tx, done2_rx) = mpsc::channel();
        let counts = Rc::new(Cell::new([0usize; 2]));

        let entity = secondary.new(|_| ());
        let life = secondary.read(Lifetime::of);
        assert!(!life.is_closed());

        let child_task = secondary.update(|cx| {
            let job = blocking::run(cx, move || {
                let _ = ready_tx.send(());
                let _ = go_rx.recv();
                let _ = done_tx.send(());
                42usize
            });
            let c = counts.clone();
            spawn(cx, async move |cx| {
                bump(&c, 0);
                let _ = job.await;
                cx.update(|_| bump(&c, 1));
            })
            .detach();

            let job2 = blocking::run(cx, move || {
                let _ = ready2_tx.send(());
                let _ = go2_rx.recv();
                let _ = done2_tx.send(());
            });
            let c = counts.clone();
            entity.update(cx, |_, cx| {
                spawn_entity(cx, async move |this, cx| {
                    bump(&c, 0);
                    let _ = job2.await;
                    let _ = this.update(cx, |_, _| bump(&c, 1));
                })
                .detach();
            });

            let c = counts.clone();
            spawn(cx, async move |cx| {
                bump(&c, 0);
                cx.background_executor().timer(Duration::from_secs(5)).await;
                cx.update(|_| bump(&c, 1));
            })
            .detach();

            let (tx3, rx3) = oneshot::channel::<()>();
            let _ = tx3.send(());
            let c = counts.clone();
            spawn_or(
                cx,
                || 0usize,
                async move |cx| {
                    let _ = rx3.await;
                    bump(&c, 0);
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    cx.update(|_| {
                        bump(&c, 1);
                        7
                    })
                },
            )
        });

        ready_rx.recv_timeout(limit).unwrap();
        ready2_rx.recv_timeout(limit).unwrap();
        secondary.run_until_parked();
        assert_eq!(counts.get(), [4, 0]);

        drop(secondary);
        assert!(life.is_closed());
        go_tx.send(()).unwrap();
        go2_tx.send(()).unwrap();
        done_rx.recv_timeout(limit).unwrap();
        done2_rx.recv_timeout(limit).unwrap();

        cx.executor().allow_parking();
        cx.executor().advance_clock(Duration::from_secs(10));
        cx.run_until_parked();

        assert_eq!(cx.foreground_executor().block_test(child_task), 0);
        assert_eq!(counts.get(), [4, 0]);
        drop(entity);
    }
}
