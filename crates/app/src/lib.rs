#![deny(clippy::unwrap_used, clippy::expect_used)]

pub mod actions;
pub mod appearance;
pub mod chat;
mod council;
pub mod dock;
pub mod docs;
pub mod files;
mod forge;
pub mod history;
mod jira;
pub mod keymap;
pub mod nav;
pub mod notices;
pub mod owner;
pub mod pages;
pub mod panel;
mod plugins;
pub mod processes;
pub mod remote;
pub mod repos;
pub mod search;
pub(crate) mod seen;
mod sessions;
pub mod settings;
pub mod shell;
pub(crate) mod sizes;
pub mod terminal;
pub mod today;
pub mod tour;
pub mod usage;
pub mod util;
mod waiting;
pub(crate) mod who;
pub(crate) mod window;

use gpui_kit::{App, AsyncApp, AsyncWindowContext, Context, Global, Task, WeakEntity, Window};

/// Registers what each feature adds to the window, before it opens. A zone lists its apps in
/// this order.
pub fn register(cx: &mut App) {
    kit::init(cx);
    window::register(cx);
    council::register(cx);
    let kept = [
        shell::register(cx),
        dock::register(cx),
        nav::register(cx),
        repos::register(cx),
        settings::register(cx),
        remote::register(cx),
        chat::register(cx),
        files::register(cx),
        history::register(cx),
        forge::register(cx),
        jira::register(cx),
        search::register(cx),
        terminal::register(cx),
        docs::register(cx),
        processes::register(cx),
        plugins::register(cx),
        sessions::register(cx),
        today::register(cx),
        tour::register(cx),
    ];
    usage::register(cx);
    cx.set_global(Kept {
        _actions: kept.into_iter().flatten().collect(),
    });
}

/// The registrations of actions that live as long as the app.
struct Kept {
    _actions: Vec<actions::Registration>,
}

impl Global for Kept {}

/// Runs `f` on the window's foreground executor, stopping cleanly if the app is dropped first.
pub(crate) fn spawn_window(
    window: &Window,
    cx: &App,
    f: impl AsyncFnOnce(&mut AsyncWindowContext) + 'static,
) -> Task<()> {
    let life = kernel::Lifetime::of(cx);
    window.spawn(cx, async move |cx| life.guard(f(cx), || ()).await)
}

/// Like `spawn_window`, for an entity `Context<T>`.
pub(crate) fn spawn_entity_in<T: 'static>(
    window: &Window,
    cx: &Context<T>,
    f: impl AsyncFnOnce(WeakEntity<T>, &mut AsyncWindowContext) + 'static,
) -> Task<()> {
    let life = kernel::Lifetime::of(cx);
    cx.spawn_in(window, async move |this, cx| {
        life.guard(f(this, cx), || ()).await
    })
}

/// Tells why work begun in `this` failed: `show` puts it there and answers whether the person sees
/// it; when not, or when the view is gone, a notice says it.
pub(crate) fn tell<T: 'static>(
    this: &WeakEntity<T>,
    cx: &mut AsyncApp,
    why: String,
    show: impl FnOnce(&mut T, &str, &mut Context<T>) -> bool,
) {
    if !this
        .update(cx, |this, cx| show(this, &why, cx))
        .unwrap_or(false)
    {
        cx.update(|cx| kernel::activity::say(why, true, cx));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::{AppContext, TestAppContext};
    use kernel::activity::Activity;
    use kernel::doc::Doc;

    #[gpui_kit::test]
    fn every_doc_kind_has_an_object(cx: &mut TestAppContext) {
        cx.update(|cx| {
            super::register(cx);
            for kind in Doc::KINDS {
                assert!(crate::dock::doc_kind(kind, cx).is_some(), "{kind}");
            }
        });
    }

    #[gpui_kit::test]
    fn a_failure_is_told_once_wherever_the_person_is(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let Sandbox { dir: _dir, state } = Sandbox::new();
        cx.update(|cx| kernel::init(Arc::new(state), cx));
        for (view, seen) in [(true, true), (true, false), (false, true)] {
            let page = cx.update(|cx| cx.new(|_| String::new()));
            let weak = page.downgrade();
            let page = view.then_some(page);
            cx.run_until_parked();
            super::tell(
                &weak,
                &mut cx.to_async(),
                "No space".into(),
                |page, why, _| {
                    *page = why.into();
                    seen
                },
            );
            cx.update(|cx| {
                let there = page.is_some_and(|page| page.read(cx) == "No space");
                let activity = Activity::global(cx);
                let told = activity.read(cx).notices.iter();
                let told = told.filter(|n| n.title == "No space").count();
                assert_eq!((there, told), (view, usize::from(!(view && seen))));
                activity.update(cx, |a, _| a.notices.clear());
            });
        }
    }

    #[gpui_kit::test]
    fn register_populates_window_and_dock_hooks(cx: &mut TestAppContext) {
        cx.update(|cx| {
            super::register(cx);
            assert!(crate::window::has_controls(cx), "window controls");
            let slots = crate::window::slots(cx);
            assert!(!slots.foot.is_empty(), "window foot slots");
            assert!(!slots.overlays.is_empty(), "window overlays");
            assert_eq!(crate::dock::missing_hooks(cx), Vec::<&str>::new());
            assert!(
                crate::terminal::api::has_remote_host(cx),
                "terminal remote_host hook"
            );
        });
    }
}
