//! Window, view, overlay, review and side-rail controls for the shell.

use gpui_kit::base::Root;
use gpui_kit::{App, AppContext, Context, Entity, Pixels, Styled, Window, px};
use kernel::doc::Doc;
use kernel::ui_state;
use kernel::workspace::Workspace;

use super::{ActiveShellView, Shell, ShellView, data, review};
use crate::{chat, dock, keymap, sessions};
use ui::grip::{Pane, Size};
use ui::theme::rail;
use ui::{self, space};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Sessions,
    Explorer,
    Right,
}

impl Side {
    fn size_key(self) -> &'static str {
        match self {
            Self::Sessions => "session.list",
            Self::Explorer => "session.explorer",
            Self::Right => "shell.right",
        }
    }

    fn limits(self) -> (f32, f32, f32) {
        match self {
            Self::Sessions => (rail::LEFT, rail::LEFT_MIN, rail::LEFT_MAX),
            Self::Explorer => (212., 200., 520.),
            Self::Right => (rail::RIGHT, rail::RIGHT_MIN, rail::RIGHT_MAX),
        }
    }

    fn edge(self) -> ui::Edge {
        match self {
            Self::Right => ui::Edge::Left,
            Self::Sessions | Self::Explorer => ui::Edge::Right,
        }
    }

    pub(super) fn load_size(self, cx: &App) -> Size {
        Size::load(self.size_key(), self.limits().0, cx)
    }

    pub(super) fn open_width(self, size: &Size, room: Pixels, force_fit: bool) -> Option<Pixels> {
        let (_, min, max) = self.limits();
        let preferred = size.pixels(min, max);
        if preferred <= room {
            Some(preferred)
        } else if (size.fit_to_room || force_fit) && px(min) <= room {
            Some(room)
        } else {
            None
        }
    }

    pub(super) fn pane(self, size: &Entity<Size>, width: Option<Pixels>) -> Pane {
        let (default, min, max) = self.limits();
        // A zero-width pane still receives drag events after folding.
        ui::pane(self.size_key(), self.edge(), default, min, max)
            .named(match self {
                Side::Sessions => "Sessions divider",
                Side::Explorer => "Explorer divider",
                Side::Right => "Activity divider",
            })
            .with_size(size.clone(), width.unwrap_or_default(), width.is_some())
            .h_full()
    }

    pub(super) fn key_for(self, width: Pixels, view: ShellView) -> &'static str {
        let narrow = width < rail::NARROW;
        match (self, view, narrow) {
            (Self::Sessions, ShellView::Session, false) => "shell.left.session",
            (Self::Sessions, ShellView::Session, true) => "shell.left.session.narrow",
            (Self::Sessions, _, false) => "shell.left",
            (Self::Sessions, _, true) => "shell.left.narrow",
            (Self::Explorer, ShellView::ChatOnly, false) => "shell.chatOnly.explorer",
            (Self::Explorer, ShellView::ChatOnly, true) => "shell.chatOnly.explorer.narrow",
            (Self::Explorer, _, false) => "session.explorer.open",
            (Self::Explorer, _, true) => "session.explorer.open.narrow",
            (Self::Right, ShellView::Overview, false) => "shell.right.open",
            (Self::Right, ShellView::Overview, true) => "shell.right.open.narrow",
            (Self::Right, _, false) => "shell.right.session",
            (Self::Right, _, true) => "shell.right.session.narrow",
        }
    }
}

pub(super) const SIDES: [Side; 3] = [Side::Sessions, Side::Explorer, Side::Right];

pub(super) fn shell(window: &Window, cx: &App) -> Option<Entity<Shell>> {
    let root = window.root::<Root>()??;
    root.read(cx).view().clone().downcast().ok()
}

pub(crate) fn show_labels_after_palette(window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |shell, cx| {
            window.focus(shell.default_focus(), cx);
            shell.labels_after_palette = true;
            cx.notify();
        });
    }
}

pub(crate) fn label_key(key: &gpui_kit::Keystroke, w: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(w, cx)
        && shell.read(cx).labels.is_open()
    {
        shell.update(cx, |s, cx| s.labels.key(key, keymap::navigating(w), w, cx));
    }
}

pub(crate) fn show_overview(window: &mut Window, cx: &mut App) {
    sessions::provision::dismiss_new(cx);
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |s, cx| {
            s.set_view(ShellView::Overview, cx);
            if s.review_focus.contains_focused(window, cx) {
                window.focus(&s.focus, cx);
            }
            cx.notify();
        });
    }
    window.refresh();
}

pub(crate) fn enter_session(window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx)
        && shell.read(cx).view != ShellView::Session
    {
        shell.update(cx, |s, cx| {
            s.set_view(ShellView::Session, cx);
            if s.review_focus.contains_focused(window, cx) {
                window.focus(&s.focus, cx);
            }
            cx.notify();
        });
    }
}

pub(crate) fn is_chat_only(window: &Window, cx: &App) -> bool {
    shell(window, cx).is_some_and(|s| s.read(cx).view == ShellView::ChatOnly)
}

fn enter_chat_only(window: &mut Window, cx: &mut App) {
    sessions::provision::dismiss_new(cx);
    let Some((repo, n, chat)) = chat::ensure_session_chat(cx) else {
        kernel::activity::say("Select a repository to chat about", false, cx);
        return;
    };
    let Some(shell) = shell(window, cx) else {
        return;
    };
    let view = shell.update(cx, |s, cx| {
        s.set_view(ShellView::ChatOnly, cx);
        let key = (repo.clone(), n);
        let view = match &s.chat_only {
            Some((k, v)) if *k == key && v.read(cx).shows(&chat) => v.clone(),
            _ => {
                let v = cx.new(|cx| chat::ChatView::new(chat, window, cx));
                s.chat_only = Some((key, v.clone()));
                s.synced_right_open = None;
                v
            }
        };
        cx.notify();
        view
    });
    view.update(cx, |v, cx| v.focus(window, cx));
    window.refresh();
}

pub(crate) fn toggle_chat_only(window: &mut Window, cx: &mut App) {
    if !is_chat_only(window, cx) {
        enter_chat_only(window, cx);
    } else if Workspace::get(cx).session_tab_only() {
        enter_session(window, cx);
        window.refresh();
    } else {
        dock::open_doc(Doc::SessionOverview, true, window, cx);
    }
}

pub(crate) fn current_view(window: &Window, cx: &App) -> Option<ShellView> {
    shell(window, cx).map(|s| s.read(cx).view)
}

pub(crate) fn active_chat_only(window: &Window, cx: &App) -> Option<Entity<chat::ChatView>> {
    let s = shell(window, cx)?.read(cx);
    (s.view == ShellView::ChatOnly)
        .then(|| s.chat_only.as_ref().map(|(_, v)| v.clone()))
        .flatten()
}

pub(crate) fn active_view(cx: &App) -> Option<ShellView> {
    cx.try_global::<ActiveShellView>().map(|v| v.0)
}

pub(crate) fn overlay_active(window: &Window, cx: &App) -> Option<String> {
    shell(window, cx).and_then(|s| s.read(cx).overlay_layer.read(cx).active().map(String::from))
}

pub(crate) fn open_overlay(layer: ui::Layer, window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let overlay = shell.read(cx).overlay_layer.clone();
        overlay.update(cx, |o, cx| o.open(layer, window, cx));
    }
}

pub(crate) fn replace_overlay(layer: ui::Layer, window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let overlay = shell.read(cx).overlay_layer.clone();
        overlay.update(cx, |o, cx| o.replace(layer, window, cx));
    }
}

pub(crate) fn close_overlay(window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let overlay = shell.read(cx).overlay_layer.clone();
        overlay.update(cx, |o, cx| o.close(window, cx));
    }
}

pub(crate) fn popover_anchor(
    id: &str,
    window: &Window,
    cx: &App,
) -> Option<(gpui_kit::Point<Pixels>, Pixels)> {
    shell(window, cx).and_then(|s| s.read(cx).overlay_layer.read(cx).popover_anchor(id))
}

pub(crate) fn reposition_overlay(
    id: &str,
    at: gpui_kit::Point<Pixels>,
    backdrop_right: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(shell) = shell(window, cx) {
        let overlay = shell.read(cx).overlay_layer.clone();
        overlay.update(cx, |o, cx| o.reposition(id, at, backdrop_right, cx));
    }
}

pub(crate) fn mission_peek_snapshot(
    session_id: &str,
    window: &Window,
    cx: &App,
) -> Option<(usize, usize, data::MissionPeekData)> {
    shell(window, cx)?;
    let (mut ready, working) = data::mission_cards(cx);
    ready.extend(working);
    if ready.is_empty() {
        return None;
    }
    let idx = ready
        .iter()
        .position(|c| c.session_id == session_id)
        .unwrap_or(0);
    let peek = data::mission_peek_data(cx, &ready[idx]);
    Some((idx, ready.len(), peek))
}

pub(crate) fn focused_card(window: &Window, cx: &App) -> Option<String> {
    shell(window, cx).and_then(|s| s.read(cx).overview_state.read(cx).focused_card.clone())
}

pub(crate) fn set_focused_card(id: Option<String>, window: &Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let state = shell.read(cx).overview_state.clone();
        state.update(cx, |st, cx| {
            st.focused_card = id;
            cx.notify();
        });
    }
}

pub(crate) fn anchored_event(window: &Window, cx: &App) -> Option<String> {
    shell(window, cx).and_then(|s| s.read(cx).overview_state.read(cx).anchored_event.clone())
}

pub(crate) fn set_anchored_event(id: Option<String>, window: &Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let state = shell.read(cx).overview_state.clone();
        state.update(cx, |st, cx| {
            st.anchored_event = id;
            cx.notify();
        });
    }
}

pub(crate) fn toggle_all_events(window: &Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let state = shell.read(cx).overview_state.clone();
        state.update(cx, |st, cx| {
            st.show_all_events = !st.show_all_events;
            cx.notify();
        });
    }
}

pub(super) fn open_review(window: &mut Window, cx: &mut App) {
    let retained =
        shell(window, cx).is_some_and(|s| s.read(cx).review.read(cx).retained_selection(cx));
    let initial = if retained {
        None
    } else {
        data::mission_cards(cx)
            .0
            .into_iter()
            .next()
            .map(|card| card.session_id)
    };
    show_review(initial, window, cx);
}

pub(crate) fn show_review(id: Option<String>, window: &mut Window, cx: &mut App) {
    sessions::provision::dismiss_new(cx);
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |s, cx| {
            s.set_view(ShellView::Review, cx);
            s.review.update(cx, |r, cx| r.select(id, cx));
            window.focus(s.default_focus(), cx);
            cx.notify();
        });
    }
}

pub(super) fn review_action(
    window: &mut Window,
    cx: &mut App,
    action: impl FnOnce(&mut review::Review, &mut Window, &mut Context<review::Review>),
) {
    if let Some(s) = shell(window, cx).map(|s| s.read(cx))
        && s.view == ShellView::Review
        && s.overlay_layer.read(cx).active().is_none()
        && !crate::settings::is_open(window, cx)
        && !window.has_active_prompt()
    {
        s.review.clone().update(cx, |r, cx| action(r, window, cx));
    }
}

fn window_columns(window: &Window, cx: &App, minimum: Pixels) -> [Option<Pixels>; 3] {
    shell(window, cx).map_or([None; 3], |shell| {
        shell.read(cx).columns(window, cx, minimum)
    })
}

pub(crate) fn explorer_fold_gain(window: &Window, cx: &App, minimum: Pixels) -> Option<Pixels> {
    window_columns(window, cx, minimum)[Side::Explorer as usize].map(|w| w + space::MD)
}

pub(super) fn right_rail_allowed(view: ShellView, cx: &App) -> bool {
    !matches!(view, ShellView::ChatOnly | ShellView::Review)
        && sessions::provision::page(cx).is_none()
}

pub(crate) fn side_open(side: Side, window: &Window, cx: &App) -> bool {
    window_columns(window, cx, dock::minimum_width(cx))[side as usize].is_some()
}

pub(crate) fn set_side(side: Side, open: bool, window: &mut Window, cx: &mut App) {
    let view = shell(window, cx).map_or(ShellView::Session, |s| s.read(cx).view);
    ui_state::set(side.key_for(window.viewport_size().width, view), open, cx);
    if let Some(shell) = shell(window, cx) {
        let size = shell.read(cx).side_sizes[side as usize].clone();
        size.update(cx, |size, _| size.fit_to_room = open);
    }
    window.refresh();
}

pub(crate) fn toggle_side(side: Side, window: &mut Window, cx: &mut App) {
    set_side(side, !side_open(side, window, cx), window, cx);
}

pub(crate) fn preview_side(side: Side, open: bool, window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        shell.update(cx, |s, cx| {
            s.side_overrides[side as usize] = Some(open);
            cx.notify();
        });
    }
    window.refresh();
}

pub(crate) fn clear_side_previews(window: &mut Window, cx: &mut App) {
    if let Some(shell) = shell(window, cx) {
        let changed = shell.update(cx, |s, cx| {
            let any = s.side_overrides.iter().any(Option::is_some);
            if any {
                s.side_overrides = [None; 3];
                cx.notify();
            }
            any
        });
        if changed {
            window.refresh();
        }
    }
}
