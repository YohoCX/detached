//! The palette over the window and its keys.

use std::rc::Rc;

use gpui_kit::base::input::{Backspace, Enter, Escape, MoveDown, MoveLeft, MoveUp};
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Window, div,
    prelude::FluentBuilder,
};
use kernel::workspace::Workspace;
use kit::controls::{button, field};
use kit::patterns::palette;

use super::items::{history_session, resolve_sel, session_name};
use super::{
    AttachExternalDoc, HandoverPlaces, Item, Mode, NextGroup, Palette, PaletteMoveDown,
    PaletteMoveUp, PrevGroup, Row, RowMenu, Search, close,
};
use crate::actions;
use crate::keymap;
use crate::repos;

fn hint(rows: &[Row], sel: usize) -> Option<&'static str> {
    match rows.get(sel)?.item {
        Item::Action(_, reason) => reason,
        Item::ExternalDoc(_) => Some("Enter to open · Alt+Enter to attach to chat"),
        _ => None,
    }
}

impl Palette {
    fn nothing(&self, mode: Mode, typed: bool) -> &'static str {
        match mode {
            Mode::Everywhere if !typed => "Type to find missions, actions, files and branches",
            Mode::File | Mode::Recent if !typed => "No recent files",
            Mode::Session if self.mr.as_ref().is_some_and(|mr| mr.matches.is_none()) => {
                "Looking up the merge request…"
            }
            _ => "Nothing found",
        }
    }

    fn repo_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let this = cx.entity();
        let scope = cx.global::<Search>().scope.clone();
        let pick = move |next, window: &mut Window, cx: &mut gpui_kit::App| {
            cx.global_mut::<Search>().scope = next;
            let input = this.read(cx).input.clone();
            input.update(cx, |s, cx| s.focus(window, cx));
        };
        repos::repo_menu("palette.repo", &scope, true, pick, cx)
    }

    fn handover_places(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        let trigger = self.return_focus.take().and_then(|f| f.upgrade());
        close(cx);
        if let Some(trigger) = trigger {
            window.focus(&trigger, cx);
        }
        crate::repos::open_places_sessions(query, window, cx);
    }

    /// The menu of the lit chat.
    fn row_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let lit = rows.get(resolve_sel(&rows, self.sel));
        if let Some(Item::Chat(_, _, chat)) = lit.map(|r| &r.item) {
            self.chat_menu(chat, window.mouse_position(), window, cx);
        }
    }

    fn key_context(&self, mode: Mode, scoped: bool, cx: &gpui_kit::App) -> &'static str {
        // Yield ctrl-p to file.goto in Go to File / Recent Files on Linux/Windows.
        let ctrl_p_opens = matches!(mode, Mode::File | Mode::Recent)
            && keymap::keystroke_for("file.goto", cx).as_deref() == Some("ctrl-p");
        match mode {
            Mode::Session if !scoped => "Palette PaletteCtrlP SessionPalette",
            _ if ctrl_p_opens => "Palette PaletteGroups",
            _ => "Palette PaletteCtrlP PaletteGroups",
        }
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(mode) = self.mode else {
            return div();
        };
        let scoped = self.in_chat_history(cx);
        if self.history_page.is_some() && self.history_chat(cx).is_none() {
            self.back_to_history(window, cx);
        }
        let rows = Rc::new(self.rows(window, cx));
        self.sel = resolve_sel(&rows, self.sel);
        if scoped && self.history_page.is_none() {
            self.restore_history_selection(&rows, cx);
        }
        let title = match history_session(cx) {
            Some(id) if scoped => format!("Chats of {}", session_name(id, Workspace::get(cx))),
            _ => mode.title().to_owned(),
        };
        let typed = !self.input.read(cx).value().trim().is_empty();
        let ends = match (&self.history_page, mode) {
            (Some(_), _) => Some(
                button("palette.back", "Back")
                    .quiet()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.back_to_history(window, cx);
                    }))
                    .into_any_element(),
            ),
            (None, Mode::File) => (self.repo_menu(cx)).map(IntoElement::into_any_element),
            _ => None,
        };
        let hint = (self.history_note(cx)).or_else(|| hint(&rows, self.sel).map(String::from));
        let query = field("palette.query", &self.input, title.clone());
        let face = palette("palette", title, query, |_, cx| close(cx)).hint(hint);
        let face = match ends {
            Some(end) => face.end(end),
            None => face,
        };
        let face = match rows.len() {
            0 => face.none("palette.empty", self.nothing(mode, typed)),
            count => {
                let numbers = numbered(&rows);
                let this = cx.weak_entity();
                face.rows("palette.list", count, &self.scroll, move |i, _, cx| {
                    let row = this.update(cx, |this, cx| {
                        rows.get(i).map(|row| this.row(i, numbers[i], row, cx))
                    });
                    div().children(row.ok().flatten())
                })
            }
        };
        self.with_keys(mode, scoped, cx).child(face)
    }
}

/// The place of each row among those that can be picked, or of a name among the names.
fn numbered(rows: &[Row]) -> Vec<usize> {
    let mut next = [0, 0];
    let mut number = |row: &Row| {
        let next = &mut next[usize::from(row.item.selectable())];
        *next += 1;
        *next - 1
    };
    rows.iter().map(&mut number).collect()
}

impl Palette {
    fn with_keys(&self, mode: Mode, scoped: bool, cx: &mut Context<Self>) -> gpui_kit::Div {
        div()
            .key_context(self.key_context(mode, scoped, cx))
            .on_action(cx.listener(|this, _: &HandoverPlaces, window, cx| {
                this.handover_places(window, cx);
            }))
            .on_action(cx.listener(|this, _: &PaletteMoveDown, w, cx| this.step(1, w, cx)))
            .on_action(cx.listener(|this, _: &PaletteMoveUp, w, cx| this.step(-1, w, cx)))
            .on_action(cx.listener(|this, _: &NextGroup, w, cx| this.step_group(false, w, cx)))
            .on_action(cx.listener(|this, _: &PrevGroup, w, cx| this.step_group(true, w, cx)))
            .on_action(cx.listener(|this, _: &RowMenu, w, cx| this.row_menu(w, cx)))
            .on_action(cx.listener(|this, _: &AttachExternalDoc, w, cx| {
                this.attach_selected_doc(w, cx);
            }))
            .capture_action(cx.listener(|this, jump: &actions::JumpRecent, w, cx| {
                this.jump(jump.0, w, cx);
                cx.stop_propagation();
            }))
            .when(mode == Mode::Tabs, |d| {
                d.on_modifiers_changed(cx.listener(
                    |this, e: &gpui_kit::ModifiersChangedEvent, w, cx| {
                        if !e.modifiers.control {
                            this.choose(this.sel, w, cx);
                        }
                    },
                ))
            })
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if !this.back_to_history(window, cx) {
                    close(cx);
                }
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Backspace, window, cx| {
                if this.input.read(cx).value().is_empty() && this.back_to_history(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveLeft, window, cx| {
                if this.input.read(cx).cursor() == 0 && this.back_to_history(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                let sel = resolve_sel(&this.rows(window, cx), this.sel);
                this.choose(sel, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, w, cx| {
                this.step(-1, w, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, w, cx| {
                this.step(1, w, cx);
                cx.stop_propagation();
            }))
    }
}
