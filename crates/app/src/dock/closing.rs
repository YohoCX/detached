//! Closing tabs, windows and the app, with what is asked before.

use gpui_kit::base::dock::{Panel, PanelState, PanelView};
use gpui_kit::{AnyView, App, Entity, Task, Window};
use kernel::doc::Doc;
use kernel::ui_state;
use kernel::workspace::Workspace;

use super::chats::{self, all_tabs};
use super::drafts::{confirm_and_discard, discard_tabs, unsaved_tabs};
use super::saved::{saved_doc, session_layout};
use super::{DocTab, Layouts, areas, current_area, docs, file_tabs, hooks, panes, session_key};

pub fn close_doc(tab: Entity<DocTab>, window: &mut Window, cx: &mut App) {
    if tab.read(cx).closable(cx)
        && let Some(area) = current_area(cx)
    {
        panes::confirm_close(area, vec![tab.panel_id(cx)], None, window, cx);
    }
}

pub(crate) fn running(cx: &App) -> Vec<String> {
    let mut live = hooks::live_work(cx);
    live.extend(kernel::workset::running_work(cx));
    let local = Workspace::get(cx).local_id();
    live.extend(
        kernel::proc::all_in(cx, local)
            .iter()
            .map(|process| process.read(cx))
            .filter(|process| process.running())
            .map(|process| format!("Process: {} · {}", process.name, process.repo)),
    );
    live
}

pub fn confirm_window_close(window: &mut Window, cx: &mut App) -> bool {
    let tabs = unsaved_tabs(cx);
    let other_shell = cx
        .windows()
        .into_iter()
        .any(|w| w != window.window_handle() && w.downcast::<gpui_kit::base::Root>().is_some());
    if !other_shell && hooks::quits_on_close(cx) {
        let work = running(cx);
        if !work.is_empty() {
            panes::confirm_live(
                work,
                "Close the last window with work in progress?",
                ("Stop and quit", Some("Keep running in the background")),
                move |kept, w, cx| {
                    confirm_and_discard(
                        tabs,
                        move |w, cx| {
                            if kept {
                                hooks::stay_on_close(cx);
                            }
                            w.remove_window();
                        },
                        w,
                        cx,
                    )
                },
                window,
                cx,
            );
            return false;
        }
    }
    if tabs.is_empty() {
        return true;
    }
    confirm_and_discard(tabs, |w, _| w.remove_window(), window, cx);
    false
}

pub fn quit(cx: &mut App) {
    let tabs = unsaved_tabs(cx);
    let live = running(cx);
    let window = hooks::main_window(cx);
    match window.filter(|_| !tabs.is_empty() || !live.is_empty()) {
        Some(window) => cx.defer(move |cx| {
            cx.activate(true);
            window
                .update(cx, |_, w, cx| {
                    w.activate_window();
                    panes::confirm_live(
                        live,
                        "Quit Detached and stop live work?",
                        ("Quit", None),
                        move |_, w, cx| confirm_and_discard(tabs, |_, cx| cx.quit(), w, cx),
                        w,
                        cx,
                    )
                })
                .ok();
        }),
        None => cx.quit(),
    }
}

pub fn confirm_restart(
    run: impl FnOnce(&mut Window, &mut App) -> Task<bool> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let tabs = unsaved_tabs(cx);
    let discard = tabs.clone();
    panes::confirm_unsaved(
        tabs,
        move |discarded, w, cx| {
            let done = run(w, cx);
            kernel::spawn(cx, async move |cx| {
                if done.await {
                    let tasks = if discarded {
                        cx.update(|cx| discard_tabs(&discard, cx))
                    } else {
                        vec![]
                    };
                    futures::future::join_all(tasks).await;
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        },
        window,
        cx,
    );
}

pub(crate) fn remove_doc(tab: Entity<DocTab>, window: &mut Window, cx: &mut App) {
    if chats::remove(&tab, window, cx)
        || file_tabs::remove(&tab, window, cx)
        || super::terminals::remove(&tab, window, cx)
    {
        return;
    }
    for area in areas(cx) {
        if docs(area.read(cx)).iter().any(|(_, t)| *t == tab) {
            area.update(cx, |a, cx| a.remove_panel(tab.clone(), window, cx));
            break;
        }
    }
}

pub fn close_docs(gone: impl Fn(&Doc) -> bool, window: &mut Window, cx: &mut App) {
    let tabs: Vec<_> = all_tabs(cx)
        .into_iter()
        .filter(|t| {
            let tab = t.read(cx);
            tab.machine.is_local() && !tab.archived() && gone(&tab.doc)
        })
        .collect();
    for tab in tabs {
        remove_doc(tab, window, cx);
    }
}

/// Closes the tabs, in any session, whose built view is `gone`.
pub(crate) fn close_docs_where(gone: fn(&AnyView, &App) -> bool, cx: &mut App) {
    let tabs: Vec<_> = all_tabs(cx)
        .into_iter()
        .filter(|t| t.read(cx).view.as_ref().is_some_and(|v| gone(v, cx)))
        .collect();
    let id = cx.try_global::<Layouts>().and_then(|l| l.window);
    if let Some(window) = cx.windows().into_iter().find(|w| Some(w.window_id()) == id)
        && !tabs.is_empty()
    {
        _ = window.update(cx, |_, window, cx| {
            for tab in tabs {
                remove_doc(tab, window, cx);
            }
        });
    }
}

/// Closes the tab of the chat `doc` in the mission that owns it, or wherever it stands without one.
pub(crate) fn close_chat(
    owner: Option<&(String, String)>,
    doc: &Doc,
    window: &mut Window,
    cx: &mut App,
) {
    let Some((workspace, session)) = owner else {
        return close_docs(|d| d == doc, window, cx);
    };
    let key = session_key(workspace, session);
    let Some(layouts) = cx.try_global::<Layouts>() else {
        return;
    };
    if let Some(chats) = layouts.chats.get(&key) {
        let tab = chats.tabs.iter().find(|t| t.read(cx).doc == *doc).cloned();
        if let Some(tab) = tab {
            chats::remove(&tab, window, cx);
        }
        return;
    }
    if let Some(mut layout) = session_layout(workspace, session, cx) {
        layout.gather(workspace, session);
        let keep = |p: &PanelState| saved_doc(p, workspace, session).as_ref() != Some(doc);
        layout.chats.tabs.retain(keep);
        layouts.saved_chats.borrow_mut().remove(&key);
        ui_state::set(&key, layout, cx);
        cx.refresh_windows();
    }
}

pub(crate) fn close_chat_later(workspace: String, session: String, doc: Doc, cx: &mut App) {
    cx.defer(move |cx| {
        let id = cx.try_global::<Layouts>().and_then(|l| l.window);
        if let Some(window) = cx.windows().into_iter().find(|w| Some(w.window_id()) == id) {
            _ = window.update(cx, |_, window, cx| {
                close_chat(Some(&(workspace, session)), &doc, window, cx);
            });
        }
    });
}
