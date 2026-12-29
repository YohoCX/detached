//! Main-window slots, overlay helpers, and the open view, shared by the frame
//! and the features.

mod confirm;
mod float;
mod since;

use std::collections::HashMap;

use gpui_kit::base::Root;
use gpui_kit::{AnyView, AnyWindowHandle, App, EntityId, Global, Window, WindowId};
use kernel::calls::ScopeId;
use kernel::own::{owned, set_own};
use kernel::workspace::{self, Workspace};

use crate::pages;

pub(crate) use confirm::confirm;
pub(crate) use float::{
    afloat, clear, float, float_over, gives_way, is_afloat, register, sheet_in, sink, sink_it,
    sink_over,
};
pub(crate) use since::{Since, note_key, note_mouse, window_closed};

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

/// The windows in which Settings stand in place of all else, with their view.
#[derive(Default)]
struct Covered(HashMap<WindowId, EntityId>);

impl Global for Covered {}

pub(crate) fn cover(window: WindowId, settings: Option<EntityId>, cx: &mut App) {
    let all = &mut cx.default_global::<Covered>().0;
    match settings {
        Some(view) => all.insert(window, view),
        None => all.remove(&window),
    };
    pages::sync_seen(cx);
    cx.refresh_windows();
}

/// The views that a view shows inside itself.
#[derive(Default)]
struct Inside(HashMap<EntityId, Vec<EntityId>>);

impl Global for Inside {}

/// Says as `view` is drawn what it shows inside itself, for [`in_sight`].
pub(crate) fn shows(view: EntityId, inside: Vec<EntityId>, cx: &mut App) {
    if cx.try_global::<Inside>().and_then(|all| all.0.get(&view)) != Some(&inside) {
        cx.default_global::<Inside>().0.insert(view, inside);
    }
}

/// Whether `view` is a sheet, Settings or the page of `window`, or stands in one.
pub(crate) fn in_sight_in(view: EntityId, id: WindowId, cx: &App) -> bool {
    let inside = cx.try_global::<Inside>();
    let settings = cx
        .try_global::<Covered>()
        .and_then(|all| all.0.get(&id).copied());
    let page = settings.or_else(|| float::peeked(id, cx).or_else(|| pages::shown_in(id, cx)));
    let mut all = float::sheets(id, cx);
    all.extend(page);
    while let Some(one) = all.pop() {
        if one == view {
            return true;
        }
        all.extend(inside.and_then(|all| all.0.get(&one)).into_iter().flatten());
    }
    false
}

/// Whether `view` is a sheet, Settings or the page of a window, or stands in one.
pub(crate) fn in_sight(view: EntityId, cx: &App) -> bool {
    cx.windows()
        .iter()
        .any(|window| in_sight_in(view, window.window_id(), cx))
}

pub(crate) fn covered_in(id: WindowId, cx: &App) -> bool {
    cx.try_global::<Covered>()
        .is_some_and(|c| c.0.contains_key(&id))
}

pub(crate) fn covered(window: &Window, cx: &App) -> bool {
    covered_in(window.window_handle().window_id(), cx)
}

/// The windows with a workspace, the one last in front first.
pub(crate) fn mains(cx: &App) -> Vec<AnyWindowHandle> {
    let open = cx.windows();
    let handle = |id| open.iter().find(|w| w.window_id() == id).copied();
    let ids = workspace::windows(cx);
    ids.into_iter().filter_map(handle).collect()
}

/// The window at hand, or without one the one last in front.
pub fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    let (all, id) = (mains(cx), workspace::window(cx));
    let here = all.iter().find(|w| Some(w.window_id()) == id);
    let bare = || {
        let ask = cx.try_global::<AskWindowHook>().and_then(|h| (h.0)(cx));
        cx.windows()
            .into_iter()
            .find(|w| Some(w.window_id()) != ask && w.downcast::<Root>().is_some())
    };
    here.or(all.first()).copied().or_else(bare)
}

/// The window that has `scope`, when it is not the one at hand.
pub(crate) fn elsewhere(scope: &ScopeId, cx: &App) -> Option<AnyWindowHandle> {
    let id = Workspace::window_of(scope, cx).filter(|id| Some(*id) != workspace::window(cx))?;
    mains(cx).into_iter().find(|w| w.window_id() == id)
}

/// Brings `to` forward and does `act` in it.
pub(crate) fn go_to(
    to: AnyWindowHandle,
    act: impl FnOnce(&mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    cx.defer(move |cx| {
        let go = |_, window: &mut Window, cx: &mut App| {
            window.activate_window();
            act(window, cx);
        };
        to.update(cx, go).ok();
    });
}

/// Whether the person is in one of them.
pub(crate) fn main_active(cx: &mut App) -> bool {
    let active = |_, w: &mut Window, _: &mut App| w.is_window_active() && w.is_visible();
    let mut all = mains(cx).into_iter();
    all.any(|w| w.update(cx, active).unwrap_or(false))
}

pub(crate) fn active_view(cx: &App) -> Option<ShellView> {
    owned(cx).copied()
}

pub(crate) fn set_active_view(view: ShellView, cx: &mut App) {
    set_own(view, cx);
}

pub(crate) fn enter_session(window: &mut Window, cx: &mut App) {
    if let Some(c) = cx.try_global::<Controls>().copied() {
        (c.enter_session)(window, cx);
    }
}

type AskWindow = fn(&App) -> Option<WindowId>;

struct AskWindowHook(AskWindow);

impl Global for AskWindowHook {}

pub(crate) fn register_ask_window(cx: &mut App, ask: AskWindow) {
    cx.set_global(AskWindowHook(ask));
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
