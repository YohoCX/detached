//! Code with highlighting and line numbers, to read or to edit.

use std::{rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, App, Context, Edges, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, RenderOnce, SharedString, Styled, Window,
    accesskit::Role,
    base::{
        TestSupportExt,
        input::{Editor, EditorState, InputAccessibility, InputEditorStyle},
    },
    div,
};

use crate::theme::{colors, theme};
use crate::tokens::{height, space, text};
use crate::{caret, highlight};

type FoldMark = Rc<dyn Fn(usize, bool) -> AnyElement>;

#[derive(IntoElement)]
pub struct Code {
    name: SharedString,
    state: Entity<EditorState>,
    editable: bool,
    fold_mark: Option<FoldMark>,
}

/// The text of `state`, as large as its place and only to read. `name` is what a screen reader calls
/// it; the language is the state's, by the name of a `highlight::Language`.
pub fn code(name: impl Into<SharedString>, state: &Entity<EditorState>) -> Code {
    Code {
        name: name.into(),
        state: state.clone(),
        editable: false,
        fold_mark: None,
    }
}

impl Code {
    pub fn editable(mut self, editable: bool) -> Self {
        self.editable = editable;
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
        self.state.update(cx, |state, cx| {
            state.ensure_highlighter_factory(highlight::factory());
            state.set_accessibility(role.with_label(Some(self.name)));
            state.set_editor_paddings(Edges::all(space::SM));
            state.set_readonly(!self.editable, cx);
        });
        let style = InputEditorStyle {
            foreground: c.ink,
            muted_foreground: c.dim,
            background: c.sheet,
            border: c.line(),
            selection: c.selection(),
            caret: c.ink,
            highlight_styles: Arc::new(highlight::Colors::of(c)),
            editor_active_line: self.editable.then_some(c.raised),
            editor_gutter_background: Some(c.sheet),
            fold_icon_renderer: self.fold_mark,
            ..Default::default()
        };
        let editor = Editor::new(&self.state);
        let typed = self.state.clone();
        let id = ("code", self.state.entity_id());
        div()
            .id(id)
            .test_support()
            .size_full()
            .bg(c.sheet)
            .text_color(c.ink)
            .font_family(theme(cx).mono.clone())
            .text_size(text::code())
            .line_height(height::line())
            .capture_key_down(move |event, window, cx| {
                if typed.update(cx, |state, cx| wrap(state, event, window, cx)) {
                    cx.stop_propagation();
                }
            })
            .child(caret::around(&self.state, editor, style, caret::GLIDE, window, cx).size_full())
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
