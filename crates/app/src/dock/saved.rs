//! What is kept of a session's panel, chats and files while they are not open.

use std::path::PathBuf;

use detached_core::drafts::Key;
use gpui_kit::base::dock::{DockArea, DockAreaState, PanelInfo, PanelState};
use gpui_kit::{App, Entity, Task, Window};
use kernel::calls::{FileSource, ScopeId};
use kernel::doc::Doc;
use kernel::own::{every, owned};
use kernel::ui_state;
use kernel::workspace::Workspace;
use serde::{Deserialize, Serialize};

use super::held::{self, Held, Saved as SavedHeld};
use super::place::Place;
use super::terminals::{SavedStrip, Strip};
use super::{
    DocTab, Layouts, SavedChats, VERSION, current_area, doc, file_tabs, layout_key, panes,
    session_key, tabs_in,
};
use crate::util::base_name;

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
    let layouts = owned::<Layouts>(cx);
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
    let area = owned::<Layouts>(cx);
    if let Some((_, area)) = area.and_then(|l| l.areas.get(key)).cloned() {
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

pub(super) fn session_layout(key: &str, cx: &App) -> Option<SavedLayout> {
    ui_state::get::<SavedLayout>(key, cx).filter(|layout| layout.dock.version == Some(VERSION))
}

/// The files in the session's tabs that were not on screen yet: a draft of theirs is on disk alone.
fn unseen_files(scope: &ScopeId, session: &str, cx: &App) -> Vec<(Doc, PathBuf)> {
    let Some(mut layout) = session_layout(&scope.ui_key("session", &[session, "layout"]), cx)
    else {
        return vec![];
    };
    layout.gather(&scope.workspace, session);
    let mut seen = tabs_in(scope, cx);
    seen.retain(|tab| tab.read(cx).view.is_some());
    let files = layout.files.tabs.iter();
    files
        .filter_map(|tab| saved_doc(tab, &scope.workspace, session))
        .filter(|doc| {
            let mut seen = seen.iter().map(|tab| tab.read(cx));
            !seen.any(|tab| tab.session.as_deref() == Some(session) && tab.doc == *doc)
        })
        .filter_map(|doc| {
            let source = match doc.clone() {
                Doc::File(at) => FileSource::Repo {
                    repo: at.repo,
                    rev: at.rev,
                    path: at.path,
                },
                Doc::Loose(path) => FileSource::Loose(path),
                _ => return None,
            };
            Some((doc, source.draft_path()?))
        })
        .collect()
}

/// A draft from before a restart, in a tab that was not on screen since.
#[derive(Clone)]
pub(crate) struct Unseen {
    pub session: String,
    pub doc: Doc,
    pub file: PathBuf,
}

impl Unseen {
    pub fn name(&self) -> String {
        base_name(&self.file.to_string_lossy()).to_owned()
    }
}

pub(crate) fn unseen(scope: &ScopeId, sessions: &[String], cx: &App) -> Task<Vec<Unseen>> {
    let files = sessions.iter().flat_map(|session| {
        let files = unseen_files(scope, session, cx).into_iter();
        files.map(|(doc, file)| (session.clone(), doc, scope.draft_key(file)))
    });
    let files: Vec<_> = files.collect();
    let data = kernel::core(cx).data_dir.clone();
    kernel::blocking::run(cx, move || {
        let files = files.into_iter();
        let drafts = files.filter(|(_, _, key)| key.load(&data).is_some());
        let unseen = |(session, doc, key): (_, _, Key)| Unseen {
            session,
            doc,
            file: key.file(),
        };
        drafts.map(unseen).collect()
    })
}

/// Builds the tabs that have a draft, so that they say it and ask before they close.
pub(super) fn show_drafts(scope: ScopeId, session: String, window: &mut Window, cx: &mut App) {
    let unseen = unseen(&scope, &[session], cx);
    crate::spawn_window(window, cx, async move |cx| {
        let unseen = unseen.await;
        _ = cx.update(|window, cx| {
            // A view works where the window is.
            if Workspace::get(cx).scope().id() != &scope {
                return;
            }
            for tab in tabs_in(&scope, cx) {
                let has = |tab: &DocTab| {
                    let mut drafts = unseen.iter();
                    drafts.any(|d| tab.session.as_ref() == Some(&d.session) && tab.doc == d.doc)
                };
                if has(tab.read(cx)) {
                    tab.update(cx, |tab, cx| _ = tab.mount(window, cx));
                }
            }
        });
    })
    .detach();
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
    let mut layouts = every::<Layouts>(cx);
    if let Some(chats) = layouts.find_map(|(_, l)| l.chats.get(&key)) {
        return chats
            .tabs
            .iter()
            .filter_map(|tab| match &tab.read(cx).doc {
                Doc::Chat { repo, n } => Some((repo.clone(), *n)),
                _ => None,
            })
            .collect();
    }
    let Some(saved) = cx.try_global::<SavedChats>() else {
        return vec![];
    };
    saved
        .0
        .borrow_mut()
        .entry(key)
        .or_insert_with(|| {
            let Some(mut layout) = session_layout(&session_key(workspace, session), cx) else {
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
