//! Closing tabs, windows and the app, with what is asked before.

use detached_core::drafts::Draft;
use detached_core::logger;
use gpui_kit::base::dock::{Panel, PanelState, PanelView};
use gpui_kit::{AnyView, AnyWindowHandle, App, Entity, Task, Window};
use kernel::activity::{Activity, Op};
use kernel::calls::{Machine, ScopeId};
use kernel::doc::Doc;
use kernel::own::{every, owned};
use kernel::pty::Ptys;
use kernel::ui_state;
use kernel::update::Update;

use super::chats::{self, all_tabs};
use super::drafts::{confirm_and_discard, discard_tabs, save_drafts, unsaved, unsaved_tabs};
use super::saved::{saved_doc, session_layout};
use super::tabs::tabs_in;
use super::{
    DocTab, Layouts, SavedChats, areas, current_area, docs, file_tabs, hooks, panes, session_key,
};

pub fn close_doc(tab: Entity<DocTab>, window: &mut Window, cx: &mut App) {
    if let Some(why) = tab.read(cx).close_blocked(cx) {
        return kernel::activity::say(format!("Cannot close tab: {why}"), true, cx);
    }
    if tab.read(cx).closable(cx)
        && let Some(area) = current_area(cx)
    {
        panes::confirm_close(area, vec![tab.panel_id(cx)], None, window, cx);
    }
}

pub(crate) fn running(cx: &App) -> Vec<String> {
    running_where(None, cx)
}

fn running_where(scope: Option<&ScopeId>, cx: &App) -> Vec<String> {
    let mut live = hooks::live_work(scope, cx);
    live.extend(kernel::workset::running_work_in(scope, cx));
    let local = ScopeId::local(String::new());
    let proc_scope = scope.unwrap_or(&local);
    live.extend(
        kernel::proc::all_in(cx, proc_scope)
            .iter()
            .map(|process| process.read(cx))
            .filter(|process| {
                process.running()
                    && scope.is_none_or(|s| !s.is_local() || process.workspace == s.workspace)
            })
            .map(|process| format!("Process: {} · {}", process.name, process.repo)),
    );
    let activity = Activity::global(cx).read(cx);
    let op_line = |op: &Op| match op.repo.is_empty() {
        true => op.label.clone(),
        false => format!("{} · {}", op.label, crate::util::folder_name(&op.repo)),
    };
    match scope {
        None => live.extend(activity.ops.iter().map(op_line)),
        Some(scope) => live.extend(activity.ops_in(scope).map(op_line)),
    }
    match scope {
        None => live.extend(Ptys::get(cx).ends_with_app()),
        Some(scope) => {
            let tab_runs: Vec<_> = tabs_in(scope, cx)
                .into_iter()
                .filter_map(|t| t.read(cx).running_now(cx))
                .collect();
            if tab_runs.is_empty() && scope.is_local() {
                live.extend(Ptys::get(cx).ends_with_app_in(&scope.workspace));
            } else {
                live.extend(tab_runs);
            }
        }
    }
    if scope.is_none() {
        let update = Update::global(cx).read(cx);
        if update.installing() {
            let line = match &update.release {
                Some(r) => format!("the update to {}, being installed", r.version),
                None => "the update, being installed".into(),
            };
            live.push(line);
        }
    }
    live
}

pub fn confirm_window_close(window: &mut Window, cx: &mut App) -> bool {
    let tabs = owned::<Layouts>(cx).map_or(vec![], |layouts| layouts.tabs(cx));
    let tabs = unsaved(tabs, cx);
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

/// Closes the window as the button of the system does.
pub(crate) fn close_window(window: &mut Window, cx: &mut App) {
    if confirm_window_close(window, cx) {
        window.remove_window();
    }
}

pub fn quit(cx: &mut App) {
    if unsaved_tabs(cx).is_empty() && running(cx).is_empty() {
        return cx.quit();
    }
    match hooks::main_window(cx) {
        Some(window) => cx.defer(move |cx| ask_quit(window, cx)),
        None => {
            let shown = hooks::show_window(cx);
            kernel::spawn(cx, async move |cx| {
                shown.await;
                cx.update(|cx| {
                    if let Some(window) = hooks::main_window(cx) {
                        ask_quit(window, cx);
                    }
                });
            })
            .detach();
        }
    }
}

fn ask_quit(window: AnyWindowHandle, cx: &mut App) {
    let tabs = unsaved_tabs(cx);
    let live = running(cx);
    if tabs.is_empty() && live.is_empty() {
        return cx.quit();
    }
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
}

/// Confirms unsaved files and optionally live work across all windows for `scopes` before `then`.
pub(crate) fn confirm_leave(
    scopes: Vec<ScopeId>,
    ask_live: Option<(&'static str, &'static str)>,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let tabs = unsaved(scopes.iter().flat_map(|s| tabs_in(s, cx)).collect(), cx);
    let live: Vec<_> = match ask_live {
        Some(_) => scopes
            .iter()
            .flat_map(|s| running_where(Some(s), cx))
            .collect(),
        None => vec![],
    };
    let discard = tabs.clone();
    panes::confirm_unsaved(
        tabs,
        move |discarded, w, cx| {
            let finish = move |w: &mut Window, cx: &mut App| {
                if !discarded {
                    return then(w, cx);
                }
                let tasks = discard_tabs(&discard, cx);
                crate::spawn_window(w, cx, async move |cx| {
                    futures::future::join_all(tasks).await;
                    let _ = cx.update(then);
                })
                .detach();
            };
            match ask_live {
                Some((title, go)) if !live.is_empty() => panes::confirm_live(
                    live,
                    title,
                    (go, None),
                    move |_, w, cx| finish(w, cx),
                    w,
                    cx,
                ),
                _ => finish(w, cx),
            }
        },
        window,
        cx,
    );
}

fn draft_of(tab: &Entity<DocTab>, cx: &App) -> Option<Draft> {
    tab.read(cx).draft(cx).map(|(_, draft)| draft)
}

fn added_live(mut before: Vec<String>, after: Vec<String>) -> Vec<String> {
    let mut added = vec![];
    for item in after {
        match before.iter().position(|old| old == &item) {
            Some(i) => {
                before.swap_remove(i);
            }
            None => added.push(item),
        }
    }
    added
}

fn finish_restart(discard: Vec<Entity<DocTab>>, cx: &mut App) {
    let tasks = discard_tabs(&discard, cx);
    kernel::spawn(cx, async move |cx| {
        futures::future::join_all(tasks).await;
        // Flush drafts before relaunching; the Windows installer ends this process itself.
        let flushed = cx.update(|cx| {
            save_drafts(cx);
            kernel::blocking::save(cx, || ())
        });
        flushed.await;
        let started = cx.update(|cx| Update::global(cx).update(cx, Update::start_again));
        if let Err(e) = started.await {
            logger::again("update", format!("Restart failed: {e}"));
            return;
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

pub fn confirm_restart(
    run: impl FnOnce(&mut Window, &mut App) -> Task<bool> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let before_live = running(cx);
    let tabs = unsaved_tabs(cx);
    let discard = tabs.clone();
    let handle = window.window_handle();
    panes::confirm_unsaved(
        tabs,
        move |discarded, w, cx| {
            let approved: Vec<(Entity<DocTab>, Option<Draft>)> = if discarded {
                discard
                    .iter()
                    .map(|t| (t.clone(), draft_of(t, cx)))
                    .collect()
            } else {
                vec![]
            };
            let done = run(w, cx);
            kernel::spawn(cx, async move |cx| {
                if !done.await {
                    return;
                }
                let pending = cx.update(|cx| {
                    let new_live = added_live(before_live, running(cx));
                    let (mut unchanged, mut new_tabs) = (vec![], vec![]);
                    for tab in unsaved_tabs(cx) {
                        let kept_old = approved.iter().any(|(old, draft)| {
                            *old == tab && draft.is_some() && *draft == draft_of(&tab, cx)
                        });
                        if kept_old {
                            unchanged.push(tab);
                        } else {
                            new_tabs.push(tab);
                        }
                    }
                    if new_live.is_empty() && new_tabs.is_empty() {
                        finish_restart(unchanged, cx);
                        return None;
                    }
                    Some((new_live, unchanged, new_tabs))
                });
                let Some((new_live, unchanged, new_tabs)) = pending else {
                    return;
                };
                let target = cx.update(|cx| {
                    cx.windows()
                        .into_iter()
                        .find(|w| *w == handle)
                        .or_else(|| hooks::main_window(cx))
                });
                let target = match target {
                    Some(window) => Some(window),
                    None => {
                        let shown = cx.update(hooks::show_window);
                        shown.await;
                        cx.update(|cx| hooks::main_window(cx))
                    }
                };
                if let Some(window) = target {
                    cx.update(|cx| {
                        let new_discard = new_tabs.clone();
                        window
                            .update(cx, |_, w, cx| {
                                w.activate_window();
                                panes::confirm_live(
                                    new_live,
                                    "Restart Detached and stop live work?",
                                    ("Restart", None),
                                    move |_, w, cx| {
                                        panes::confirm_unsaved(
                                            new_tabs,
                                            move |discarded_new, _, cx| {
                                                let mut all = unchanged;
                                                if discarded_new {
                                                    all.extend(new_discard);
                                                }
                                                finish_restart(all, cx);
                                            },
                                            w,
                                            cx,
                                        );
                                    },
                                    w,
                                    cx,
                                );
                            })
                            .ok();
                    });
                }
            })
            .detach();
        },
        window,
        cx,
    );
}

/// Like `confirm_restart`, when a service manager stops the app itself.
pub(crate) fn confirm_host_restart(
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
                if done.await && discarded {
                    let tasks = cx.update(|cx| discard_tabs(&discard, cx));
                    futures::future::join_all(tasks).await;
                }
            })
            .detach();
        },
        window,
        cx,
    );
}

/// The other window that has the tab.
fn elsewhere(tab: &Entity<DocTab>, window: &Window, cx: &App) -> Option<AnyWindowHandle> {
    let mut all = every::<Layouts>(cx);
    let id = all.find(|(_, layouts)| layouts.tabs(cx).contains(tab))?.0?;
    let mut others = cx
        .windows()
        .into_iter()
        .filter(|w| *w != window.window_handle());
    others.find(|w| w.window_id() == id)
}

pub(crate) fn remove_doc(tab: Entity<DocTab>, window: &mut Window, cx: &mut App) {
    if let Some(other) = elsewhere(&tab, window, cx) {
        return cx.defer(move |cx| {
            _ = other.update(cx, |_, window, cx| remove_doc(tab, window, cx));
        });
    }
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

pub fn close_docs(
    machine: &Machine,
    gone: impl Fn(&Doc) -> bool,
    window: &mut Window,
    cx: &mut App,
) {
    let tabs: Vec<_> = all_tabs(cx)
        .into_iter()
        .filter(|t| {
            let tab = t.read(cx);
            tab.machine == *machine && !tab.archived() && gone(&tab.doc)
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
    if let Some(window) = hooks::main_window(cx)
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
        return close_docs(&Machine::Local, |d| d == doc, window, cx);
    };
    let key = session_key(workspace, session);
    let open = every::<Layouts>(cx).find_map(|(_, l)| l.chats.get(&key));
    if let Some(chats) = open {
        let mut tabs = chats.tabs.iter();
        if let Some(tab) = tabs.find(|t| t.read(cx).doc == *doc).cloned() {
            remove_doc(tab, window, cx);
        }
        return;
    }
    if let Some(mut layout) = session_layout(&key, cx) {
        layout.gather(workspace, session);
        let keep = |p: &PanelState| saved_doc(p, workspace, session).as_ref() != Some(doc);
        layout.chats.tabs.retain(keep);
        cx.default_global::<SavedChats>().0.get_mut().remove(&key);
        ui_state::set(&key, layout, cx);
        cx.refresh_windows();
    }
}

/// Closes the tab of a chat of another machine.
pub(crate) fn close_chat_there(
    scope: &ScopeId,
    session: &str,
    doc: &Doc,
    window: &mut Window,
    cx: &mut App,
) {
    let of = |tab: &DocTab| tab.doc == *doc && tab.session.as_deref() == Some(session);
    for tab in tabs_in(scope, cx) {
        if of(tab.read(cx)) {
            remove_doc(tab, window, cx);
        }
    }
}

pub(crate) fn close_chat_later(workspace: String, session: String, doc: Doc, cx: &mut App) {
    cx.defer(move |cx| {
        if let Some(window) = hooks::main_window(cx) {
            _ = window.update(cx, |_, window, cx| {
                close_chat(Some(&(workspace, session)), &doc, window, cx);
            });
        }
    });
}
