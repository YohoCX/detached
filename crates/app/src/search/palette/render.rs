//! The palette over the window and its keys.

use kernel::own::{own, owned};
use std::rc::Rc;

use gpui_kit::base::ElementExt;
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Window, div,
    prelude::FluentBuilder,
};
use kit::controls::field;
use kit::input::{Enter, Escape, MoveDown, MoveUp};
use kit::patterns::palette;

use super::items::resolve_sel;
use super::{
    AttachExternalDoc, HandoverPlaces, Item, Mode, NextGroup, Palette, PaletteMoveDown,
    PaletteMoveUp, PrevGroup, Row, RowMenu, Search, close, scope,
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
            Mode::File | Mode::Recent if !typed => "No recent files",
            Mode::Session if self.mr.as_ref().is_some_and(|mr| mr.matches.is_none()) => {
                "Looking up the merge request…"
            }
            _ if self.ext_docs_load.is_some() => "Searching…",
            _ => "Nothing found",
        }
    }

    fn repo_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let this = cx.entity();
        let scope = scope(cx);
        let pick = move |next, window: &mut Window, cx: &mut gpui_kit::App| {
            own::<Search>(cx).scope = next;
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
    pub(super) fn row_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let lit = rows.get(resolve_sel(&rows, self.sel));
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
        let Some(mode) = self.mode else {
            return div();
        };
        let rows = Rc::new(self.rows(window, cx));
        self.sel = resolve_sel(&rows, self.sel);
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
            .when(
                mode == Mode::Tabs && owned::<Search>(cx).is_some_and(|s| s.tab_release),
                |d| {
                    d.on_modifiers_changed(cx.listener(
                        |this, e: &gpui_kit::ModifiersChangedEvent, w, cx| {
                            if !e.modifiers.control {
                                this.choose(this.sel, w, cx);
                            }
                        },
                    ))
                },
            )
            .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                close(cx);
                cx.stop_propagation();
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
