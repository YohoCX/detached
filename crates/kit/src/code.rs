//! Code with highlighting and line numbers, to read or to edit.

use std::{rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, App, Edges, Entity, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, SharedString, Styled, Window,
    accesskit::Role,
    base::{
        TestSupportExt,
        input::{Editor, EditorState, InputAccessibility, InputEditorStyle},
    },
    div,
};

use crate::{caret, highlight};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Colors {
    pub code: highlight::Colors,
    pub text: Hsla,
    /// Line numbers.
    pub dim: Hsla,
    pub background: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
    /// The lines that show the indent.
    pub edge: Hsla,
    /// Behind the line with the caret.
    pub line: Hsla,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Metrics {
    pub font: SharedString,
    pub text: Pixels,
    pub line: Pixels,
    /// Between the text and what is beside it.
    pub gap: Pixels,
}

type FoldMark = Rc<dyn Fn(usize, bool) -> AnyElement>;

#[derive(IntoElement)]
pub struct Code {
    name: SharedString,
    state: Entity<EditorState>,
    colors: Colors,
    metrics: Metrics,
    editable: bool,
    fold_mark: Option<FoldMark>,
}

/// The text of `state`, as large as its place and only to read. `name` is what a screen reader calls
/// it; the language is the state's, by the name of a `highlight::Language`.
pub fn code(
    name: impl Into<SharedString>,
    state: &Entity<EditorState>,
    colors: Colors,
    metrics: Metrics,
) -> Code {
    Code {
        name: name.into(),
        state: state.clone(),
        colors,
        metrics,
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
        let Colors {
            code,
            text,
            dim,
            background,
            selection,
            caret,
            edge,
            line,
        } = self.colors;
        let role = InputAccessibility::new(Some(Role::MultilineTextInput));
        self.state.update(cx, |state, cx| {
            state.ensure_highlighter_factory(highlight::factory());
            state.set_accessibility(role.with_label(Some(self.name)));
            state.set_editor_paddings(Edges::all(self.metrics.gap));
            state.set_readonly(!self.editable, cx);
        });
        let style = InputEditorStyle {
            foreground: text,
            muted_foreground: dim,
            background,
            border: edge,
            selection,
            caret,
            highlight_styles: Arc::new(code),
            editor_active_line: Some(line),
            editor_gutter_background: Some(background),
            fold_icon_renderer: self.fold_mark,
            ..Default::default()
        };
        let editor = Editor::new(&self.state);
        let id = ("code", self.state.entity_id());
        div()
            .id(id)
            .test_support()
            .size_full()
            .bg(background)
            .text_color(text)
            .font_family(self.metrics.font)
            .text_size(self.metrics.text)
            .line_height(self.metrics.line)
            .child(caret::around(&self.state, editor, style, caret::GLIDE, window, cx).size_full())
    }
}

#[cfg(test)]
mod tests;
