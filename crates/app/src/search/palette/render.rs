//! The palette over the window and its keys.

use std::rc::Rc;

use gpui_kit::base::ElementExt;
use gpui_kit::{
    Context, Focusable, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    Window, div, prelude::FluentBuilder,
};
use kit::controls::field;
use kit::input::{Enter, Escape, MoveDown, MoveUp};
use kit::patterns::palette;

use super::{
    AttachExternalDoc, HandoverPlaces, Item, Mode, NextGroup, Palette, PaletteMoveDown,
    PaletteMoveUp, PrevGroup, Row, RowMenu, close, scope,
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
    fn nothing(&self, mode: Mode, typed: bool) -> SharedString {
        match mode {
            Mode::Recent if self.recent_load.is_some() => "Loading…".into(),
            Mode::File | Mode::Recent if !typed => if self.recent_load.is_some() {
                "Loading…"
            } else {
                "No recent files"
            }
            .into(),
            Mode::File if self.file_load.is_some() => "Searching…".into(),
            Mode::File => self
                .file_error
                .as_deref()
                .map(|e| crate::util::first_line(e).to_owned().into())
                .unwrap_or_else(|| "Nothing found".into()),
            Mode::Session => match self.mr.as_ref().map(|mr| &mr.matches) {
                Some(None) => "Looking up the merge request…".into(),
                Some(Some(Err(e))) => crate::util::first_line(e).to_owned().into(),
                _ => "Nothing found".into(),
            },
            Mode::Everywhere
                if (!typed && self.recent_load.is_some())
                    || (typed
                        && (self.file_load.is_some()
                            || self.load.is_some()
                            || self.ext_docs_load.is_some())) =>
            {
                "Searching…".into()
            }
            _ if self.ext_docs_load.is_some() => "Searching…".into(),
            _ => "Nothing found".into(),
        }
    }

    fn repo_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let this = cx.entity();
        let scope = scope(cx);
        let pick = move |next, window: &mut Window, cx: &mut gpui_kit::App| {
            super::super::set_scope(next, cx);
            let input = this.read(cx).input.clone();
            input.update(cx, |s, cx| s.focus(window, cx));
        };
        repos::repo_menu("palette.repo", &scope, true, pick, cx)
    }

    fn handover_places(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        close(cx);
        crate::repos::open_places_sessions(query, window, cx);
    }

    /// The menu of the lit chat.
    fn row_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let lit = rows.get(self.lit(&rows, cx));
        if let Some(Item::Chat(_, _, chat)) = lit.map(|r| &r.item) {
            let at = self.spot.get().bottom_left();
            self.chat_menu(chat, at, window, cx);
        }
    }

    fn key_context(&self, mode: Mode, cx: &gpui_kit::App) -> &'static str {
        // Yield ctrl-p to file.goto in Go to File / Recent Files on Linux/Windows.
        let ctrl_p_opens = matches!(mode, Mode::File | Mode::Recent)
            && keymap::keystroke_for("file.goto", cx).as_deref() == Some("ctrl-p");
        match mode {
            Mode::Session => "Palette PaletteCtrlP SessionPalette",
            _ if ctrl_p_opens => "Palette PaletteGroups",
            _ => "Palette PaletteCtrlP PaletteGroups",
        }
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // hide on the closing frame before the global observer clears self.mode
        let Some(mode) = self.mode.filter(|_| super::mode(cx).is_some()) else {
            return div();
        };
        let rows = Rc::new(self.rows(window, cx));
        self.sel = self.lit(&rows, cx);
        let title = mode.title();
        let typed = !self.input.read(cx).value().trim().is_empty();
        let repos = (mode == Mode::File).then(|| self.repo_menu(cx)).flatten();
        let hint = hint(&rows, self.sel);
        let query = field("palette.query", &self.input, title);
        let face = palette("palette", title, query, |_, cx| close(cx)).hint(hint);
        let face = match repos {
            Some(repos) => face.end(repos),
            None => face,
        };
        let face = match rows.len() {
            0 => face.none("palette.empty", self.nothing(mode, typed)),
            count => {
                let numbers = numbered(&rows);
                let this = cx.weak_entity();
                face.rows("palette.list", count, &self.scroll, move |i, _, cx| {
                    let row = this.update(cx, |this, cx| {
                        let spot = (i == this.sel).then(|| this.spot.clone());
                        (
                            rows.get(i).map(|row| this.row(i, numbers[i], row, cx)),
                            spot,
                        )
                    });
                    let (row, spot) = row.unwrap_or_default();
                    div()
                        .children(row)
                        .when_some(spot, |d, spot| d.on_prepaint(move |at, _, _| spot.set(at)))
                })
            }
        };
        self.with_keys(mode, cx).child(face)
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
    fn with_keys(&self, mode: Mode, cx: &mut Context<Self>) -> gpui_kit::Div {
        div()
            .key_context(self.key_context(mode, cx))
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
            .when(mode == Mode::Tabs && super::super::held(cx), |d| {
                d.on_modifiers_changed(cx.listener(
                    |this, e: &gpui_kit::ModifiersChangedEvent, w, cx| {
                        if !e.modifiers.control {
                            this.choose(w, cx);
                        }
                    },
                ))
            })
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.input.focus_handle(cx).is_focused(window) {
                    close(cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                if this.input.focus_handle(cx).is_focused(window) {
                    this.choose(window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.input.focus_handle(cx).is_focused(window) {
                    this.step(-1, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.input.focus_handle(cx).is_focused(window) {
                    this.step(1, window, cx);
                    cx.stop_propagation();
                }
            }))
    }
}
