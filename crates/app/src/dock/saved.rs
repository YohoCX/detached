//! What is kept of a session's panel, chats and files while they are not open.

use gpui_kit::base::dock::{DockArea, DockAreaState, PanelInfo, PanelState};
use gpui_kit::{App, Entity};
use kernel::doc::Doc;
use kernel::ui_state;
use kernel::workspace::Workspace;
use serde::{Deserialize, Serialize};

use super::held::{self, Held, Saved as SavedHeld};
use super::place::Place;
use super::terminals::{SavedStrip, Strip};
use super::{Layouts, VERSION, current_area, doc, file_tabs, layout_key, panes, session_key};

#[derive(Deserialize, Serialize)]
pub(super) struct SavedLayout {
    pub(super) dock: DockAreaState,
    pub(super) focus: usize,
    #[serde(default)]
    pub(super) chats: SavedHeld,
    #[serde(default)]
    pub(super) files: SavedHeld,
    #[serde(default)]
    pub(super) terminals: SavedStrip,
    #[serde(default)]
    pub(super) place: Place,
}

impl SavedLayout {
    /// Migrates tabs that moved out of the panel's strip: chats, files, archive and terminals.
    pub(super) fn gather(&mut self, workspace: &str, session: &str) {
        let center = &mut self.dock.center;
        held::take(center, &|p| {
            matches!(&p.info, PanelInfo::Panel(tab) if tab["doc"] == "SessionArchive")
                || matches!(saved_doc(p, workspace, session), Some(Doc::Tool { name, .. }) if name == "chats")
        });
        let chat = |doc: &Doc| matches!(doc, Doc::Chat { .. });
        for (held, wanted) in [
            (&mut self.chats, &chat as &dyn Fn(&Doc) -> bool),
            (&mut self.files, &file_tabs::is_file),
        ] {
            let older = held::take(center, &|p| {
                saved_doc(p, workspace, session).is_some_and(|doc| wanted(&doc))
            });
            held.tabs.extend(older);
        }
        let older_terms = held::take(center, &|p| {
            saved_doc(p, workspace, session).is_some_and(|doc| matches!(doc, Doc::Terminal { .. }))
        });
        if !older_terms.is_empty() {
            self.terminals.tabs.extend(older_terms);
            self.terminals.open = true;
        }
    }
}

pub(super) fn persist(key: &str, area: &Entity<DockArea>, cx: &mut App) {
    let dock = area.read(cx).dump(cx);
    let focus = if layout_key(cx) == key {
        panes::focus_index(area.read(cx), cx)
    } else {
        ui_state::get::<SavedLayout>(key, cx).map_or(0, |s| s.focus)
    };
    let layouts = cx.try_global::<Layouts>();
    let dump = |held: Option<&Held>| held.map_or_else(SavedHeld::default, |h| h.dump(cx));
    let chats = dump(layouts.and_then(|l| l.chats.get(key)));
    let files = dump(layouts.and_then(|l| l.files.get(key)));
    let terminals = layouts
        .and_then(|l| l.terminals.get(key))
        .map_or_else(SavedStrip::default, |s: &Strip| s.dump(cx));
    let place = layouts.and_then(|l| l.places.get(key)).copied();
    let saved = SavedLayout {
        dock,
        focus,
        chats,
        files,
        terminals,
        place: place.unwrap_or_default(),
    };
    ui_state::set(key, saved, cx);
}

pub(super) fn persist_key(key: &str, cx: &mut App) {
    let area = cx.try_global::<Layouts>();
    if let Some(area) = area.and_then(|l| l.areas.get(key)).cloned() {
        persist(key, &area, cx);
    }
}

pub fn save_current(cx: &mut App) {
    if let Some(area) = current_area(cx) {
        persist(&layout_key(cx), &area, cx);
    }
}

pub(super) fn saved_focus(cx: &App) -> usize {
    ui_state::get::<SavedLayout>(&layout_key(cx), cx).map_or(0, |layout| layout.focus)
}

pub(super) fn session_layout(workspace: &str, session: &str, cx: &App) -> Option<SavedLayout> {
    ui_state::get::<SavedLayout>(&session_key(workspace, session), cx)
        .filter(|layout| layout.dock.version == Some(VERSION))
}

/// Whether files are open in this session of the current workspace, or were when it was left.
pub(crate) fn has_files(session: &str, cx: &App) -> bool {
    let key = Workspace::get(cx)
        .scope()
        .id()
        .ui_key("session", &[session, "layout"]);
    let live = cx.try_global::<Layouts>().and_then(|l| l.files.get(&key));
    match live {
        Some(files) => !files.tabs.is_empty(),
        None => ui_state::get::<SavedLayout>(&key, cx).is_some_and(|l| !l.files.tabs.is_empty()),
    }
}

/// The document of a tab of this session that was saved open.
pub(super) fn saved_doc(panel: &PanelState, workspace: &str, session: &str) -> Option<Doc> {
    if panel.panel_name == doc::NAME
        && let PanelInfo::Panel(value) = &panel.info
        && let Ok(saved) = doc::Saved::deserialize(value)
        && saved.workspace.as_deref() == Some(workspace)
        && !saved.archived
        && saved.session.as_deref() == Some(session)
    {
        return Some(saved.doc);
    }
    None
}

pub(crate) fn session_chats(workspace: &str, session: &str, cx: &App) -> Vec<(String, u32)> {
    let key = session_key(workspace, session);
    let Some(layouts) = cx.try_global::<Layouts>() else {
        return vec![];
    };
    if let Some(chats) = layouts.chats.get(&key) {
        return chats
            .tabs
            .iter()
            .filter_map(|tab| match &tab.read(cx).doc {
                Doc::Chat { repo, n } => Some((repo.clone(), *n)),
                _ => None,
            })
            .collect();
    }
    layouts
        .saved_chats
        .borrow_mut()
        .entry(key)
        .or_insert_with(|| {
            let Some(mut layout) = session_layout(workspace, session, cx) else {
                return vec![];
            };
            layout.gather(workspace, session);
            let chats = layout.chats.tabs.iter();
            chats
                .filter_map(|state| match saved_doc(state, workspace, session)? {
                    Doc::Chat { repo, n } => Some((repo, n)),
                    _ => None,
                })
                .collect()
        })
        .clone()
}
