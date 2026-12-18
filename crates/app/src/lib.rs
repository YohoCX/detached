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
pub mod tour;
pub mod usage;
pub mod util;
mod waiting;

use futures::future::select;
use gpui_kit::{App, AsyncWindowContext, Context, Global, Task, WeakEntity, Window};

/// Registers what each feature adds to the window, before it opens. A zone lists its apps in
/// this order.
pub fn register(cx: &mut App) {
    ui::set_key_tips(keymap::Tips, cx);
    let kept = [
        shell::register(cx),
        keymap::register(cx),
        dock::register(cx),
        nav::register(cx),
        repos::register(cx),
        remote::register(cx),
        settings::register(cx),
        chat::register(cx),
        files::register(cx),
        history::register(cx),
        forge::register(cx),
        jira::register(cx),
        search::register(cx),
        terminal::register(cx),
        events::register(cx),
        council::register(cx),
        docs::register(cx),
        processes::register(cx),
        plugins::register(cx),
        sessions::register(cx),
        tour::register(cx),
        usage::register(cx),
    ];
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
    let closed = kernel::app_closed(cx);
    window.spawn(cx, async move |cx| match closed {
        Some(closed) => _ = select(closed, Box::pin(f(cx))).await,
        None => f(cx).await,
    })
}

/// Like `spawn_window`, for an entity `Context<T>`.
pub(crate) fn spawn_entity_in<T: 'static>(
    window: &Window,
    cx: &Context<T>,
    f: impl AsyncFnOnce(WeakEntity<T>, &mut AsyncWindowContext) + 'static,
) -> Task<()> {
    let closed = kernel::app_closed(cx);
    cx.spawn_in(window, async move |this, cx| match closed {
        Some(closed) => _ = select(closed, Box::pin(f(this, cx))).await,
        None => f(this, cx).await,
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
}
