use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AppContext, Context, ElementId, Entity, Focusable, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, Styled, Task, TestAppContext, VisualTestContext, Window,
    WindowOptions,
    base::{
        input::{EditorState, Rope},
        test_support::texts,
    },
    div, point, px,
    test::TestWindowExt,
};

use super::{
    ColorSpan, Mark, Notes, ProblemNote, Word, Words, code, indent::indent, plugin::RETURNED,
};
use crate::highlight::{Language, Syntax};
use crate::stage::{FIND, dress};
use crate::theme::colors;
use crate::tokens::{HAIR, MENU, height};

const UNDO: &str = match cfg!(target_os = "macos") {
    true => "cmd-z",
    false => "ctrl-z",
};

struct Host {
    state: Entity<EditorState>,
    editable: bool,
    /// How many fold marks the last frame has.
    folds: Rc<Cell<usize>>,
    words: Option<Words>,
    notes: Option<Rc<Notes>>,
    place: &'static str,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let folds = self.folds.clone();
        let mut view = code("main.rs", &self.state)
            .editable(self.editable)
            .notes(self.notes.clone())
            .fold_mark(move |_, _| {
                folds.set(folds.get() + 1);
                div()
            });
        if let Some(ask) = &self.words {
            view = view.words(ask.clone());
        }
        let place = div().id(self.place).w(px(600.)).h(px(200.));
        div().child(place.child(view))
    }
}

struct Stand {
    cx: VisualTestContext,
    host: Entity<Host>,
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
        let mut host = None;
        let window = cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                let state = cx.new(|cx| {
                    let state = EditorState::new(window, cx).language(tag);
                    state.default_value(text)
                });
                let folds = Rc::clone(&folds);
                let view = cx.new(|_| Host {
                    state,
                    editable,
                    folds,
                    words: None,
                    notes: None,
                    place: "here",
                });
                host = Some(view.clone());
                view
            })
            .unwrap()
        });
        let host = host.unwrap();
        let state = window.read_with(cx, |host, _| host.state.clone()).unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| {
            window.activate_window();
            state.update(cx, |state, cx| state.focus(window, cx));
        });
        let mut stand = Self {
            cx,
            host,
            state,
            folds,
        };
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
            let color = colors(cx).t1;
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
    assert_eq!(height, Some(px(21.)));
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

    fn click(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.cx.update(|window, cx| window.click(id, cx));
        self.cx.run_until_parked();
        self.draw();
    }

    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        let id = id.into();
        self.cx.update(|window, _| window.try_find(id).is_some())
    }

    fn clear(&mut self) {
        let state = self.state.clone();
        self.cx.update(|window, cx| {
            state.update(cx, |state, cx| state.set_value("", window, cx));
        });
        self.cx.run_until_parked();
        self.draw();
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

#[gpui_kit::test]
fn words_menu_replaces_prefix_walks_scrolls_and_removes_provider(cx: &mut TestAppContext) {
    let mut stand = Stand::of("text", String::new(), true, cx);
    let ask: Words = Rc::new(|text, _, _, _, _| {
        let list = match text.as_str() {
            "Content-Ty" => vec![
                Word {
                    label: "Content-Type".into(),
                    insert: "Content-Type: ".into(),
                    about: Some("header".into()),
                },
                Word {
                    label: "Cookie".into(),
                    insert: "Cookie: ".into(),
                    about: Some("header".into()),
                },
            ],
            "{{ho" => vec![Word {
                label: "HOST".into(),
                insert: "HOST}}".into(),
                about: Some("environment".into()),
            }],
            "po" => vec![Word {
                label: "POST".into(),
                insert: "POST ".into(),
                about: Some("method".into()),
            }],
            "" => (0..10)
                .map(|n| Word {
                    label: format!("item-{n}").into(),
                    insert: format!("item-{n}").into(),
                    about: Some(format!("about-{n}").into()),
                })
                .collect(),
            _ => Vec::new(),
        };
        Task::ready(list)
    });
    let host = stand.host.clone();
    stand.cx.update(|_, cx| {
        host.update(cx, |h, cx| {
            h.words = Some(ask);
            cx.notify();
        });
    });
    stand.draw();

    // Case-insensitive prefix replacement and Enter insertion.
    stand.write("Content-Ty");
    assert!(stand.shows("code.words"));
    assert!(stand.shows(("code.word", 0_usize)));
    assert!(stand.says("header"));
    press("enter", &mut stand);
    assert!(!stand.shows("code.words"));
    assert_eq!(stand.text(), "Content-Type: ");

    // Prefix keeps `{{` and Tab inserts.
    stand.clear();
    stand.write("{{ho");
    assert!(stand.shows("code.words"));
    press("tab", &mut stand);
    assert!(!stand.shows("code.words"));
    assert_eq!(stand.text(), "{{HOST}}");

    // Escape closes the menu only; next Enter inserts a newline.
    stand.clear();
    stand.write("po");
    assert!(stand.shows("code.words"));
    press("escape", &mut stand);
    assert!(!stand.shows("code.words"));
    press("enter", &mut stand);
    assert_eq!(stand.text(), "po\n");

    // Ctrl+Space opens on empty line, caps at 8 rows, Up/Down wraps, click inserts.
    stand.clear();
    press("ctrl-space", &mut stand);
    assert!(stand.shows("code.words"));
    let max_h = height::menu_row() * 8. + MENU * 2. + HAIR * 2.;
    let menu_h = stand
        .cx
        .update(|w, _| w.find("code.words").bounds().size.height);
    assert!(menu_h <= max_h + px(1.), "{menu_h:?} > {max_h:?}");
    press("down", &mut stand);
    assert_eq!(
        stand
            .cx
            .update(|w, _| w.find(("code.word", 1_usize)).selected()),
        Some(true)
    );
    press("up", &mut stand);
    press("up", &mut stand);
    assert_eq!(
        stand
            .cx
            .update(|w, _| w.find(("code.word", 9_usize)).selected()),
        Some(true)
    );
    stand.click(("code.word", 8_usize));
    assert!(!stand.shows("code.words"));
    assert_eq!(stand.text(), "item-8");

    // Press outside closes the menu.
    stand.clear();
    press("ctrl-space", &mut stand);
    assert!(stand.shows("code.words"));
    let outside = stand
        .cx
        .update(|w, _| w.find("code.words").bounds().bottom_right() + point(px(20.), px(20.)));
    stand
        .cx
        .simulate_mouse_down(outside, MouseButton::Left, Default::default());
    stand.cx.run_until_parked();
    stand.draw();
    assert!(!stand.shows("code.words"));

    // Multi-line paste does not trigger completions.
    stand.clear();
    stand.write("po\npo");
    assert!(!stand.shows("code.words"));

    // Taking `words` away removes the provider.
    stand.clear();
    stand.cx.update(|_, cx| {
        host.update(cx, |h, cx| {
            h.words = None;
            cx.notify();
        });
    });
    stand.draw();
    stand.write("po");
    assert!(!stand.shows("code.words"));
}

fn note(stand: &mut Stand, place: &'static str, notes: Notes) {
    stand.host.update(&mut stand.cx, |host, cx| {
        (host.place, host.notes) = (place, Some(notes.into()));
        cx.notify();
    });
    stand.draw();
    stand.draw();
}

#[gpui_kit::test]
fn colors_that_come_after_the_editor_moved_are_shown(cx: &mut TestAppContext) {
    let mut stand = Stand::new("GET /".into(), false, cx);
    let get = ColorSpan {
        line: 1,
        start: 0,
        end: 3,
        token: "keyword",
    };
    let notes = Notes {
        colors: vec![get],
        ..Notes::default()
    };
    note(&mut stand, "there", notes);
    let keyword = stand.cx.update(|_, cx| colors(cx).kw);
    assert_eq!(RETURNED.take().first(), Some(&(0..3, keyword.into())));
}

#[gpui_kit::test]
fn a_problem_underlines_its_words_and_paints_no_block(cx: &mut TestAppContext) {
    let mut stand = Stand::new("  get {{host}}  \nlet a = 1;".into(), false, cx);
    let problem = |line, chars, error| ProblemNote {
        line,
        chars,
        error,
        message: "Not set".into(),
    };
    let quads = |stand: &mut Stand| stand.cx.update(|window, _| window.painted_quads().len());
    let before = quads(&mut stand);
    let notes = Notes {
        problems: vec![problem(1, Some(6..14), true), problem(2, None, false)],
        ..Notes::default()
    };
    note(&mut stand, "here", notes);
    assert_eq!(quads(&mut stand), before);
    stand.cx.update(|window, cx| {
        let (c, lines) = (colors(cx), window.painted_underlines());
        let width = |color| {
            let of = lines.iter().filter(|line| line.color == color);
            of.map(|line| line.bounds.size.width.as_f32()).sum::<f32>()
        };
        let (host, line) = (width(c.bad), width(c.wait));
        assert!(host > 0. && line > host, "{host} and {line}");
        assert!(lines.iter().all(|line| line.wavy == false.into()));
    });
}

#[gpui_kit::test]
fn a_mark_on_a_problem_line_shows_its_problem_in_its_tip(cx: &mut TestAppContext) {
    let mut stand = Stand::new(
        "GET https://{{host}}/api\nGET https://example.test\n".into(),
        true,
        cx,
    );
    let notes = Notes {
        marks: vec![
            Mark {
                line: 1,
                title: "GET api".into(),
            },
            Mark {
                line: 2,
                title: "GET ok".into(),
            },
        ],
        problems: vec![
            ProblemNote {
                line: 1,
                chars: Some(12..20),
                error: true,
                message: "Unknown variable: host".into(),
            },
            ProblemNote {
                line: 1,
                chars: None,
                error: false,
                message: "Check scheme".into(),
            },
        ],
        ..Notes::default()
    };
    note(&mut stand, "here", notes);
    let want = "GET api\nUnknown variable: host\nCheck scheme";
    stand.cx.update(|window, _| {
        assert_eq!(window.find("code.mark.1").label(), Some("GET api"));
        assert_eq!(window.find("code.mark.1").description(), Some(want));
        assert_eq!(window.find("code.mark.2").description(), None);
        assert!(window.try_find("code.problem.1").is_none());
    });
    // Let window activation finish before hovering, or it resets the pointer to (0, 0).
    stand.cx.run_until_parked();
    stand.draw();
    stand
        .cx
        .update(|window, cx| window.hover("code.mark.1", cx));
    stand.cx.run_until_parked();
    let delay = std::time::Duration::from_secs(1);
    stand.cx.executor().advance_clock(delay);
    stand.cx.run_until_parked();
    stand.draw();
    stand.draw();
    assert!(stand.says(want));
}

#[gpui_kit::test]
fn a_file_stands_on_the_ground_of_its_page(cx: &mut TestAppContext) {
    let mut stand = Stand::new("let a = 1;".into(), false, cx);
    stand.cx.update(|window, cx| {
        let quads = window.painted_quads();
        let mut solid = quads.iter().filter_map(|quad| quad.background.as_solid());
        assert!(solid.all(|color| color != colors(cx).code));
    });
}

#[gpui_kit::test]
fn stale_matches_are_not_shown_stepped_or_replaced_while_searching(cx: &mut TestAppContext) {
    let mut stand = Stand::new("alpha alpha\nalphabeta\n".into(), true, cx);
    press(FIND, &mut stand);
    stand.write("alpha");
    assert!(stand.says("1 of 3"));

    // Enter comes before the search is over.
    stand.cx.update(|window, cx| {
        window.input("b", cx);
        window.press("enter", cx);
    });
    stand.draw();
    assert!(stand.says("Searching…"));
    assert_eq!(stand.selected().0, 0..5);
    stand.cx.run_until_parked();
    stand.draw();
    assert!(stand.says("1 of 1"));
    assert_eq!(stand.selected().0, 12..18);

    let state = stand.state.clone();
    stand.cx.update(|window, cx| {
        let text = "aa alphab bb alphab";
        state.update(cx, |state, cx| state.set_value(text, window, cx));
    });
    stand.draw();
    stand
        .cx
        .update(|window, cx| window.press("shift-enter", cx));
    stand.cx.run_until_parked();
    stand.draw();
    assert_eq!(stand.selected().0, 13..19);
}

#[gpui_kit::test]
fn log_list_starts_at_the_end_follows_growth_and_pauses_on_scroll_up(cx: &mut TestAppContext) {
    use super::LogList;
    use crate::TestTextExt;
    use gpui_kit::{ScrollDelta, ScrollEvent, SharedString};

    struct LogHost {
        lines: Vec<String>,
        list: LogList,
    }

    impl Render for LogHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.list.sync(self.lines.len());
            let line = cx.processor(|this, ix: usize, _, _| {
                let text = SharedString::from(this.lines[ix].clone());
                div().h(height::line()).child(text.clone().test_text(text))
            });
            div()
                .id("log.host")
                .flex()
                .flex_col()
                .w(px(400.))
                .h(px(140.))
                .child(self.list.view("log.list", (self.lines.len(), 0), line, cx))
        }
    }

    cx.update(dress);
    let mut host = None;
    let window = cx.update(|cx| {
        cx.open_window(WindowOptions::default(), |_, cx| {
            let view = cx.new(|_| LogHost {
                lines: (0..40).map(|i| format!("line-{i:02}")).collect(),
                list: LogList::new(),
            });
            host = Some(view.clone());
            view
        })
        .unwrap()
    });
    let host = host.unwrap();
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let draw = |vcx: &mut VisualTestContext| {
        vcx.update(|window, cx| window.render_frame(cx));
    };
    let shown = |vcx: &mut VisualTestContext, needle: &str| {
        vcx.update(|window, _| texts(window).iter().any(|t| t.text() == needle))
    };

    draw(&mut vcx);
    assert!(shown(&mut vcx, "line-39"));
    assert!(!shown(&mut vcx, "line-00"));
    assert!(host.read_with(&vcx, |h, _| h.list.following()));

    host.update(&mut vcx, |h, cx| {
        h.lines.push("line-40".into());
        cx.notify();
    });
    draw(&mut vcx);
    assert!(shown(&mut vcx, "line-40"));

    vcx.simulate_event(ScrollEvent {
        position: point(px(100.), px(70.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(300.))),
        ..Default::default()
    });
    draw(&mut vcx);
    assert!(!host.read_with(&vcx, |h, _| h.list.following()));
    host.update(&mut vcx, |h, cx| {
        h.lines.push("line-41".into());
        cx.notify();
    });
    draw(&mut vcx);
    assert!(!shown(&mut vcx, "line-41"));

    host.update(&mut vcx, |h, cx| {
        h.list.follow();
        cx.notify();
    });
    draw(&mut vcx);
    assert!(host.read_with(&vcx, |h, _| h.list.following()));
    assert!(shown(&mut vcx, "line-41"));
}
