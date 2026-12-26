//! Between Read and Edit.

use super::*;

const LONG: usize = 400;

/// Opens `path` of the repository app, which holds `text`.
fn with_file(cx: &mut TestAppContext, path: &str, text: &str) -> (TestApp, PathBuf) {
    let app = open_app_with(cx, |sb| {
        let app = repo(sb, "app");
        sb.commit(&app, path, text, "init");
    });
    let file = app.sb.path("repos/app").join(path);
    (app, file)
}

fn edits(cx: &mut VisualTestContext) -> bool {
    let picked = cx.update(|w, cx| {
        w.render_frame(cx);
        w.within("viewer.md").find(("option", 1usize)).checked()
    });
    picked == Some(true)
}

fn scroll(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
    let down = ScrollDelta::Pixels(point(px(0.), px(-1500.)));
    cx.update(|w, cx| w.scroll(id, down, cx));
    settle(cx);
}

/// The line a typed letter goes to, counted from 0. Takes the letter back.
fn typed_at(cx: &mut VisualTestContext) -> usize {
    cx.input("X");
    let text = editor_text(cx).unwrap();
    let line = text.lines().position(|l| l.contains('X')).unwrap();
    cx.press("secondary-z");
    line
}

#[gpui_kit::test]
fn a_space_and_its_undo_leave_nothing_to_save(cx: &mut TestAppContext) {
    let (mut app, file) = with_file(cx, "notes.txt", "one\r\n");
    let draft = app.workspace(|w, cx| w.view(cx).scope().id().draft_key(file.clone()));
    let data = app.sb.state.data_dir.clone();
    let cx = &mut app;
    open(cx, file.parent().unwrap(), None, "notes.txt", None);
    shown(cx, "one");
    cx.press("secondary-shift-e");
    for back in ["secondary-z", "backspace"] {
        cx.input(" ");
        assert!(is_dirty(cx, "doc.file.notes.txt"));
        assert!(cx.find("file.save").is_some());
        cx.press(back);
        assert_eq!(editor_text(cx).as_deref(), Some("one\r\n"));
        assert!(!is_dirty(cx, "doc.file.notes.txt"), "{back}");
        assert!(cx.find("file.save").is_none(), "{back}");
    }
    cx.update(|w, _| w.remove_window());
    settle(cx);
    assert_eq!(draft.load(&data), None);
}

#[gpui_kit::test]
fn typing_in_read_changes_nothing_and_escape_goes_back_to_it(cx: &mut TestAppContext) {
    let (mut app, file) = with_file(cx, "notes.txt", "one\n");
    let cx = &mut app;
    open(cx, file.parent().unwrap(), None, "notes.txt", None);
    shown(cx, "one");
    assert!(!edits(cx));
    cx.input("X");
    cx.press("backspace");
    cx.press("enter");
    assert_eq!(editor_text(cx).as_deref(), Some("one\n"));
    assert!(!is_dirty(cx, "doc.file.notes.txt"));

    cx.press("secondary-shift-e");
    assert!(edits(cx) && editor_focused(cx));
    cx.press("secondary-f");
    cx.press("escape");
    assert!(edits(cx), "Escape closes the search first");
    cx.input("X");
    cx.press("escape");
    assert!(edits(cx), "there is something to save");
    cx.press("secondary-z");
    cx.press("escape");
    assert!(!edits(cx) && editor_focused(cx));
}

#[gpui_kit::test]
fn the_switch_keeps_the_line_in_sight(cx: &mut TestAppContext) {
    let text: String = (0..LONG).map(|i| format!("line {i}\n")).collect();
    let (mut app, file) = with_file(cx, "notes.txt", &text);
    let cx = &mut app;
    open(cx, file.parent().unwrap(), None, "notes.txt", None);
    shown(cx, "line 1");
    scroll(cx, "viewer.code");
    act(cx, "file.edit");
    let line = typed_at(cx);
    assert!((30..LONG - 30).contains(&line), "{line}");
    cx.press("escape");
    assert!(!edits(cx));
    act(cx, "file.edit");
    assert_eq!(typed_at(cx), line);
}

#[gpui_kit::test]
fn markdown_is_edited_at_the_line_it_was_read_to(cx: &mut TestAppContext) {
    let text: String = (0..LONG).map(|i| format!("word {i}\n\n")).collect();
    let (mut app, file) = with_file(cx, "guide.md", &text);
    let cx = &mut app;
    open(cx, file.parent().unwrap(), None, "guide.md", None);
    wait_until(cx, |cx| !painted(cx, "word 1").is_empty());
    assert!(!edits(cx));
    scroll(cx, "markdown");
    assert!(painted(cx, "word 1").is_empty());
    act(cx, "file.edit");
    settle(cx);
    let line = typed_at(cx);
    assert!((30..2 * LONG - 60).contains(&line), "{line}");
    cx.press("escape");
    let word = format!("word {}", line / 2);
    wait_until(cx, |cx| !painted(cx, &word).is_empty());
    assert!(editors(cx).is_empty());
    act(cx, "file.edit");
    assert_eq!(typed_at(cx), line);
}

#[gpui_kit::test]
fn a_draft_and_an_empty_file_open_in_edit_and_a_revision_has_no_switch(cx: &mut TestAppContext) {
    let (mut app, file) = with_file(cx, "notes.txt", "one\n");
    let (root, empty) = (file.parent().unwrap(), app.sb.path("empty.txt"));
    std::fs::write(&empty, "").unwrap();
    let draft = app.workspace(|w, cx| w.view(cx).scope().id().draft_key(file.clone()));
    let kept = detached_core::drafts::Draft {
        text: "two\n".into(),
        base: Some("one\n".into()),
    };
    draft.save(&app.sb.state.data_dir, &kept).unwrap();
    let cx = &mut app;
    open(cx, root, None, "notes.txt", None);
    shown(cx, "two");
    assert!(edits(cx) && is_dirty(cx, "doc.file.notes.txt"));

    open(cx, root, Some("main"), "notes.txt", None);
    shown(cx, "one");
    assert!(cx.find("viewer.md").is_none());
    act(cx, "file.edit");
    cx.input("X");
    assert_eq!(editor_text(cx).as_deref(), Some("one\n"));

    cx.update(|_, cx| files::open_paths(cx, vec![empty]));
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some(""));
    assert!(edits(cx));
}
