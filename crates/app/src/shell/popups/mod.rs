//! In-window popups hosted on `ui::overlay`: Mission peek, Ask sheet, Quick Look, Event popover.

pub(crate) mod ask_sheet;
pub(crate) mod event_popover;
pub(crate) mod mission_peek;
pub(crate) mod quick_look;

use std::rc::Rc;

use gpui_kit::{App, Pixels, Point, Window};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::ShellView;
use super::data::{self, RailEvent};
pub(crate) use quick_look::QuickLookItem;

pub(crate) fn open_mission_peek(session_id: String, window: &mut Window, cx: &mut App) {
    mission_peek::open(session_id, window, cx);
}

pub(crate) fn open_ask_sheet(index: usize, window: &mut Window, cx: &mut App) {
    ask_sheet::open(index, window, cx);
}

pub(crate) fn toggle_ask_sheet(window: &mut Window, cx: &mut App) {
    ask_sheet::toggle(window, cx);
}

pub(crate) fn open_ask_sheet_for_session(session_id: &str, window: &mut Window, cx: &mut App) {
    ask_sheet::open_for_session(session_id, window, cx);
}

pub(crate) fn open_quick_look(
    items: Vec<QuickLookItem>,
    index: usize,
    on_select: Option<Rc<dyn Fn(usize, &mut Window, &mut App)>>,
    window: &mut Window,
    cx: &mut App,
) {
    quick_look::open(items, index, on_select, window, cx);
}

pub(crate) fn open_event_popover(
    event: RailEvent,
    at: Point<Pixels>,
    rail_strip: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    event_popover::open(event, at, rail_strip, window, cx);
}

/// Handler for the `peek.toggle` action: toggles Mission peek on Overview or Quick Look on the
/// currently shown file/diff.
pub(crate) fn peek_toggle(window: &mut Window, cx: &mut App) {
    if let Some(active) = crate::shell::overlay_active(window, cx)
        && (active == mission_peek::ID || active == quick_look::ID)
    {
        crate::shell::close_overlay(window, cx);
        return;
    }
    if crate::shell::current_view(window, cx) == Some(ShellView::Overview) {
        let (stale, fixes) = crate::shell::loaded_signals(window, cx);
        let waiting = data::waiting_items(cx, &stale, &fixes);
        let (mut ready, working) = data::mission_cards(cx, &waiting);
        ready.extend(working);
        let target = crate::shell::focused_card(window, cx)
            .filter(|id| ready.iter().any(|c| c.session_id == *id))
            .or_else(|| ready.first().map(|c| c.session_id.clone()));
        if let Some(sid) = target {
            open_mission_peek(sid, window, cx);
        }
        return;
    }
    let w = Workspace::get(cx);
    let item = match w.shown() {
        Some(Doc::File(loc)) => Some(QuickLookItem::File {
            repo: loc.repo.clone(),
            repo_name: w.name_of(&loc.repo).to_string(),
            rev: loc.rev.clone(),
            path: loc.path.clone(),
            status: None,
        }),
        Some(Doc::Diff(doc)) => Some(QuickLookItem::Diff {
            doc: doc.clone(),
            repo_name: w.name_of(&doc.repo).to_string(),
            status: None,
        }),
        _ => None,
    };
    if let Some(item) = item {
        open_quick_look(vec![item], 0, None, window, cx);
    }
}
