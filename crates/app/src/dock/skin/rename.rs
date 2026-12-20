//! Inline rename for terminal tabs (double-click, context menu, or `terminal.rename` action).

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, Entity, Focusable, Global, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Styled, Subscription, Window, div,
};
use kernel::doc::{Doc, TERMINAL_TITLE_MAX};
use ui::{TAB_TITLE, radius, theme};

use super::super::{DocTab, panes};
use crate::actions::{self, Group, Registration};

struct RenameState {
    tab: Entity<DocTab>,
    input: Entity<InputState>,
    _sub: Subscription,
}

#[derive(Default)]
struct ActiveRename(Option<RenameState>);

impl Global for ActiveRename {}

/// Registers `terminal.rename` with the dock's action registrations.
pub(super) fn register(cx: &mut App) -> Registration {
    actions::register_with_context(
        cx,
        "terminal.rename",
        "Rename Terminal Tab",
        Group::View,
        |_, cx| active_terminal_tab(cx).is_some(),
        rename_active,
    )
}

pub(super) fn is_terminal_tab(tab: &Entity<DocTab>, cx: &App) -> bool {
    let tab = tab.read(cx);
    !tab.archived() && matches!(tab.doc, Doc::Terminal { .. })
}

fn active_terminal_tab(cx: &App) -> Option<Entity<DocTab>> {
    let area = super::super::current_area(cx)?;
    let tab = panes::focused_tab(area.read(cx), cx)?;
    is_terminal_tab(&tab, cx).then_some(tab)
}

fn rename_active(window: &mut Window, cx: &mut App) {
    if let Some(tab) = active_terminal_tab(cx) {
        start(tab, window, cx);
    }
}

pub(super) fn start(tab: Entity<DocTab>, window: &mut Window, cx: &mut App) {
    if !is_terminal_tab(&tab, cx) {
        return;
    }
    cx.default_global::<ActiveRename>().0 = None;
    let initial = match &tab.read(cx).doc {
        Doc::Terminal {
            title: Some(custom),
            ..
        } if !custom.is_empty() => custom.clone(),
        _ => tab.read(cx).title(cx).to_string(),
    };
    let input = cx.new(|cx| InputState::new(window, cx).default_value(initial));
    let sub = window.subscribe(&input, cx, |input, e: &InputEvent, window, cx| match e {
        InputEvent::Change => {
            let capped = {
                let value = input.read(cx).value();
                (value.chars().count() > TERMINAL_TITLE_MAX)
                    .then(|| value.chars().take(TERMINAL_TITLE_MAX).collect::<String>())
            };
            if let Some(capped) = capped {
                input.update(cx, |s, cx| s.set_value(capped, window, cx));
            }
        }
        InputEvent::PressEnter { .. } => {
            if let Some(tab) = commit(window, cx) {
                restore_focus(&tab, window, cx);
            }
        }
        InputEvent::Blur => {
            commit(window, cx);
        }
        _ => {}
    });
    cx.default_global::<ActiveRename>().0 = Some(RenameState {
        tab,
        input: input.clone(),
        _sub: sub,
    });
    input.update(cx, |s, cx| {
        s.focus(window, cx);
        s.select_all(window, cx);
    });
    window.refresh();
}

pub(super) fn commit(window: &mut Window, cx: &mut App) -> Option<Entity<DocTab>> {
    let state = cx.default_global::<ActiveRename>().0.take()?;
    let raw = state.input.read(cx).value().to_string();
    let changed = state.tab.update(cx, |t, cx| {
        let changed = t.doc.set_terminal_title(&raw);
        if changed {
            cx.notify();
        }
        changed
    });
    if changed {
        if let Some(area) = super::super::current_area(cx) {
            panes::changed(&area, cx);
        }
        super::super::save_current(cx);
    }
    window.refresh();
    Some(state.tab)
}

fn cancel(window: &mut Window, cx: &mut App) {
    let Some(state) = cx.default_global::<ActiveRename>().0.take() else {
        return;
    };
    restore_focus(&state.tab, window, cx);
    window.refresh();
}

fn restore_focus(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) {
    let focus = tab.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
    tab.update(cx, |t, cx| t.take_focus(window, cx));
}

pub(super) fn active_input(doc: Option<&Entity<DocTab>>, cx: &App) -> Option<Entity<InputState>> {
    let doc = doc?;
    let state = cx.try_global::<ActiveRename>()?.0.as_ref()?;
    (state.tab == *doc).then(|| state.input.clone())
}

pub(super) fn render_input(input: Entity<InputState>, cx: &App) -> AnyElement {
    let t = theme(cx);
    div()
        .id("tab.rename")
        .test_support()
        .w(TAB_TITLE)
        .capture_action(|_: &Escape, window, cx| {
            cancel(window, cx);
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(Input::new(&input).small().bg(t.input).rounded(radius::ITEM))
        .into_any_element()
}
