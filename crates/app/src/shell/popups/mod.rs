//! In-window popups hosted on `ui::overlay`: Mission peek, Ask sheet, Quick Look, Event popover.

pub(crate) mod ask_sheet;
pub(crate) mod event_popover;
pub(crate) mod mission_peek;
pub(crate) mod quick_look;
pub(crate) mod waiting_hud;

use gpui_kit::{App, Pixels, Point, Window};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::ShellView;
use super::data::{self, RailEvent};
pub(crate) use quick_look::{NoteOpen, OnSelect, QuickLookItem};

pub(crate) fn open_mission_peek(session_id: String, window: &mut Window, cx: &mut App) {
    mission_peek::open(session_id, window, cx);
}

pub(crate) fn open_ask_sheet_for_session(session_id: &str, window: &mut Window, cx: &mut App) {
    ask_sheet::open_for_session(session_id, window, cx);
}

pub(crate) fn open_quick_look(
    items: Vec<QuickLookItem>,
    index: usize,
    on_select: Option<OnSelect>,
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

pub(super) fn can_peek(window: &Window, cx: &App) -> bool {
    if crate::shell::overlay_active(window, cx)
        .is_some_and(|id| id == mission_peek::ID || id == quick_look::ID)
    {
        return true;
    }
    let workspace = Workspace::get(cx);
    match crate::shell::current_view(window, cx) {
        Some(ShellView::Overview) => workspace.sessions().iter().any(|session| session.visible()),
        Some(ShellView::Session) => matches!(workspace.shown(), Some(Doc::File(_) | Doc::Diff(_))),
        _ => false,
    }
}

/// Handler for the `peek.toggle` action: toggles Mission peek on Overview or Quick Look on the
/// currently shown file/diff.
pub(crate) fn peek_toggle(window: &mut Window, cx: &mut App) {
    if !can_peek(window, cx) {
        kernel::activity::Activity::global(cx).update(cx, |activity, cx| {
            activity.say(
                "Select a mission on Overview or open a file or diff to preview it",
                false,
                cx,
            );
        });
        return;
    }
    if let Some(active) = crate::shell::overlay_active(window, cx)
        && (active == mission_peek::ID || active == quick_look::ID)
    {
        crate::shell::close_overlay(window, cx);
        return;
    }
    if crate::shell::current_view(window, cx) == Some(ShellView::Overview) {
        let (mut ready, working) = data::mission_cards(cx);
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
