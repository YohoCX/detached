use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use detached_core::error::Result;
use detached_core::os::{IdleSleepInhibitor, KeepAwake};
use futures::channel::oneshot;
use gpui::{App, EntityId, Global};

use crate::blocking;
use crate::settings::Settings;

struct Hold<T = IdleSleepInhibitor> {
    wanted: AtomicBool,
    inhibitor: Mutex<Option<T>>,
}

impl<T> Default for Hold<T> {
    fn default() -> Self {
        Self {
            wanted: AtomicBool::new(false),
            inhibitor: Mutex::new(None),
        }
    }
}

impl<T> Hold<T> {
    fn reconcile_with(&self, acquire: impl FnOnce() -> Result<T>) -> Result<()> {
        let mut inhibitor = self.inhibitor.lock().unwrap_or_else(|e| e.into_inner());
        if !self.wanted.load(Ordering::Relaxed) {
            *inhibitor = None;
        } else if inhibitor.is_none() {
            let acquired = acquire()?;
            if self.wanted.load(Ordering::Relaxed) {
                *inhibitor = Some(acquired);
            }
        }
        Ok(())
    }
}

impl Hold {
    fn reconcile(&self) -> Result<()> {
        self.reconcile_with(IdleSleepInhibitor::acquire)
    }
}

#[derive(Default)]
struct Awake {
    active: HashSet<EntityId>,
    hold: Arc<Hold>,
    quitting: bool,
}

impl Global for Awake {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Awake::default());
    cx.observe(&Settings::global(cx), |_, cx| refresh(cx))
        .detach();
    cx.on_app_quit(|cx| {
        let state = cx.global_mut::<Awake>();
        state.quitting = true;
        let hold = state.hold.clone();
        hold.wanted.store(false, Ordering::Relaxed);
        let (released, done) = oneshot::channel();
        if !cx.is_test() {
            // The quit future waits directly on the worker.
            blocking::submit(
                cx,
                Box::new(move || {
                    _ = hold.reconcile();
                    _ = released.send(());
                }),
            );
        }
        async move { _ = done.await }
    })
    .detach();
}

pub(crate) fn session_active(cx: &mut App, id: EntityId, active: bool) {
    let sessions = &mut cx.global_mut::<Awake>().active;
    let was_idle = sessions.is_empty();
    if active {
        sessions.insert(id);
    } else {
        sessions.remove(&id);
    }
    if was_idle != sessions.is_empty() {
        cx.defer(|cx| refresh(cx));
    }
}

pub(super) fn refresh(cx: &App) {
    let state = cx.global::<Awake>();
    if state.quitting || !Settings::ready(cx) {
        return;
    }
    let want = match KeepAwake::read(Settings::get(cx)) {
        KeepAwake::Auto => {
            !state.active.is_empty()
                || crate::session::plan_loop::local_plans(cx).next().is_some()
                || crate::session::plan::any(cx)
        }
        KeepAwake::On => true,
        KeepAwake::Off => false,
    };
    let hold = state.hold.clone();
    if hold.wanted.swap(want, Ordering::Relaxed) == want || cx.is_test() {
        return;
    }
    let apply = blocking::run(cx, {
        let hold = hold.clone();
        move || hold.reconcile()
    });
    crate::spawn(cx, async move |cx| {
        if let Err(e) = apply.await
            && hold.wanted.load(Ordering::Relaxed)
        {
            cx.update(|cx| {
                crate::activity::say(format!("Could not keep the host awake: {e}"), true, cx);
            });
        }
    })
    .detach();
}

#[cfg(test)]
pub(crate) fn requested(cx: &App) -> bool {
    cx.global::<Awake>().hold.wanted.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use detached_core::error::Error;
    use gpui::{AppContext, TestAppContext};

    use super::*;
    use crate::agents::Edit;
    use crate::remote::{LinkState, Remote};
    use crate::workspace::Workspace;
    use crate::{boot, wait_until};

    #[test]
    fn hold_acquires_once_releases_when_unwanted_and_drops_on_race() {
        struct Token(Arc<AtomicUsize>);
        impl Drop for Token {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }

        let hold = Hold::<Token>::default();
        let active = Arc::new(AtomicUsize::new(0));
        let acquires = AtomicUsize::new(0);
        let acquire = || {
            acquires.fetch_add(1, Ordering::Relaxed);
            active.fetch_add(1, Ordering::Relaxed);
            Ok(Token(active.clone()))
        };

        hold.reconcile_with(acquire).unwrap();
        assert_eq!(acquires.load(Ordering::Relaxed), 0);
        assert_eq!(active.load(Ordering::Relaxed), 0);

        hold.wanted.store(true, Ordering::Relaxed);
        hold.reconcile_with(acquire).unwrap();
        hold.reconcile_with(acquire).unwrap();
        assert_eq!(acquires.load(Ordering::Relaxed), 1);
        assert_eq!(active.load(Ordering::Relaxed), 1);

        hold.wanted.store(false, Ordering::Relaxed);
        hold.reconcile_with(acquire).unwrap();
        assert_eq!(active.load(Ordering::Relaxed), 0);

        hold.wanted.store(true, Ordering::Relaxed);
        assert!(
            hold.reconcile_with(|| Err(Error::Other("unavailable".into())))
                .is_err()
        );
        assert_eq!(active.load(Ordering::Relaxed), 0);
        hold.reconcile_with(acquire).unwrap();
        assert_eq!(acquires.load(Ordering::Relaxed), 2);
        assert_eq!(active.load(Ordering::Relaxed), 1);

        // If `wanted` turns false while acquiring, the new inhibitor drops instead of staying held.
        hold.wanted.store(false, Ordering::Relaxed);
        hold.reconcile_with(acquire).unwrap();
        hold.wanted.store(true, Ordering::Relaxed);
        hold.reconcile_with(|| {
            hold.wanted.store(false, Ordering::Relaxed);
            acquire()
        })
        .unwrap();
        assert_eq!(acquires.load(Ordering::Relaxed), 3);
        assert_eq!(active.load(Ordering::Relaxed), 0);
        assert!(hold.inhibitor.lock().unwrap().is_none());
    }

    #[gpui::test]
    fn keep_awake_modes_and_sessions_drive_requested_state(cx: &mut TestAppContext) {
        let _dir = boot(cx);
        let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
        let set_mode = |cx: &mut TestAppContext, mode: KeepAwake| {
            let save = cx.read(|cx| scope.edit_agents(cx, Edit::KeepAwake(mode)));
            cx.foreground_executor().block_test(save).unwrap();
            wait_until(cx, |cx| KeepAwake::read(Settings::get(cx)) == mode);
        };
        let _a = cx.new(|_| ());
        let _b = cx.new(|_| ());
        let (a, b) = (_a.entity_id(), _b.entity_id());

        assert!(!cx.read(requested));
        cx.update(|cx| session_active(cx, a, true));
        cx.run_until_parked();
        assert!(cx.read(requested));

        cx.update(|cx| {
            session_active(cx, b, true);
            session_active(cx, a, false);
        });
        cx.run_until_parked();
        assert!(cx.read(requested));

        cx.update(|cx| session_active(cx, b, false));
        cx.run_until_parked();
        assert!(!cx.read(requested));

        set_mode(cx, KeepAwake::On);
        assert!(cx.read(requested));

        cx.update(|cx| session_active(cx, a, true));
        cx.run_until_parked();
        set_mode(cx, KeepAwake::Off);
        assert!(!cx.read(requested));

        set_mode(cx, KeepAwake::Auto);
        assert!(cx.read(requested));

        cx.update(|cx| {
            let state = cx.global_mut::<Awake>();
            state.quitting = true;
            state.hold.wanted.store(false, Ordering::Relaxed);
            refresh(cx);
        });
        assert!(!cx.read(requested));
    }

    #[gpui::test]
    fn keep_awake_is_changed_on_the_serving_host(cx: &mut TestAppContext) {
        let _client = boot(cx);
        let mut host = cx.new_app();
        let _host = boot(&mut host);
        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("home".into(), String::new(), server, cx))
        });
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let save = cx.read(|cx| scope.edit_agents(cx, Edit::KeepAwake(KeepAwake::On)));
        cx.foreground_executor().block_test(save).unwrap();
        wait_until(&mut host, requested);
        wait_until(cx, |cx| {
            Settings::in_scope(cx, scope.id()).is_some_and(|s| KeepAwake::read(s) == KeepAwake::On)
        });
        cx.read(|cx| assert_eq!(KeepAwake::read(Settings::get(cx)), KeepAwake::Auto));
        assert!(!cx.read(requested));
    }
}
