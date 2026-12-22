use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, WindowOptions,
    base::{
        input::{EditorState, Rope},
        test_support::texts,
    },
    div, px,
    test::TestWindowExt,
};

use super::{code, indent::indent};
use crate::highlight::{Language, Syntax};
use crate::stage::{FIND, dress};
use crate::theme::colors;

const UNDO: &str = match cfg!(target_os = "macos") {
    true => "cmd-z",
    false => "ctrl-z",
};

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
        ["Undo", "Redo", "Cut", "Copy", "Paste", "Select all"].map(|act| stand.shows(act))
    };
    assert_eq!(acts(true), [true; 6]);
    assert_eq!(acts(false), [false, false, false, true, false, true]);
}

const NEXT: &str = match cfg!(target_os = "macos") {
    true => "cmd-g",
    false => "ctrl-g",
};

impl Stand {
    fn write(&mut self, text: &str) {
        self.cx.update(|window, cx| window.input(text, cx));
        self.cx.run_until_parked();
        self.draw();
    }

    fn click(&mut self, id: &'static str) {
        self.cx.update(|window, cx| window.click(id, cx));
        self.cx.run_until_parked();
        self.draw();
    }

    fn shows(&mut self, id: &'static str) -> bool {
        self.cx.update(|window, _| window.try_find(id).is_some())
    }

    fn says(&mut self, words: &str) -> bool {
        self.cx
            .update(|window, _| texts(window).iter().any(|text| text.text() == words))
    }

    fn selected(&mut self) -> (std::ops::Range<usize>, bool) {
        let state = self.state.clone();
        self.cx.update(|window, cx| {
            let has_keyboard = state.focus_handle(cx).is_focused(window);
            (state.read(cx).selected_range(), has_keyboard)
        })
    }
}

#[gpui_kit::test]
fn words_are_found_walked_and_left_with_the_keyboard(cx: &mut TestAppContext) {
    let mut stand = Stand::new("One\none\ntwo ONE".into(), false, cx);
    press(FIND, &mut stand);
    stand.write("one");
    assert!(stand.says("1 of 3"));
    assert_eq!(stand.selected(), (0..3, false));
    press("enter", &mut stand);
    press(NEXT, &mut stand);
    assert!(stand.says("3 of 3"));
    press("enter", &mut stand);
    assert_eq!(stand.selected().0, 0..3, "around the end");
    press("shift-enter", &mut stand);
    assert_eq!(stand.selected().0, 12..15);
    stand.click("find.case");
    assert!(stand.says("1 of 1"));
    assert_eq!(stand.selected().0, 4..7);
    press("escape", &mut stand);
    assert_eq!(stand.selected(), (4..7, true));
    assert!(!stand.shows("find.words"));
    let state = stand.state.clone();
    stand
        .cx
        .update(|_, cx| state.update(cx, |state, cx| state.set_selected_range(8..11, cx)));
    press(FIND, &mut stand);
    assert!(stand.says("1 of 1"), "the selected words are looked for");
    assert!(!stand.shows("find.replaces"), "it is only to read");
    stand.write("zz");
    assert!(stand.says("Not found"));
}

#[gpui_kit::test]
fn words_are_replaced_one_by_one_or_all_at_once(cx: &mut TestAppContext) {
    let mut stand = Stand::new("a.b a.b axb a.b".into(), true, cx);
    press(FIND, &mut stand);
    stand.write("a.b");
    assert!(stand.says("1 of 3"));
    stand.click("find.replaces");
    stand.click("find.with");
    stand.write("$0a.b");
    press("enter", &mut stand);
    assert_eq!(stand.text(), "$0a.b a.b axb a.b");
    assert!(stand.says("2 of 3"));
    assert_eq!(stand.selected().0, 6..9, "past what was put in");
    stand.click("find.all");
    assert_eq!(stand.text(), "$0$0a.b $0a.b axb $0a.b");
    let undo = |state: &mut EditorState, window: &mut Window, cx: &mut Context<_>| {
        state.focus(window, cx);
    };
    let state = stand.state.clone();
    stand
        .cx
        .update(|window, cx| state.update(cx, |state, cx| undo(state, window, cx)));
    press(UNDO, &mut stand);
    assert_eq!(stand.text(), "$0a.b a.b axb a.b", "in one step");
}

#[gpui_kit::test]
fn a_long_text_is_searched_in_the_background(cx: &mut TestAppContext) {
    let mut stand = Stand::new("fn a() {}\n".repeat(50_000), true, cx);
    press(FIND, &mut stand);
    stand.cx.update(|window, cx| window.input("fn", cx));
    stand.draw();
    assert!(!stand.says("1 of 50000"));
    stand.cx.run_until_parked();
    stand.draw();
    assert!(stand.says("1 of 50000"));
    press("shift-enter", &mut stand);
    assert_eq!(stand.selected().0.start, 499_990);
    let state = stand.state.clone();
    let edit = |state: &mut EditorState, window: &mut Window, cx: &mut Context<_>| {
        state.set_value("fn", window, cx);
    };
    stand
        .cx
        .update(|window, cx| state.update(cx, |state, cx| edit(state, window, cx)));
    stand.cx.run_until_parked();
    stand.draw();
    assert!(stand.says("1 of 1"), "a new text is searched anew");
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
    assert_eq!(typed("python", "if a:", &["enter", "b"]), "if a:\n    b");
    assert_eq!(typed("rust", "if a:", &["enter", "b"]), "if a:\nb");
    let go = "f {\n\tg {\n\t}\n}\nh";
    assert_eq!(typed("go", go, &["{", "enter"]), format!("{go}{{\n\t\n}}"));
}

#[test]
fn the_indent_is_the_one_most_lines_go_in_by() {
    let of = |text: &str| {
        let tab = indent(&Rope::from(text));
        (tab.tab_size, tab.hard_tabs)
    };
    assert_eq!(of("a\n  b\n    c\n  d"), (2, false));
    assert_eq!(
        of("/**\n * a\n */\nb\n    c\n        d\n\n    e"),
        (4, false)
    );
    assert_eq!(of("f(a,\n  b)\nc\n    d\ne\n    f"), (4, false));
    assert_eq!(of("a\n\tb"), (4, true));
    assert_eq!(of(""), (4, false));
}
