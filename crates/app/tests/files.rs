#[path = "files/changes.rs"]
mod changes;
#[path = "files/explorer.rs"]
mod explorer;
#[path = "files/viewer.rs"]
mod viewer;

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

/// Markdown files open in their source, as these tests read README.md in the editor.
fn md_source(cx: &mut VisualTestContext) {
    cx.update(|_, cx| ui_state::set("viewer.mdPreview", false, cx));
}

/// The texts reading `text` in a fresh frame.
fn painted(cx: &mut VisualTestContext, text: &str) -> Vec<TextSnapshot> {
    let all = cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w)
    });
    all.into_iter().filter(|t| t.text() == text).collect()
}

fn make_current(cx: &mut VisualTestContext, repo: &Path) {
    let repo = repo.display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(repo), cx));
    settle(cx);
}

fn open_changes(cx: &mut VisualTestContext) {
    open_tab(cx, "tool.Changes");
}

fn double_click(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
    cx.update(|w, cx| w.double_click(id, cx));
    settle(cx);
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

fn shown_file(cx: &mut VisualTestContext) -> Option<Location> {
    cx.workspace(|w, _| match w.shown() {
        Some(Doc::File(loc)) => Some(loc.clone()),
        _ => None,
    })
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
