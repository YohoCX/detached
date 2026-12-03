use gpui_kit::{AnyView, App, Entity, Window};

use super::DocTab;
use crate::actions::{self, Group, Registration};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::workspace::Workspace;

pub(crate) const CATEGORIES: [(&str, &str); 3] =
    [("docs", "Docs"), ("chats", "Chats"), ("code", "Code")];

pub(super) fn mine(tab: &DocTab, cx: &App) -> bool {
    let w = Workspace::get(cx);
    tab.machine == w.scope().id().machine
        && tab.workspace.as_deref() == w.id()
        && tab.session.as_deref() == Some(w.session_id())
}

/// Actions for navigating the tabs.
pub(super) fn register(cx: &mut App) -> Vec<Registration> {
    let reg = |cx: &mut App, id, title, f: fn(&mut Window, &mut App)| {
        actions::register(cx, id, title, Group::View, f)
    };
    vec![
        reg(cx, "tabs.next", "Next Tab", |w, cx| {
            super::panes::step_tab(1, w, cx)
        }),
        reg(cx, "tabs.prev", "Previous Tab", |w, cx| {
            super::panes::step_tab(-1, w, cx)
        }),
    ]
}

/// Workspace `id`'s open tabs.
pub fn tabs_of(id: &str, cx: &App) -> Vec<Entity<DocTab>> {
    tabs_in(&ScopeId::local(id.into()), cx)
}

pub(crate) fn tabs_in(id: &ScopeId, cx: &App) -> Vec<Entity<DocTab>> {
    let all = super::areas(cx)
        .into_iter()
        .flat_map(|area| super::docs(area.read(cx)))
        .map(|(_, t)| t);
    all.filter(|t| {
        let tab = t.read(cx);
        tab.machine == id.machine && tab.workspace.as_deref() == Some(id.workspace.as_str())
    })
    .collect()
}

/// Drops the built views `stale` names; their tabs build them again when next shown.
pub(crate) fn unmount_where(stale: fn(&AnyView, &App) -> bool, cx: &mut App) {
    let tabs: Vec<_> = (super::areas(cx)
        .iter()
        .flat_map(|a| super::docs(a.read(cx))))
    .map(|(_, t)| t)
    .filter(|t| t.read(cx).view.as_ref().is_some_and(|v| stale(v, cx)))
    .collect();
    for tab in tabs {
        tab.update(cx, |t, cx| {
            t.view = None;
            cx.notify();
        });
    }
}

pub(crate) fn close_terminal(id: u64, window: &mut Window, cx: &mut App) {
    let tab = super::areas(cx)
        .into_iter()
        .flat_map(|area| super::docs(area.read(cx)))
        .map(|(_, tab)| tab)
        .find(|tab| {
            let tab = tab.read(cx);
            !tab.archived() && matches!(tab.doc, Doc::Terminal { id: open, .. } if open == id)
        });
    if let Some(tab) = tab {
        super::remove_doc(tab, window, cx);
    }
}

/// Closes workspace `id`'s tabs.
pub fn forget(id: &str, window: &mut Window, cx: &mut App) {
    let tabs = tabs_of(id, cx);
    for tab in tabs {
        super::remove_doc(tab, window, cx);
    }
    kernel::ui_state::forget_archived_tabs(id, cx);
}
