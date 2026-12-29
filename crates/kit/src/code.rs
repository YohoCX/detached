//! Code with highlighting and line numbers, to read or to edit.

mod card;
mod complete;
mod find;
mod indent;
mod log;
mod plugin;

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
    prelude::FluentBuilder,
    px, transparent_black,
};

pub use gpui_kit::base::input::EditorState;

pub use card::{Card, Lines, card, lines};
pub(crate) use complete::init;
pub use complete::{Word, Words};
pub use log::{LogList, log};
pub use plugin::{ColorSpan, Mark, Notes, ProblemNote};

use crate::controls::{Menu, More, edits, look};
use crate::theme::{colors, theme};
use crate::tokens::{self, height, space};
use crate::{caret, highlight};
use complete::WordsState;
use find::{Finder, found_in};
use indent::indent;
use plugin::{PluginLayer, RunHandler, gutter};

type FoldMark = Rc<dyn Fn(usize, bool) -> AnyElement>;

#[derive(IntoElement)]
pub struct Code {
    name: SharedString,
    state: Entity<EditorState>,
    editable: bool,
    open_find: bool,
    fold_mark: Option<FoldMark>,
    finding: Option<&'static str>,
    notes: Option<Rc<Notes>>,
    on_run: Option<RunHandler>,
    words: Option<Words>,
    menu: Option<More>,
    demo_words: Option<Vec<Word>>,
    file: SharedString,
}

/// The text of `state`, as large as its place, on the ground of that place and only to read. `name` is
/// what a screen reader calls it; the language is the state's, by the name of a `highlight::Language`.
pub fn code(name: impl Into<SharedString>, state: &Entity<EditorState>) -> Code {
    Code {
        name: name.into(),
        state: state.clone(),
        editable: false,
        open_find: false,
        fold_mark: None,
        finding: None,
        notes: None,
        on_run: None,
        words: None,
        menu: None,
        demo_words: None,
        file: SharedString::default(),
    }
}

impl Code {
    /// Which file the text is of: one editor may show many.
    pub fn file(mut self, file: impl Into<SharedString>) -> Self {
        self.file = file.into();
        self
    }

    pub fn editable(mut self, editable: bool) -> Self {
        self.editable = editable;
        self
    }

    /// Opens the bar that finds words and puts the keyboard in it.
    pub fn open_find(mut self, open: bool) -> Self {
        self.open_find = open;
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

    pub fn notes(mut self, notes: Option<Rc<Notes>>) -> Self {
        self.notes = notes;
        self
    }

    /// Runs the mark on a line.
    pub fn on_run(mut self, f: impl Fn(u32, &mut Window, &mut App) + 'static) -> Self {
        self.on_run = Some(Rc::new(f));
        self
    }

    /// Offers words to insert at the caret while editing.
    pub fn words(mut self, ask: Words) -> Self {
        self.words = Some(ask);
        self
    }

    /// Adds to the menu of the text.
    pub fn menu(mut self, more: impl Fn(Menu, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(more));
        self
    }

    /// Comes up with words to insert open, for the gallery.
    pub(crate) fn showing_words(mut self, words: Vec<Word>) -> Self {
        self.demo_words = Some(words);
        self
    }
}

impl RenderOnce for Code {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let role = InputAccessibility::new(Some(Role::MultilineTextInput));
        let id = self.state.entity_id();
        let indented = window.use_keyed_state(("indented", id), cx, |_, _| None);
        // Once for a file, as the first text may come later than the editor.
        let is_new =
            indented.read(cx).as_ref() != Some(&self.file) && self.state.read(cx).text().len() > 0;
        if is_new {
            indented.write(cx, Some(self.file.clone()));
        }
        PluginLayer::of(&self.state, cx).update(cx, |layer, cx| {
            layer.sync(&self.state, self.notes.as_ref(), cx);
        });
        let words = window.use_keyed_state(("code.words", id), cx, |_, cx| {
            WordsState::new(&self.state, cx)
        });
        words.update(cx, |words, cx| {
            words.sync(&self.state, self.editable, self.words, self.demo_words, cx);
        });
        self.state.update(cx, |state, cx| {
            state.ensure_highlighter_factory(highlight::factory());
            state.set_accessibility(role.with_label(Some(self.name)));
            state.set_editor_paddings(Edges::all(space::SM));
            state.set_readonly(!self.editable, cx);
            if is_new {
                state.set_tab_size(indent(state.text()), cx);
            }
        });
        // The base lays the line numbers over text that slides sideways.
        let numbers = match self.state.read(cx).scroll_offset().x < px(0.) {
            true => c.popover,
            false => transparent_black(),
        };
        let style = InputEditorStyle {
            foreground: c.plain(),
            highlight_styles: Arc::new(highlight::Colors::of(c)),
            editor_active_line: self.editable.then_some(c.hov),
            editor_gutter_background: Some(numbers),
            fold_icon_renderer: self.fold_mark,
            ..look(c, transparent_black())
        };
        let editor = Editor::new(&self.state);
        let typed = self.state.clone();
        let tab = words.clone();
        let open = words.read(cx).is_open();
        let text = caret::around(&self.state, editor, style, caret::GLIDE, window, cx)
            .size_full()
            .when(open, |d| d.key_context(complete::CONTEXT))
            .on_action(move |_: &complete::AcceptWord, window, cx| {
                tab.update(cx, |words, cx| {
                    words.accept_selected(window, cx);
                });
            })
            .capture_key_down(move |event, window, cx| {
                if typed.update(cx, |state, cx| wrap(state, event, window, cx)) {
                    cx.stop_propagation();
                }
            });
        let text = edits(&self.state, text, self.menu, window, cx).size_full();
        let finder = window.use_keyed_state(("finder", id), cx, |window, cx| {
            Finder::new(&self.state, self.finding.map(Into::into), window, cx)
        });
        if self.open_find {
            finder.update(cx, |finder, cx| finder.open(window, cx));
        }
        let gutter = (self.notes.as_ref())
            .and_then(|notes| gutter(&self.state, notes, self.on_run.as_ref(), cx));
        let editor_box = found_in(&finder, text, self.editable, window, cx);
        let content = match gutter {
            Some(strip) => div()
                .flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(strip)
                .child(div().flex_1().min_w_0().h_full().child(editor_box))
                .into_any_element(),
            None => editor_box.into_any_element(),
        };
        let menu = WordsState::draw(&words, &self.state, window, cx);
        div()
            .id(("code", id))
            .test_support()
            .relative()
            .size_full()
            .text_color(c.plain())
            .font_family(theme(cx).mono.clone())
            .text_size(tokens::text::code())
            .line_height(height::line())
            .child(content)
            .children(menu)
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
