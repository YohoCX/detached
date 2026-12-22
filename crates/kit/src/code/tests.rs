use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, WindowOptions, base::input::EditorState, div, px,
    test::TestWindowExt,
};

use super::code;
use crate::highlight::{Language, Syntax};
use crate::stage::dress;
use crate::theme::colors;

struct Host {
    state: Entity<EditorState>,
    editable: bool,
    /// How many fold marks the last frame has.
    folds: Rc<Cell<usize>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let folds = self.folds.clone();
        let code = code("main.rs", &self.state)
            .editable(self.editable)
            .fold_mark(move |_, _| {
                folds.set(folds.get() + 1);
                div()
            });
        div().child(div().w(px(600.)).h(px(200.)).child(code))
    }
}

struct Stand {
    cx: VisualTestContext,
    state: Entity<EditorState>,
    folds: Rc<Cell<usize>>,
}

impl Stand {
    fn new(text: String, editable: bool, cx: &mut TestAppContext) -> Self {
        Self::of("rust", text, editable, cx)
    }

    /// Draws a text once, before anything ran in the background.
    fn of(tag: &'static str, text: String, editable: bool, cx: &mut TestAppContext) -> Self {
        cx.update(dress);
        let folds = Rc::default();
        let window = cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                let state = cx.new(|cx| {
                    let state = EditorState::new(window, cx).language(tag);
                    state.default_value(text)
                });
                let folds = Rc::clone(&folds);
                cx.new(|_| Host {
                    state,
                    editable,
                    folds,
                })
            })
            .unwrap()
        });
        let state = window.read_with(cx, |host, _| host.state.clone()).unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| {
            window.activate_window();
            state.update(cx, |state, cx| state.focus(window, cx));
        });
        let mut stand = Self { cx, state, folds };
        stand.draw();
        stand
    }

    fn draw(&mut self) {
        self.folds.set(0);
        self.cx.update(|window, cx| window.render_frame(cx));
    }

    fn text(&mut self) -> String {
        self.state
            .read_with(&self.cx, |state, _| state.text().to_string())
    }

    fn has_caret(&mut self) -> bool {
        self.cx.update(|window, cx| {
            let color = colors(cx).ink;
            let quads = window.painted_quads();
            let solid = quads.iter().filter_map(|quad| quad.background.as_solid());
            solid
                .into_iter()
                .any(|c| (c.h, c.s, c.l, c.a) == (color.h, color.s, color.l, color.a))
        })
    }
}

fn press(key: &str, stand: &mut Stand) {
    stand.cx.update(|window, cx| window.press(key, cx));
    stand.cx.run_until_parked();
    stand.draw();
}

#[gpui_kit::test]
fn only_editable_code_has_a_caret_and_takes_keys(cx: &mut TestAppContext) {
    let mut read = Stand::new("let a = 1;".into(), false, cx);
    press("x", &mut read);
    assert_eq!(
        (read.text().as_str(), read.has_caret()),
        ("let a = 1;", false)
    );
    let mut write = Stand::new("let a = 1;".into(), true, cx);
    press("backspace", &mut write);
    press("x", &mut write);
    assert!(write.has_caret());
    assert_eq!(write.text(), "xlet a = 1;");
}

#[gpui_kit::test]
fn a_long_file_is_drawn_before_it_is_parsed(cx: &mut TestAppContext) {
    let text = "fn a() {\n    b();\n    c();\n}\n\n".repeat(10_000);
    let mut stand = Stand::new(text, false, cx);
    assert_eq!(stand.folds.get(), 0, "nothing ran in the background");
    let height = stand
        .state
        .read_with(&stand.cx, |state, _| state.line_height());
    assert_eq!(height, Some(px(20.)));
    stand.cx.run_until_parked();
    stand.draw();
    assert!(stand.folds.get() > 1);
}

#[gpui_kit::test]
fn the_menu_of_code_only_to_read_changes_nothing(cx: &mut TestAppContext) {
    let mut acts = |editable| {
        let mut stand = Stand::new("let a = 1;".into(), editable, cx);
        press("shift-f10", &mut stand);
        let has = |act: &'static str| stand.cx.update(|w, _| w.try_find(act).is_some());
        ["Undo", "Redo", "Cut", "Copy", "Paste", "Select all"].map(has)
    };
    assert_eq!(acts(true), [true; 6]);
    assert_eq!(acts(false), [false, false, false, true, false, true]);
}

#[gpui_kit::test]
fn brackets_and_indent_follow_the_language(cx: &mut TestAppContext) {
    let mut typed = |tag, text: &str, keys: &[&str]| {
        // Compiles the grammar, without which strings are not told from code.
        Syntax::of(Language::of_tag(tag).unwrap(), "");
        let mut stand = Stand::of(tag, text.into(), true, cx);
        let end = text.len();
        let state = stand.state.clone();
        stand.cx.update(|_, cx| {
            state.update(cx, |state, cx| state.set_selected_range(end..end, cx));
        });
        for key in keys {
            press(key, &mut stand);
        }
        stand.text()
    };
    assert_eq!(typed("rust", "f", &["(", "1", ")", ";"]), "f(1);");
    assert_eq!(
        typed("rust", "  f", &["{", "enter", "a"]),
        "  f{\n    a\n  }"
    );
    assert_eq!(typed("rust", "// f", &["("]), "// f(");
    assert_eq!(
        typed("rust", "ab", &["shift-left", "shift-left", "\""]),
        "\"ab\""
    );
    assert_eq!(typed("json", "", &["("]), "(");
    assert_eq!(typed("python", "if a:", &["enter", "b"]), "if a:\n  b");
    assert_eq!(typed("rust", "if a:", &["enter", "b"]), "if a:\nb");
}
