use gpui_kit::{AnyView, App, Entity, EntityId, Window};

use super::{DocTab, PanelId, PanelView};
use crate::actions::{self, Registration};
use crate::pages;
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::ui_state;
use kernel::workspace::Workspace;

pub(super) fn mine(tab: &DocTab, cx: &App) -> bool {
    let w = Workspace::get(cx);
    tab.machine == w.scope().id().machine
        && tab.workspace.as_deref() == w.id()
        && tab.session.as_deref() == Some(w.session_id())
}

/// Actions for navigating the tabs.
pub(super) fn register(cx: &mut App) -> Vec<Registration> {
    let reg = |cx: &mut App, id, f: fn(&mut Window, &mut App)| actions::register(cx, id, f);
    vec![
        reg(cx, "tabs.next", |w, cx| super::panes::step_tab(1, w, cx)),
        reg(cx, "tabs.prev", |w, cx| super::panes::step_tab(-1, w, cx)),
    ]
}

/// Workspace `id`'s open tabs.
pub fn tabs_of(id: &str, cx: &App) -> Vec<Entity<DocTab>> {
    tabs_in(&ScopeId::local(id.into()), cx)
}

pub(crate) fn tabs_in(id: &ScopeId, cx: &App) -> Vec<Entity<DocTab>> {
    let all = super::all_tabs(cx).into_iter();
    all.filter(|t| {
        let tab = t.read(cx);
        tab.machine == id.machine && tab.workspace.as_deref() == Some(id.workspace.as_str())
    })
    .collect()
}

/// The titles of open terminal tabs in workspace `id`, across all windows.
pub(crate) fn open_terminals(id: &ScopeId, cx: &App) -> Vec<String> {
    tabs_in(id, cx)
        .into_iter()
        .filter_map(|t| {
            let tab = t.read(cx);
            (!tab.archived() && matches!(tab.doc, Doc::Terminal { .. }))
                .then(|| tab.title(cx).to_string())
        })
        .collect()
}

/// Updates the document of the tab showing `view` and persists the layout.
pub(crate) fn set_view_doc(view: EntityId, doc: Doc, window: &mut Window, cx: &mut App) {
    let Some(kind) = super::doc_kind(doc.kind(), cx) else {
        return;
    };
    let tab = super::all_tabs(cx).into_iter().find(|t| {
        t.read(cx)
            .view
            .as_ref()
            .is_some_and(|v| v.entity_id() == view)
    });
    let Some(tab) = tab else {
        return;
    };
    tab.update(cx, |t, cx| t.set_doc(doc, kind, window, cx));
    if let Some(area) = super::current_area(cx) {
        super::panes::changed(&area, cx);
    }
    super::save_current(cx);
}

/// Drops the built views `stale` names; their tabs build them again when next shown.
pub(crate) fn unmount_where(stale: fn(&AnyView, &App) -> bool, cx: &mut App) {
    let tabs: Vec<_> = super::all_tabs(cx)
        .into_iter()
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
    let tab = super::all_tabs(cx).into_iter().find(|tab| {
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
    super::forgotten(&ScopeId::local(id.into()), cx);
    ui_state::forget_archived_tabs(id, cx);
}

/// The window at hand forgets `scope`, which another one opens; all it has without one.
pub(super) fn let_go(scope: Option<&ScopeId>, cx: &mut App) {
    let areas = super::owned::<super::Layouts>(cx)
        .into_iter()
        .flat_map(|l| &l.areas);
    let keys: Vec<_> = areas
        .filter(|(_, (of, _))| scope.is_none_or(|scope| of == scope))
        .map(|(key, _)| key.clone())
        .collect();
    let_go_keys(keys, cx);
}

fn let_go_keys(keys: Vec<String>, cx: &mut App) {
    if !keys.is_empty() {
        super::save_drafts(cx);
    }
    for key in keys {
        super::persist_key(&key, cx);
        super::terminals::let_go(&key, cx);
        let mounted: Vec<_> = super::owned::<super::Layouts>(cx)
            .and_then(|l| l.areas.get(&key))
            .map(|(_, area)| super::docs(area.read(cx)))
            .into_iter()
            .flatten()
            .filter_map(|(_, tab)| {
                let t = tab.read(cx);
                Some((t.kind(), t.view.clone()?))
            })
            .collect();
        for (kind, view) in mounted {
            kind.set_visible(&view, false, cx);
        }
        let l = super::own::<super::Layouts>(cx);
        l.areas.remove(&key);
        l.chats.remove(&key);
        l.files.remove(&key);
        l.places.remove(&key);
    }
}

/// Drops the mounted layout of an archived or deleted mission; its saved layout stays in `ui_state`.
pub(crate) fn forget_session(scope: &ScopeId, session: &str, cx: &mut App) {
    let key = scope.ui_key("session", &[session, "layout"]);
    super::each::<super::Layouts>(cx, |cx| {
        if super::owned::<super::Layouts>(cx).is_some_and(|l| {
            l.areas.contains_key(&key) || l.chats.contains_key(&key) || l.files.contains_key(&key)
        }) {
            let_go_keys(vec![key.clone()], cx);
        }
    });
}

pub(crate) fn archived_tabs(cx: &App) -> Vec<Doc> {
    let w = Workspace::get(cx);
    if !w.scope().id().is_local() {
        return vec![];
    }
    let workspace = w.id();
    ui_state::archived_tabs(cx)
        .into_iter()
        .filter(|tab| {
            tab.workspace.as_deref() == workspace && super::doc_kind(tab.doc.kind(), cx).is_some()
        })
        .map(|tab| tab.doc)
        .collect()
}

pub(crate) fn open_archived(doc: Doc, window: &mut Window, cx: &mut App) {
    if let Some(kind) = super::doc_kind(doc.kind(), cx) {
        super::hooks::enter_session(window, cx);
        super::place::uncover(window, cx);
        super::area(window, cx).update(cx, |area, cx| {
            super::panes::show_doc(
                area,
                doc,
                kind,
                super::panes::Open::Archived,
                None,
                window,
                cx,
            );
        });
    }
}

pub(crate) fn switchable_tabs(cx: &App) -> Vec<(PanelId, String)> {
    super::current_area(cx).map_or_else(Vec::new, |area| {
        let files = super::files(cx)
            .0
            .into_iter()
            .map(|tab| (tab.panel_id(cx), tab));
        let terms = super::terminals::tabs(cx)
            .0
            .into_iter()
            .map(|tab| (tab.panel_id(cx), tab));
        super::docs(area.read(cx))
            .into_iter()
            .chain(files)
            .chain(terms)
            .filter(|(_, tab)| {
                let tab = tab.read(cx);
                mine(tab, cx) && !matches!(tab.doc, Doc::Chat { .. }) && recent(tab).is_none()
            })
            .map(|(id, tab)| (id, tab.read(cx).title(cx).to_string()))
            .collect()
    })
}

#[derive(Clone)]
pub(crate) struct RecentTab {
    pub title: String,
    pub doc: Doc,
    pub session: String,
    pub panel: PanelId,
}

fn recent(tab: &DocTab) -> Option<u64> {
    (tab.visited > 0
        && !tab.archived()
        && matches!(tab.doc, Doc::Chat { .. } | Doc::Terminal { .. }))
    .then_some(tab.visited)
}

pub(crate) fn recent_tabs(cx: &App) -> Vec<RecentTab> {
    let w = Workspace::get(cx);
    let mut tabs: Vec<_> = super::all_tabs(cx)
        .into_iter()
        .filter_map(|tab| {
            let panel = tab.panel_id(cx);
            let tab = tab.read(cx);
            let session = tab.session.as_deref()?;
            if tab.machine != w.scope().id().machine
                || tab.workspace.as_deref() != w.id()
                || (session != detached_core::sessions::MAIN
                    && !w.sessions().iter().any(|s| s.id == session && s.visible()))
            {
                return None;
            }
            Some((
                recent(tab)?,
                RecentTab {
                    title: tab.title(cx).to_string(),
                    doc: tab.doc.clone(),
                    session: session.into(),
                    panel,
                },
            ))
        })
        .collect();
    tabs.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    tabs.into_iter().map(|(_, tab)| tab).collect()
}

/// The strip that the keys for the next tab go along, and which of its tabs is in sight.
pub(crate) fn tabs_at_hand(window: &mut Window, cx: &mut App) -> (Vec<(PanelId, String)>, usize) {
    let on_mission = pages::is_open(pages::MISSION, window, cx);
    if pages::is_floating(window, cx) {
        return Default::default();
    }
    let shells = (on_mission && super::terminals::focused(cx)).then(|| super::terminals::tabs(cx));
    let strip = shells
        .map(|(tabs, at, _)| (tabs, at))
        .filter(|s| s.0.len() > 1);
    let strip = strip.or_else(|| super::file_tabs::at_hand(window, cx).filter(|s| s.0.len() > 1));
    match strip {
        Some((tabs, at)) => {
            let named = |t: &Entity<DocTab>| (t.panel_id(cx), t.read(cx).title(cx).to_string());
            (tabs.iter().map(named).collect(), at)
        }
        None if on_mission => focused_tabs(cx),
        None => Default::default(),
    }
}

pub(crate) fn focused_tabs(cx: &App) -> (Vec<(PanelId, String)>, usize) {
    super::current_area(cx).map_or_else(Default::default, |area| {
        super::panes::focused_tabs(area.read(cx), cx)
    })
}
