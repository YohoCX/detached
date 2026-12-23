#![deny(clippy::unwrap_used, clippy::expect_used)]

pub mod actions;
pub mod appearance;
pub mod chat;
pub mod council;
pub mod dock;
pub mod docs;
pub mod events;
pub mod files;
pub mod forge;
pub mod history;
pub mod jira;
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
mod sessions;
pub mod settings;
pub mod shell;
pub mod status_bar;
pub mod terminal;
pub mod today;
pub mod tour;
pub mod usage;
pub mod util;
mod waiting;
pub(crate) mod window;

use gpui_kit::{App, AsyncWindowContext, Context, Global, Task, WeakEntity, Window};

struct UiHost;

impl ui::Host for UiHost {
    fn say(&self, text: String, error: bool, cx: &mut App) {
        kernel::activity::say(text, error, cx);
    }

    fn set_notice_hint_mode(&self, on: bool, cx: &mut App) {
        kernel::activity::Activity::global(cx)
            .update(cx, |activity, cx| activity.set_notice_hint_mode(on, cx));
    }

    fn get_state(&self, key: &str, cx: &App) -> Option<serde_json::Value> {
        kernel::ui_state::value(key, cx).cloned()
    }

    fn set_state(&self, key: &str, value: serde_json::Value, cx: &mut App) {
        kernel::ui_state::set(key, value, cx);
    }

    fn reload_theme(&self, cx: &mut App) {
        appearance::reload(cx);
    }

    fn open_link(&self, url: &str, cx: &mut App) {
        util::open_link(url, cx);
    }
}

/// Registers what each feature adds to the window, before it opens. A zone lists its apps in
/// this order.
pub fn register(cx: &mut App) {
    ui::set_host(UiHost, cx);
    ui::set_key_tips(keymap::Tips, cx);
    window::register(cx);
    council::register(cx);
    let kept = [
        shell::register(cx),
        keymap::register(cx),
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
        events::register(cx),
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

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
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
