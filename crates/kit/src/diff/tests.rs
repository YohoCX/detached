// Moved from gpui-component 0.9.0, the tests of `diff` (Apache-2.0, see `LICENSE-gpui-component.txt`).
use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    AppContext, Context, ElementId, Entity, Focusable, InteractiveElement, IntoElement, Modifiers,
    ParentElement, Pixels, Point, Render, ScrollDelta, Styled, TestAppContext, VisualTestContext,
    Window, WindowOptions,
    base::{TestSupportExt, TextSelectionLayer, test_support::texts},
    div, point, px,
    test::{ClickOptions, TestEventExt, TestWindowExt},
};

use super::{
    File, Line, Mode, Pressed, Side, State, diff,
    marks::changed_words,
    rows::{Row, rows},
    selection::word,
};
use crate::highlight::Language;
use crate::stage::{FIND, dress};

const PATCH: &str = "\
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,4 +1,5 @@
 one
-two words
-three
+two\twords here
+three!
+four
 end
@@ -10,2 +11,1 @@ fn far
-ten
 eleven
\\ No newline at end of file
";

fn file(patch: &str) -> File {
    File::parse(patch, Language::plain()).unwrap()
}

fn old(number: usize) -> Line {
    Line::new(Side::Old, number)
}

fn new(number: usize) -> Line {
    Line::new(Side::New, number)
}

fn number(line: Line) -> ElementId {
    let side = if line.side == Side::Old { "old" } else { "new" };
    (side, line.number).into()
}

/// Every line of a file replaced by another one.
fn replaced(count: usize, line: impl Fn(&str, usize) -> String) -> File {
    let side = |sign, word| (0..count).map(move |ix| (sign, word, ix));
    let mut patch = format!("@@ -1,{count} +1,{count} @@\n");
    for (sign, word, ix) in side('-', "old").chain(side('+', "new")) {
        patch += &format!("{sign}{}\n", line(word, ix));
    }
    file(&patch)
}

#[test]
fn a_patch_gives_both_texts_their_numbers_and_what_is_hidden() {
    let file = file(PATCH);
    let numbers = |side| {
        let lines = file.side(side).lines.iter();
        lines.map(|line| line.number).collect::<Vec<_>>()
    };
    assert_eq!(numbers(Side::Old), [1, 2, 3, 4, 10, 11]);
    assert_eq!(numbers(Side::New), [1, 2, 3, 4, 5, 11]);
    assert_eq!(
        file.side(Side::Old).source,
        "one\ntwo words\nthree\nend\nten\neleven"
    );
    assert_eq!(file.0.hunks[1].hidden, 5);
    assert_eq!(file.digits(), 2);
}

#[test]
fn one_column_has_the_deleted_lines_before_the_added_ones() {
    let file = file(PATCH);
    let shown = |mode| {
        let rows = rows(&file, mode);
        let at = |side, ix: Option<usize>| ix.map_or(0, |ix| file.at(side, ix).number);
        let numbers = rows.iter().map(|row| match row {
            Row::Hidden(count) => (*count, *count),
            Row::Code(pair, _) => (at(Side::Old, pair.old), at(Side::New, pair.new)),
        });
        numbers.collect::<Vec<_>>()
    };
    assert_eq!(
        shown(Mode::Split),
        [
            (1, 1),
            (2, 2),
            (3, 3),
            (0, 4),
            (4, 5),
            (5, 5),
            (10, 0),
            (11, 11)
        ]
    );
    assert_eq!(
        shown(Mode::Unified),
        [
            (1, 1),
            (2, 0),
            (3, 0),
            (0, 2),
            (0, 3),
            (0, 4),
            (4, 5),
            (5, 5),
            (10, 0),
            (11, 11)
        ]
    );
}

#[test]
fn a_line_says_how_it_ends_when_that_matters() {
    let file = file(
        "@@ -1,3 +1,3 @@\n-same\r\n-other\r\n-last\n+same\n+changed\n+last\n\\ No newline at end of file\n",
    );
    let ending = |side, ix| file.ending(side, ix, Some(ix));
    assert_eq!(ending(Side::Old, 0), Some("Ends with CRLF"));
    assert_eq!(ending(Side::New, 0), Some("Ends with LF"));
    assert_eq!(ending(Side::Old, 1), None);
    assert_eq!(ending(Side::Old, 2), None);
    assert_eq!(ending(Side::New, 2), Some("No newline at the end"));
    assert_eq!(file.line(Side::Old, 0).shown, "same");
}

#[test]
fn a_broken_patch_says_where() {
    let error = |patch: &str| {
        let error = File::parse(patch, Language::plain()).err().unwrap();
        (error.line, error.message)
    };
    assert_eq!(error("hello"), (1, "this is no patch"));
    assert_eq!(error("@@ -1 +x @@\n"), (1, "a hunk's header is broken"));
    assert_eq!(error("@@ -1,2 +1,2 @@\n one\n"), (3, "the hunk ends early"));
    assert_eq!(
        error("@@ -1 +1 @@\n one\n two\n"),
        (3, "more lines than the hunk says")
    );
    assert_eq!(
        error("@@ -1 +1 @@\n-a\n-b\n+c\n"),
        (3, "more lines than the hunk says")
    );
    let overlap = "@@ -5 +5 @@\n a\n@@ -5 +5 @@\n a\n";
    assert_eq!(error(overlap), (3, "hunks overlap or are out of order"));
    let two = "--- a\n+++ b\n@@ -1 +1 @@\n-a\n+b\n--- c\n+++ d\n@@ -1 +1 @@\n-a\n+b\n";
    assert_eq!(error(two), (6, "the patch has more than one file"));
    assert_eq!(
        error("@@@ -1 -1 +1 @@@\n"),
        (1, "a merge's combined diff is not supported")
    );
}

#[test]
fn unusual_patches_are_read() {
    assert!(file("").is_empty());
    assert!(file("diff --git a/a b/b\nrename from a\nrename to b\n").is_empty());
    let stripped = file("@@ -1,3 +1,3 @@\n a\n\n b\n");
    assert_eq!(stripped.side(Side::New).source, "a\n\nb\n");
    let dashes = file("@@ -1,2 +1,2 @@\n--- a\n-x\n+++ b\n+y\n");
    assert_eq!(dashes.side(Side::Old).source, "-- a\nx\n");
    let created = file("@@ -0,0 +1,2 @@\n+a\n+b\n");
    assert_eq!((created.0.hunks[0].hidden, created.0.pairs.len()), (0, 2));
    assert!(created.side(Side::Old).lines.is_empty());
}

#[test]
fn an_unchanged_text_is_on_both_sides() {
    for text in ["", "a\n", "a\r\n\nb"] {
        let file = File::unchanged(text, Language::plain());
        assert_eq!(file.side(Side::Old).source, text);
        assert_eq!(file.0.pairs.len(), text.lines().count());
        assert!(!file.0.has_changes);
    }
}

#[test]
fn a_tab_is_all_of_its_spaces() {
    let file = File::unchanged("\té\tx\n", Language::plain());
    let line = file.line(Side::New, 0);
    assert_eq!(line.shown, "    é   x");
    assert_eq!(
        [0, 3, 4, 6, 8, 9].map(|at| line.byte(at)),
        [0, 0, 1, 3, 3, 4]
    );
    assert_eq!(line.byte(line.shown.len()), 5);
    assert_eq!(
        [line.shown(1..3), line.shown(3..4), line.shown(4..5)],
        [4..6, 6..9, 9..10]
    );
}

#[test]
fn only_changed_words_are_marked() {
    let marked = |old: &str, new: &str| {
        let [before, after] = changed_words(old, new);
        let texts = |text: &str, runs: Vec<std::ops::Range<usize>>| {
            let runs = runs.into_iter().map(|run| text[run].to_owned());
            runs.collect::<Vec<_>>().join("|")
        };
        (texts(old, before), texts(new, after))
    };
    let pair = |old: &str, new: &str| (old.to_owned(), new.to_owned());
    assert_eq!(marked("let a = 1;", "let b = 2;"), pair("a|1", "b|2"));
    assert_eq!(
        marked("x one two y", "x three four y"),
        pair("one two", "three four")
    );
    assert_eq!(marked("all", "nothing(left)"), pair("", ""));
}

#[test]
fn a_double_click_takes_a_word_or_the_spaces() {
    assert_eq!(word("let été_2 = 1", 6), Some(4..11));
    assert_eq!(word("a   b", 2), Some(1..4));
    assert_eq!(word("a == b", 2), Some(2..3));
    assert_eq!(word("ab", 2), None);
}

const LINE: Pixels = px(21.);

struct Host {
    state: Entity<State>,
    note: Option<Line>,
    hovered: Rc<RefCell<Vec<Option<Line>>>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let hovered = self.hovered.clone();
        let mut diff = diff("The change", &self.state)
            .marker(|line, _, _| {
                let marker = div().id(("marker", line.number)).size_2().test_support();
                (line == new(1)).then(|| marker.into_any_element())
            })
            .on_hover(move |line, _, _| hovered.borrow_mut().push(line));
        if let Some(line) = self.note {
            diff = diff.note(line, |_, _| div().id("note").h(LINE * 2.).test_support());
        }
        div()
            .size_full()
            .child(TextSelectionLayer)
            .child(div().w(px(600.)).h(px(200.)).child(diff))
    }
}

struct Stand {
    cx: VisualTestContext,
    host: Entity<Host>,
    state: Entity<State>,
}

impl Stand {
    /// Shows a file; its colors are not ready yet.
    fn new(file: File, mode: Mode, cx: &mut TestAppContext) -> Self {
        cx.update(dress);
        let state = cx.new(|cx| State::new(mode, cx));
        let window = cx.update(|cx| {
            let host = |_: &mut Window, cx: &mut gpui_kit::App| {
                cx.new(|_| Host {
                    state: state.clone(),
                    note: None,
                    hovered: Rc::default(),
                })
            };
            cx.open_window(WindowOptions::default(), host).unwrap()
        });
        let host = window.root(cx).unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        cx.update(|_, cx| state.update(cx, |state, cx| state.set_file(file, cx)));
        let mut stand = Self { cx, host, state };
        stand.draw();
        stand
    }

    /// Twice, as the first frame measures for the next one.
    fn draw(&mut self) {
        self.act(|window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
        });
    }

    fn act<R>(&mut self, act: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R) -> R {
        self.cx.update(act)
    }

    fn read<R>(&mut self, read: impl FnOnce(&State, &gpui_kit::App) -> R) -> R {
        let state = self.state.clone();
        self.act(|_, cx| read(state.read(cx), cx))
    }

    fn change(&mut self, change: impl FnOnce(&mut State, &mut Context<State>)) {
        let state = self.state.clone();
        self.act(|_, cx| state.update(cx, change));
        self.draw();
    }

    fn click(&mut self, id: impl Into<ElementId>, options: ClickOptions) {
        self.act(|window, cx| window.click_with_options(id, options, cx));
        self.draw();
    }

    fn press(&mut self, key: &str) {
        self.act(|window, cx| window.press(key, cx));
        self.draw();
    }

    fn selected(&mut self) -> (Option<(Line, Line)>, String) {
        self.read(|state, cx| (state.selected_lines(), state.selected_text(cx)))
    }

    fn shows(&mut self, line: Line) -> bool {
        self.act(|window, _| window.try_find(super::view::id("text", line)).is_some())
    }

    /// Where the character `column` of a line starts.
    fn at(&mut self, line: Line, column: usize) -> Point<Pixels> {
        let bounds = self.act(|window, _| window.find(super::view::id("text", line)).bounds());
        let step = bounds.size.width / self.shown(line) as f32;
        bounds.origin + point(step * column as f32 + px(0.5), LINE / 2.)
    }

    fn shown(&mut self, line: Line) -> usize {
        self.read(|state, _| {
            let ix = state.file.index(line).unwrap();
            state.file.line(line.side, ix).shown.chars().count()
        })
    }
}

#[gpui_kit::test]
fn numbers_select_lines_and_shift_extends_on_one_side(cx: &mut TestAppContext) {
    let mut stand = Stand::new(file(PATCH), Mode::Split, cx);
    let pressed = Rc::new(RefCell::new(Vec::new()));
    let (seen, state) = (pressed.clone(), stand.state.clone());
    let _seen = stand.act(|_, cx| {
        cx.subscribe(&state, move |_, Pressed(line), _| {
            seen.borrow_mut().push(*line)
        })
    });
    let shift = || ClickOptions::new().with_modifiers(Modifiers::shift());
    stand.click(number(new(4)), ClickOptions::new());
    assert_eq!(stand.selected(), (Some((new(4), new(4))), "four\n".into()));
    stand.click(number(new(2)), shift());
    let text = "two\twords here\nthree!\nfour\n";
    assert_eq!(stand.selected(), (Some((new(2), new(4))), text.into()));
    assert_eq!(*pressed.borrow(), [new(4)]);
    stand.click(number(old(2)), shift());
    assert_eq!(
        stand.selected(),
        (Some((old(2), old(2))), "two words\n".into())
    );
    assert_eq!(*pressed.borrow(), [new(4), old(2)]);
    stand.act(|window, cx| window.drag_to(number(old(2)), number(old(4)), cx));
    let text = "two words\nthree\nend\n";
    assert_eq!(stand.selected(), (Some((old(2), old(4))), text.into()));
    stand.change(State::clear_selection);
    assert_eq!(stand.selected(), (None, String::new()));
}

#[gpui_kit::test]
fn one_column_selects_deleted_and_added_lines_together(cx: &mut TestAppContext) {
    let mut stand = Stand::new(file(PATCH), Mode::Unified, cx);
    stand.act(|window, cx| window.drag_to(number(old(3)), number(new(2)), cx));
    let text = "three\ntwo\twords here\n";
    assert_eq!(stand.selected(), (Some((old(3), new(2))), text.into()));
    stand.press("shift-down");
    stand.press(if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    });
    let copied = stand.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.unwrap(), "three\ntwo\twords here\nthree!\n");
}

#[gpui_kit::test]
fn dragged_text_is_copied_as_it_is_in_the_file(cx: &mut TestAppContext) {
    let mut stand = Stand::new(file(PATCH), Mode::Unified, cx);
    // From the tab, which is shown as one space here, to the middle of the next line.
    let (from, to) = (stand.at(new(2), 3), stand.at(new(3), 2));
    stand.act(|window, cx| window.drag(from, to, cx));
    stand.draw();
    assert_eq!(stand.selected(), (None, "\twords here\nth".into()));
    stand.click(number(new(4)), ClickOptions::new());
    assert_eq!(stand.selected().1, "four\n");
    let id = super::view::id("text", new(2));
    let at = ClickOptions::new().with_offset(point(px(2.), LINE / 2.));
    stand.click(id.clone(), at.with_count(2));
    assert_eq!(stand.selected(), (None, "two".into()));
    stand.click(id, at.with_count(3));
    assert_eq!(stand.selected(), (None, "two\twords here".into()));
}

#[gpui_kit::test]
fn the_keyboard_scrolls_and_selects(cx: &mut TestAppContext) {
    let mut stand = Stand::new(
        replaced(300, |word, ix| format!("{word} {ix}")),
        Mode::Split,
        cx,
    );
    stand.click(number(new(1)), ClickOptions::new());
    stand.press("shift-down");
    stand.press("shift-down");
    stand.press("shift-up");
    assert_eq!(stand.selected().0, Some((new(1), new(2))));
    stand.press("end");
    assert!(stand.shows(new(300)) && !stand.shows(new(1)));
    stand.press("pageup");
    assert!(!stand.shows(new(300)) && stand.shows(new(285)));
    stand.press("home");
    stand.press("down");
    assert!(!stand.shows(new(1)) && stand.shows(new(2)));
    stand.press(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    assert_eq!(stand.selected().0, Some((new(1), new(300))));
}

#[gpui_kit::test]
fn the_line_at_the_top_stays_when_the_mode_changes(cx: &mut TestAppContext) {
    let mut stand = Stand::new(
        replaced(300, |word, ix| format!("{word} {ix}")),
        Mode::Split,
        cx,
    );
    stand.change(|state, cx| state.scroll_to(new(100), cx));
    assert!(stand.shows(new(100)) && !stand.shows(new(99)));
    stand.change(|state, cx| state.set_mode(Mode::Unified, cx));
    assert!(stand.shows(new(100)) && !stand.shows(new(99)));
    stand.change(|state, cx| state.set_mode(Mode::Split, cx));
    assert!(stand.shows(new(100)) && !stand.shows(new(99)));
}

#[gpui_kit::test]
fn long_lines_scroll_in_one_column_and_wrap_in_two(cx: &mut TestAppContext) {
    let long = |word: &str, ix| format!("{word} {ix} ").repeat(if ix == 200 { 60 } else { 1 });
    let mut stand = Stand::new(replaced(300, long), Mode::Unified, cx);
    let reach = |state: &State, _: &gpui_kit::App| state.along.max_offset().x;
    assert!(
        stand.read(reach) > px(1000.),
        "before the long line is drawn"
    );
    let id = super::view::id("text", old(1));
    let left = |window: &mut Window, _: &mut gpui_kit::App| window.find(id.clone()).bounds().left();
    stand.click(id.clone(), ClickOptions::new());
    let before = stand.act(left);
    stand.press("right");
    let after = stand.act(left);
    assert_eq!(before - after, LINE);
    stand.act(|window, cx| {
        let by = ScrollDelta::Pixels(point(px(-50.), px(0.)));
        window.scroll(id.clone(), by, cx);
    });
    stand.draw();
    assert_eq!(after - stand.act(left), px(50.));
    stand.change(|state, cx| state.set_mode(Mode::Split, cx));
    stand.change(|state, cx| state.scroll_to(new(201), cx));
    assert_eq!(stand.read(reach), px(0.));
    let wrapped = super::view::id("text", new(201));
    let wrapped = stand.act(|window, _| window.find(wrapped).bounds());
    assert!(wrapped.size.height >= LINE * 5. && wrapped.right() <= px(600.));
}

#[gpui_kit::test]
fn notes_and_markers_belong_to_their_line(cx: &mut TestAppContext) {
    let mut stand = Stand::new(file(PATCH), Mode::Split, cx);
    let top = |stand: &mut Stand| {
        let id = super::view::id("text", new(5));
        stand.act(|window, _| window.find(id).bounds().top())
    };
    let before = top(&mut stand);
    let host = stand.host.clone();
    stand.act(|_, cx| host.update(cx, |host, _| host.note = Some(new(4))));
    stand.draw();
    let note = stand.act(|window, _| window.find("note").bounds());
    assert!(note.left() >= px(300.), "on its side");
    assert!(top(&mut stand) - before >= note.size.height);
    stand.click(("marker", 1usize), ClickOptions::new());
    assert_eq!(stand.selected(), (None, String::new()));
    let id = super::view::id("text", new(3));
    stand.act(|window, cx| window.hover(id, cx));
    let hovered = stand.act(|_, cx| host.read(cx).hovered.clone());
    assert!(hovered.take().ends_with(&[Some(new(1)), Some(new(3))]));
    stand.act(|window, cx| window.pointer_move(point(px(300.), px(400.)), None, cx));
    assert_eq!(hovered.take(), [None]);
}

#[gpui_kit::test]
fn words_are_found_in_what_is_shown(cx: &mut TestAppContext) {
    let text = |word: &str, ix: usize| match ix {
        0 | 250 => format!("{word} needle"),
        _ => format!("{word} {ix}"),
    };
    let mut stand = Stand::new(replaced(300, text), Mode::Split, cx);
    let says = |stand: &mut Stand, words: &str| {
        stand.cx.run_until_parked();
        stand.draw();
        stand.act(|window, _| texts(window).iter().any(|text| text.text() == words))
    };
    stand.click(number(new(1)), ClickOptions::new());
    stand.press(FIND);
    stand.act(|window, cx| window.input("NEEDLE", cx));
    assert!(says(&mut stand, "1 of 4"));
    stand.press("enter");
    assert!(says(&mut stand, "2 of 4"));
    stand.press("enter");
    assert!(stand.shows(new(251)) && says(&mut stand, "3 of 4"));
    stand.change(|state, cx| state.set_mode(Mode::Unified, cx));
    assert!(says(&mut stand, "2 of 4"), "the old lines come first");
    stand.press("shift-enter");
    stand.press("escape");
    let state = stand.state.clone();
    assert!(stand.act(|window, cx| state.focus_handle(cx).is_focused(window)));
}

#[gpui_kit::test]
fn words_far_along_a_line_come_into_view(cx: &mut TestAppContext) {
    let long = |word: &str, _| format!("{}needle", format!("{word} ").repeat(100));
    let mut stand = Stand::new(replaced(2, long), Mode::Unified, cx);
    stand.click(number(new(1)), ClickOptions::new());
    stand.press(FIND);
    stand.act(|window, cx| window.input("needle", cx));
    stand.cx.run_until_parked();
    stand.draw();
    let at = stand.at(old(1), 402).x;
    assert!(at > px(0.) && at < px(600.), "{at}");
}

#[gpui_kit::test]
fn a_note_stays_in_view_while_long_lines_scroll(cx: &mut TestAppContext) {
    let long = |word: &str, _| format!("{word} ").repeat(100);
    let mut stand = Stand::new(replaced(2, long), Mode::Unified, cx);
    let host = stand.host.clone();
    stand.act(|_, cx| host.update(cx, |host, _| host.note = Some(old(1))));
    stand.click(super::view::id("text", old(1)), ClickOptions::new());
    for _ in 0..3 {
        let note = stand.act(|window, _| window.find("note").bounds());
        assert_eq!((note.left(), note.right()), (px(0.), px(600.)));
        stand.press("right");
    }
}

#[gpui_kit::test]
fn a_file_without_changes_is_one_column(cx: &mut TestAppContext) {
    let text = File::unchanged("a\nb\n", Language::plain());
    let mut stand = Stand::new(text, Mode::Split, cx);
    assert!(stand.shows(new(2)) && !stand.shows(old(2)));
    stand.click(number(new(2)), ClickOptions::new());
    assert_eq!(stand.selected(), (Some((new(2), new(2))), "b\n".into()));
}

#[gpui_kit::test]
fn a_long_diff_is_drawn_before_its_colors_are_ready(cx: &mut TestAppContext) {
    let line = |word: &str, ix| format!("let {word}_{ix} = \"{ix}\";");
    let mut patch = "@@ -1,5000 +1,5000 @@\n".to_owned();
    for (sign, word) in [('-', "old"), ('+', "new")] {
        (0..5000).for_each(|ix| patch += &format!("{sign}{}\n", line(word, ix)));
    }
    let rust = Language::of_tag("rust").unwrap();
    let mut stand = Stand::new(File::parse(&patch, rust).unwrap(), Mode::Unified, cx);
    // Nothing has run in the background yet, and all the rows have their height.
    assert!(stand.shows(old(1)));
    assert!(stand.read(|state, _| state.marks.is_none()));
    let reach = stand.read(|state, _| state.list.max_offset_for_scrollbar().y);
    assert_eq!(reach, LINE * 10_000. - px(200.));
    let drawn = stand.read(|state, _| state.runs.borrow().count());
    assert!(drawn < 100, "{drawn} lines drawn");
    stand.cx.run_until_parked();
    let marks = stand.read(|state, _| state.marks.clone()).unwrap();
    assert_eq!(marks.parts[0][4999][0], (0..3, "keyword"));
    assert_eq!(marks.words[0][4999].first(), Some(&(4..12)));
}

#[gpui_kit::test]
fn colors_of_a_file_no_longer_shown_do_not_come(cx: &mut TestAppContext) {
    let mut stand = Stand::new(
        replaced(300, |word, ix| format!("{word} {ix}")),
        Mode::Split,
        cx,
    );
    stand.change(|state, cx| state.set_file(file(PATCH), cx));
    stand.cx.run_until_parked();
    let marks = stand.read(|state, _| state.marks.clone()).unwrap();
    assert_eq!(marks.words[1].len(), 6);
}

struct CountingTextSystem {
    inner: gpui_kit::NoopTextSystem,
    max_bytes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl gpui_kit::PlatformTextSystem for CountingTextSystem {
    fn add_fonts(&self, fonts: Vec<std::borrow::Cow<'static, [u8]>>) -> gpui_kit::Result<()> {
        self.inner.add_fonts(fonts)
    }
    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }
    fn font_id(&self, descriptor: &gpui_kit::Font) -> gpui_kit::Result<gpui_kit::FontId> {
        self.inner.font_id(descriptor)
    }
    fn font_metrics(&self, font_id: gpui_kit::FontId) -> gpui_kit::FontMetrics {
        self.inner.font_metrics(font_id)
    }
    fn typographic_bounds(
        &self,
        font_id: gpui_kit::FontId,
        glyph_id: gpui_kit::GlyphId,
    ) -> gpui_kit::Result<gpui_kit::Bounds<f32>> {
        self.inner.typographic_bounds(font_id, glyph_id)
    }
    fn advance(
        &self,
        font_id: gpui_kit::FontId,
        glyph_id: gpui_kit::GlyphId,
    ) -> gpui_kit::Result<gpui_kit::Size<f32>> {
        self.inner.advance(font_id, glyph_id)
    }
    fn glyph_for_char(&self, font_id: gpui_kit::FontId, ch: char) -> Option<gpui_kit::GlyphId> {
        self.inner.glyph_for_char(font_id, ch)
    }
    fn glyph_raster_bounds(
        &self,
        params: &gpui_kit::RenderGlyphParams,
    ) -> gpui_kit::Result<gpui_kit::Bounds<gpui_kit::DevicePixels>> {
        self.inner.glyph_raster_bounds(params)
    }
    fn rasterize_glyph(
        &self,
        params: &gpui_kit::RenderGlyphParams,
        raster_bounds: gpui_kit::Bounds<gpui_kit::DevicePixels>,
    ) -> gpui_kit::Result<(gpui_kit::Size<gpui_kit::DevicePixels>, Vec<u8>)> {
        self.inner.rasterize_glyph(params, raster_bounds)
    }
    fn layout_line(
        &self,
        text: &str,
        font_size: Pixels,
        runs: &[gpui_kit::FontRun],
    ) -> gpui_kit::LineLayout {
        self.max_bytes
            .fetch_max(text.len(), std::sync::atomic::Ordering::Relaxed);
        self.inner.layout_line(text, font_size, runs)
    }
    fn recommended_rendering_mode(
        &self,
        font_id: gpui_kit::FontId,
        font_size: Pixels,
    ) -> gpui_kit::TextRenderingMode {
        self.inner.recommended_rendering_mode(font_id, font_size)
    }
}

#[test]
fn a_megabyte_line_is_drawn_cut_and_copied_whole() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let max_bytes = Arc::new(AtomicUsize::new(0));
    let text_system = Arc::new(CountingTextSystem {
        inner: gpui_kit::NoopTextSystem::new(),
        max_bytes: max_bytes.clone(),
    });
    let mut cx =
        TestAppContext::build_with_text_system(gpui_kit::TestDispatcher::new(0), None, text_system);
    let body = format!("{}needle", "a".repeat(1_000_000));
    let patch = format!("@@ -1,1 +1,1 @@\n-old\n+{body}\n");
    let mut stand = Stand::new(file(&patch), Mode::Unified, &mut cx);
    let max_drawn = super::file::DRAW_LIMIT + '…'.len_utf8();
    let shaped = max_bytes.load(Ordering::Relaxed);
    assert!(
        shaped <= max_drawn,
        "shaped {shaped} bytes of a 1 MB line in unified mode"
    );
    stand.change(|state, cx| state.set_mode(Mode::Split, cx));
    let shaped = max_bytes.load(Ordering::Relaxed);
    assert!(
        shaped <= max_drawn,
        "shaped {shaped} bytes of a 1 MB line in split mode"
    );
    stand.click(number(new(1)), ClickOptions::new());
    stand.press(if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    });
    let copied = stand.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(format!("{body}\n").as_str()));
    stand.press(FIND);
    stand.act(|window, cx| window.input("needle", cx));
    stand.cx.run_until_parked();
    stand.draw();
    let found = stand.act(|window, _| texts(window).iter().any(|t| t.text() == "1 of 1"));
    assert!(found, "match past the display cut should still be found");
    let rust = Language::of_tag("rust").unwrap();
    let marks = super::marks::Marks::of(&File::parse(&patch, rust).unwrap());
    assert!(marks.parts[1][0].is_empty());
    let huge = format!("@@ -0,0 +1,20001 @@\n{}", "+let a = 1;\n".repeat(20_001));
    let huge_marks = super::marks::Marks::of(&File::parse(&huge, rust).unwrap());
    assert!(huge_marks.parts[1].iter().all(Vec::is_empty));
    stand.cx.quit();
}
