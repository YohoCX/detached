//! Inline rename for terminal tabs (double-click, context menu, or `terminal.rename` action).

use gpui_kit::{
    AnyElement, App, AppContext, Entity, Focusable, Global, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Styled, Subscription, Window, div,
};
use kernel::doc::{Doc, TERMINAL_TITLE_MAX};
use kit::controls::{FieldEvent, FieldState, field};
use kit::input::Escape;
use kit::tokens::width;

use super::super::{DocTab, panes};
use crate::actions::{self, Group, Registration};

struct RenameState {
    tab: Entity<DocTab>,
    input: Entity<FieldState>,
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
    if let Some(tab) = super::super::terminals::active(cx)
        .filter(|_| super::super::terminal_open(cx))
        .filter(|t| is_terminal_tab(t, cx))
    {
        return Some(tab);
    }
    let area = super::super::current_area(cx)?;
    let tab = panes::focused_tab(area.read(cx), cx)?;
    is_terminal_tab(&tab, cx).then_some(tab)
}

fn rename_active(window: &mut Window, cx: &mut App) {
    if let Some(tab) = active_terminal_tab(cx) {
        start(tab, window, cx);
    }
}

pub(crate) fn start(tab: Entity<DocTab>, window: &mut Window, cx: &mut App) {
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
    let input = cx.new(|cx| FieldState::new(window, cx).default_value(initial));
    let sub = window.subscribe(&input, cx, |input, e: &FieldEvent, window, cx| match e {
        FieldEvent::Change => {
            let capped = {
                let value = input.read(cx).value();
                (value.chars().count() > TERMINAL_TITLE_MAX)
                    .then(|| value.chars().take(TERMINAL_TITLE_MAX).collect::<String>())
            };
            if let Some(capped) = capped {
                input.update(cx, |s, cx| s.set_value(capped, window, cx));
            }
        }
        FieldEvent::PressEnter { .. } => {
            if let Some(tab) = commit(window, cx) {
                restore_focus(&tab, window, cx);
            }
        }
        FieldEvent::Blur => {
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

pub(crate) fn commit(window: &mut Window, cx: &mut App) -> Option<Entity<DocTab>> {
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

pub(crate) fn active_input(doc: Option<&Entity<DocTab>>, cx: &App) -> Option<Entity<FieldState>> {
    let doc = doc?;
    let state = cx.try_global::<ActiveRename>()?.0.as_ref()?;
    (state.tab == *doc).then(|| state.input.clone())
}

pub(crate) fn render_input(input: &Entity<FieldState>) -> AnyElement {
    div()
        .w(width::tag())
        .capture_action(|_: &Escape, window, cx| {
            cancel(window, cx);
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(field("tab.rename", input, "Tab title").bare())
        .into_any_element()
}
