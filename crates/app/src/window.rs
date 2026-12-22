//! Main-window slots, overlay helpers, active view mode and side-rail controls shared by frame
//! and feature modules.

use gpui_kit::base::Root;
use gpui_kit::{AnyView, AnyWindowHandle, App, Entity, Global, Pixels, Point, Window};
use kernel::workspace::Workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopBar {
    Workspace,
    Branch,
    /// The MR chip and the pipeline badge, after the branch widget.
    Center,
    /// Fetch and pull.
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellView {
    Overview,
    Review,
    Session,
    ChatOnly,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Sessions,
    Explorer,
    Right,
}

pub(crate) type SlotView = fn(&mut Window, &mut App) -> AnyView;

#[derive(Clone, Default)]
pub(crate) struct Slots {
    pub(crate) top_bar: Vec<(TopBar, i32, SlotView)>,
    pub(crate) overlays: Vec<SlotView>,
}

impl Global for Slots {}

struct ActiveShellView(ShellView);

impl Global for ActiveShellView {}

#[derive(Clone, Copy)]
pub(crate) struct Controls {
    pub enter_session: fn(&mut Window, &mut App),
    pub current_view: fn(&Window, &App) -> Option<ShellView>,
    pub side_open: fn(Side, &Window, &App) -> bool,
    pub set_side: fn(Side, bool, &mut Window, &mut App),
    pub toggle_side: fn(Side, &mut Window, &mut App),
    pub preview_side: fn(Side, bool, &mut Window, &mut App),
}

impl Global for Controls {}

/// Adds a view to the title bar's `slot`, placed by `order` in it.
pub fn top_bar(cx: &mut App, slot: TopBar, order: i32, view: SlotView) {
    cx.default_global::<Slots>()
        .top_bar
        .push((slot, order, view));
}

/// Adds a modal over the window and under the notices, inside the shell's key context so the
/// app's chords still reach it.
pub fn overlay(cx: &mut App, view: SlotView) {
    cx.default_global::<Slots>().overlays.push(view);
}

pub(crate) fn slots(cx: &App) -> Slots {
    cx.try_global::<Slots>().cloned().unwrap_or_default()
}

pub(crate) fn register_controls(cx: &mut App, controls: Controls) {
    cx.set_global(controls);
}

#[cfg(test)]
pub(crate) fn has_controls(cx: &App) -> bool {
    cx.try_global::<Controls>().is_some()
}

/// The workspace of `window`.
pub(crate) fn workspace(_: &Window, cx: &App) -> Entity<Workspace> {
    Workspace::global(cx)
}

pub fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    let windows = cx.windows();
    cx.active_window()
        .filter(|window| windows.contains(window))
        .into_iter()
        .chain(windows)
        .find(|w| w.downcast::<Root>().is_some())
}

pub(crate) fn main_active(cx: &mut App) -> bool {
    main_window(cx).is_some_and(|w| {
        w.update(cx, |_, w, _| w.is_window_active() && w.is_visible())
            .unwrap_or(false)
    })
}

pub(crate) fn active_view(cx: &App) -> Option<ShellView> {
    cx.try_global::<ActiveShellView>().map(|v| v.0)
}

pub(crate) fn set_active_view(view: ShellView, cx: &mut App) {
    cx.set_global(ActiveShellView(view));
}

pub(crate) fn enter_session(window: &mut Window, cx: &mut App) {
    if let Some(c) = cx.try_global::<Controls>().copied() {
        (c.enter_session)(window, cx);
    }
}

pub(crate) fn current_view(window: &Window, cx: &App) -> Option<ShellView> {
    cx.try_global::<Controls>()
        .and_then(|c| (c.current_view)(window, cx))
}

pub(crate) fn side_open(side: Side, window: &Window, cx: &App) -> bool {
    cx.try_global::<Controls>()
        .is_some_and(|c| (c.side_open)(side, window, cx))
}

pub(crate) fn set_side(side: Side, open: bool, window: &mut Window, cx: &mut App) {
    if let Some(c) = cx.try_global::<Controls>().copied() {
        (c.set_side)(side, open, window, cx);
    }
}

pub(crate) fn toggle_side(side: Side, window: &mut Window, cx: &mut App) {
    if let Some(c) = cx.try_global::<Controls>().copied() {
        (c.toggle_side)(side, window, cx);
    }
}

pub(crate) fn preview_side(side: Side, open: bool, window: &mut Window, cx: &mut App) {
    if let Some(c) = cx.try_global::<Controls>().copied() {
        (c.preview_side)(side, open, window, cx);
    }
}

pub(crate) fn overlay_active(window: &Window, cx: &App) -> Option<String> {
    ui::overlay::of(window, cx).and_then(|o| o.read(cx).active().map(String::from))
}

pub(crate) fn open_overlay(layer: ui::Layer, window: &mut Window, cx: &mut App) {
    if let Some(overlay) = ui::overlay::of(window, cx) {
        overlay.update(cx, |o, cx| o.open(layer, window, cx));
    }
}

pub(crate) fn replace_overlay(layer: ui::Layer, window: &mut Window, cx: &mut App) {
    if let Some(overlay) = ui::overlay::of(window, cx) {
        overlay.update(cx, |o, cx| o.replace(layer, window, cx));
    }
}

/// Opens `layer`, replacing any active overlay in place instead of pushing to Back history.
pub(crate) fn show_overlay(layer: ui::Layer, window: &mut Window, cx: &mut App) {
    if let Some(overlay) = ui::overlay::of(window, cx) {
        overlay.update(cx, |o, cx| {
            if o.active().is_some() {
                o.replace(layer, window, cx);
            } else {
                o.open(layer, window, cx);
            }
        });
    }
}

pub(crate) fn close_overlay(window: &mut Window, cx: &mut App) {
    if let Some(overlay) = ui::overlay::of(window, cx) {
        overlay.update(cx, |o, cx| o.close(window, cx));
    }
}

pub(crate) fn popover_anchor(
    id: &str,
    window: &Window,
    cx: &App,
) -> Option<(Point<Pixels>, Pixels)> {
    ui::overlay::of(window, cx).and_then(|o| o.read(cx).popover_anchor(id))
}

pub(crate) fn reposition_overlay(
    id: &str,
    at: Point<Pixels>,
    backdrop_right: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(overlay) = ui::overlay::of(window, cx) {
        overlay.update(cx, |o, cx| o.reposition(id, at, backdrop_right, cx));
    }
}
