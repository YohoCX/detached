use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use detached_core::error::Result;
use detached_core::os::{IdleSleepInhibitor, KeepAwake};
use futures::channel::oneshot;
use gpui::{App, EntityId, Global};

use crate::activity::Activity;
use crate::blocking;
use crate::settings::Settings;

#[derive(Default)]
struct Hold {
    wanted: AtomicBool,
    inhibitor: Mutex<Option<IdleSleepInhibitor>>,
}

impl Hold {
    fn reconcile(&self) -> Result<()> {
        let mut inhibitor = self.inhibitor.lock().unwrap();
        if !self.wanted.load(Ordering::Relaxed) {
            *inhibitor = None;
        } else if inhibitor.is_none() {
            let acquired = IdleSleepInhibitor::acquire()?;
            if self.wanted.load(Ordering::Relaxed) {
                *inhibitor = Some(acquired);
            }
        }
        Ok(())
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
            blocking::submit(Box::new(move || {
                _ = hold.reconcile();
                _ = released.send(());
            }));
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
            !state.active.is_empty() || crate::session::plan_loop::local_plans(cx).next().is_some()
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
                let message = format!("Could not keep the host awake: {e}");
                Activity::global(cx).update(cx, |a, cx| a.say(message, true, cx));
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
    use gpui::TestAppContext;

    use super::*;
    use crate::agents::Edit;
    use crate::remote::{LinkState, Remote};
    use crate::{boot, wait_until};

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
