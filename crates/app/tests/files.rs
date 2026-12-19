use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use crate::common::*;
use detached_app::actions::{self, Group, Registration};
use detached_app::files::{
    self, Annotation, DiffDoc, DiffOptions, DiffSide, DiffView, Links, Location, Side,
    markdown_options,
};
use detached_core::git::runner::{Kind, Opts, run};
use gpui_kit::base::TestSupportExt;
use gpui_kit::base::test_support::{TextSnapshot, texts};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AppContext, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    TestAppContext, VisualContext, VisualTestContext, Window, div, point, px,
};
use kernel::doc::Doc;
use kernel::invalidate;
use kernel::ui_state;
use kernel::workspace::Workspace;
use render::{ImageFetch, Markdown};

fn diff(app: &TestApp, path: &str, orig_path: Option<&str>) -> DiffDoc {
    DiffDoc {
        repo: app.sb.repo("app").display().to_string(),
        path: path.into(),
        orig_path: orig_path.map(Into::into),
        left: Side::Head,
        right: Side::Worktree,
    }
}

fn readme(app: &TestApp) -> DiffDoc {
    diff(app, "README.md", None)
}

fn show(cx: &mut VisualTestContext, doc: DiffDoc, focus: bool) {
    cx.update(|_, cx| files::show_diff(cx, doc, focus));
    settle(cx);
}

/// A DiffView alone in a window of its own.
fn mount(app: &mut TestApp, doc: DiffDoc, options: DiffOptions) -> &mut VisualTestContext {
    app.cx
        .add_window_view(|_, cx| DiffView::new(doc, options, cx))
        .1
}

/// The text of line `n` on `side` ("old" or "new") as drawn; None when it is not.
fn text(cx: &mut VisualTestContext, side: &'static str, n: usize) -> Option<String> {
    let cell = ElementId::from((side, n - 1));
    cx.update(|w, cx| {
        w.render_frame(cx);
        let line = w.find_all("source").into_iter();
        line.filter(|e| e.path().contains(&cell))
            .find_map(|e| e.label().map(Into::into))
    })
}

fn hover(cx: &mut VisualTestContext, side: &'static str, n: usize) {
    cx.update(|w, cx| w.within((side, n - 1)).hover("source", cx));
    settle(cx);
}

/// The editor's selection, as Copy takes it.
fn cursor(cx: &mut VisualTestContext) -> String {
    cx.press("secondary-c");
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    copied.unwrap_or_default()
}

fn focused(cx: &mut VisualTestContext) -> Option<bool> {
    cx.find("diff-body").and_then(|e| e.focused())
}

fn label(cx: &mut VisualTestContext, id: &'static str) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(Into::into))
}

/// The layout's README, `line 1` to `line 60`, with the numbered `edit`s.
fn readme_text(edits: &[(usize, &str)]) -> String {
    let line = |i| {
        let edit = edits.iter().find(|e| e.0 == i);
        edit.map_or(format!("line {i}"), |e| e.1.into())
    };
    (1..=60).map(|i| line(i) + "\n").collect()
}

#[gpui_kit::test]
fn the_readme_diff_starts_on_its_first_change_and_steps_with_f7(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let doc = readme(cx);
    show(cx, doc, true);
    wait_until(cx, |cx| focused(cx) == Some(true));
    assert_eq!(
        label(cx, "diff.pill").as_deref(),
        Some("HEAD ↔ Working tree")
    );
    assert!(cx.find("viewer.zed").is_none(), "no Open in Zed");
    assert!(actions::find("file.openInZed").is_none());
    assert_eq!(text(cx, "old", 5).as_deref(), Some("line 5"));
    assert_eq!(current_line(cx), "line 5 changed");
    cx.press("f7");
    assert_eq!(current_line(cx), "line 50 changed");
    cx.press("f7");
    assert_eq!(current_line(cx), "line 5 changed", "wraps to the first");
    cx.press("shift-f7");
    assert_eq!(current_line(cx), "line 50 changed");
    cx.press("shift-f7");
    assert_eq!(current_line(cx), "line 5 changed");
}

#[gpui_kit::test]
fn a_diff_mounted_later_takes_f7_until_it_goes(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, layout);
    let doc = readme(app);
    show(app, doc.clone(), true);
    wait_until(app, |cx| focused(cx) == Some(true));
    let later = mount(app, doc, DiffOptions::default());
    wait_until(later, |cx| text(cx, "new", 10).is_some());
    let later = later.window_handle();
    app.press("f7");
    assert_eq!(
        current_line(app),
        "line 5 changed",
        "F7 went to the later diff"
    );
    app.update(|_, cx| cx.update_window(later, |_, w, _| w.remove_window()))
        .unwrap();
    settle(app);
    app.press("f7");
    assert_eq!(current_line(app), "line 50 changed");
}

#[gpui_kit::test]
fn unified_is_remembered_and_a_forced_side_by_side_ignores_it(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, layout);
    let doc = readme(app);
    show(app, doc.clone(), false);
    wait_until(app, |cx| text(cx, "old", 10).is_some());
    app.update(|w, cx| w.within("diff.mode").click(1usize, cx));
    settle(app);
    assert_eq!(
        text(app, "old", 10),
        None,
        "unified shows unchanged lines once"
    );
    assert_eq!(text(app, "new", 10).as_deref(), Some("line 10"));
    let saved = app.update(|_, cx| ui_state::get::<bool>("viewer.sideBySide", cx));
    assert_eq!(saved, Some(false));
    app.update(|_, cx| ui_state::flush(cx));
    let file = std::fs::read_to_string(app.sb.state.config_dir.join("ui.json")).unwrap();
    assert!(file.contains(r#""viewer.sideBySide": false"#), "{file}");

    let forced = DiffOptions {
        side_by_side: Some(true),
        ..DiffOptions::default()
    };
    let cx = mount(app, doc, forced);
    wait_until(cx, |cx| text(cx, "old", 10).is_some());
    let mode = cx.update(|w, cx| {
        w.render_frame(cx);
        w.try_find_by_label("Unified")
    });
    assert!(mode.is_none(), "no Split | Unified when forced");
}

#[gpui_kit::test]
fn diff_view_scales_with_text_size(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, layout);
    let doc = readme(app);
    show(app, doc, false);
    wait_until(app, |cx| text(cx, "new", 10).is_some());
    let line_height = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.within(("new", 9usize))
                .find("source")
                .bounds()
                .size
                .height
        })
    };
    let at_100 = line_height(app);
    app.press("secondary-=");
    app.press("secondary-=");
    app.press("secondary-=");
    wait_until(app, |cx| cx.settings(|s| s.text_size()) == 130);
    settle(app);
    assert!(
        line_height(app) > at_100,
        "diff line height scales with text zoom"
    );
}

#[gpui_kit::test]
fn an_unchanged_file_side_by_side_copies_its_own_line_endings(cx: &mut TestAppContext) {
    let crlf = "one\r\ntwo";
    let app = &mut open_app_with(cx, |sb| {
        layout(sb);
        sb.commit_files(&sb.repo("app"), "crlf", [("crlf.txt", crlf)]);
    });
    let forced = DiffOptions {
        side_by_side: Some(true),
        ..DiffOptions::default()
    };
    let doc = diff(app, "crlf.txt", None);
    let cx = mount(app, doc, forced);
    wait_until(cx, |cx| text(cx, "new", 2).is_some());
    cx.click("diff-body");
    cx.press("secondary-a");
    assert_eq!(cursor(cx), crlf);
}

#[gpui_kit::test]
fn a_long_line_keeps_both_sides_of_side_by_side_on_screen(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, layout);
    let long = format!("line 5 {}", "long ".repeat(200));
    write(
        &app.sb.repo("app"),
        [("README.md", readme_text(&[(5, &long)]))],
    );
    let forced = DiffOptions {
        side_by_side: Some(true),
        ..DiffOptions::default()
    };
    let doc = readme(app);
    let cx = mount(app, doc, forced);
    wait_until(cx, |cx| text(cx, "new", 10).is_some());
    let (cell, width) = cx.update(|w, cx| {
        w.render_frame(cx);
        let gutter = w.within(("new", 9usize)).find(("line", 9usize)).bounds();
        (gutter, w.viewport_size().width)
    });
    assert!(
        cell.origin.x < width / 2. + px(40.),
        "{cell:?} in {width:?}"
    );
}

#[gpui_kit::test]
fn a_pure_rename_shows_one_column(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let doc = diff(cx, "src/new.ts", Some("src/old.ts"));
    show(cx, doc, false);
    wait_until(cx, |cx| text(cx, "new", 1).is_some());
    assert_eq!(text(cx, "new", 1).as_deref(), Some("export const old = 1"));
    assert_eq!(text(cx, "old", 1), None);
}

#[gpui_kit::test]
fn a_binary_side_shows_what_each_side_is_and_the_next_text_diff_takes_focus(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    write(&cx.sb.repo("app"), [("bin.dat", b"\0\x01\x02")]);
    let doc = diff(cx, "bin.dat", None);
    show(cx, doc, false);
    wait_until(cx, |cx| cx.find("diff.placeholder").is_some());
    assert_eq!(
        label(cx, "diff.placeholder").as_deref(),
        Some("HEAD: No file here. Working tree: Binary file.")
    );

    let doc = readme(cx);
    let (started, release) = detached_core::testutil::hold_file_read(&doc.repo, &doc.path);
    show(cx, doc, true);
    wait_until(cx, |_| started.try_recv().is_ok());
    assert!(cx.find("diff.placeholder").is_some());
    release.send(()).unwrap();
    wait_until(cx, |cx| focused(cx) == Some(true));
}

#[gpui_kit::test]
fn the_diff_reloads_in_place_on_a_status_refresh(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let doc = readme(cx);
    show(cx, doc, true);
    wait_until(cx, |cx| focused(cx) == Some(true));
    assert_eq!(text(cx, "new", 20).as_deref(), Some("line 20"));
    cx.press("f7");
    assert_eq!(current_line(cx), "line 50 changed");
    let edits = [
        (5, "line 5 changed"),
        (20, "line 20 edited"),
        (50, "line 50 changed"),
    ];
    write(&cx.sb.repo("app"), [("README.md", readme_text(&edits))]);
    cx.update(|_, cx| invalidate::rescan(cx));
    wait_until(cx, |cx| {
        text(cx, "new", 20).as_deref() == Some("line 20 edited")
    });
    assert_eq!(focused(cx), Some(true), "the same view, still focused");
    assert_eq!(current_line(cx), "line 50 changed", "the cursor stays");
}

#[gpui_kit::test]
fn show_diff_focuses_the_diff_only_when_asked(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let doc = readme(cx);
    show(cx, doc.clone(), false);
    wait_until(cx, |cx| text(cx, "new", 10).is_some());
    assert_eq!(focused(cx), Some(false));
    show(cx, doc, true);
    wait_until(cx, |cx| focused(cx) == Some(true));
}

#[gpui_kit::test]
fn the_status_path_goes_when_the_new_session_page_opens(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let doc = readme(cx);
    show(cx, doc, false);
    wait_until(cx, |cx| cx.find("status.path").is_some());
    new_session_form(cx);
    assert!(cx.find("sessions.provision").is_some());
    assert!(cx.find("status.path").is_none());
}

#[gpui_kit::test]
fn the_status_path_and_bar_collapse_outside_session_view(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let doc = readme(cx);
    show(cx, doc.clone(), false);
    wait_until(cx, |cx| cx.find("status.path").is_some());
    assert!(cx.find("status.bar").is_some());

    cx.click("rail.overview");
    assert!(cx.find("overview.page").is_some());
    assert!(cx.find("status.path").is_none());
    assert!(cx.find("status.bar").is_none());

    show(cx, doc.clone(), false);
    assert!(cx.find("status.path").is_some());
    assert!(cx.find("status.bar").is_some());

    cx.click("title.chatOnly");
    assert!(cx.find("chat.only").is_some());
    assert!(cx.find("status.path").is_none());
    assert!(cx.find("status.bar").is_none());

    show(cx, doc, false);
    assert!(cx.find("chat.only").is_none());
    assert!(cx.find("status.path").is_some());
    assert!(cx.find("status.bar").is_some());
}

#[gpui_kit::test]
fn the_status_path_stays_visible_beside_a_status_message(cx: &mut TestAppContext) {
    let long = "a/deeply/nested/directory/structure/with/a_very_long_status_path_filename_for_layout_testing.txt";
    let cx = &mut open_app_with(cx, |sb| {
        let root = repo(sb, "app");
        sb.commit_files(&root, "long", [(long, "base\n")]);
    });
    let root = cx.sb.root().join("repos/app");
    open(cx, &root, None, long, Some(1));
    wait_until(cx, |cx| cx.find("status.path").is_some());
    cx.activity(|s, cx| s.say("Fetched", false, cx));
    let bar = cx.find("status.bar").unwrap().bounds();
    let path = cx.find("status.path").unwrap();
    let msg = cx.find("status.message").unwrap();
    assert!(path.visible());
    assert!(msg.visible());
    assert!(path.bounds().size.width <= bar.size.width * 0.5);
    assert!(path.bounds().right() < msg.bounds().left());
    assert!(msg.bounds().size.width > px(0.));
}

struct Note;

impl Render for Note {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().id("note").test_support().h(px(40.)).child("A thread")
    }
}

#[gpui_kit::test]
fn an_annotation_draws_its_view_under_its_line(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, layout);
    let note = app.update(|_, cx| cx.new(|_| Note));
    let options = DiffOptions {
        annotations: vec![Annotation {
            side: DiffSide::Modified,
            line: 5,
            view: note.into(),
        }],
        ..DiffOptions::default()
    };
    let doc = readme(app);
    let cx = mount(app, doc, options);
    wait_until(cx, |cx| cx.find("note").is_some());
    let bounds = |cx: &mut VisualTestContext, side: &'static str, n: usize| {
        let cell = ElementId::from((side, n - 1));
        cx.update(|w, _| {
            let line = w
                .find_all("source")
                .into_iter()
                .find(|e| e.path().contains(&cell));
            line.unwrap().bounds()
        })
    };
    let note = cx.find("note").unwrap().bounds();
    assert!(bounds(cx, "new", 5).bottom() <= note.top());
    assert!(note.bottom() <= bounds(cx, "new", 6).top());
}

#[gpui_kit::test]
fn a_commentable_lines_plus_or_number_adds_with_the_other_sides_line(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, layout);
    let added = Rc::new(RefCell::new(vec![]));
    let sink = added.clone();
    let options = DiffOptions {
        on_add: Some(Rc::new(move |side, line, other, _, _| {
            sink.borrow_mut().push((side, line, other))
        })),
        commentable: Some(Rc::new(|_, line| line != 3)),
        ..DiffOptions::default()
    };
    let doc = readme(app);
    let cx = mount(app, doc, options);
    wait_until(cx, |cx| text(cx, "new", 10).is_some());
    hover(cx, "new", 3);
    assert!(cx.find("diff.add").is_none(), "line 3 is not commentable");
    for (side, n) in [("new", 4), ("new", 5), ("old", 5), ("old", 6)] {
        hover(cx, side, n);
        cx.click("diff.add");
    }
    for (side, n) in [("new", 3usize), ("new", 7), ("old", 5)] {
        cx.update(|w, cx| w.within((side, n - 1)).click(("line", n - 1), cx));
        settle(cx);
    }
    use DiffSide::{Modified, Original};
    let want = [
        (Modified, 4, Some(4)),
        (Modified, 5, None),
        (Original, 5, None),
        (Original, 6, Some(6)),
        (Modified, 7, Some(7)),
        (Original, 5, None),
    ];
    assert_eq!(*added.borrow(), want);
}

fn open(cx: &mut VisualTestContext, repo: &Path, rev: Option<&str>, path: &str, line: Option<u32>) {
    let loc = Location {
        repo: repo.display().to_string(),
        rev: rev.map(Into::into),
        path: path.into(),
        line,
        doc: None,
    };
    cx.update(|_, cx| files::open(cx, loc));
    settle(cx);
}

/// The viewer's editors: the file's, then its find field when open.
fn editors(cx: &mut VisualTestContext) -> Vec<ElementSnapshot> {
    let code = ElementId::from("viewer.code");
    cx.update(|w, cx| {
        w.render_frame(cx);
        let all = w.find_all("input-state").into_iter();
        all.filter(|e| e.path().contains(&code)).collect()
    })
}

fn editor_text(cx: &mut VisualTestContext) -> Option<String> {
    editors(cx).first()?.value().map(Into::into)
}

fn editor_focused(cx: &mut VisualTestContext) -> bool {
    editors(cx).first().and_then(|e| e.focused()) == Some(true)
}

/// Waits for `text` in the focused editor.
fn shown(cx: &mut VisualTestContext, text: &str) {
    wait_until(cx, |cx| {
        editor_text(cx).is_some_and(|t| t.contains(text)) && editor_focused(cx)
    });
}

/// From the cursor to the end of its line, as Copy takes it.
fn rest_of_line(cx: &mut VisualTestContext) -> String {
    cx.press("shift-end");
    cursor(cx)
}

/// Waits for the cursor to be where the rest of its line is `rest`.
fn cursor_at(cx: &mut VisualTestContext, rest: &str) {
    wait_until(cx, |cx| rest_of_line(cx) == rest);
}

/// Markdown files open in their source, as these tests read README.md in the editor.
fn md_source(cx: &mut VisualTestContext) {
    cx.update(|_, cx| ui_state::set("viewer.mdPreview", false, cx));
}

/// `todo 1` to `todo 60`.
fn todo() -> String {
    (1..=60).map(|i| format!("todo {i}\n")).collect()
}

#[gpui_kit::test]
fn open_shows_the_file_its_header_and_the_cursor_on_its_line(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = cx.sb.repo("app");
    write(&app, [("src/notes/todo.txt", todo())]);
    open(cx, &app, None, "src/notes/todo.txt", Some(30));
    shown(cx, "todo 60");
    assert_eq!(editor_text(cx), Some(todo()));
    assert_eq!(label(cx, "viewer.name").as_deref(), Some("todo.txt"));
    assert_eq!(label(cx, "viewer.dir").as_deref(), Some("src/notes"));
    assert_eq!(label(cx, "viewer.repo").as_deref(), Some("app"));
    assert_eq!(rest_of_line(cx), "todo 30");
}

#[gpui_kit::test]
fn a_late_read_of_the_same_file_in_another_workspace_leaves_focus_in_the_shown_tab(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        detached_core::api::save_workspace(&sb.state, "Other".into(), None).unwrap();
    });
    let repo = cx.sb.repo("app");
    let (started, release) =
        detached_core::testutil::hold_file_read(&repo.display().to_string(), "README.md");
    open(cx, &repo, None, "README.md", None);
    wait_until(cx, |_| started.try_recv().is_ok());
    assert!(cx.find("viewer.md").is_none());

    let other = cx.settings(|s| {
        s.workspaces
            .iter()
            .find(|w| w.name == "Other")
            .unwrap()
            .id
            .clone()
    });
    cx.workspace(|w, cx| w.switch(other.clone(), cx));
    wait_until(cx, |cx| cx.workspace(|w, _| w.id() == Some(other.as_str())));
    open(cx, &repo, None, "README.md", None);
    wait_until(cx, |cx| cx.find("markdown").is_some());
    let focus = cx.update(|w, cx| w.focused(cx).unwrap());

    let loaded = Rc::new(Cell::new(false));
    let done = loaded.clone();
    let _preview = cx.update(|_, cx| cx.observe_new::<Markdown>(move |_, _, _| done.set(true)));
    release.send(()).unwrap();
    wait_until(cx, |_| loaded.get());
    assert!(cx.update(|w, _| focus.is_focused(w)));
}

#[gpui_kit::test]
fn a_file_at_a_ref_shows_the_ref_and_its_text(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    md_source(cx);
    let app = cx.sb.repo("app");
    open(cx, &app, Some("main"), "README.md", None);
    shown(cx, "line 60");
    assert_eq!(editor_text(cx), Some(readme_text(&[])));
    assert_eq!(label(cx, "viewer.repo").as_deref(), Some("app @ main"));
}

#[gpui_kit::test]
fn files_that_are_not_text_say_what_they_are(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = cx.sb.repo("app");
    let big = "a".repeat(6 * 1048576);
    write(
        &app,
        [("bin.dat", &b"\0\x01"[..]), ("big.txt", big.as_bytes())],
    );
    let sub = app.join("sub");
    std::fs::create_dir(&sub).unwrap();
    cx.sb.git(&sub, &["init", "-q"]);
    let sha = cx.sb.commit(&sub, "f", "x\n", "sub");
    let cases = [
        ("bin.dat", "Binary file".to_string()),
        ("big.txt", "File too large to show (6.0 MB)".into()),
        ("nope.txt", "File not found: nope.txt".into()),
        ("sub", format!("Submodule at {}", &sha[..10])),
    ];
    for (path, want) in cases {
        open(cx, &app, None, path, None);
        wait_until(cx, |cx| {
            label(cx, "file.placeholder").as_deref() == Some(&want)
        });
        assert_eq!(label(cx, "viewer.name").as_deref(), Some(path));
    }
}

#[gpui_kit::test]
fn a_conflicted_file_shows_the_bar_and_its_markers(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "c");
        sb.git(&r, &["switch", "-qc", "side"]);
        sb.commit(&r, "README.md", "side\n", "side");
        sb.git(&r, &["switch", "-q", "main"]);
        sb.commit(&r, "README.md", "main\n", "main");
        // Exits 1 on the conflict.
        run(
            &sb.state.env(),
            &r,
            &["merge", "side"],
            Kind::Write,
            Opts::default(),
        )
        .unwrap();
    });
    let r = cx.sb.path("repos/c");
    let bar = "This file has merge conflicts.";
    open(cx, &r, None, "README.md", None);
    shown(cx, "<<<<<<<");
    assert_eq!(label(cx, "viewer.conflict").as_deref(), Some(bar));
    assert!(cx.find("viewer.zed").is_none() && cx.find("viewer.conflict.zed").is_none());
    let doc = DiffDoc {
        repo: r.display().to_string(),
        path: "README.md".into(),
        orig_path: None,
        left: Side::Head,
        right: Side::Worktree,
    };
    show(cx, doc, true);
    wait_until(cx, |cx| cx.find("diff.pill").is_some());
    shown(cx, ">>>>>>> side");
    assert_eq!(label(cx, "viewer.conflict").as_deref(), Some(bar));
    assert!(cx.find("viewer.conflict.zed").is_none());
    assert!(
        cx.find("diff.next").is_none(),
        "no change stepping in the editor"
    );
}

#[gpui_kit::test]
fn go_to_line_moves_the_cursor_and_records_the_line(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    md_source(cx);
    let app = cx.sb.repo("app");
    open(cx, &app, None, "README.md", None);
    shown(cx, "line 60");
    let goto = |cx: &mut VisualTestContext, typed: &str| {
        cx.press("secondary-l");
        assert!(!editor_focused(cx), "the field has focus");
        cx.input(typed);
        cx.press("enter");
        wait_until(cx, editor_focused);
    };
    goto(cx, "12");
    assert_eq!(rest_of_line(cx), "line 12");
    goto(cx, "12:3");
    assert_eq!(rest_of_line(cx), "ne 12");
    cx.press("left");

    cx.press("secondary-l");
    for typed in ["x", "7x:0", ":4"] {
        cx.press("secondary-a");
        cx.input(typed);
        cx.press("enter");
        let field = cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("input-state")
                .into_iter()
                .find(|e| e.focused() == Some(true))
        });
        assert_eq!(field.as_ref().and_then(|e| e.value()), Some(typed));
        assert!(!editor_focused(cx));
        let hint = cx
            .find("viewer.goto.invalid")
            .expect("invalid address hint");
        assert!(hint.visible());
        assert_eq!(
            hint.label(),
            Some("Use a line or line:column, such as 12:3.")
        );
    }
    cx.press("escape");
    wait_until(cx, editor_focused);
    assert!(cx.find("viewer.goto.invalid").is_none());
    assert_eq!(rest_of_line(cx), "ne 12", "Escape keeps the valid address");
    let back = if cfg!(target_os = "macos") {
        "cmd-["
    } else {
        "alt-left"
    };
    let forward = if cfg!(target_os = "macos") {
        "cmd-]"
    } else {
        "alt-right"
    };
    cx.press(back);
    cursor_at(cx, "line 1");
    cx.press(forward);
    cursor_at(cx, "line 12");
}

#[gpui_kit::test]
fn back_and_forward_reveal_the_line_again(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = cx.sb.repo("app");
    open(cx, &app, None, "README.md", Some(40));
    shown(cx, "line 60");
    open(cx, &app, None, "src/index.ts", None);
    shown(cx, "export {}");
    let back = if cfg!(target_os = "macos") {
        "cmd-["
    } else {
        "alt-left"
    };
    let forward = if cfg!(target_os = "macos") {
        "cmd-]"
    } else {
        "alt-right"
    };
    cx.press(back);
    shown(cx, "line 60");
    assert_eq!(rest_of_line(cx), "line 40");
    cx.press(forward);
    shown(cx, "export {}");
    assert_eq!(label(cx, "viewer.name").as_deref(), Some("index.ts"));
}

#[gpui_kit::test]
fn a_file_reloads_in_place_on_a_status_refresh(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = cx.sb.repo("app");
    open(cx, &app, None, "README.md", Some(30));
    shown(cx, "line 60");
    let edits = [(5, "line 5 changed and longer"), (50, "line 50 edited")];
    write(&app, [("README.md", readme_text(&edits))]);
    cx.update(|_, cx| invalidate::rescan(cx));
    wait_until(cx, |cx| {
        editor_text(cx).is_some_and(|t| t.contains("line 50 edited"))
    });
    assert!(editor_focused(cx));
    assert_eq!(rest_of_line(cx), "line 30", "the cursor stays");
}

const README_TAB: &str = "doc.file.README.md";

fn readme_changed(cx: &mut VisualTestContext) -> bool {
    label(cx, README_TAB).is_some_and(|l| l.ends_with('•'))
}

#[gpui_kit::test]
fn a_working_tree_file_is_edited_and_saved_and_a_ref_file_is_read_only(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    md_source(cx);
    let app = cx.sb.repo("app");
    open(cx, &app, Some("main"), "README.md", Some(1));
    shown(cx, "line 60");
    cx.input("X");
    assert_eq!(editor_text(cx), Some(readme_text(&[])));
    assert!(!readme_changed(cx));

    let readme = app.join("README.md");
    let text = std::fs::read_to_string(&readme).unwrap();
    std::fs::write(&readme, format!("{text}worktree\n")).unwrap();
    open(cx, &app, None, "README.md", Some(1));
    shown(cx, "worktree");
    cx.input("X");
    wait_until(cx, readme_changed);
    cx.press("secondary-s");
    wait_until(cx, |cx| !readme_changed(cx));
    let saved = std::fs::read_to_string(app.join("README.md")).unwrap();
    assert!(saved.starts_with("Xline 1\n"));
    assert_eq!(editor_text(cx), Some(saved));
}

#[gpui_kit::test]
fn a_long_dirty_filename_keeps_its_dirty_dot_outside_the_truncated_title(cx: &mut TestAppContext) {
    let long = "a_very_long_filename_that_exceeds_the_tab_title_width_limit.txt";
    let cx = &mut open_app_with(cx, |sb| {
        let root = repo(sb, "app");
        sb.commit_files(&root, "long", [(long, "base\n")]);
    });
    let root = cx.sb.root().join("repos/app");
    let tab: gpui_kit::SharedString = format!("doc.file.{long}").into();
    open(cx, &root, None, long, Some(1));
    shown(cx, "base");
    cx.input("X");
    let tab_id = ElementId::from(tab.clone());
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("tab.dirty")
                .into_iter()
                .any(|e| e.path().contains(&tab_id))
        })
    });
    let (tab_bounds, dirty_bounds, close_bounds) = cx.update(|w, cx| {
        w.render_frame(cx);
        (
            w.find(tab.clone()).bounds(),
            w.within(tab.clone()).find("tab.dirty").bounds(),
            w.within(tab.clone()).find("tab.close").bounds(),
        )
    });
    assert!(
        cx.find(tab)
            .and_then(|e| e.label().map(str::to_owned))
            .is_some_and(|l| l.ends_with('•'))
    );
    assert!(dirty_bounds.size.width > px(0.));
    assert!(dirty_bounds.left() >= close_bounds.left());
    assert!(dirty_bounds.right() <= close_bounds.right());
    assert!(dirty_bounds.right() <= tab_bounds.right());
}

#[gpui_kit::test]
fn a_local_save_checks_the_disk_before_the_file_watch_returns(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let root = repo(sb, "app");
        sb.commit_files(
            &root,
            "notes",
            [("a/notes.txt", "base\n"), ("b/notes.txt", "other\n")],
        );
    });
    let root = cx.sb.root().join("repos/app");
    let file = root.join("a/notes.txt");
    let tab = "doc.file.a/notes.txt";
    let dirty = |cx: &mut VisualTestContext| label(cx, tab).is_some_and(|l| l.ends_with('•'));
    open(cx, &root, None, "a/notes.txt", Some(1));
    shown(cx, "base");
    cx.input("my ");
    wait_until(cx, dirty);

    let repo = root.to_str().unwrap();
    let (started, release) = detached_core::testutil::hold_file_read(repo, "a/notes.txt");
    cx.update(|_, cx| invalidate::status(cx, repo).detach());
    wait_until(cx, |_| started.try_recv().is_ok());
    std::fs::write(&file, "first external\n").unwrap();
    assert!(cx.find("code.changed").is_none());
    cx.click("file.save");
    wait_until(cx, |cx| cx.find("code.changed").is_some());
    assert_eq!(label(cx, "code.keep").as_deref(), Some("Keep draft"));
    assert_eq!(
        label(cx, "code.reload").as_deref(),
        Some("Reload from disk")
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"first external\n");
    assert_eq!(editor_text(cx).as_deref(), Some("my base\n"));
    assert!(dirty(cx));

    std::fs::write(&file, "second external\n").unwrap();
    cx.click("code.keep");
    assert!(dirty(cx) && cx.find("code.changed").is_none());
    assert_eq!(std::fs::read(&file).unwrap(), b"second external\n");
    cx.press("secondary-s");
    wait_until(cx, |cx| cx.find("code.changed").is_some());
    assert_eq!(editor_text(cx).as_deref(), Some("my base\n"));
    assert_eq!(std::fs::read(&file).unwrap(), b"second external\n");
    assert!(dirty(cx));

    std::fs::write(&file, "latest external\n").unwrap();
    cx.click("code.reload");
    assert!(dirty(cx));
    assert_eq!(editor_text(cx).as_deref(), Some("my base\n"));
    release.send(()).unwrap();
    wait_until(cx, |cx| {
        editor_text(cx).as_deref() == Some("latest external\n")
    });
    assert!(!dirty(cx) && cx.find("code.changed").is_none());
    assert_eq!(std::fs::read(&file).unwrap(), b"latest external\n");
    assert_eq!(std::fs::read(root.join("b/notes.txt")).unwrap(), b"other\n");
}

#[gpui_kit::test]
fn closing_a_changed_file_tab_asks_and_a_disk_change_is_offered_to_it(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    md_source(cx);
    let app = cx.sb.repo("app");
    let repo = app.display().to_string();
    open(cx, &app, None, "README.md", Some(1));
    shown(cx, "line 60");
    cx.input("X");
    wait_until(cx, readme_changed);

    write(
        &app,
        [("README.md", readme_text(&[(50, "line 50 edited")]))],
    );
    cx.update(|_, cx| invalidate::status(cx, &repo).detach());
    wait_until(cx, |cx| cx.find("code.changed").is_some());
    assert!(editor_text(cx).is_some_and(|t| t.starts_with("Xline 1\n") && !t.contains("edited")));
    cx.click("code.reload");
    wait_until(cx, |cx| {
        editor_text(cx).is_some_and(|t| t.contains("line 50 edited"))
    });
    assert!(!readme_changed(cx));

    cx.input("Y");
    wait_until(cx, readme_changed);
    write(&app, [("README.md", readme_text(&[(50, "line 50 again")]))]);
    cx.update(|_, cx| invalidate::status(cx, &repo).detach());
    wait_until(cx, |cx| cx.find("code.changed").is_some());
    cx.click("code.keep");
    assert!(readme_changed(cx) && editor_text(cx).is_some_and(|t| t.starts_with("Yline 1\n")));

    cx.update(|w, cx| w.within(README_TAB).click("tab.close", cx));
    settle(cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    settle(cx);
    assert!(cx.find(README_TAB).is_some());
    cx.update(|w, cx| w.within(README_TAB).click("tab.close", cx));
    settle(cx);
    cx.simulate_prompt_answer("Discard");
    wait_until(cx, |cx| cx.find(README_TAB).is_none());
    assert!(
        !std::fs::read_to_string(app.join("README.md"))
            .unwrap()
            .contains('Y')
    );
}

#[gpui_kit::test]
fn show_diff_compares_a_file_with_its_ref_or_with_head(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    md_source(cx);
    let app = cx.sb.repo("app");
    open(cx, &app, Some("main"), "README.md", None);
    shown(cx, "line 60");
    cx.press("secondary-d");
    wait_until(cx, |cx| {
        text(cx, "new", 5).as_deref() == Some("line 5 changed")
    });
    assert_eq!(
        label(cx, "diff.pill").as_deref(),
        Some("main ↔ Working tree")
    );

    write(&app, [("src/new.ts", "export const old = 2\n")]);
    open(cx, &app, None, "src/new.ts", None);
    shown(cx, "old = 2");
    cx.press("secondary-d");
    wait_until(cx, |cx| {
        text(cx, "new", 1).as_deref() == Some("export const old = 2")
    });
    assert_eq!(
        label(cx, "diff.pill").as_deref(),
        Some("HEAD ↔ Working tree")
    );
    let old = text(cx, "old", 1);
    assert_eq!(
        old.as_deref(),
        Some("export const old = 1"),
        "from where the rename started"
    );
}

/// Handlers for `ids` that record that they ran, as the last registrations.
fn record(
    cx: &mut VisualTestContext,
    ids: &[&'static str],
) -> (Rc<RefCell<Vec<&'static str>>>, Vec<Registration>) {
    let ran = Rc::new(RefCell::new(vec![]));
    let regs = cx.update(|_, cx| {
        ids.iter()
            .map(|&id| {
                let ran = ran.clone();
                let push = move |_: &mut Window, _: &mut gpui_kit::App| ran.borrow_mut().push(id);
                actions::register(cx, id, "Recorded", Group::View, push)
            })
            .collect()
    });
    (ran, regs)
}

#[gpui_kit::test]
fn the_viewer_editor_leaves_the_apps_chords_to_the_app(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    md_source(cx);
    let app = cx.sb.repo("app");
    open(cx, &app, None, "README.md", None);
    shown(cx, "line 60");
    open(cx, &app, None, "src/index.ts", None);
    shown(cx, "export {}");
    cx.press("secondary-a");
    assert_eq!(cursor(cx), "export {}\n", "Cmd+C is the editor's");
    let ids = ["diff.next", "diff.prev", "find.inFiles"];
    let (ran, _regs) = record(cx, &ids);
    for key in ["f7", "shift-f7", "secondary-shift-f"] {
        cx.press(key);
    }
    assert_eq!(*ran.borrow(), ids);
    assert_eq!(editors(cx).len(), 1, "Cmd+Shift+F opened no replace field");
    let back = if cfg!(target_os = "macos") {
        "cmd-["
    } else {
        "alt-left"
    };
    cx.press(back);
    shown(cx, "line 60");
    assert_eq!(label(cx, "viewer.name").as_deref(), Some("README.md"));
    cx.press("secondary-f");
    let find = editors(cx);
    assert_eq!(find.len(), 2, "Cmd+F opened the editor's find field");
    let focused: Vec<_> = find.iter().filter(|e| e.focused() == Some(true)).collect();
    assert_eq!(focused.len(), 1);
    assert!(!focused[0].value().unwrap_or_default().contains("line 60"));
}

/// The texts reading `text` in a fresh frame.
fn painted(cx: &mut VisualTestContext, text: &str) -> Vec<TextSnapshot> {
    let all = cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w)
    });
    all.into_iter().filter(|t| t.text() == text).collect()
}

fn visible(cx: &mut VisualTestContext, text: &str) -> bool {
    painted(cx, text).iter().any(|t| t.visible())
}

/// Clicks the start of `text` in the markdown view, `down` of the way down its lines.
fn click_text(cx: &mut VisualTestContext, text: &str, down: f32) {
    let t = painted(cx, text).into_iter().find(|t| t.visible()).unwrap();
    let root = cx.find("markdown").unwrap().bounds().origin;
    let b = t.bounds();
    let at = point(b.left() + px(3.), b.top() + b.size.height * down) - root;
    cx.update(|w, cx| w.click_at("markdown", at, cx));
    settle(cx);
}

fn description(cx: &mut VisualTestContext, id: &'static str) -> Option<String> {
    cx.find(id).and_then(|e| e.description().map(Into::into))
}

fn md_preview(cx: &mut VisualTestContext) -> Option<bool> {
    cx.update(|_, cx| ui_state::get::<bool>("viewer.mdPreview", cx))
}

/// A guide longer than the piece the preview shows in one frame.
fn guide() -> String {
    let filler = "A filler paragraph, long enough to make this guide several pieces long.\n\n";
    let filler = filler.repeat(80);
    format!(
        "# Guide\n\n[Usage](#usage)\n\n[Other](other.md)\n\n[Web](https://example.com/x)\n\n\
         ![logo](img/logo.svg)\n\n- [x] done\n\n```ts\nconst a = 1\n```\n\n\
         ```mermaid\ngraph TD; A-->B\n```\n\n```mermaid\ngraph TD; A-->\n```\n\n\
         {filler}## Usage\n\nend\n"
    )
}

#[gpui_kit::test]
fn markdown_previews_code_diagrams_anchors_and_links_and_source_sticks(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let lib = cx.sb.repo("lib");
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    let files = [
        ("docs/guide.md", guide()),
        ("docs/other.md", "# Other\n".into()),
        ("docs/img/logo.svg", svg.into()),
    ];
    cx.sb.commit_files(&lib, "docs", files);
    open(cx, &lib, None, "docs/guide.md", None);
    wait_until(cx, |cx| visible(cx, "Guide"));
    let (h1, usage, done) = (
        painted(cx, "Guide")[0].bounds(),
        painted(cx, "Usage")[0].bounds(),
        painted(cx, "done")[0].bounds(),
    );
    assert!(h1.size.height > done.size.height * 1.3, "a large h1");
    assert!(
        usage.top() - h1.bottom() >= px(16.),
        "space under the h1 rule"
    );
    assert!(
        painted(cx, "[x] done").is_empty(),
        "the task box is no text"
    );
    assert!(visible(cx, "const a = 1"));

    wait_until(cx, |cx| cx.find("md.mermaid.error").is_some());
    wait_until(cx, |cx| cx.find("md.mermaid").is_some());
    assert_eq!(cx.update(|w, _| w.find_all("md.mermaid").len()), 1);
    let error = label(cx, "md.mermaid.error").unwrap();
    assert!(error.contains("invalid flowchart edge syntax"), "{error}");
    let source = label(cx, "md.mermaid.source");
    assert_eq!(
        source.as_deref(),
        Some("graph TD; A-->"),
        "a failed diagram shows its source"
    );
    assert_eq!(description(cx, "md.mermaid").as_deref(), Some("light"));
    for (mode, name) in [(ThemeMode::Dark, "dark"), (ThemeMode::Light, "light")] {
        cx.update(|w, cx| Theme::change(mode, Some(w), cx));
        wait_until(cx, |cx| {
            description(cx, "md.mermaid").as_deref() == Some(name)
        });
    }

    click_text(cx, "Web", 0.5);
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/x"));
    assert!(!visible(cx, "end"));
    click_text(cx, "Usage", 0.5);
    wait_until(cx, |cx| visible(cx, "end"));
    assert!(!visible(cx, "Guide"), "scrolled to the h2");
    let (h2, end) = (
        painted(cx, "Usage")
            .into_iter()
            .find(|t| t.visible())
            .unwrap()
            .bounds(),
        painted(cx, "end")
            .into_iter()
            .find(|t| t.visible())
            .unwrap()
            .bounds(),
    );
    assert!(
        end.top() - h2.bottom() >= px(16.),
        "space under the h2 rule"
    );

    open(cx, &lib, None, "docs/guide.md", None);
    wait_until(cx, |cx| visible(cx, "Other"));
    click_text(cx, "Other", 0.5);
    wait_until(cx, |cx| {
        label(cx, "viewer.name").as_deref() == Some("other.md")
    });
    wait_until(cx, |cx| visible(cx, "Other") && !visible(cx, "Guide"));

    cx.update(|w, cx| w.within("viewer.md").click(0usize, cx));
    settle(cx);
    shown(cx, "# Other");
    assert!(cx.find("markdown").is_none());
    assert_eq!(md_preview(cx), Some(false));
    open(cx, &lib, None, "docs/guide.md", None);
    shown(cx, "# Guide");
    assert!(cx.find("markdown").is_none(), "Source sticks");
}

#[gpui_kit::test]
fn markdown_preview_toggles_and_a_line_shows_the_source(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = cx.sb.repo("app");
    let toggle = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| actions::run(w, cx, "markdown.preview"));
        settle(cx);
    };
    open(cx, &app, None, "README.md", None);
    wait_until(cx, |cx| cx.find("markdown").is_some());
    toggle(cx);
    shown(cx, "line 60");
    assert_eq!(md_preview(cx), Some(false));
    toggle(cx);
    assert!(cx.find("markdown").is_some());
    assert_eq!(md_preview(cx), Some(true));

    open(cx, &app, None, "README.md", Some(6));
    shown(cx, "line 60");
    assert!(cx.find("markdown").is_none(), "a line shows in the source");
    assert_eq!(rest_of_line(cx), "line 6");
    open(cx, &app, None, "README.md", None);
    wait_until(cx, |cx| cx.find("markdown").is_some());
    cx.press("secondary-l");
    assert!(cx.find("markdown").is_none(), "Go to Line shows the source");
    cx.press("escape");
    assert_eq!(md_preview(cx), Some(true), "neither is remembered");
}

#[gpui_kit::test]
fn forge_markdown_breaks_lines_and_opens_only_web_links(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let links = Links::Forge {
        project_url: "https://git.example.com/gitlab/group/app".into(),
        base_url: "https://git.example.com/gitlab".into(),
        gitlab: true,
    };
    let text = "[the docs](docs/a.md)\n[this](javascript:alert(1))";
    let cx = app
        .cx
        .add_window_view(|_, cx| {
            let opts = markdown_options(links, true, cx);
            Markdown::new(text, opts, cx)
        })
        .1;
    wait_until(cx, |cx| visible(cx, "the docs\nthis"));
    click_text(cx, "the docs\nthis", 0.25);
    let docs = "https://git.example.com/gitlab/group/app/docs/a.md";
    assert_eq!(cx.opened_url().as_deref(), Some(docs));
    click_text(cx, "the docs\nthis", 0.75);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some(docs),
        "javascript: does nothing"
    );
}

#[gpui_kit::test]
fn agent_markdown_links_every_image_and_fetches_none(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = asked.clone();
    app.cx.update(|_, cx| {
        cx.set_global(ImageFetch(Arc::new(move |url| {
            log.lock().unwrap().push(url.into());
            None
        })))
    });
    let images = [
        ("f", None),
        ("a", Some("https://x.invalid/a.png")),
        ("b", Some("http://x.invalid/b.png")),
        ("c", Some("https://x.invalid/c.png")),
        ("d", Some("https://x.invalid/d.png")),
        ("e inline", Some("https://x.invalid/e.png")),
    ];
    let text = "![a](https://x.invalid/a.png)\n\n![b](http://x.invalid/b.png)\n\n![c][r]\n\n\
        <img src=\"https://x.invalid/d.png\" alt=\"d\">\n\n<img alt=e src='https://x.invalid/e.png'> inline\n\n\
        ![f](//x.invalid/f.png)\n\n[r]: https://x.invalid/c.png\n";
    let links = Links::Agent {
        folder: app.sb.root(),
        rev: None,
    };
    let agent = app
        .cx
        .add_window_view(|_, cx| {
            let opts = markdown_options(links, true, cx);
            Markdown::new(text, opts, cx)
        })
        .1;
    for (label, url) in images {
        wait_until(agent, |cx| visible(cx, label));
        click_text(agent, label, 0.5);
        assert_eq!(agent.opened_url().as_deref(), url, "{label}");
    }
    assert_eq!(
        *asked.lock().unwrap(),
        Vec::<String>::new(),
        "agent text fetches nothing"
    );

    let links = Links::Forge {
        project_url: "https://github.com/owner/app".into(),
        base_url: "https://github.com".into(),
        gitlab: false,
    };
    let forge = app
        .cx
        .add_window_view(|_, cx| {
            let opts = markdown_options(links, true, cx);
            Markdown::new(text, opts, cx)
        })
        .1;
    wait_until(forge, |_| asked.lock().unwrap().len() >= 4);
    settle(forge);
    let mut fetched = asked.lock().unwrap().clone();
    fetched.sort();
    let https = ["a", "c", "d", "e"].map(|n| format!("https://x.invalid/{n}.png"));
    assert_eq!(
        fetched, https,
        "a file's or MR's https images load; http and // do not"
    );
}

fn make_current(cx: &mut VisualTestContext, repo: &Path) {
    let repo = repo.display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(repo), cx));
    settle(cx);
}

fn open_changes(cx: &mut VisualTestContext) {
    open_tab(cx, "tool.Changes");
}

/// The Changes list as drawn: "title: N files" for a group, "name status" for a file.
fn changes(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        let text = |e: ElementSnapshot, sep| {
            let (label, desc) = (e.label().unwrap_or(""), e.description().unwrap_or(""));
            format!("{label}{sep}{desc}")
        };
        (0usize..)
            .map_while(|i| match w.try_find(("changes.group", i)) {
                Some(g) => Some(text(g, ": ")),
                None => w.try_find(("changes.row", i)).map(|r| text(r, " ")),
            })
            .collect()
    })
}

fn row_focused(cx: &mut VisualTestContext) -> Option<bool> {
    cx.find("changes.rows").and_then(|e| e.focused())
}

fn double_click(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
    cx.update(|w, cx| w.double_click(id, cx));
    settle(cx);
}

#[gpui_kit::test]
fn local_changes_wait_for_each_checkout_and_keep_the_list_during_refresh(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "clean");
        write(&repo(sb, "dirty"), [("draft.txt", "draft\n")]);
    });
    wait_until(&mut app, |app| {
        app.update(|_, cx| !invalidate::rescanning(cx))
    });
    let [dirty, clean] = ["dirty", "clean"].map(|name| app.sb.path(&format!("repos/{name}")));
    for path in [&dirty, &clean] {
        app.repo(path.to_str().unwrap(), |r, cx| {
            r.status = None;
            cx.notify();
        });
    }
    make_current(&mut app, &dirty);
    open_changes(&mut app);
    assert_eq!(
        label(&mut app, "changes.empty").as_deref(),
        Some("Loading status…")
    );
    app.click("changes.refresh");
    let draft = ["Unversioned Files: 1 file", "draft.txt untracked"];
    wait_until(&mut app, |app| changes(app) == draft);

    app.update(|w, cx| {
        w.click("changes.refresh", cx);
        w.render_frame(cx);
        assert!(w.try_find("changes.status").is_none());
        assert_eq!(w.find(("changes.row", 1usize)).label(), Some("draft.txt"));
    });
    wait_until(&mut app, |app| {
        app.update(|_, cx| !invalidate::status_loading(cx, dirty.to_str().unwrap()))
    });
    make_current(&mut app, &clean);
    assert!(changes(&mut app).is_empty());
    assert_eq!(
        label(&mut app, "changes.empty").as_deref(),
        Some("Loading status…")
    );
    app.repo(clean.to_str().unwrap(), |r, cx| {
        r.status = Some(Err("Cannot read index".into()));
        cx.notify();
    });
    assert_eq!(
        label(&mut app, "changes.empty").as_deref(),
        Some("Status unavailable · Cannot read index")
    );
    app.click("changes.refresh");
    wait_until(&mut app, |app| {
        label(app, "changes.empty").as_deref() == Some("No local changes")
    });
    app.workspace(|w, cx| w.set_current(None, cx));
    assert_eq!(
        label(&mut app, "changes.empty").as_deref(),
        Some("No local changes")
    );
}

#[gpui_kit::test]
fn reopening_local_changes_offline_keeps_the_host_list_until_reconnect(cx: &mut TestAppContext) {
    use detached_core::error::Error;
    use futures::StreamExt;
    use kernel::calls::{Pipe, serve_local};
    use kernel::remote::{LinkState, Remote};

    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "clean");
        write(&repo(sb, "dirty"), [("draft.txt", "draft\n")]);
    });
    let [dirty, clean] = ["dirty", "clean"].map(|name| home.sb.path(&format!("repos/{name}")));
    let workspace = home.workspace(|w, _| w.local_id().workspace.clone());
    let mut client = open_app(cx);
    open_changes(&mut client);
    client.click("sessions.fold");
    assert_eq!(
        label(&mut client, "changes.empty").as_deref(),
        Some("No repository")
    );
    let online = Rc::new(Cell::new(true));
    let pipes = Rc::new(RefCell::new(Vec::new()));
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Pipe>();
    let served = pipes.clone();
    let _accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                served
                    .borrow_mut()
                    .push(cx.update(|cx| serve_local(cx, pipe)));
            }
        })
    });
    let remote = client.update(|_, cx| {
        let online = online.clone();
        Remote::connect(
            "home".into(),
            workspace,
            move || {
                std::future::ready(if online.get() {
                    let (client, host) = Pipe::pair();
                    tx.unbounded_send(host)
                        .map(|()| client)
                        .map_err(|_| Error::Other("Test host closed".into()))
                } else {
                    Err(Error::Other("Test host offline".into()))
                })
            },
            cx,
        )
    });
    let connected = |app: &mut VisualTestContext| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    };
    wait_until(&mut client, connected);
    let scope = client.update(|_, cx| remote.read(cx).scope().id().clone());
    client.workspace(|w, cx| w.switch_scope(&scope, cx));
    client.click("sessions.row.main");
    make_current(&mut client, &dirty);
    open_changes(&mut client);
    let draft = ["Unversioned Files: 1 file", "draft.txt untracked"];
    let rail = "sessions.row.main.changed";
    wait_until(&mut client, |app| {
        changes(app) == draft && label(app, rail).as_deref() == Some("1 changed file")
    });
    online.set(false);
    pipes.borrow_mut().clear();
    wait_until(&mut client, |app| !connected(app));
    client.update(|w, cx| w.within("tool.Changes").click("tab.close", cx));
    wait_until(&mut client, |app| app.find("tool.Changes").is_none());
    client.click("sessions.row.main");
    assert!(client.find(rail).is_none());
    for i in 0..2usize {
        assert_eq!(
            client.find(("overview.status", i)).unwrap().label(),
            Some("Host offline")
        );
    }
    open_changes(&mut client);
    assert_eq!(changes(&mut client), draft);
    assert_eq!(
        label(&mut client, "changes.status").as_deref(),
        Some("Host offline · Showing last known changes")
    );
    make_current(&mut client, &clean);
    assert_eq!(
        label(&mut client, "changes.empty").as_deref(),
        Some("Host offline · No changes at last check")
    );

    make_current(&mut client, &dirty);
    home.workspace(|w, cx| {
        let local = w.local_id().clone();
        w.project_status(
            &local,
            dirty.to_str().unwrap(),
            Err("Host index unavailable".into()),
            cx,
        );
    });
    online.set(true);
    client.update(|_, cx| remote.read(cx).retry());
    wait_until(&mut client, |app| {
        connected(app)
            && label(app, "changes.empty").as_deref()
                == Some("Status unavailable · Host index unavailable")
    });
    assert!(changes(&mut client).is_empty());
    client.click("changes.refresh");
    wait_until(&mut client, |app| {
        changes(app) == draft
            && app.find("changes.status").is_none()
            && label(app, rail).as_deref() == Some("1 changed file")
    });
    make_current(&mut client, &clean);
    assert_eq!(
        label(&mut client, "changes.empty").as_deref(),
        Some("No local changes")
    );
}

#[gpui_kit::test]
fn changes_show_a_diff_on_click_the_file_on_cmd_down_and_focus_the_diff_on_double_click(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    open_changes(cx);
    let app = cx.sb.repo("app");
    make_current(cx, &app);
    let want = [
        "Changes: 2 files",
        "README.md modified",
        "new.ts renamed",
        "Unversioned Files: 1 file",
        "notes.txt untracked",
    ];
    wait_until(cx, |cx| changes(cx) == want);
    cx.click(("changes.row", 1usize));
    wait_until(cx, |cx| cx.find("diff.pill").is_some());
    assert_eq!(
        label(cx, "diff.pill").as_deref(),
        Some("HEAD ↔ Working tree")
    );
    assert_eq!(label(cx, "viewer.name").as_deref(), Some("README.md"));
    assert_eq!(row_focused(cx), Some(true));
    cx.press("secondary-down");
    wait_until(cx, |cx| cx.find("diff.pill").is_none());
    assert_eq!(label(cx, "viewer.name").as_deref(), Some("README.md"));

    double_click(cx, ("changes.row", 1usize));
    wait_until(cx, |cx| focused(cx) == Some(true));
    assert_eq!(
        label(cx, "diff.pill").as_deref(),
        Some("HEAD ↔ Working tree")
    );
    assert_eq!(current_line(cx), "line 5 changed");
    cx.press("f7");
    assert_eq!(current_line(cx), "line 50 changed");
}

#[gpui_kit::test]
fn compare_lists_the_branchs_changes_since_the_merge_base(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_changes(cx);
    let lib = cx.sb.repo("lib");
    make_current(cx, &lib);
    cx.update(|w, cx| w.within("changes.mode").click(1usize, cx));
    settle(cx);
    wait_until(cx, |cx| cx.find("changes.ab").is_some());
    assert_eq!(label(cx, "changes.ab").as_deref(), Some("↑2 ↓1"));
    let want = ["feature.txt added", "index.ts modified"];
    assert_eq!(changes(cx), want);
    assert_eq!(label(cx, "changes.count").as_deref(), Some("2 files"));
    let field = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.within("changes.base").find("input-state")
        })
    };
    assert_eq!(field(cx).placeholder(), Some("origin/main"));
    assert_eq!(field(cx).value(), Some(""));

    cx.click(("changes.row", 1usize));
    wait_until(cx, |cx| {
        text(cx, "new", 1).as_deref() == Some("export const touched = true")
    });
    let base = cx.sb.git(&lib, &["merge-base", "HEAD", "origin/main"]);
    let pill = format!("{} ↔ Working tree", &base[..10]);
    assert_eq!(label(cx, "diff.pill"), Some(pill));

    cx.click("changes.base");
    wait_until(cx, |cx| cx.find(("suggest", 0usize)).is_some());
    let names: Vec<_> = (0usize..)
        .map_while(|i| cx.find(("suggest", i)))
        .filter_map(|e| e.label().map(String::from))
        .collect();
    assert!(names.contains(&"feature".to_string()), "{names:?}");
    assert!(names.contains(&"origin/main".to_string()), "{names:?}");
    cx.input("HEAD~1");
    cx.press("enter");
    let want = ["index.ts modified"];
    wait_until(cx, |cx| changes(cx) == want);
    assert_eq!(label(cx, "changes.ab").as_deref(), Some("↑1 ↓0"));
    assert_eq!(label(cx, "changes.count").as_deref(), Some("1 file"));

    // Reopened, the tool is still in Compare with the base, as Compare with Base Branch opens it.
    cx.click("doc.session-overview");
    assert!(changes(cx).is_empty());
    open_tab(cx, "tool.Changes");
    wait_until(cx, |cx| changes(cx) == want);
    assert_eq!(field(cx).value(), Some("HEAD~1"));

    cx.update(|w, cx| w.within("changes.mode").click(0usize, cx));
    settle(cx);
    assert!(cx.find("changes.base").is_none());
    wait_until(cx, |cx| {
        label(cx, "changes.empty").as_deref() == Some("No local changes")
    });
    assert!(changes(cx).is_empty());
}

#[gpui_kit::test]
fn a_repo_returned_to_compares_again_before_it_lists_changes(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_changes(cx);
    let lib = cx.sb.repo("lib");
    make_current(cx, &lib);
    cx.update(|w, cx| w.within("changes.mode").click(1usize, cx));
    wait_until(cx, |cx| cx.find("changes.ab").is_some());
    let solo = cx.sb.solo();
    make_current(cx, &solo);
    write(&lib, [("README.md", "changed\n")]);
    let path = lib.display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(path), cx));
    let empty = label(cx, "changes.empty");
    assert!(
        empty.is_some_and(|text| text.starts_with("Comparing with ")),
        "{:?}",
        changes(cx)
    );
    wait_until(cx, |cx| changes(cx).len() == 3);
    assert_eq!(label(cx, "changes.count").as_deref(), Some("3 files"));
}

#[gpui_kit::test]
fn arrows_step_through_files_enter_focuses_the_diff_and_cmd_d_shows_the_selection(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    open_changes(cx);
    let app = cx.sb.repo("app");
    make_current(cx, &app);
    wait_until(cx, |cx| changes(cx).len() == 5);
    let diff_of = |cx: &mut VisualTestContext, name: &str| {
        wait_until(cx, |cx| {
            label(cx, "viewer.name").as_deref() == Some(name) && focused(cx).is_some()
        });
    };
    cx.click(("changes.row", 1usize));
    cx.press("down");
    diff_of(cx, "new.ts");
    cx.press("down");
    diff_of(cx, "notes.txt");
    cx.press("down");
    let selected = |cx: &mut VisualTestContext, i: usize| {
        cx.find(("changes.row", i)).and_then(|e| e.selected())
    };
    assert_eq!(selected(cx, 4), Some(true), "the last stays selected");
    assert_eq!(row_focused(cx), Some(true));
    assert_eq!(focused(cx), Some(false));
    cx.press("up");
    diff_of(cx, "new.ts");
    cx.press("enter");
    wait_until(cx, |cx| focused(cx) == Some(true));

    // A diff is shown: Show Diff gives the selected change.
    let doc = readme(cx);
    show(cx, doc, false);
    diff_of(cx, "README.md");
    cx.press("secondary-d");
    diff_of(cx, "new.ts");
    assert_eq!(
        label(cx, "diff.pill").as_deref(),
        Some("HEAD ↔ Working tree")
    );
    // A file is shown: Show Diff gives the file's own.
    open(cx, &app, None, "src/index.ts", None);
    shown(cx, "export {}");
    cx.press("secondary-d");
    diff_of(cx, "index.ts");
    // Focus in Changes: the selected change again.
    open(cx, &app, None, "src/index.ts", None);
    shown(cx, "export {}");
    cx.click(("changes.group", 0usize));
    assert_eq!(row_focused(cx), Some(true));
    cx.press("secondary-d");
    diff_of(cx, "new.ts");
}

#[gpui_kit::test]
fn the_change_of_a_diff_shown_from_elsewhere_is_selected_in_changes(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_changes(cx);
    let app = cx.sb.repo("app");
    make_current(cx, &app);
    wait_until(cx, |cx| changes(cx).len() == 5);
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.splitDown"));
    settle(cx);
    let doc = readme(cx);
    show(cx, doc, false);
    let selected: Vec<_> = cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..5)
            .filter_map(|i| w.try_find(("changes.row", i)))
            .filter(|e| e.selected() == Some(true))
            .filter_map(|e| e.label().map(String::from))
            .collect()
    });
    assert_eq!(selected, ["README.md"]);
}

#[gpui_kit::test]
fn changes_group_conflicts_changes_and_unversioned_files_and_collapse(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "c");
        sb.git(&r, &["switch", "-qc", "side"]);
        sb.commit_files(
            &r,
            "side",
            [("README.md", "side\n"), ("side.txt", "side\n")],
        );
        sb.git(&r, &["switch", "-q", "main"]);
        sb.commit(&r, "README.md", "main\n", "main");
        // Exits 1 on the conflict.
        run(
            &sb.state.env(),
            &r,
            &["merge", "side"],
            Kind::Write,
            Opts::default(),
        )
        .unwrap();
        write(&r, [("u.txt", "u\n")]);
    });
    open_changes(cx);
    let want = [
        "Conflicts: 1 file",
        "README.md conflict",
        "Changes: 1 file",
        "side.txt added",
        "Unversioned Files: 1 file",
        "u.txt untracked",
    ];
    wait_until(cx, |cx| changes(cx) == want);
    cx.click(("changes.group", 0usize));
    let collapsed = &want[..1]
        .iter()
        .chain(&want[2..])
        .copied()
        .collect::<Vec<_>>();
    assert_eq!(&changes(cx), collapsed);
    assert_eq!(
        cx.find(("changes.group", 0usize))
            .and_then(|e| e.expanded()),
        Some(false)
    );
    cx.click(("changes.group", 0usize));
    assert_eq!(changes(cx), want);
}

#[gpui_kit::test]
fn compare_without_a_default_branch_says_so_and_refresh_reloads(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "solo");
        sb.git(&r, &["branch", "-m", "trunk"]);
    });
    open_changes(cx);
    wait_until(cx, |cx| {
        label(cx, "changes.empty").as_deref() == Some("No local changes")
    });
    write(&cx.sb.path("repos/solo"), [("new.txt", "x\n")]);
    cx.click("changes.refresh");
    wait_until(cx, |cx| {
        changes(cx) == ["Unversioned Files: 1 file", "new.txt untracked"]
    });

    cx.update(|w, cx| w.within("changes.mode").click(1usize, cx));
    settle(cx);
    let error = "no default branch found; type one to compare with";
    wait_until(cx, |cx| {
        label(cx, "changes.empty").as_deref() == Some(error)
    });
    cx.click("changes.base");
    cx.input("trunk");
    cx.press("enter");
    let empty = "No changes since trunk";
    wait_until(cx, |cx| {
        label(cx, "changes.empty").as_deref() == Some(empty)
    });
}

#[gpui_kit::test]
fn a_file_saved_in_the_current_repo_shows_in_changes_by_itself(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| _ = repo(sb, "solo"));
    open_changes(cx);
    cx.update(|_, cx| invalidate::watch(cx));
    wait_until(cx, |cx| {
        cx.update(|_, cx| invalidate::watching(cx)) && cx.find("changes.empty").is_some()
    });
    write(&cx.sb.path("repos/solo"), [("new.txt", "x\n")]);
    wait_watched(cx, |cx| {
        changes(cx) == ["Unversioned Files: 1 file", "new.txt untracked"]
    });
}

fn tree_rows(cx: &mut VisualTestContext) -> Vec<ElementSnapshot> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..)
            .map_while(|i| w.try_find(("tree.row", i)))
            .collect()
    })
}

/// The project tree's rows as drawn, by name.
fn tree(cx: &mut VisualTestContext) -> Vec<String> {
    let rows = tree_rows(cx).into_iter();
    rows.map(|e| e.label().unwrap_or_default().into()).collect()
}

/// The index and snapshot of the row named `name`.
fn tree_row(cx: &mut VisualTestContext, name: &str) -> (usize, ElementSnapshot) {
    let mut rows = tree_rows(cx).into_iter().enumerate();
    let row = rows.find(|(_, e)| e.label() == Some(name));
    row.unwrap_or_else(|| panic!("no row {name}"))
}

/// Whether the row named `name` is drawn with `description`; a reload may hide it a moment.
fn described(cx: &mut VisualTestContext, name: &str, description: &str) -> bool {
    (tree_rows(cx).iter()).any(|e| e.label() == Some(name) && e.description() == Some(description))
}

fn click_row(cx: &mut VisualTestContext, name: &str) {
    let i = tree_row(cx, name).0;
    cx.click(("tree.row", i));
}

fn copy_tree_path(cx: &mut VisualTestContext, row: (&'static str, usize)) -> String {
    cx.update(|w, cx| {
        w.right_click(row, cx);
        assert!(ui::menu::pick("Copy Absolute Path", w, cx));
        cx.read_from_clipboard().unwrap().text().unwrap()
    })
}

#[gpui_kit::test]
fn copying_a_tree_path_uses_the_clicked_checkout_and_keeps_selection(cx: &mut TestAppContext) {
    let mut roots = Vec::new();
    let app = &mut open_app_with(cx, |sb| {
        for name in ["alpha", "beta"] {
            let root = repo(sb, name);
            sb.commit_files(&root, "files", [("заметки 1.md", "shared name")]);
            roots.push(detached_core::os::canonical(&root).unwrap());
        }
    });
    make_current(app, &roots[0]);
    app.click("sessions.row.main");
    app.click("tree.files");
    wait_until(app, |app| app.find(("tree.root", 1usize)).is_some());
    // Leave both roots explicitly expanded, with beta current.
    for i in 0..2usize {
        let root = ("tree.root", i);
        if app.find(root).unwrap().expanded() == Some(true) {
            app.click(root);
        }
        app.click(root);
    }
    let filename = "заметки 1.md";
    wait_until(app, |app| {
        tree(app).iter().filter(|n| *n == filename).count() == 2
    });
    let rows: Vec<_> = tree_rows(app)
        .iter()
        .enumerate()
        .filter(|(_, row)| row.label() == Some(filename))
        .map(|(i, _)| i)
        .collect();
    let current = app.workspace(|w, _| w.session_current().map(String::from));
    let selected = selected_row(app);
    for (i, root) in rows.into_iter().zip(&roots) {
        let copied = copy_tree_path(app, ("tree.row", i));
        // macOS lists the temp dir as /var, a link to /private/var.
        let copied = detached_core::os::canonical(Path::new(&copied)).unwrap();
        assert_eq!(copied, root.join(filename));
    }
    assert_eq!(
        app.workspace(|w, _| w.session_current().map(String::from)),
        current
    );
    assert_eq!(selected_row(app), selected);
}

fn selected_row(cx: &mut VisualTestContext) -> Option<String> {
    let rows = tree_rows(cx).into_iter();
    rows.filter(|e| e.selected() == Some(true))
        .find_map(|e| e.label().map(String::from))
}

#[gpui_kit::test]
fn explorer_double_click_and_enter_keep_their_file_tabs(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let repo = repo(sb, "solo");
        sb.commit_files(
            &repo,
            "files",
            [("a.txt", "a"), ("folder/b.txt", "b"), ("c.txt", "c")],
        );
    });
    open_tree(cx, "solo");
    wait_until(cx, |cx| tree(cx).iter().any(|name| name == "a.txt"));
    let i = tree_row(cx, "a.txt").0;
    double_click(cx, ("tree.row", i));
    wait_until(cx, editor_focused);
    click_row(cx, "folder");
    cx.press("right");
    cx.press("down");
    assert_eq!(selected_row(cx).as_deref(), Some("b.txt"));
    cx.press("enter");
    click_row(cx, "c.txt");
    assert!(cx.find("doc.file.a.txt").is_some());
    assert!(cx.find("doc.file.folder/b.txt").is_some());
    assert!(cx.find("doc.file.c.txt").is_some());
}

#[gpui_kit::test]
fn collapsing_a_folder_folds_its_descendants(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let repo = repo(sb, "solo");
        sb.commit_files(&repo, "files", [("a/b/c/d.txt", "d")]);
    });
    open_tree(cx, "solo");
    wait_until(cx, |cx| tree(cx).iter().any(|name| name == "a"));
    for dir in ["a", "b", "c"] {
        click_row(cx, dir);
        wait_until(cx, |cx| tree_row(cx, dir).1.expanded() == Some(true));
    }
    wait_until(cx, |cx| tree(cx).iter().any(|name| name == "d.txt"));
    click_row(cx, "a");
    wait_until(cx, |cx| !tree(cx).iter().any(|name| name == "b"));
    click_row(cx, "a");
    wait_until(cx, |cx| tree(cx).iter().any(|name| name == "b"));
    assert_eq!(tree_row(cx, "b").1.expanded(), Some(false));
    assert!(!tree(cx).iter().any(|name| name == "c"));
}

/// Makes `repo` current and shows its Files in the session explorer.
fn open_tree(cx: &mut TestApp, repo: &str) {
    let repo = cx.sb.repo(repo);
    make_current(cx, &repo);
    if cx.find("tree.files").is_none() {
        cx.click("sessions.row.main");
    }
    cx.click("tree.files");
    wait_until(cx, |cx| !tree(cx).is_empty());
}

/// The layout, with related files in lib's src.
fn nest_layout(sb: &Sandbox) {
    layout(sb);
    let files = [("src/a.ts", ""), ("src/a.spec.ts", ""), ("src/b.ts", "")];
    sb.commit_files(&sb.repo("lib"), "nest", files);
}

fn shown_file(cx: &mut VisualTestContext) -> Option<Location> {
    cx.workspace(|w, _| match w.shown() {
        Some(Doc::File(loc)) => Some(loc.clone()),
        _ => None,
    })
}

#[gpui_kit::test]
fn related_files_nest_under_their_main_file_and_the_switch_flattens_the_tree(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, nest_layout);
    open_tree(cx, "lib");
    assert_eq!(tree(cx), ["src", "feature.txt", "README.md"]);
    click_row(cx, "src");
    let want = [
        "src",
        "components",
        "a.ts",
        "b.ts",
        "index.ts",
        "old.ts",
        "feature.txt",
        "README.md",
    ];
    assert_eq!(tree(cx), want);
    assert_eq!(tree_row(cx, "src").1.expanded(), Some(true));
    assert_eq!(tree_row(cx, "a.ts").1.expanded(), Some(false));

    let i = tree_row(cx, "a.ts").0;
    cx.click(("tree.chevron", i));
    assert_eq!(&tree(cx)[2..5], ["a.ts", "a.spec.ts", "b.ts"]);
    assert_eq!(shown_file(cx), None, "the chevron does not open the file");

    cx.click("tree.browse");
    cx.click("tree.nesting");
    let flat = ["src", "components", "a.spec.ts", "a.ts", "b.ts"];
    assert_eq!(&tree(cx)[..5], flat);
    assert_eq!(
        cx.find("tree.nesting").and_then(|e| e.checked()),
        Some(false)
    );
    let saved = cx.update(|_, cx| ui_state::get::<bool>("tree.nesting", cx));
    assert_eq!(saved, Some(false));

    click_row(cx, "b.ts");
    wait_until(cx, editor_focused);
    assert_eq!(label(cx, "viewer.name").as_deref(), Some("b.ts"));
    let loc = shown_file(cx).unwrap();
    assert_eq!((loc.path.as_str(), loc.rev), ("src/b.ts", None));
    assert_eq!(selected_row(cx).as_deref(), Some("b.ts"));
}

#[gpui_kit::test]
fn leaf_files_omit_icon_and_indent_by_space_lg(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, nest_layout);
    open_tree(cx, "lib");
    assert_eq!(tree(cx), ["src", "feature.txt", "README.md"]);
    let left = cx.update(|w, cx| {
        w.render_frame(cx);
        (0..3usize)
            .map(|i| {
                w.within(("tree.row", i))
                    .try_find("name")
                    .unwrap()
                    .bounds()
                    .left()
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(left[1], left[2], "leaf file names align: {left:?}");
    assert_eq!(
        left[0] - left[1],
        ui::theme::control::ICON + ui::space::XS,
        "leaf files omit the folder icon: {left:?}"
    );
    click_row(cx, "src");
    wait_until(cx, |cx| tree(cx).iter().any(|n| n == "index.ts"));
    let child_ix = tree_row(cx, "index.ts").0;
    let child_left = cx.update(|w, cx| {
        w.render_frame(cx);
        w.within(("tree.row", child_ix))
            .try_find("name")
            .unwrap()
            .bounds()
            .left()
    });
    assert_eq!(child_left - left[1], ui::space::LG);
}

#[gpui_kit::test]
fn arrows_move_right_expands_left_collapses_or_goes_to_the_parent_and_enter_opens(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, nest_layout);
    open_tree(cx, "lib");
    cx.press("up");
    assert_eq!(selected_row(cx), None, "keys need focus in the tree");
    click_row(cx, "src");
    assert_eq!(cx.find("tree.rows").and_then(|e| e.focused()), Some(true));
    let step = |cx: &mut VisualTestContext, key: &str, want: &str| {
        cx.press(key);
        assert_eq!(selected_row(cx).as_deref(), Some(want), "after {key}");
    };
    step(cx, "down", "components");
    step(cx, "right", "components");
    step(cx, "down", "comp-01.ts");
    step(cx, "left", "components");
    step(cx, "left", "components");
    assert_eq!(tree(cx)[2], "a.ts", "Left collapsed components");
    step(cx, "down", "a.ts");
    step(cx, "right", "a.ts");
    step(cx, "down", "a.spec.ts");
    step(cx, "left", "a.ts");
    step(cx, "left", "a.ts");
    assert_eq!(tree(cx)[3], "b.ts", "Left collapsed a.ts");
    step(cx, "left", "src");
    step(cx, "left", "src");
    assert_eq!(tree(cx), ["src", "feature.txt", "README.md"]);
    cx.press("up");
    assert_eq!(selected_row(cx), None, "the repository root is selected");
    for _ in 0..4 {
        cx.press("down");
    }
    assert_eq!(selected_row(cx).as_deref(), Some("README.md"), "clamped");
    cx.press("up");
    cx.press("enter");
    wait_until(cx, editor_focused);
    assert_eq!(label(cx, "viewer.name").as_deref(), Some("feature.txt"));
}

#[gpui_kit::test]
fn explorer_roots_leave_the_common_branch_in_the_session_header(cx: &mut TestAppContext) {
    use detached_core::sessions;
    let branch = "feature/application-maintenance";
    let mut id = String::new();
    let mut app = open_app_with(cx, |sb| {
        let paths = ["api", "web"].map(|name| {
            let repo = repo(sb, &format!("health-application/{name}"));
            let tree = sb.path(&format!("{name}-tree"));
            let path = tree.display().to_string();
            sb.git(&repo, &["worktree", "add", "-b", branch, &path]);
            path
        });
        let ws = &sb.state.get_settings().workspaces[0].id;
        id = sessions::adopt(&sb.state, ws, "Maintenance", &paths)
            .unwrap()
            .id;
    });
    app.workspace(|w, cx| w.switch_session(&id, cx));
    wait_until(&mut app, |cx| {
        cx.find(("tree.root", 1usize))
            .is_some_and(|e| e.description() == Some(branch))
    });
    let explorer = app.find("session.explorer").unwrap().bounds();
    for (i, leaf) in ["api", "web"].into_iter().enumerate() {
        let row = app.find(("tree.root", i)).unwrap();
        assert_eq!(
            row.label(),
            Some(format!("health-application/{leaf}").as_str())
        );
        assert!(row.bounds().left() >= explorer.left() && row.bounds().right() <= explorer.right());
        assert!(app.find(("tree.root.detail", i)).is_none());
    }
    app.click("tree.changes");
    assert_eq!(
        label(&mut app, "tree.clean").as_deref(),
        Some("2 clean"),
        "Clean repos fold under one row with no 0 detail"
    );
    assert!(app.find(("tree.root.detail", 0usize)).is_none());
}

#[gpui_kit::test]
fn the_changes_switch_counts_only_the_current_sessions_changes(cx: &mut TestAppContext) {
    use detached_core::sessions;

    let mut id = String::new();
    let mut app = open_app_with(cx, |sb| {
        let outside = repo(sb, "outside");
        write(
            &outside,
            [
                ("one.txt", "dirty\n"),
                ("two.txt", "dirty\n"),
                ("three.txt", "dirty\n"),
            ],
        );
        let trees = ["api", "web"].map(|name| {
            let repo = repo(sb, name);
            let tree = sb.path(&format!("{name}-tree"));
            let path = tree.display().to_string();
            sb.git(&repo, &["worktree", "add", "-b", "work", &path]);
            write(&tree, [("dirty.txt", "dirty\n")]);
            path
        });
        let ws = &sb.state.get_settings().workspaces[0].id;
        id = sessions::adopt(&sb.state, ws, "Work", &trees).unwrap().id;
    });
    app.click("sessions.row.main");
    assert_changes_count(&mut app, "3");
    app.workspace(|w, cx| w.switch_session(&id, cx));
    assert_changes_count(&mut app, "2");

    for (name, count) in [("web-tree", "1"), ("api-tree", "0")] {
        let tree = detached_core::os::canonical(&app.sb.path(name)).unwrap();
        std::fs::remove_file(tree.join("dirty.txt")).unwrap();
        app.update(|_, cx| invalidate::status(cx, &tree.to_string_lossy()).detach());
        assert_changes_count(&mut app, count);
    }
    app.workspace(|w, cx| w.switch_session(sessions::MAIN, cx));
    assert_changes_count(&mut app, "3");
}

fn assert_changes_count(cx: &mut VisualTestContext, count: &str) {
    wait_until(cx, |cx| {
        cx.find("tree.changes")
            .is_some_and(|e| e.description() == Some(count))
    });
    assert!(
        painted(cx, count)
            .iter()
            .any(|t| { t.visible() && t.path().contains(&ElementId::from("tree.changes")) })
    );
}

#[gpui_kit::test]
fn checkout_aliases_count_once_in_the_changes_badge_and_overview(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let repo = repo(sb, "app");
        write(&repo, [("dirty.txt", "dirty\n")]);
        let alias = repo.join("../app").display().to_string();
        detached_core::api::add_folder(&sb.state, None, alias).unwrap();
    });
    cx.click("sessions.row.main");
    cx.workspace(|w, _| {
        let repos = w.session_repos();
        assert_eq!(repos.len(), 2);
        assert_eq!(w.repo(&repos[0].path), w.repo(&repos[1].path));
    });
    assert_eq!(cx.find("tree.changes").unwrap().description(), Some("1"));
    assert_changes_count(cx, "1");
    assert!(painted(cx, "1 changed file").iter().any(|t| {
        t.visible()
            && t.path()
                .contains(&ElementId::from("overview.checkoutSummary"))
    }));
}

#[gpui_kit::test]
fn the_ref_field_browses_a_ref_shows_a_bad_ones_error_and_goes_back_with_the_cross(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, nest_layout);
    open_tree(cx, "lib");
    click_row(cx, "src");
    let lib = cx.sb.repo("lib").display().to_string();
    let field = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.within("tree.ref").find("input-state")
        })
    };
    assert!(cx.find("tree.ref").is_none());
    cx.click("tree.browse");
    assert_eq!(field(cx).placeholder(), Some("Working tree"));
    assert!(cx.find("tree.back").is_none());

    // Inputs report focus only in an active window.
    cx.update(|w, _| w.activate_window());
    cx.click("tree.ref");
    wait_until(cx, |cx| cx.find(("suggest", 0usize)).is_some());
    let names: Vec<_> = (0usize..)
        .map_while(|i| cx.find(("suggest", i)))
        .filter_map(|e| e.label().map(String::from))
        .collect();
    assert!(names.contains(&"feature".to_string()), "{names:?}");
    assert!(names.contains(&"origin/main".to_string()), "{names:?}");

    cx.input("nope");
    cx.press("enter");
    wait_until(cx, |cx| cx.find(("tree.error", 0usize)).is_some());
    let error = cx
        .find(("tree.error", 0usize))
        .unwrap()
        .label()
        .unwrap()
        .to_string();
    assert!(error.contains("nope"), "{error}");
    assert!(tree(cx).is_empty());
    cx.click("tree.back");
    wait_until(cx, |cx| tree(cx).first().is_some_and(|r| r == "src"));
    assert_eq!(field(cx).value(), Some(""));
    assert!(cx.find("tree.back").is_none());
    assert!(cx.repo(&lib, |r, _| r.tree_ref.is_none()));

    cx.click("tree.ref");
    cx.input(" main ");
    cx.press("enter");
    // main has the upstream CHANGELOG.md and not the branch's feature.txt; src stays expanded.
    let at_main = [
        "src",
        "components",
        "index.ts",
        "old.ts",
        "CHANGELOG.md",
        "README.md",
    ];
    wait_until(cx, |cx| tree(cx) == at_main);
    assert_eq!(
        cx.repo(&lib, |r, _| r.tree_ref.clone()).as_deref(),
        Some("main")
    );
    assert_eq!(field(cx).value(), Some("main"));
    cx.click("tree.browse.done");
    assert!(cx.find("tree.ref").is_none());
    assert!(cx.find("tree.changes").is_some());
    // lib's branch changed it; main has the original.
    click_row(cx, "index.ts");
    shown(cx, "export {}");
    let loc = shown_file(cx).unwrap();
    assert_eq!(
        (loc.path.as_str(), loc.rev.as_deref()),
        ("src/index.ts", Some("main"))
    );

    cx.click("tree.browse");
    cx.click("tree.back");
    wait_until(cx, |cx| tree(cx).contains(&"feature.txt".to_string()));
    assert!(cx.repo(&lib, |r, _| r.tree_ref.is_none()));
}

#[gpui_kit::test]
fn rows_take_their_change_status_and_the_working_tree_reloads_with_the_status(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    open_tree(cx, "app");
    click_row(cx, "src");
    let statuses = |cx: &mut VisualTestContext| {
        let rows = tree_rows(cx).into_iter();
        rows.map(|e| {
            let status = e.description().unwrap_or("clean");
            format!("{} {status}", e.label().unwrap_or_default())
        })
        .collect::<Vec<_>>()
    };
    let want = [
        "src modified",
        "components clean",
        "index.ts clean",
        "new.ts renamed",
        "CHANGELOG.md clean",
        "notes.txt untracked",
        "README.md modified",
    ];
    assert_eq!(statuses(cx), want);

    let app = cx.sb.repo("app");
    write(&app, [("fresh.txt", "x\n")]);
    let repo = app.display().to_string();
    cx.update(|_, cx| invalidate::status(cx, &repo).detach());
    wait_until(cx, |cx| {
        statuses(cx).contains(&"fresh.txt untracked".to_string())
    });
}

#[gpui_kit::test]
fn expansion_and_the_selection_outlive_the_tool(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_tree(cx, "lib");
    click_row(cx, "src");
    assert_eq!(tree(cx)[1], "components");
    cx.press("secondary-1");
    assert!(cx.find("tree").is_none());
    cx.press("secondary-1");
    wait_until(cx, |cx| tree(cx).get(1).is_some_and(|r| r == "components"));
    assert_eq!(tree_row(cx, "src").1.expanded(), Some(true));
    assert_eq!(
        selected_row(cx).as_deref(),
        Some("src"),
        "the view stays alive"
    );

    // Each repo has its own.
    let app = cx.sb.repo("app");
    make_current(cx, &app);
    wait_until(cx, |cx| tree(cx).contains(&"notes.txt".to_string()));
    assert_eq!(tree(cx), ["src", "CHANGELOG.md", "notes.txt", "README.md"]);
}

#[gpui_kit::test]
fn ignored_entries_have_a_not_indexed_mark(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        let r = sb.repo("app");
        sb.commit_files(
            &r,
            "ignore dot content",
            [(".gitignore", ".claude/\n.env\n")],
        );
        write(
            &r,
            [
                (".claude/cache/note.log", ""),
                (".claude/note.log", ""),
                (".env", ""),
            ],
        );
    });
    open_tree(cx, "app");
    wait_until(cx, |cx| tree(cx).contains(&".claude".into()));
    let marked = |cx: &mut VisualTestContext, name: &str| {
        let i = tree_row(cx, name).0;
        cx.update(|w, _| {
            w.within(("tree.row", i))
                .try_find("tree.not-indexed")
                .map(|e| e.label().unwrap_or_default().to_string())
        })
    };
    for name in [".claude", ".env"] {
        assert_eq!(marked(cx, name).as_deref(), Some("Not indexed"));
    }
    assert_eq!(marked(cx, "README.md"), None);
    click_row(cx, ".claude");
    wait_until(cx, |cx| tree(cx).contains(&"note.log".into()));
    for name in ["cache", "note.log"] {
        assert_eq!(marked(cx, name).as_deref(), Some("Not indexed"));
    }
    click_row(cx, "cache");
    wait_until(cx, |cx| {
        tree(cx).iter().filter(|n| *n == "note.log").count() == 2
    });
    let marks = cx.update(|w, _| w.find_all("tree.not-indexed"));
    assert_eq!(marks.len(), 5);
}

#[gpui_kit::test]
fn ignored_dot_folders_expand_lazily_refresh_and_hide_in_every_repo(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        for name in ["app", "lib"] {
            let r = sb.repo(name);
            sb.commit_files(&r, "ignore dot content", [(".gitignore", ".claude/\n")]);
            write(
                &r,
                [
                    (".claude/worktrees/x/target/debug/big", ""),
                    (".claude/note.log", ""),
                ],
            );
        }
    });
    open_tree(cx, "app");
    wait_until(cx, |cx| tree(cx).contains(&".claude".into()));
    let folder = tree_row(cx, ".claude").1;
    assert_eq!(folder.expanded(), Some(false));
    assert_eq!(folder.description(), Some("ignored"));
    assert!(!tree(cx).contains(&"worktrees".into()));
    click_row(cx, ".claude");
    wait_until(cx, |cx| tree(cx).contains(&"worktrees".into()));
    assert_eq!(tree_row(cx, ".claude").1.description(), Some("ignored"));
    assert_eq!(tree_row(cx, "worktrees").1.expanded(), Some(false));
    click_row(cx, "worktrees");
    wait_until(cx, |cx| tree(cx).contains(&"x".into()));
    click_row(cx, "x");
    wait_until(cx, |cx| tree(cx).contains(&"target".into()));
    assert_eq!(tree_row(cx, "target").1.expanded(), Some(false));
    assert!(!tree(cx).contains(&"debug".into()));
    write(&cx.sb.repo("app"), [(".claude/new.log", "")]);
    let repo = cx.sb.repo("app").display().to_string();
    cx.update(|_, cx| invalidate::status(cx, &repo).detach());
    wait_until(cx, |cx| tree(cx).contains(&"new.log".into()));
    write(&cx.sb.repo("app"), [(".gitignore", "")]);
    cx.update(|_, cx| invalidate::status(cx, &repo).detach());
    wait_until(cx, |cx| described(cx, "note.log", "untracked"));
    write(&cx.sb.repo("app"), [(".gitignore", ".claude/\n")]);
    cx.update(|_, cx| invalidate::status(cx, &repo).detach());
    wait_until(cx, |cx| described(cx, ".claude", "ignored"));
    let i = tree_row(cx, ".claude").0;
    cx.update(|w, cx| w.right_click(("tree.row", i), cx));
    cx.update(|w, cx| assert!(ui::menu::pick("Hide '.claude' in every repository", w, cx)));
    wait_until(cx, |cx| !tree(cx).contains(&".claude".into()));
    let lib = cx.sb.repo("lib");
    make_current(cx, &lib);
    wait_until(cx, |cx| tree(cx).contains(&"feature.txt".into()));
    assert!(!tree(cx).contains(&".claude".into()));
    let saved = detached_core::settings::Settings::load(&cx.sb.state.config_dir);
    assert_eq!(
        saved
            .block::<detached_core::git::files::TreeSettings>("files")
            .unwrap()
            .hidden,
        [".claude"]
    );
}

#[gpui_kit::test]
fn the_session_pane_opens_the_compare_tool(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let lib = cx.sb.repo("lib");
    make_current(cx, &lib);
    cx.click("sessions.row.main");
    cx.click("pane.new");
    let item = (0usize..16)
        .map(|n| ("menu.item", n))
        .find(|&id| {
            cx.find(id)
                .is_some_and(|row| row.label() == Some("Compare changes"))
        })
        .expect("compare launcher");
    cx.click(item);
    assert_eq!(cx.find("tool.Changes").unwrap().checked(), Some(true));
    cx.update(|w, cx| w.within("changes.mode").click(1usize, cx));
    wait_until(cx, |cx| cx.find("changes.ab").is_some());
}

#[gpui_kit::test]
fn a_change_row_spans_the_explorer(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let repo = repo(sb, "app");
        write(&repo, [("README.md", "dirty\n")]);
    });
    cx.click("sessions.row.main");
    cx.click("tree.changes");
    wait_until(cx, |cx| cx.find(("tree.change", 0usize)).is_some());
    let (rows, row) = (
        cx.find("tree.rows").unwrap(),
        cx.find(("tree.change", 0usize)).unwrap(),
    );
    assert!(row.bounds().size.width > rows.bounds().size.width - px(16.));
    assert_eq!(label(cx, "tree.changeStatus").as_deref(), Some("M"));
}

#[gpui_kit::test]
fn host_files_follow_links_and_reload_in_the_host_workspace(cx: &mut TestAppContext) {
    use detached_core::api;
    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let sb = Sandbox::new();
    let path = repo(&sb, "host").canonicalize().unwrap();
    let workspace_path = path.display().to_string();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    sb.commit_files(
        &path,
        "files",
        [("notes.txt", "host before\n"), ("logo.svg", svg)],
    );
    let guide = sb.path("guide.md");
    std::fs::write(&guide, "# Host guide\n\n[Read notes](repos/host/notes.txt)").unwrap();
    let (workspace, _) = api::add_folder_in(&sb.state, None, workspace_path).unwrap();
    let Sandbox {
        dir: _host_dir,
        state,
    } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let cx = &mut open_app_with(cx, |sb| {
        let client = repo(sb, "client");
        write(
            &client,
            [("notes.txt", "client text\n"), ("local.txt", "client only")],
        );
    });
    let remote = host
        .read(|server| cx.update(|_, cx| Remote::loopback("home".into(), workspace, server, cx)));
    wait_until(cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = cx.update(|_, cx| remote.read(cx).scope().id().clone());
    cx.workspace(|w, cx| w.switch_scope(&scope, cx));
    make_current(cx, &path);
    if cx.find("tree.files").is_none() {
        cx.click("sessions.row.main");
    }
    cx.click("tree.files");
    wait_until(cx, |cx| tree(cx).iter().any(|name| name == "logo.svg"));
    assert!(!tree(cx).iter().any(|name| name == "local.txt"));
    let note = tree_row(cx, "notes.txt").0;
    assert_eq!(
        copy_tree_path(cx, ("tree.row", note)),
        path.join("notes.txt").to_string_lossy()
    );
    click_row(cx, "logo.svg");
    wait_until(cx, |cx| cx.find("file.image").is_some());

    let guide_path = guide.canonicalize().unwrap().display().to_string();
    cx.workspace(|w, cx| w.show_tab(Doc::Loose(guide_path), true, cx));
    wait_until(cx, |cx| visible(cx, "Host guide"));
    std::fs::write(
        &guide,
        "# Revised guide\n\n[Read notes](repos/host/notes.txt)",
    )
    .unwrap();
    wait_watched(cx, |cx| {
        visible(cx, "Revised guide") && visible(cx, "Read notes")
    });
    click_text(cx, "Read notes", 0.5);
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some("host before\n"));
    assert_eq!(shown_file(cx).unwrap().repo, path.display().to_string());

    write(&path, [("notes.txt", "host after\n")]);
    wait_watched(cx, |cx| editor_text(cx).as_deref() == Some("host after\n"));
    show(
        cx,
        DiffDoc {
            repo: path.display().to_string(),
            path: "notes.txt".into(),
            orig_path: None,
            left: Side::Head,
            right: Side::Worktree,
        },
        false,
    );
    wait_until(cx, |cx| text(cx, "new", 1).as_deref() == Some("host after"));
    write(&path, [("notes.txt", "host again\n")]);
    wait_watched(cx, |cx| text(cx, "new", 1).as_deref() == Some("host again"));

    let local = cx.sb.path("repos/client/local.txt");
    cx.update(|_, cx| files::open_paths(cx, vec![local]));
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some("client only"));
    assert!(cx.workspace(|w, _| w.scope().id().is_local()));
}

#[gpui_kit::test]
fn host_edits_survive_a_drop_and_reopen_until_saved_by_the_user(outer: &mut TestAppContext) {
    use detached_app::shell;
    use detached_core::{api, error::Error};
    use futures::{StreamExt, channel::mpsc};
    use kernel::calls::{Pipe, serve_local};
    use kernel::remote::{LinkState, Remote};

    let host = outer.new_app();
    let sb = Sandbox::new();
    let path = repo(&sb, "host").canonicalize().unwrap();
    sb.commit_files(&path, "files", [("notes.txt", "host before\n")]);
    let loose = sb.path("loose.txt");
    std::fs::write(&loose, "loose before").unwrap();
    let loose = loose.canonicalize().unwrap();
    let (workspace, _) = api::add_folder_in(&sb.state, None, path.display().to_string()).unwrap();
    let Sandbox {
        dir: _host_dir,
        state,
    } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let TestApp { mut cx, sb } = open_app(outer);
    let online = Rc::new(Cell::new(true));
    let subscribe = Rc::new(Cell::new(true));
    let feed = Rc::new(RefCell::new(None));
    let (tx, mut incoming) = mpsc::unbounded();
    let _server = host.update(|cx| {
        let feed = feed.clone();
        kernel::spawn(cx, async move |cx| {
            while let Some((pipe, subscription)) = incoming.next().await {
                let task = cx.update(|cx| serve_local(cx, pipe));
                if subscription {
                    *feed.borrow_mut() = Some(task);
                } else {
                    task.detach();
                }
            }
        })
    });
    let remote = cx.update(|_, cx| {
        let online = online.clone();
        let subscribe = subscribe.clone();
        Remote::connect(
            "home".into(),
            workspace,
            move || {
                if !online.get() {
                    return std::future::ready(Err(Error::Other("offline".into())));
                }
                let (client, host) = Pipe::pair();
                // A reconnect can land after the host's server task is gone at teardown.
                std::future::ready(
                    tx.unbounded_send((host, subscribe.replace(false)))
                        .map(|_| client)
                        .map_err(|_| Error::Other("host gone".into())),
                )
            },
            cx,
        )
    });
    let connected = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    };
    wait_until(&mut cx, connected);
    let scope = cx.update(|_, cx| remote.read(cx).scope().id().clone());
    cx.workspace(|w, cx| w.switch_scope(&scope, cx));
    make_current(&mut cx, &path);
    open(&mut cx, &path, None, "notes.txt", Some(1));
    shown(&mut cx, "host before");
    cx.input("X");
    assert_eq!(editor_text(&mut cx).as_deref(), Some("Xhost before\n"));
    let notes = path.join("notes.txt");
    std::fs::write(&notes, "host changed\n").unwrap();
    cx.press("secondary-s");
    wait_watched(&mut cx, |cx| cx.find("code.changed").is_some());
    assert_eq!(editor_text(&mut cx).as_deref(), Some("Xhost before\n"));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "host changed\n");
    cx.click("code.keep");
    assert!(cx.find("code.changed").is_none());
    cx.press("secondary-s");
    wait_until(&mut cx, |_| {
        std::fs::read_to_string(&notes).is_ok_and(|s| s == "Xhost before\n")
    });

    let doc = Doc::Loose(loose.display().to_string());
    cx.workspace(|w, cx| w.show_tab(doc.clone(), true, cx));
    shown(&mut cx, "loose before");
    cx.input("Y");
    online.set(false);
    drop(feed.borrow_mut().take());
    wait_until(&mut cx, |cx| !connected(cx));
    cx.press("secondary-s");
    assert_eq!(editor_text(&mut cx).as_deref(), Some("Yloose before"));
    assert_eq!(std::fs::read_to_string(&loose).unwrap(), "loose before");

    cx.update(|w, _| w.remove_window());
    let draft = scope.draft_key(loose.clone());
    wait_until(&mut cx, |_| {
        draft
            .load(&sb.state.data_dir)
            .is_some_and(|d| d.text == "Yloose before")
    });
    let w = cx.cx.update(shell::open).unwrap();
    let mut next = VisualTestContext::from_window(w, &cx.cx);
    next.workspace(|w, cx| w.show_tab(doc, true, cx));
    shown(&mut next, "Yloose before");

    subscribe.set(true);
    online.set(true);
    next.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    wait_until(&mut next, connected);
    assert_eq!(std::fs::read_to_string(&loose).unwrap(), "loose before");
    next.press("secondary-s");
    wait_until(&mut next, |_| {
        std::fs::read_to_string(&loose).is_ok_and(|s| s == "Yloose before")
            && draft.load(&sb.state.data_dir).is_none()
    });
}

#[gpui_kit::test]
fn renaming_a_nesting_rule_moves_its_children_and_cancel_dismisses_a_conflict(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        layout(sb);
        let root = sb.repo("lib");
        sb.commit_files(
            &root,
            "nest",
            [
                ("widget.css", "a"),
                ("next.scss", "b"),
                ("next.map", "d"),
                ("widget.map", "c"),
            ],
        );
    });
    let dir = app.sb.state.config_dir.clone();
    let rules = || detached_core::settings::Settings::load(&dir).file_nesting;
    let edit = |cx: &mut TestApp, id: &'static str, s: &str| {
        cx.click(id);
        cx.press("secondary-a");
        cx.input(s);
    };
    let settings =
        |app: &mut TestApp| app.update(|_, cx| detached_app::settings::open(cx, "files"));
    open_tree(app, "lib");
    settings(app);
    edit(app, "files.nesting.pattern", ".css");
    edit(app, "files.nesting.children", ".map");
    app.click("files.nesting.save");
    wait_until(app, |app| {
        rules().len() == 1 && app.find(("files.nesting.edit", 0usize)).is_some()
    });
    app.click("settings.close");
    wait_until(app, |app| {
        tree_rows(app)
            .iter()
            .any(|r| r.label() == Some("widget.css") && r.expanded() == Some(false))
    });
    let click_arrow = |app: &mut TestApp, name: &str| {
        let i = tree_row(app, name).0;
        app.click(("tree.chevron", i));
    };
    click_arrow(app, "widget.css");
    assert!(
        tree(app)
            .windows(2)
            .any(|w| w == ["widget.css", "widget.map"])
    );
    settings(app);
    app.click(("files.nesting.edit", 0usize));
    edit(app, "files.nesting.pattern", ".scss");
    app.click("files.nesting.save");
    wait_until(app, |app| {
        rules().contains_key(".scss") && app.find("files.nesting.new").is_none()
    });
    assert!(!rules().contains_key(".css"));
    assert!(app.find(("files.nesting.edit", 1usize)).is_none());
    app.click("settings.close");
    wait_until(app, |app| {
        tree_rows(app)
            .iter()
            .any(|r| r.label() == Some("next.scss") && r.expanded() == Some(false))
    });
    click_arrow(app, "next.scss");
    assert!(tree(app).windows(2).any(|w| w == ["next.scss", "next.map"]));
    assert_ne!(tree_row(app, "widget.css").1.expanded(), Some(true));
    settings(app);
    edit(app, "files.nesting.pattern", ".css");
    edit(app, "files.nesting.children", ".other");
    app.click("files.nesting.save");
    wait_until(app, |app| {
        rules().len() == 2 && app.find(("files.nesting.edit", 1usize)).is_some()
    });
    let expected = rules();
    app.click(("files.nesting.edit", 0usize));
    edit(app, "files.nesting.pattern", ".scss");
    app.click("files.nesting.save");
    wait_until(app, |app| app.find("files.nesting.error").is_some());
    assert_eq!(rules(), expected);
    app.click("files.nesting.new");
    assert!(app.find("files.nesting.new").is_none());
    assert!(
        app.find("files.nesting.error").is_none(),
        "Cancel left the rename conflict on the new form"
    );
    assert_eq!(rules(), expected);
}

#[gpui_kit::test]
fn change_rows_share_context_menu_and_tree_shows_file_status(cx: &mut TestAppContext) {
    let mut app_path = std::path::PathBuf::new();
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        app_path = r.clone();
        sb.commit_files(&r, "nested", [("src/deep/widget.rs", "fn a() {}\n")]);
        write(
            &r,
            [
                ("src/deep/widget.rs", "fn b() {}\n"),
                ("src/deep/z_new.rs", "fn c() {}\n"),
            ],
        );
    });
    cx.click("sessions.row.main");
    open_tree(cx, "app");
    for dir in ["src", "deep"] {
        let i = tree_row(cx, dir).0;
        assert!(
            cx.find(("tree.fileStatus", i)).is_none(),
            "directory {dir} must not show a file status letter"
        );
        cx.click(("tree.chevron", i));
    }
    wait_until(cx, |cx| {
        tree_rows(cx).iter().any(|r| r.label() == Some("widget.rs"))
    });
    let (idx, _) = tree_row(cx, "widget.rs");
    assert_eq!(
        cx.find(("tree.fileStatus", idx))
            .and_then(|e| e.label().map(str::to_owned)),
        Some("M".into())
    );
    let (new_idx, _) = tree_row(cx, "z_new.rs");
    assert_eq!(
        cx.find(("tree.fileStatus", new_idx))
            .and_then(|e| e.label().map(str::to_owned)),
        Some("U".into())
    );

    cx.click("tree.changes");
    wait_until(cx, |cx| cx.find(("tree.change", 0usize)).is_some());
    cx.update(|w, cx| w.right_click(("tree.change", 0usize), cx));
    assert!(cx.update(|w, cx| ui::menu::pick("Copy Relative Path", w, cx)));
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|c| c.text().map(|s| s.to_string()))
            .as_deref(),
        Some("src/deep/widget.rs")
    );
    cx.update(|w, cx| w.right_click(("tree.change", 0usize), cx));
    assert!(cx.update(|w, cx| ui::menu::pick("Open File", w, cx)));
    wait_until(cx, |cx| cx.find("doc.file.src/deep/widget.rs").is_some());

    make_current(cx, &app_path);
    open_changes(cx);
    wait_until(cx, |cx| cx.find(("changes.row", 1usize)).is_some());
    cx.update(|w, cx| w.right_click(("changes.row", 1usize), cx));
    assert!(cx.update(|w, cx| ui::menu::pick("File History", w, cx)));
    wait_until(cx, |cx| {
        cx.find("log.path")
            .and_then(|e| e.value().map(str::to_owned))
            .as_deref()
            == Some("src/deep/widget.rs")
    });
}

#[gpui_kit::test]
fn disk_conflict_compare_shows_disk_vs_draft_diff_and_toggles_back(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.commit(&r, "notes.txt", "base line\n", "init");
        sb.commit(&r, "other.txt", "other\n", "other");
    });
    let root = cx.sb.path("repos/app");
    let repo_path = root.display().to_string();
    open(cx, &root, None, "notes.txt", Some(1));
    shown(cx, "base line");
    cx.input("draft ");
    wait_until(cx, |cx| {
        label(cx, "doc.file.notes.txt").is_some_and(|l| l.ends_with('•'))
    });

    write(&root, [("notes.txt", "disk line\n")]);
    cx.update(|_, cx| invalidate::status(cx, &repo_path).detach());
    wait_until(cx, |cx| cx.find("code.changed").is_some());
    assert_eq!(label(cx, "code.compare").as_deref(), Some("Compare"));

    cx.click("code.compare");
    wait_until(cx, |cx| text(cx, "old", 1).is_some());
    assert_eq!(label(cx, "code.diff").as_deref(), Some("Disk ↔ Draft"));
    assert_eq!(label(cx, "code.compare").as_deref(), Some("Hide diff"));
    assert_eq!(text(cx, "old", 1).as_deref(), Some("disk line"));
    assert_eq!(text(cx, "new", 1).as_deref(), Some("draft base line"));

    // Switching tabs and returning while Compare is active keeps focus on the diff and shortcuts working.
    open(cx, &root, None, "other.txt", Some(1));
    wait_until(cx, |cx| cx.find("code.diff").is_none());
    cx.click("doc.file.notes.txt");
    wait_until(cx, |cx| cx.find("code.diff").is_some());
    cx.press("secondary-e");
    wait_until(cx, |cx| cx.find("palette.query").is_some());
    cx.press("escape");
    wait_until(cx, |cx| cx.find("palette.query").is_none());

    cx.click("code.compare");
    wait_until(cx, |cx| cx.find("code.diff").is_none());
    assert_eq!(label(cx, "code.compare").as_deref(), Some("Compare"));
    assert_eq!(editor_text(cx).as_deref(), Some("draft base line\n"));
    assert!(editor_focused(cx));
}

#[gpui_kit::test]
fn viewer_diff_explorer_and_changes_stay_single_line_at_narrow_130_percent(
    cx: &mut TestAppContext,
) {
    let long_file = "very_long_markdown_filename_that_should_truncate_cleanly.md";
    let deep_path = format!("src/deeply/nested/workspace/folder/path/{long_file}");
    let long_branch = "feature/very-long-base-branch-name-that-would-wrap-a-changes-group-header";
    let cx = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        write(
            &sb.state.config_dir,
            [("ui.json", r#"{"size.session.explorer":200}"#)],
        );
        let r = repo(sb, "very-long-repository-name-for-header-test");
        std::fs::create_dir_all(r.join("src/deeply/nested/workspace/folder/path")).unwrap();
        sb.commit(&r, &deep_path, "# Title\nline 1\n", "add doc");
        sb.git(&r, &["branch", long_branch]);
        sb.commit(&r, &deep_path, "# Title\nline 1 branch\n", "branch edit");
        write(&r, [(&deep_path, "# Title\nline 1 edited\n")]);
        for i in 0..105 {
            write(&r, [(format!("extra_{i:03}.txt"), "x\n")]);
        }
    });
    let root = cx
        .sb
        .path("repos/very-long-repository-name-for-header-test");
    cx.simulate_resize(gpui_kit::size(px(800.), px(700.)));

    // Explorer header stays single-line with 99+ cap and stable height across Files <-> Changes.
    if cx.find("sessions.row.main").is_some() {
        cx.click("sessions.row.main");
    } else {
        cx.click("rail.session.main");
    }
    if cx.find("tree.header").is_none() {
        cx.click("explorer.fold");
    }
    wait_until(cx, |cx| {
        cx.find("tree.changes")
            .is_some_and(|e| e.description() == Some("99+"))
    });
    let header_files = cx.find("tree.header").unwrap().bounds();
    let files_y = cx.find("tree.files").unwrap().bounds().center().y;
    for id in [
        "tree.files",
        "tree.changes",
        "tree.find",
        "tree.browse",
        "explorer.fold",
    ] {
        let b = cx.find(id).unwrap().bounds();
        assert!((b.center().y - files_y).abs() < px(2.), "{id}");
        assert!(b.right() <= header_files.right() + px(1.), "{id}");
    }
    cx.click("tree.changes");
    settle(cx);
    let header_changes = cx.find("tree.header").unwrap().bounds();
    assert_eq!(header_changes.size.height, header_files.size.height);
    assert!(cx.find("tree.browse").is_some());

    // Viewer header keeps Save and Source|Preview inside the band with long file/dir/repo.
    md_source(cx);
    open(cx, &root, None, &deep_path, None);
    shown(cx, "line 1 edited");
    let md_btn = |cx: &mut VisualTestContext, i: usize| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.within("viewer.md").find(i)
        })
    };
    cx.input("x");
    wait_until(cx, |cx| cx.find("file.save").is_some());
    let vh = cx.find("viewer.header").unwrap().bounds();
    let save = cx.find("file.save").unwrap().bounds();
    let md = md_btn(cx, 1).bounds();
    assert!((save.center().y - md.center().y).abs() < px(2.));
    assert!(md.right() <= vh.right() + px(1.));

    // Diff header stays single-line at fixed height with all controls inside the band.
    let doc = DiffDoc {
        repo: root.display().to_string(),
        path: deep_path.clone(),
        orig_path: None,
        left: Side::Head,
        right: Side::Worktree,
    };
    show(cx, doc, true);
    let loading_h = cx.find("viewer.header").map(|e| e.bounds().size.height);
    wait_until(cx, |cx| {
        label(cx, "diff.count").is_some_and(|l| l != "Loading…")
    });
    let dh = cx.find("viewer.header").unwrap().bounds();
    assert_eq!(dh.size.height, vh.size.height);
    if let Some(h) = loading_h {
        assert_eq!(dh.size.height, h);
    }
    for id in ["viewer.name", "diff.pill", "diff.count", "diff.next"] {
        let b = cx.find(id).unwrap().bounds();
        assert!((b.center().y - dh.center().y).abs() < px(2.), "{id}");
        assert!(b.right() <= dh.right() + px(1.), "{id}");
    }
    let mode_last = cx
        .update(|w, cx| {
            w.render_frame(cx);
            w.within("diff.mode").find(1usize)
        })
        .bounds();
    assert!((mode_last.center().y - dh.center().y).abs() < px(2.));
    assert!(mode_last.right() <= dh.right() + px(1.));

    // Changes group rows stay single-line in Local mode; Compare omits the single group row.
    open_changes(cx);
    wait_until(cx, |cx| cx.find(("changes.group", 0usize)).is_some());
    let group = cx.find(("changes.group", 0usize)).unwrap().bounds();
    let title = cx.find(("changes.group.title", 0usize)).unwrap().bounds();
    let count = cx.find(("changes.group.count", 0usize)).unwrap().bounds();
    assert!((group.size.height - ui::theme::control::height()).abs() < px(1.));
    assert!((title.center().y - group.center().y).abs() < px(2.));
    assert!((count.center().y - group.center().y).abs() < px(2.));
    assert!(title.size.height <= group.size.height + px(1.));
    assert!(count.right() <= group.right() + px(1.));
    assert!(title.right() <= count.left() + px(1.));

    cx.update(|w, cx| w.within("changes.mode").click(1usize, cx));
    settle(cx);
    wait_until(cx, |cx| cx.find("changes.base").is_some());
    cx.click("changes.base");
    cx.input(long_branch);
    cx.press("enter");
    wait_until(cx, |cx| cx.find("changes.count").is_some());
    assert!(cx.find(("changes.group", 0usize)).is_none());
    let bar = cx.find("changes.bar").unwrap().bounds();
    let base = cx.find("changes.base").unwrap().bounds();
    let ab = cx.find("changes.ab").unwrap().bounds();
    let cnt = cx.find("changes.count").unwrap().bounds();
    assert!(base.top() >= bar.bottom() - px(1.));
    assert!(cnt.right() <= bar.right() + px(1.));
    assert!((ab.center().y - base.center().y).abs() < px(2.));
    assert!((cnt.center().y - base.center().y).abs() < px(2.));
}

#[gpui_kit::test]
fn nesting_settings_inputs_and_primary_button_stay_stable_across_states(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        repo(sb, "app");
    });
    cx.simulate_resize(gpui_kit::size(px(820.), px(700.)));
    cx.update(|_, cx| detached_app::settings::open(cx, "files"));
    wait_until(cx, |cx| cx.find("files.nesting.pattern").is_some());

    let pat0 = cx.find("files.nesting.pattern").unwrap().bounds();
    let chi0 = cx.find("files.nesting.children").unwrap().bounds();
    let save0 = cx.find("files.nesting.save").unwrap().bounds();
    assert!((pat0.center().y - chi0.center().y).abs() < px(2.));

    cx.click("files.nesting.pattern");
    cx.input(".js");
    cx.click("files.nesting.children");
    cx.input(".js.map");
    cx.click("files.nesting.save");
    wait_until(cx, |cx| cx.find(("files.nesting.edit", 0usize)).is_some());

    cx.click(("files.nesting.edit", 0usize));
    wait_until(cx, |cx| cx.find("files.nesting.new").is_some());
    let pat1 = cx.find("files.nesting.pattern").unwrap().bounds();
    let chi1 = cx.find("files.nesting.children").unwrap().bounds();
    let save1 = cx.find("files.nesting.save").unwrap().bounds();
    assert!((pat1.center().y - chi1.center().y).abs() < px(2.));
    assert_eq!(save1.size.width, save0.size.width);

    cx.click("files.nesting.pattern");
    cx.input("x");
    settle(cx);
    let save2 = cx.find("files.nesting.save").unwrap().bounds();
    assert_eq!(save2.size.width, save0.size.width);
}

#[gpui_kit::test]
fn changes_repo_picker_all_repos_and_open_compare_for_keep_current_repo(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        write(&api, [("api.txt", "api change\n")]);
        let web = repo(sb, "web");
        sb.git(&web, &["checkout", "-q", "-b", "feature"]);
        sb.commit(&web, "branch.txt", "branch change\n", "web branch commit");
        write(&web, [("web.txt", "web change\n")]);
    });
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    open_changes(&mut app);
    wait_until(&mut app, |app| {
        changes(app).iter().any(|r| r == "api.txt untracked")
    });

    // Switch Changes picker to `web`: shows `web.txt`, opens diff for `web`, keeps current `api`.
    pick_repo(&mut app, "changes.repo", "web");
    assert_eq!(app.find("changes.repo").unwrap().label(), Some("web"));
    wait_until(&mut app, |app| {
        changes(app).iter().any(|r| r == "web.txt untracked")
            && !changes(app).iter().any(|r| r == "api.txt untracked")
    });
    app.click(("changes.row", 1usize));
    settle(&app);
    assert_eq!(
        app.workspace(|w, _| match w.shown() {
            Some(Doc::Diff(d)) => Some((d.repo.clone(), d.path.clone())),
            _ => None,
        }),
        Some((web.clone(), "web.txt".into()))
    );
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // Switch Changes picker to "All repos": shows both repos' files, acts on clicked row's repo.
    pick_repo(&mut app, "changes.repo", "All repos");
    assert_eq!(app.find("changes.repo").unwrap().label(), Some("All repos"));
    wait_until(&mut app, |app| {
        let rows = changes(app);
        rows.iter().any(|r| r == "api.txt untracked")
            && rows.iter().any(|r| r == "web.txt untracked")
    });
    let row_of = |app: &mut VisualTestContext, name: &str| {
        (0usize..10)
            .find(|&i| {
                app.find(("changes.row", i))
                    .is_some_and(|e| e.label() == Some(name))
            })
            .unwrap_or_else(|| panic!("{name} row"))
    };
    let api_row = row_of(&mut app, "api.txt");
    app.click(("changes.row", api_row));
    settle(&app);
    assert_eq!(
        app.workspace(|w, _| match w.shown() {
            Some(Doc::Diff(d)) => Some((d.repo.clone(), d.path.clone())),
            _ => None,
        }),
        Some((api.clone(), "api.txt".into()))
    );
    let web_row = row_of(&mut app, "web.txt");
    app.click(("changes.row", web_row));
    settle(&app);
    assert_eq!(
        app.workspace(|w, _| match w.shown() {
            Some(Doc::Diff(d)) => Some((d.repo.clone(), d.path.clone())),
            _ => None,
        }),
        Some((web.clone(), "web.txt".into()))
    );
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // `files::open_compare_for` pins Changes to `web` in Compare mode without changing `current()`.
    app.update(|w, cx| detached_app::files::open_compare_for(web.clone(), w, cx));
    wait_until(&mut app, |app| {
        changes(app).iter().any(|r| r == "branch.txt added")
    });
    assert_eq!(app.find("changes.repo").unwrap().label(), Some("web"));
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn explorer_ref_picker_inline_reset_and_clicks_keep_current_repo(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        sb.commit(&api, "api.txt", "api\n", "api");
        let web = repo(sb, "web");
        sb.commit(&web, "base.txt", "base\n", "base");
        sb.git(&web, &["checkout", "-q", "-b", "web-feat"]);
        sb.commit(&web, "extra.txt", "extra\n", "extra");
    });
    let api = cx.sb.path("repos").join("api").display().to_string();
    let web = cx.sb.path("repos").join("web").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    if cx.find("tree.files").is_none() {
        cx.click("sessions.row.main");
    }
    cx.click("tree.files");
    wait_until(cx, |cx| !tree(cx).is_empty());

    // Clicking `web` root and a file inside `web` must not change `Workspace::current()`.
    let web_root = (0usize..4)
        .find(|&i| {
            cx.find(("tree.root", i))
                .is_some_and(|e| e.label() == Some("web"))
        })
        .expect("web root");
    cx.click(("tree.root", web_root));
    wait_until(cx, |cx| tree(cx).contains(&"extra.txt".to_string()));
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );
    click_row(cx, "extra.txt");
    wait_until(cx, |cx| {
        editor_text(cx).is_some_and(|text| text.contains("extra"))
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // Pick `web` in Explorer ref bar and browse `main`: only `web` moves to `main`, `current()` stays `api`.
    cx.update(|w, _| w.activate_window());
    cx.click("tree.browse");
    wait_until(cx, |cx| cx.find("tree.repo").is_some());
    pick_repo(cx, "tree.repo", "web");
    assert_eq!(cx.find("tree.repo").unwrap().label(), Some("web"));
    cx.click("tree.ref");
    cx.input("main");
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.repo(&web, |r, _| r.tree_ref.as_deref() == Some("main"))
    });
    wait_until(cx, |cx| !tree(cx).contains(&"extra.txt".to_string()));
    assert!(cx.repo(&api, |r, _| r.tree_ref.is_none()));
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // Close ref bar and clear `web`'s ref via the inline `×` reset chip on its root row.
    cx.click("tree.browse.done");
    wait_until(cx, |cx| cx.find(("tree.root.reset", web_root)).is_some());
    cx.click(("tree.root.reset", web_root));
    wait_until(cx, |cx| cx.repo(&web, |r, _| r.tree_ref.is_none()));
    wait_until(cx, |cx| tree(cx).contains(&"extra.txt".to_string()));
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn late_file_load_keeps_open_repo_picker_menu_open(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        sb.commit(&api, "api.txt", "api\n", "api");
        let web = repo(sb, "web");
        sb.commit(&web, "extra.txt", "extra\n", "extra");
    });
    let api = cx.sb.path("repos").join("api").display().to_string();
    let web = cx.sb.path("repos").join("web").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(api), cx));
    if cx.find("tree.files").is_none() {
        cx.click("sessions.row.main");
    }
    cx.click("tree.files");
    wait_until(cx, |cx| !tree(cx).is_empty());

    let web_root = (0usize..4)
        .find(|&i| {
            cx.find(("tree.root", i))
                .is_some_and(|e| e.label() == Some("web"))
        })
        .expect("web root");
    cx.click(("tree.root", web_root));
    wait_until(cx, |cx| tree(cx).contains(&"extra.txt".to_string()));

    let (started, release) = detached_core::testutil::hold_file_read(&web, "extra.txt");
    click_row(cx, "extra.txt");
    wait_until(cx, |_| started.try_recv().is_ok());

    cx.update(|w, _| w.activate_window());
    cx.click("tree.browse");
    wait_until(cx, |cx| cx.find("tree.repo").is_some());
    cx.click("tree.repo");
    assert!(
        (0usize..16).any(|i| cx
            .find(("menu.item", i))
            .is_some_and(|e| e.label() == Some("web"))),
        "repo picker menu should be open before file read completes"
    );

    release.send(()).unwrap();
    wait_until(cx, |cx| {
        editor_text(cx).is_some_and(|text| text.contains("extra"))
    });
    let web_item = (0usize..16)
        .find(|&i| {
            cx.find(("menu.item", i))
                .is_some_and(|e| e.label() == Some("web"))
        })
        .expect("repo picker menu must stay open after late file load");
    cx.click(("menu.item", web_item));
    assert_eq!(cx.find("tree.repo").unwrap().label(), Some("web"));
}

#[gpui_kit::test]
fn shift_f10_opens_context_menu_on_focused_tree_row(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.commit(&r, "hello.txt", "hi\n", "add hello");
    });
    open_tree(cx, "app");
    wait_until(cx, |cx| tree(cx).contains(&"hello.txt".into()));

    click_row(cx, "hello.txt");
    assert_eq!(cx.find("tree.rows").and_then(|e| e.focused()), Some(true));

    cx.press("shift-f10");
    assert!(cx.update(|w, cx| ui::menu::pick("Copy Relative Path", w, cx)));
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|c| c.text().map(|s| s.to_string()))
            .as_deref(),
        Some("hello.txt")
    );

    cx.press("menu");
    assert!(cx.update(|w, cx| ui::menu::pick("Copy Absolute Path", w, cx)));
    assert!(
        cx.read_from_clipboard()
            .and_then(|c| c.text().map(|s| s.to_string()))
            .is_some_and(|p| p.ends_with("hello.txt"))
    );
}

#[gpui_kit::test]
fn save_report_sheet_pins_actions_at_720x480_with_large_text(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    compact_large_text(cx);
    let long_name = format!("{}report.html", "quarterly diagnostics summary ".repeat(40));
    let long_path = PathBuf::from("/host").join(long_name);
    cx.update(|w, cx| {
        let scope = Workspace::get(cx).scope().clone();
        files::open_report(scope, long_path, w, cx);
    });
    wait_until(cx, |cx| cx.find("report.save.choose").is_some());
    let source = cx.find("report.save.source").unwrap().bounds();
    let choose = cx.find("report.save.choose").unwrap().bounds();
    assert!(
        source.bottom() > choose.top(),
        "report body must overflow into scroll: {source:?} vs {choose:?}"
    );
    assert_reachable(cx, "report.save.choose");
}

#[gpui_kit::test]
fn reveal_works_from_explorer_tree_tab_menu_chord_and_reports_errors(cx: &mut TestAppContext) {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.commit(&r, "hello.txt", "hi\n", "add hello");
    });
    let recorded: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let fail = Arc::new(AtomicBool::new(false));
    let (rec, should_fail) = (recorded.clone(), fail.clone());
    cx.update(|_, cx| {
        files::set_reveal_runner(
            move |path| {
                if should_fail.load(Ordering::Relaxed) {
                    return Err(detached_core::error::Error::Other("no file manager".into()));
                }
                rec.lock().unwrap().push(path.to_path_buf());
                Ok(())
            },
            cx,
        );
    });
    let take = |cx: &mut VisualTestContext| {
        wait_until(cx, |_| !recorded.lock().unwrap().is_empty());
        recorded.lock().unwrap().remove(0)
    };
    let hello = cx.sb.path("repos/app/hello.txt");

    // Explorer tree: Shift+F10 and Mod+Shift+R reveal the selected file.
    open_tree(cx, "app");
    wait_until(cx, |cx| tree(cx).contains(&"hello.txt".into()));
    click_row(cx, "hello.txt");
    cx.press("shift-f10");
    assert!(cx.update(|w, cx| ui::menu::pick(files::REVEAL_LABEL, w, cx)));
    assert_eq!(take(cx), hello);

    cx.press("secondary-shift-r");
    assert_eq!(take(cx), hello);

    // File viewer tab menu: right-click reveals the tab's file.
    wait_until(cx, |cx| cx.find("doc.file.hello.txt").is_some());
    cx.update(|w, cx| w.right_click("doc.file.hello.txt", cx));
    assert!(cx.update(|w, cx| ui::menu::pick(files::REVEAL_LABEL, w, cx)));
    assert_eq!(take(cx), hello);

    // Errors from reveal surface as an error notice.
    fail.store(true, Ordering::Relaxed);
    cx.press("secondary-shift-r");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            kernel::activity::Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .any(|n| {
                    n.level == kernel::activity::Level::Error
                        && n.body
                            .as_deref()
                            .is_some_and(|b| b.contains("no file manager"))
                })
        })
    });
}

fn hover_tooltip(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Vec<String> {
    let id = id.into();
    cx.update(|w, cx| w.hover(id, cx));
    settle(cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w)
            .into_iter()
            .filter(|t| t.visible() && t.path().contains(&"tooltip-popup".into()))
            .map(|t| t.text().to_string())
            .collect()
    })
}

#[gpui_kit::test]
fn slim_viewer_and_diff_header_omits_single_repo_uses_split_label_and_keeps_full_path_tooltip(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        let app = repo(sb, "app");
        std::fs::create_dir_all(app.join("src/notes")).unwrap();
        sb.commit(&app, "src/notes/todo.txt", "before\n", "init");
        write(&app, [("src/notes/todo.txt", "after\n")]);
    });
    let app = cx.sb.path("repos/app");
    open(cx, &app, None, "src/notes/todo.txt", None);
    shown(cx, "after");
    let header_h = cx.find("viewer.header").unwrap().bounds().size.height;
    assert_eq!(header_h, ui::theme::control::height() + ui::space::XS);
    assert!(cx.find("viewer.repo").is_none());
    assert_eq!(label(cx, "viewer.dir").as_deref(), Some("src/notes"));
    assert_eq!(label(cx, "viewer.name").as_deref(), Some("todo.txt"));
    let tip = hover_tooltip(cx, "viewer.name");
    assert!(
        tip.iter().any(|t| t == "app / src/notes/todo.txt"),
        "{tip:?}"
    );
    let dir_tip = hover_tooltip(cx, "viewer.dir");
    assert!(
        dir_tip.iter().any(|t| t == "app / src/notes/todo.txt"),
        "{dir_tip:?}"
    );

    // Viewing a file at a ref still shows repo @ rev even in a single-repo session.
    open(cx, &app, Some("main"), "src/notes/todo.txt", None);
    shown(cx, "before");
    assert_eq!(label(cx, "viewer.repo").as_deref(), Some("app @ main"));

    // Diff header shares the slim height, omits single repo, and labels diff.mode Split / Unified.
    let doc = DiffDoc {
        repo: app.display().to_string(),
        path: "src/notes/todo.txt".into(),
        orig_path: None,
        left: Side::Head,
        right: Side::Worktree,
    };
    show(cx, doc, true);
    wait_until(cx, |cx| {
        label(cx, "diff.count").is_some_and(|l| l != "Loading…")
    });
    assert_eq!(
        cx.find("viewer.header").unwrap().bounds().size.height,
        ui::theme::control::height() + ui::space::XS
    );
    assert!(cx.find("viewer.repo").is_none());
    assert_eq!(label(cx, "viewer.name").as_deref(), Some("todo.txt"));
    let mode_labels = cx.update(|w, cx| {
        w.render_frame(cx);
        [0usize, 1usize].map(|i| {
            w.within("diff.mode")
                .find(i)
                .label()
                .unwrap_or_default()
                .to_string()
        })
    });
    assert_eq!(mode_labels, ["Split", "Unified"]);
}

#[gpui_kit::test]
fn explorer_changes_folds_clean_repos_omits_zero_detail_and_drops_working_tree_caption(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        write(&api, [("README.md", "dirty\n")]);
        repo(sb, "lib");
        repo(sb, "web");
    });
    cx.click("sessions.row.main");
    cx.click("tree.changes");
    wait_until(cx, |cx| cx.find("tree.clean").is_some());

    assert!(painted(cx, "Working tree").is_empty());
    assert!(painted(cx, "No changes").is_empty());
    assert_eq!(label(cx, "tree.clean").as_deref(), Some("2 clean"));
    assert_eq!(
        cx.find("tree.clean").and_then(|e| e.expanded()),
        Some(false)
    );
    assert_eq!(
        cx.find(("tree.root.detail", 0usize))
            .and_then(|e| e.label().map(String::from)),
        Some("1".into())
    );
    assert!(cx.find(("tree.root", 1usize)).is_none());

    let tip = hover_tooltip(cx, "tree.clean");
    assert!(
        tip.iter().any(|t| t.contains("lib") && t.contains("web")),
        "{tip:?}"
    );

    // Expanding reveals clean roots without a "0" detail or "No changes" rows.
    cx.click("tree.clean");
    wait_until(cx, |cx| cx.find(("tree.root", 2usize)).is_some());
    assert!(cx.find(("tree.root.detail", 1usize)).is_none());
    assert!(cx.find(("tree.root.detail", 2usize)).is_none());
    assert!(painted(cx, "No changes").is_empty());

    // When no clean repos remain, the clean group row disappears.
    for name in ["lib", "web"] {
        let p = cx.sb.path(&format!("repos/{name}"));
        write(&p, [("README.md", "dirty\n")]);
        let path = p.display().to_string();
        cx.update(|_, cx| invalidate::status(cx, &path).detach());
    }
    wait_until(cx, |cx| cx.find("tree.clean").is_none());
}

#[gpui_kit::test]
fn changes_toolbar_is_slim_places_base_inline_when_wide_and_hides_compare_group(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    open_changes(cx);
    let lib = cx.sb.repo("lib");
    make_current(cx, &lib);

    let bar = cx.find("changes.bar").unwrap().bounds();
    assert_eq!(
        bar.size.height,
        ui::theme::control::height() + ui::space::XS
    );
    assert!(
        !painted(cx, "Changes")
            .iter()
            .any(|t| t.path().contains(&ElementId::from("changes.bar"))),
        "redundant Changes heading must be dropped"
    );

    cx.update(|w, cx| w.within("changes.mode").click(1usize, cx));
    wait_until(cx, |cx| cx.find("changes.count").is_some());
    assert!(cx.find(("changes.group", 0usize)).is_none());
    assert_eq!(label(cx, "changes.count").as_deref(), Some("2 files"));
    let mode = cx.update(|w, cx| {
        w.render_frame(cx);
        w.within("changes.mode").find(1usize).bounds()
    });
    let base = cx.find("changes.base").unwrap().bounds();
    let cnt = cx.find("changes.count").unwrap().bounds();
    assert!((base.center().y - mode.center().y).abs() < px(2.));
    assert!((cnt.center().y - mode.center().y).abs() < px(2.));

    let tip = hover_tooltip(cx, "changes.count");
    assert!(
        tip.iter().any(|t| t == "Changes since origin/main"),
        "{tip:?}"
    );
}

#[gpui_kit::test]
fn disk_conflict_banner_is_one_row_with_tooltips_and_no_extra_diff_bar(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.commit(&r, "notes.txt", "base line\n", "init");
    });
    let root = cx.sb.path("repos/app");
    let repo_path = root.display().to_string();
    open(cx, &root, None, "notes.txt", Some(1));
    shown(cx, "base line");
    cx.input("draft ");
    wait_until(cx, |cx| {
        label(cx, "doc.file.notes.txt").is_some_and(|l| l.ends_with('•'))
    });

    write(&root, [("notes.txt", "disk line\n")]);
    cx.update(|_, cx| invalidate::status(cx, &repo_path).detach());
    wait_until(cx, |cx| cx.find("code.changed").is_some());

    let banner = cx.find("code.changed").unwrap().bounds();
    assert!(
        banner.size.height <= ui::theme::control::height() + ui::space::XS + px(1.),
        "single-row banner height: {:?}",
        banner.size.height
    );
    for id in ["code.keep", "code.compare", "code.reload"] {
        let b = cx.find(id).unwrap().bounds();
        assert!((b.center().y - banner.center().y).abs() < px(2.), "{id}");
    }
    let keep_tip = hover_tooltip(cx, "code.keep");
    assert!(
        keep_tip.iter().any(|t| t.contains("overwrite")),
        "{keep_tip:?}"
    );
    let reload_tip = hover_tooltip(cx, "code.reload");
    assert!(
        reload_tip.iter().any(|t| t.contains("Replace")),
        "{reload_tip:?}"
    );

    // Narrow pane wraps the actions onto a second row so none clip past the right edge.
    cx.simulate_resize(gpui_kit::size(px(420.), px(700.)));
    settle(cx);
    let narrow = cx.find("code.changed").unwrap().bounds();
    assert!(narrow.size.height > banner.size.height);
    for id in ["code.keep", "code.compare", "code.reload"] {
        let b = cx.find(id).unwrap().bounds();
        assert!(
            b.right() <= narrow.right() + px(1.),
            "{id}: {b:?} vs {narrow:?}"
        );
        assert!(
            b.bottom() <= narrow.bottom() + px(1.),
            "{id}: {b:?} vs {narrow:?}"
        );
    }
    cx.simulate_resize(gpui_kit::size(px(1200.), px(800.)));
    settle(cx);

    cx.click("code.compare");
    wait_until(cx, |cx| text(cx, "old", 1).is_some());
    assert_eq!(label(cx, "code.diff").as_deref(), Some("Disk ↔ Draft"));
    assert!(painted(cx, "Disk ↔ Draft").is_empty());
    let hide_tip = hover_tooltip(cx, "code.compare");
    assert!(
        hide_tip.iter().any(|t| t.contains("Disk ↔ Draft")),
        "{hide_tip:?}"
    );
}
