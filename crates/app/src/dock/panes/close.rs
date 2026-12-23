//! Closes tabs and halves, after asking about running work and unsaved files.

use gpui_kit::base::dock::{DockArea, DockPlacement, InsertTarget, NodeId, PanelId, PanelView};
use gpui_kit::{App, PromptLevel, Window};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::{Panes, groups, other_half};
use crate::dock::{self, DocTab, chat};

pub(in crate::dock) fn confirm_close(
    area: gpui_kit::Entity<DockArea>,
    ids: Vec<PanelId>,
    pane: Option<NodeId>,
    w: &mut Window,
    cx: &mut App,
) {
    let tabs: Vec<_> = dock::all_tabs(cx)
        .into_iter()
        .filter(|tab| ids.contains(&tab.panel_id(cx)))
        .collect();
    let held = tabs.clone();
    let busy: Vec<_> = tabs.iter().filter_map(|t| t.read(cx).running(cx)).collect();
    let changed: Vec<_> = tabs
        .into_iter()
        .filter(|t| t.read(cx).unsaved(cx))
        .collect();
    let close = move |w: &mut Window, cx: &mut App| {
        for tab in held {
            _ = dock::chats::remove(&tab, w, cx)
                || dock::file_tabs::remove(&tab, w, cx)
                || super::super::terminals::remove(&tab, w, cx);
        }
        area.update(cx, |a, cx| {
            if let Some(pane) = pane {
                let all = groups(a);
                let Some((other, ..)) = other_half(a, pane) else {
                    return;
                };
                let tabs = all.into_iter().filter(|g| g.0 == pane).flat_map(|g| g.1);
                let pinned: Vec<_> = tabs
                    .filter(|id| a.panel(*id).is_some_and(|p| !p.closable(cx)))
                    .collect();
                for id in pinned {
                    let target = InsertTarget::Tabs {
                        node: other,
                        ix: None,
                        activate: false,
                    };
                    a.move_panel(id, target, w, cx);
                }
            }
            for id in ids {
                if let Some(panel) = a.panel(id).filter(|p| p.closable(cx)) {
                    let view = panel.view();
                    match view.downcast::<DocTab>() {
                        Ok(tab) => a.remove_panel(tab, w, cx),
                        Err(view) => {
                            if let Ok(missing) = view.downcast::<dock::Missing>() {
                                a.remove_panel(missing, w, cx);
                            }
                        }
                    }
                }
            }
        });
        let area_ref = area.read(cx);
        let no_closable = area_ref.layout(DockPlacement::Center).is_none_or(|tree| {
            tree.panels()
                .all(|id| area_ref.panel(id).is_some_and(|p| !p.closable(cx)))
        });
        if dock::current_area(cx).as_ref() == Some(&area)
            && Workspace::get(cx).session_tab_only()
            && chat(cx).is_none()
            && no_closable
        {
            Workspace::global(cx).update(cx, |w, cx| {
                w.switch_session(detached_core::sessions::MAIN, cx);
            });
        }
    };
    let stop = move |w: &mut Window, cx: &mut App| {
        if busy.is_empty() {
            return close(w, cx);
        }
        let title = if pane.is_some() {
            "Close pane and stop its running work?"
        } else {
            "Close tab and stop its running work?"
        };
        let prompt = w.prompt(
            PromptLevel::Warning,
            title,
            Some(&busy.join("\n")),
            &["Close", "Cancel"],
            cx,
        );
        crate::spawn_window(w, cx, async move |cx| {
            if matches!(prompt.await, Ok(0)) {
                let _ = cx.update(close);
            }
        })
        .detach();
    };
    confirm_unsaved(changed, |_, w, cx| stop(w, cx), w, cx);
}

pub(in crate::dock) fn confirm_live(
    live: Vec<String>,
    title: &str,
    buttons: &[&str],
    then: impl FnOnce(usize, &mut Window, &mut App) + 'static,
    w: &mut Window,
    cx: &mut App,
) {
    if live.is_empty() {
        return then(0, w, cx);
    }
    if cx.default_global::<Panes>().asking {
        return;
    }
    cx.default_global::<Panes>().asking = true;
    let cancel = buttons.len() - 1;
    let prompt = w.prompt(
        PromptLevel::Warning,
        title,
        Some(&live.join("\n")),
        buttons,
        cx,
    );
    crate::spawn_window(w, cx, async move |cx| {
        let choice = prompt.await;
        let _ = cx.update(|w, cx| {
            cx.default_global::<Panes>().asking = false;
            if let Ok(i) = choice
                && i < cancel
            {
                then(i, w, cx);
            }
        });
    })
    .detach();
}

/// Asks to save or discard the changes of `tabs`, then runs `then(discarded)`;
/// Cancel or a failed save stops.
pub(in crate::dock) fn confirm_unsaved(
    tabs: Vec<gpui_kit::Entity<DocTab>>,
    then: impl FnOnce(bool, &mut Window, &mut App) + 'static,
    w: &mut Window,
    cx: &mut App,
) {
    if tabs.is_empty() {
        return then(false, w, cx);
    }
    if cx.default_global::<Panes>().asking {
        return;
    }
    cx.default_global::<Panes>().asking = true;
    let destinations: Vec<_> = tabs
        .iter()
        .map(|tab| {
            let tab = tab.read(cx);
            let path = match &tab.doc {
                Doc::File(loc) => loc.path.as_str(),
                Doc::Loose(path) => path.as_str(),
                _ => "",
            };
            let repo = tab.doc.repo().unwrap_or_default();
            (tab.title(cx), path, repo)
        })
        .collect();
    let names: Vec<_> = destinations
        .iter()
        .enumerate()
        .map(|(i, (name, path, repo))| {
            let similar: Vec<_> = destinations
                .iter()
                .enumerate()
                .filter(|(j, (other, _, _))| *j != i && other == name)
                .map(|(_, (_, path, repo))| (*path, *repo))
                .collect();
            if similar.is_empty() || path.is_empty() {
                return name.to_string();
            }
            let parts: Vec<_> = path.split('/').collect();
            let suffix = (0..parts.len())
                .rev()
                .map(|i| parts[i..].join("/"))
                .find(|suffix| {
                    similar.iter().all(|(other, same_repo)| {
                        repo != same_repo || !std::path::Path::new(other).ends_with(suffix)
                    })
                })
                .unwrap_or_else(|| path.to_string());
            if repo.is_empty() {
                suffix
            } else {
                let basename = crate::util::folder_name(repo);
                let label = if similar
                    .iter()
                    .any(|(_, other)| other != repo && crate::util::folder_name(other) == basename)
                {
                    *repo
                } else {
                    basename
                };
                format!("{label} · {suffix}")
            }
        })
        .collect();
    let discard = match tabs.len() {
        1 => "Discard".into(),
        count => format!("Discard {count} files"),
    };
    let prompt = w.prompt(
        PromptLevel::Warning,
        "Save changes before closing?",
        Some(&names.join(
            "
",
        )),
        &["Save", &discard, "Cancel"],
        cx,
    );
    crate::spawn_window(w, cx, async move |cx| match prompt.await {
        Ok(0) => {
            let save = |w: &mut Window, cx: &mut App| {
                let saves = tabs.iter().map(|t| t.update(cx, |t, cx| t.save(w, cx)));
                saves.collect::<Vec<_>>()
            };
            let saves = cx.update(save).unwrap_or_default();
            let ok = futures::future::join_all(saves)
                .await
                .into_iter()
                .all(|ok| ok);
            let _ = cx.update(|w, cx| {
                cx.default_global::<Panes>().asking = false;
                if ok {
                    then(false, w, cx);
                }
            });
        }
        Ok(1) => {
            let _ = cx.update(|w, cx| {
                cx.default_global::<Panes>().asking = false;
                then(true, w, cx);
            });
        }
        _ => {
            let _ = cx.update(|_, cx| cx.default_global::<Panes>().asking = false);
        }
    })
    .detach();
}

pub(in crate::dock) fn close_panels(ids: Vec<PanelId>, w: &mut Window, cx: &mut App) {
    if !ids.is_empty()
        && let Some(area) = dock::current_area(cx)
    {
        confirm_close(area, ids, None, w, cx);
    }
}

pub(super) fn close(w: &mut Window, cx: &mut App) {
    if let Some(tab) = dock::focused_tab(cx) {
        dock::close_doc(tab, w, cx);
    }
}

/// Closes the panel's lower half; the panel itself when it has one.
pub(super) fn close_half(w: &mut Window, cx: &mut App) {
    let Some(area) = dock::current_area(cx) else {
        return;
    };
    match groups(area.read(cx)).as_slice() {
        [_, (node, tabs, _)] => confirm_close(area, tabs.clone(), Some(*node), w, cx),
        _ => dock::hide_panel(w, cx),
    }
}
