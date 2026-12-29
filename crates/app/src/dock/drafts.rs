//! Unsaved-tab draft persistence and discard confirmation for dock tabs.

use detached_core::logger;
use gpui_kit::{App, Entity, Task, Window};

use super::{DocTab, all_tabs, panes};

pub(super) fn unsaved_tabs(cx: &App) -> Vec<Entity<DocTab>> {
    unsaved(all_tabs(cx), cx)
}

pub(super) fn unsaved(mut tabs: Vec<Entity<DocTab>>, cx: &App) -> Vec<Entity<DocTab>> {
    tabs.retain(|t| t.read(cx).unsaved(cx));
    tabs
}

pub(super) fn save_drafts(cx: &mut App) {
    let tabs = unsaved_tabs(cx).into_iter();
    let drafts: Vec<_> = tabs.filter_map(|tab| tab.read(cx).draft(cx)).collect();
    let data = kernel::core(cx).data_dir.clone();
    let save = move || {
        for (key, draft) in drafts {
            if let Err(e) = key.save(&data, &draft) {
                let file = key.file();
                logger::warn("drafts", format!("{} is not kept: {e}", file.display()));
            }
        }
    };
    kernel::blocking::save(cx, save).detach();
}

pub(super) fn discard_tabs(tabs: &[Entity<DocTab>], cx: &mut App) -> Vec<Task<()>> {
    tabs.iter()
        .map(|t| t.update(cx, |t, cx| t.discard(cx)))
        .collect()
}

pub(super) fn confirm_and_discard(
    tabs: Vec<Entity<DocTab>>,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let discard = tabs.clone();
    panes::confirm_unsaved(
        tabs,
        move |discarded, w, cx| {
            if !discarded {
                return then(w, cx);
            }
            let tasks = discard_tabs(&discard, cx);
            crate::spawn_window(w, cx, async move |cx| {
                futures::future::join_all(tasks).await;
                let _ = cx.update(then);
            })
            .detach();
        },
        window,
        cx,
    );
}
