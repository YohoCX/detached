//! The files open in a session, beside the tree of the tool that has them.

use gpui_kit::base::dock::PanelView;
use gpui_kit::{App, Entity, Focusable, Window};
use kernel::doc::Doc;
use kernel::own::{own, owned};
use kernel::workspace::Workspace;

use super::held::{self, Held};
use super::{DocTab, Layouts, PanelId, doc_kind, hooks, layout_key, panes, tool_doc};

const TOOL: &str = "project";

pub(super) fn is_file(doc: &Doc) -> bool {
    matches!(doc, Doc::File(_) | Doc::Loose(_))
}

pub(super) fn is_tool(doc: &Doc) -> bool {
    matches!(doc, Doc::Tool { name, .. } if name == TOOL)
}

fn current(cx: &App) -> Option<&Held> {
    owned::<Layouts>(cx)?.files.get(&layout_key(cx))
}

/// The open files of the current session and which of them is in sight.
pub(crate) fn files(cx: &App) -> (Vec<Entity<DocTab>>, usize) {
    current(cx).map_or_else(Default::default, |held| {
        let last = held.tabs.len().saturating_sub(1);
        (held.tabs.clone(), held.shown.min(last))
    })
}

/// The file in sight.
pub(crate) fn file(cx: &App) -> Option<Entity<DocTab>> {
    current(cx)?.shown().cloned()
}

fn bring_strip(doc: &Doc, window: &mut Window, cx: &mut App) -> bool {
    if hooks::on_file_page(doc, window, cx) {
        super::area(window, cx);
        return true;
    }
    hooks::enter_session(window, cx);
    let area = super::area(window, cx);
    super::place::uncover(window, cx);
    let Some(tool) = tool_doc(TOOL, cx) else {
        return false;
    };
    area.update(cx, |a, cx| panes::bring(a, tool, window, cx));
    true
}

/// Opens it where the files are: on the page in sight when that shows them, else in the panel.
pub(super) fn open(
    doc: Doc,
    keep: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<DocTab>> {
    if !bring_strip(&doc, window, cx) {
        return None;
    }
    let tab = show(doc, keep, window, cx)?;
    if keep {
        focus_file(window, cx);
    }
    Some(tab)
}

/// Its tab when it is open, else the one that only looks, else a new one.
fn show(doc: Doc, keep: bool, window: &mut Window, cx: &mut App) -> Option<Entity<DocTab>> {
    let kind = doc_kind(doc.kind(), cx)?;
    let (tabs, _) = files(cx);
    let same = |t: &Entity<DocTab>| {
        let old = &t.read(cx).doc;
        old.kind() == doc.kind() && kind.same(old, &doc)
    };
    let found = tabs.iter().position(same);
    let looks = |t: &Entity<DocTab>| {
        let t = t.read(cx);
        let free = !t.keep && !t.unsaved(cx) && !t.runs(cx);
        !keep && kind.preview() && t.doc.kind() == doc.kind() && free
    };
    let at = found.or_else(|| tabs.iter().position(looks));
    let at = match at {
        Some(at) => {
            tabs[at].update(cx, |t, cx| {
                t.set_doc(doc, kind.clone(), window, cx);
                if keep || !kind.preview() {
                    t.keep(cx);
                }
            });
            at
        }
        None => {
            let tab = DocTab::new(doc, kind, panes::Open::live(keep), cx);
            let key = layout_key(cx);
            let held = own::<Layouts>(cx).files.entry(key).or_default();
            held.tabs.push(tab);
            held.tabs.len() - 1
        }
    };
    select(at, window, cx)
}

fn select(at: usize, window: &mut Window, cx: &mut App) -> Option<Entity<DocTab>> {
    let key = layout_key(cx);
    own::<Layouts>(cx).files.get_mut(&key)?.shown = at;
    super::chats::leave(cx);
    super::terminals::leave(cx);
    let tab = file(cx)?;
    tab.update(cx, super::visit);
    let doc = tab.read(cx).doc.clone();
    Workspace::global(cx).update(cx, |w, cx| w.set_shown(Some(doc), cx));
    super::save_current(cx);
    super::sync_chat_visibility(cx);
    window.refresh();
    Some(tab)
}

/// Brings an open file into sight with the keyboard in it.
pub(crate) fn select_file(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) {
    if let Some(at) = files(cx).0.iter().position(|t| t == tab) {
        select(at, window, cx);
        focus_file(window, cx);
    }
}

/// Moves the keyboard to the file in sight.
fn focus_file(window: &mut Window, cx: &mut App) {
    if let Some(tab) = file(cx) {
        window.focus(&tab.read(cx).focus_handle(cx), cx);
        tab.update(cx, |tab, cx| tab.take_focus(window, cx));
    }
}

fn has_keyboard(cx: &App) -> bool {
    Workspace::get(cx).shown().is_some_and(is_file) && !super::chat_focused(cx)
}

/// The files in one strip and which of them is in sight: a repository's page shows its own alone.
pub(super) fn focused_strip(
    on_mission: bool,
    window: &Window,
    cx: &App,
) -> Option<(Vec<Entity<DocTab>>, usize)> {
    if !has_keyboard(cx) {
        return None;
    }
    let (mut tabs, at) = files(cx);
    let shown = tabs.get(at)?.clone();
    let on_page = |tab: &Entity<DocTab>| hooks::shown_on_file_page(&tab.read(cx).doc, window, cx);
    let here = on_page(&shown);
    if !here && !on_mission {
        return None;
    }
    tabs.retain(|tab| on_page(tab) == here);
    let at = tabs.iter().position(|tab| *tab == shown).unwrap_or(0);
    Some((tabs, at))
}

pub(super) fn select_panel_id(id: PanelId, window: &mut Window, cx: &mut App) -> bool {
    let Some(tab) = files(cx).0.into_iter().find(|t| t.panel_id(cx) == id) else {
        return false;
    };
    let doc = tab.read(cx).doc.clone();
    _ = bring_strip(&doc, window, cx);
    select_file(&tab, window, cx);
    true
}

/// Moves the file in sight one place along its strip; false when the files do not have the keyboard.
pub(super) fn shift(by: isize, window: &mut Window, cx: &mut App) -> bool {
    if crate::pages::is_floating(window, cx) {
        return false;
    }
    let on_mission = crate::pages::is_open(crate::pages::MISSION, window, cx);
    let Some((tabs, at)) = focused_strip(on_mission, window, cx) else {
        return false;
    };
    if let Some(to) = at.checked_add_signed(by).and_then(|to| tabs.get(to)) {
        move_file(&tabs[at], to, window, cx);
    }
    true
}

/// Puts an open file in the place of another and shows it.
pub(crate) fn move_file(
    tab: &Entity<DocTab>,
    to: &Entity<DocTab>,
    window: &mut Window,
    cx: &mut App,
) {
    let tabs = files(cx).0;
    let place = |of| tabs.iter().position(|t| t == of);
    let (Some(from), Some(to)) = (place(tab), place(to)) else {
        return;
    };
    let key = layout_key(cx);
    if let Some(held) = own::<Layouts>(cx).files.get_mut(&key) {
        let tab = held.tabs.remove(from);
        held.tabs.insert(to, tab);
    }
    select_file(tab, window, cx);
}

pub(crate) fn close_other_files(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) {
    let others = files(cx).0.into_iter().filter(|t| t != tab);
    let others = others.map(|t| t.panel_id(cx)).collect();
    panes::close_panels(others, window, cx);
}

/// Drops the tab when it is an open file; false when it is not.
pub(super) fn remove(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) -> bool {
    let Some(key) = held::remove(own::<Layouts>(cx).files.iter_mut(), tab) else {
        return false;
    };
    let was_shown = Workspace::get(cx).shown() == Some(&tab.read(cx).doc);
    let focused = held::closed(tab, window, cx);
    super::persist_key(&key, cx);
    if key == layout_key(cx) {
        if was_shown && let Some(area) = super::current_area(cx) {
            panes::changed(&area, cx);
        }
        if focused {
            focus_file(window, cx);
        }
        window.refresh();
    }
    true
}
