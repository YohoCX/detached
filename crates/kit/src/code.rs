//! Code with highlighting and line numbers, to read or to edit.

mod card;
mod find;
mod indent;
mod log;

use std::{rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, App, Context, Edges, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, RenderOnce, SharedString, Styled, Window,
    accesskit::Role,
    base::{
        TestSupportExt,
        input::{Editor, InputAccessibility, InputEditorStyle},
    },
    div,
};

pub use gpui_kit::base::input::EditorState;

pub use card::{Card, Lines, card, lines};
pub use log::log;

use crate::controls::{edits, look};
use crate::theme::{colors, theme};
use crate::tokens::{self, height, space};
use crate::{caret, highlight};
use find::{Finder, found_in};
use indent::indent;

type FoldMark = Rc<dyn Fn(usize, bool) -> AnyElement>;

#[derive(IntoElement)]
pub struct Code {
    name: SharedString,
    state: Entity<EditorState>,
    editable: bool,
    fold_mark: Option<FoldMark>,
    finding: Option<&'static str>,
}

/// The text of `state`, as large as its place and only to read. `name` is what a screen reader calls
/// it; the language is the state's, by the name of a `highlight::Language`.
pub fn code(name: impl Into<SharedString>, state: &Entity<EditorState>) -> Code {
    Code {
        name: name.into(),
        state: state.clone(),
        editable: false,
        fold_mark: None,
        finding: None,
    }
}

impl Code {
    pub fn editable(mut self, editable: bool) -> Self {
        self.editable = editable;
        self
    }

    /// Comes up with the bar that finds words, for the gallery.
    pub(crate) fn finding(mut self, words: &'static str) -> Self {
        self.finding = Some(words);
        self
    }

    /// Draws what folds lines on a press, from its number among those in view and whether they are
    /// folded now.
    pub fn fold_mark<E: IntoElement>(mut self, draw: impl Fn(usize, bool) -> E + 'static) -> Self {
        self.fold_mark = Some(Rc::new(move |ix, folded| {
            draw(ix, folded).into_any_element()
        }));
        self
    }
}

impl RenderOnce for Code {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let role = InputAccessibility::new(Some(Role::MultilineTextInput));
        let id = self.state.entity_id();
        let indented = window.use_keyed_state(("indented", id), cx, |_, _| false);
        // Once, as the first text may come later than the editor.
        let is_new = !indented.read(cx) && self.state.read(cx).text().len() > 0;
        if is_new {
            indented.write(cx, true);
        }
        self.state.update(cx, |state, cx| {
            state.ensure_highlighter_factory(highlight::factory());
            state.set_accessibility(role.with_label(Some(self.name)));
            state.set_editor_paddings(Edges::all(space::SM));
            state.set_readonly(!self.editable, cx);
            if is_new {
                state.set_tab_size(indent(state.text()), cx);
            }
        });
        let style = InputEditorStyle {
            highlight_styles: Arc::new(highlight::Colors::of(c)),
            editor_active_line: self.editable.then_some(c.card),
            editor_gutter_background: Some(c.code),
            fold_icon_renderer: self.fold_mark,
            ..look(c, c.code)
        };
        let editor = Editor::new(&self.state);
        let typed = self.state.clone();
        let text = caret::around(&self.state, editor, style, caret::GLIDE, window, cx)
            .size_full()
            .capture_key_down(move |event, window, cx| {
                if typed.update(cx, |state, cx| wrap(state, event, window, cx)) {
                    cx.stop_propagation();
                }
            });
        let text = edits(&self.state, text, window, cx).size_full();
        let finder = window.use_keyed_state(("finder", id), cx, |window, cx| {
            Finder::new(&self.state, self.finding.map(Into::into), window, cx)
        });
        div()
            .id(("code", id))
            .test_support()
            .size_full()
            .bg(c.code)
            .text_color(c.t1)
            .font_family(theme(cx).mono.clone())
            .text_size(tokens::text::code())
            .line_height(height::line())
            .child(found_in(&finder, text, self.editable, window, cx))
    }
}

/// Puts a typed bracket or quote around the selection, which the editor would replace with it.
fn wrap(
    state: &mut EditorState,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) -> bool {
    let range = state.selected_range();
    let open = event.keystroke.key_char.as_deref().unwrap_or_default();
    let close = highlight::closing(&state.language_name(), open);
    let Some(close) = close.filter(|_| state.is_editable() && !range.is_empty()) else {
        return false;
    };
    let text = format!("{open}{}{close}", state.selected_text());
    // Of several selections this leaves the last one.
    state.set_selected_range(range.clone(), cx);
    state.replace(text, window, cx);
    state.set_selected_range(range.start + open.len()..range.end + open.len(), cx);
    true
}

#[cfg(test)]
mod tests;
