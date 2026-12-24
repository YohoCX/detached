//! Main-window slots, overlay helpers, and the open view, shared by the frame
//! and the features.

mod confirm;
mod float;

use std::collections::HashSet;

use gpui_kit::base::Root;
use gpui_kit::{AnyView, AnyWindowHandle, App, Entity, Global, Window, WindowId};
use kernel::workspace::Workspace;

pub(crate) use confirm::confirm;
pub(crate) use float::{afloat, clear, float, gives_way, register, sink};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foot {
    /// Not in a foot: beside the repositories in the mission's head.
    Head,
    Branch,
    /// The merge request and the pipelines, after the branch.
    Center,
    /// Fetch and pull.
    Right,
    /// Beside the machine in the menu, on every page.
    Machine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellView {
    Overview,
    Session,
    /// Any other page.
    Page,
}

pub(crate) type SlotView = fn(&mut Window, &mut App) -> AnyView;

#[derive(Clone, Default)]
pub(crate) struct Slots {
    pub(crate) foot: Vec<(Foot, i32, SlotView)>,
    pub(crate) overlays: Vec<SlotView>,
}

impl Global for Slots {}

struct ActiveShellView(ShellView);

impl Global for ActiveShellView {}

#[derive(Clone, Copy)]
pub(crate) struct Controls {
    pub enter_session: fn(&mut Window, &mut App),
}

impl Global for Controls {}

/// Adds a view to the foot of the panel or of the menu, placed by `order` in its `slot`.
pub fn foot(cx: &mut App, slot: Foot, order: i32, view: SlotView) {
    cx.default_global::<Slots>().foot.push((slot, order, view));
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

/// The windows in which Settings stand in place of all else.
#[derive(Default)]
struct Covered(HashSet<WindowId>);

impl Global for Covered {}

pub(crate) fn cover(window: WindowId, on: bool, cx: &mut App) {
    let all = &mut cx.default_global::<Covered>().0;
    match on {
        true => all.insert(window),
        false => all.remove(&window),
    };
    cx.refresh_windows();
}

pub(crate) fn covered(window: &Window, cx: &App) -> bool {
    let id = window.window_handle().window_id();
    cx.try_global::<Covered>()
        .is_some_and(|c| c.0.contains(&id))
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

type QuickLookFiles = fn(String, Vec<String>, usize, &mut Window, &mut App);

struct QuickLookHook(QuickLookFiles);

impl Global for QuickLookHook {}

pub(crate) fn register_quick_look_files(cx: &mut App, open: QuickLookFiles) {
    cx.set_global(QuickLookHook(open));
}

pub(crate) fn quick_look_files(
    repo: String,
    paths: Vec<String>,
    index: usize,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(open) = cx.try_global::<QuickLookHook>().map(|h| h.0) {
        open(repo, paths, index, window, cx);
    }
}
