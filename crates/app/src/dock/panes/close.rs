//! Closes tabs and halves, after asking about running work and unsaved files.

use gpui_kit::base::dock::{DockArea, DockPlacement, InsertTarget, NodeId, PanelId, PanelView};
use gpui_kit::{App, Window};
use kernel::doc::Doc;
use kernel::own::own;
use kernel::workspace::Workspace;

use super::{Asking, groups, other_half};
use crate::dock::{
    self, DocTab, chat,
    hooks::{Question, ask},
};
use crate::util::names_of;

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
    let busy: Vec<_> = tabs
        .iter()
        .filter_map(|t| t.read(cx).running_now(cx))
        .collect();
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
    let title = match pane {
        Some(_) => "Close this half and stop its work?",
        None => "Close this tab and stop its work?",
    };
    let stop = move |_, w: &mut Window, cx: &mut App| {
        confirm_live(busy, title, ("Close", None), |_, w, cx| close(w, cx), w, cx);
    };
    confirm_unsaved(changed, stop, w, cx);
}

/// Asks before `live` work stops, then runs `then`; the second of `acts` goes on without
/// stopping it, and `then` gets true.
pub(in crate::dock) fn confirm_live(
    live: Vec<String>,
    title: &'static str,
    acts: (&'static str, Option<&'static str>),
    then: impl FnOnce(bool, &mut Window, &mut App) + 'static,
    w: &mut Window,
    cx: &mut App,
) {
    if live.is_empty() {
        return then(false, w, cx);
    }
    if std::mem::replace(&mut own::<Asking>(cx).0, true) {
        return;
    }
    let question = Question {
        title,
        says: live.join("\n"),
        go: acts.0.into(),
        keep: acts.1,
    };
    let answer = ask(question, w, cx);
    crate::spawn_window(w, cx, async move |cx| {
        let answer = answer.await;
        let _ = cx.update(|w, cx| {
            own::<Asking>(cx).0 = false;
            if let Ok(kept) = answer {
                then(kept, w, cx);
            }
        });
    })
    .detach();
}

fn path_segments(p: &str) -> Vec<&str> {
    if detached_core::any_path::is_windows(p) {
        p.split(['/', '\\']).filter(|s| !s.is_empty()).collect()
    } else {
        p.split('/').filter(|s| !s.is_empty()).collect()
    }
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
    if std::mem::replace(&mut own::<Asking>(cx).0, true) {
        return;
    }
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
            (tab.scope(), tab.title(cx), path, repo)
        })
        .collect();
    let repos = names_of(
        destinations
            .iter()
            .filter(|(_, _, _, repo)| !repo.is_empty())
            .map(|(scope, _, _, repo)| (scope, *repo)),
        cx,
    );
    let names: Vec<_> = destinations
        .iter()
        .enumerate()
        .map(|(i, (scope, name, path, repo))| {
            let similar: Vec<_> = destinations
                .iter()
                .enumerate()
                .filter(|(j, (_, other, _, _))| *j != i && other == name)
                .map(|(_, (scope, _, path, repo))| (scope, *path, *repo))
                .collect();
            if similar.is_empty() || path.is_empty() {
                return name.to_string();
            }
            let parts = path_segments(path);
            let sep = if detached_core::any_path::is_windows(path) && path.contains('\\') {
                "\\"
            } else {
                "/"
            };
            let suffix = (0..parts.len())
                .rev()
                .find(|&i| {
                    let tail = &parts[i..];
                    similar.iter().all(|(other_scope, other, same_repo)| {
                        (scope, repo) != (*other_scope, same_repo)
                            || !path_segments(other).ends_with(tail)
                    })
                })
                .map(|i| parts[i..].join(sep))
                .unwrap_or_else(|| path.to_string());
            if repo.is_empty() {
                suffix
            } else {
                format!("{} · {suffix}", repos[&(scope.clone(), (*repo).into())])
            }
        })
        .collect();
    let discard = match tabs.len() {
        1 => "Discard".to_owned(),
        count => format!("Discard {count} files"),
    };
    let question = Question {
        title: "Save changes before closing?",
        says: names.join("\n"),
        go: discard.into(),
        keep: Some("Save"),
    };
    let answer = ask(question, w, cx);
    crate::spawn_window(w, cx, async move |cx| match answer.await {
        Ok(true) => {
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
                own::<Asking>(cx).0 = false;
                if ok {
                    then(false, w, cx);
                }
            });
        }
        Ok(false) => {
            let _ = cx.update(|w, cx| {
                own::<Asking>(cx).0 = false;
                for tab in tabs {
                    tab.update(cx, |tab, _| tab.kept = false);
                }
                then(true, w, cx);
            });
        }
        _ => {
            let _ = cx.update(|_, cx| own::<Asking>(cx).0 = false);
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
    let tab = if crate::pages::is_open(crate::pages::MISSION, w, cx) {
        dock::focused_tab(cx)
    } else if crate::actions::on_file_tabs(w, cx) {
        super::super::file_tabs::shown_in(w, cx)
    } else {
        None
    };
    if let Some(tab) = tab {
        dock::close_doc(tab, w, cx);
    }
}

/// Closes the half `node` of the panel, or the lower one; the panel itself when it has one.
pub(super) fn close_half(node: Option<NodeId>, w: &mut Window, cx: &mut App) {
    let Some(area) = dock::current_area(cx) else {
        return;
    };
    let halves = groups(area.read(cx));
    let half = match node {
        Some(node) => halves.iter().find(|half| half.0 == node),
        None => halves.get(1),
    };
    match half.filter(|_| halves.len() > 1) {
        Some((node, tabs, _)) => confirm_close(area, tabs.clone(), Some(*node), w, cx),
        None => dock::hide_panel(w, cx),
    }
}
