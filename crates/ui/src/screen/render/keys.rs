use gpui_kit::base::ObservedElement;
use gpui_kit::component::input::{
    Enter as InputEnter, MoveDown as InputMoveDown, MoveLeft as InputMoveLeft,
    MoveRight as InputMoveRight, MoveUp as InputMoveUp,
};
use gpui_kit::{Context, Div, InteractiveElement, KeyDownEvent, Stateful};

use super::super::view::{ScreenView, printable_char};
use super::super::{
    Back, Drill, DrillKey, Enter, MoveDown, MoveUp, NextSection, OpenTab, Pick, PrevSection,
    Primary, QuickLook, RowMenu, StartFilter,
};
use crate::overlay;

pub(super) fn wire_actions(
    el: ObservedElement<Stateful<Div>>,
    cx: &mut Context<ScreenView>,
) -> ObservedElement<Stateful<Div>> {
    el.on_action(cx.listener(|this, _: &MoveDown, _, cx| {
        this.move_by(1, cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|this, _: &MoveUp, _, cx| {
        this.move_by(-1, cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|this, _: &Enter, window, cx| {
        this.run_open(this.selected, window, cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|this, pick: &Pick, window, cx| {
        this.run_open(pick.0, window, cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|this, _: &QuickLook, window, cx| {
        this.run_peek(window, cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|this, _: &Drill, window, cx| {
        this.run_drill(window, cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|this, _: &DrillKey, window, cx| {
        if !this.run_screen_key("l", window, cx) && !this.run_drill(window, cx) {
            this.start_filter(Some("l".into()), window, cx);
        }
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|_, _: &Back, window, cx| {
        overlay::back(window, cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|this, _: &NextSection, _, cx| {
        this.step_section(1, cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|this, _: &PrevSection, _, cx| {
        this.step_section(-1, cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|this, _: &StartFilter, window, cx| {
        this.start_filter(None, window, cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|this, _: &OpenTab, window, cx| {
        if let Some((_, run)) = &this.screen.open_tab {
            let run = run.clone();
            let rows = this.current_rows(cx);
            let row = rows
                .get(this.selected.min(rows.len().saturating_sub(1)))
                .map(|item| &item.row);
            run(this.section, row, window, cx);
            cx.stop_propagation();
        }
    }))
    .on_action(cx.listener(|this, _: &Primary, window, cx| {
        if let Some((_, run)) = &this.screen.primary {
            let run = run.clone();
            run(window, cx);
            cx.stop_propagation();
        }
    }))
    .on_action(cx.listener(|this, _: &RowMenu, window, cx| {
        this.run_row_menu(window, cx);
        cx.stop_propagation();
    }))
}

pub(super) fn wire_keys(
    el: ObservedElement<Stateful<Div>>,
    cx: &mut Context<ScreenView>,
) -> ObservedElement<Stateful<Div>> {
    el.capture_action(cx.listener(|this, _: &InputMoveDown, window, cx| {
        if this.filter_focused(window, cx) {
            this.move_by(1, cx);
            cx.stop_propagation();
        }
    }))
    .capture_action(cx.listener(|this, _: &InputMoveUp, window, cx| {
        if this.filter_focused(window, cx) {
            this.move_by(-1, cx);
            cx.stop_propagation();
        }
    }))
    .capture_action(cx.listener(|this, _: &InputEnter, window, cx| {
        if this.filter_focused(window, cx) {
            this.run_open(this.selected, window, cx);
            cx.stop_propagation();
        }
    }))
    .capture_action(cx.listener(|this, _: &InputMoveRight, window, cx| {
        if this.filter_focused(window, cx) {
            let f = this.filter.read(cx);
            if f.cursor() >= f.value().len() {
                this.run_drill(window, cx);
                cx.stop_propagation();
            }
        }
    }))
    .capture_action(cx.listener(|this, _: &InputMoveLeft, window, cx| {
        if this.filter_focused(window, cx) && this.filter.read(cx).cursor() == 0 {
            overlay::back(window, cx);
            cx.stop_propagation();
        }
    }))
    .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
        if e.keystroke.key == "backspace"
            && !e.keystroke.modifiers.modified()
            && this.filter_focused(window, cx)
            && this.filter.read(cx).value().is_empty()
        {
            if this.list_mode() {
                window.focus(&this.list_focus, cx);
            } else {
                overlay::back(window, cx);
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }))
    .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
        let in_input = window.context_stack().iter().any(|c| c.contains("Input"));
        if in_input
            || overlay::of(window, cx).is_some_and(|o| o.read(cx).matches_trigger(&e.keystroke, cx))
        {
            return;
        }
        if !e.keystroke.modifiers.modified() && this.run_screen_key(&e.keystroke.key, window, cx) {
            cx.stop_propagation();
            return;
        }
        if let Some(ch) = printable_char(&e.keystroke) {
            this.start_filter(Some(ch), window, cx);
            cx.stop_propagation();
        }
    }))
}
