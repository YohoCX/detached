//! File viewer, editor, markdown preview, host files, and disk conflict tests.

use super::*;

/// From the cursor to the end of its line, as Copy takes it.
fn rest_of_line(cx: &mut VisualTestContext) -> String {
    cx.press("shift-end");
    cursor(cx)
}

/// Waits for the cursor to be where the rest of its line is `rest`.
fn cursor_at(cx: &mut VisualTestContext, rest: &str) {
    wait_until(cx, |cx| rest_of_line(cx) == rest);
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

type FeedTask = gpui_kit::Task<detached_core::error::Result<()>>;
type FeedSlot = Rc<RefCell<Option<FeedTask>>>;

struct RemoteHost {
    scope: kernel::calls::ScopeId,
    path: PathBuf,
    remote: gpui_kit::Entity<kernel::remote::Remote>,
    _server: gpui_kit::Task<()>,
    feed: FeedSlot,
    subscribe: Rc<Cell<bool>>,
    online: Rc<Cell<bool>>,
    _host_dir: tempfile::TempDir,
    _host: TestAppContext,
}

impl RemoteHost {
    fn connect<T>(
        outer: &mut TestAppContext,
        seed: impl FnOnce(&Sandbox, &Path) -> T,
    ) -> (Self, TestApp, T) {
        use detached_core::{api, error::Error};
        use futures::{StreamExt, channel::mpsc};
        use kernel::calls::{Pipe, serve_local};
        use kernel::remote::Remote;

        let host = outer.new_app();
        let sb = Sandbox::new();
        let path = repo(&sb, "host").canonicalize().unwrap();
        let seeded = seed(&sb, &path);
        let (workspace, _) =
            api::add_folder_in(&sb.state, None, path.display().to_string()).unwrap();
        let Sandbox {
            dir: host_dir,
            state,
        } = sb;
        host.update(|cx| kernel::init(Arc::new(state), cx));

        let mut app = open_app(outer);
        let online = Rc::new(Cell::new(true));
        let subscribe = Rc::new(Cell::new(true));
        let feed: FeedSlot = Rc::new(RefCell::new(None));
        let (tx, mut incoming) = mpsc::unbounded();
        let server = host.update(|cx| {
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
        let remote = app.update(|_, cx| {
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
        let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
        let fixture = Self {
            scope,
            path,
            remote,
            _server: server,
            feed,
            subscribe,
            online,
            _host_dir: host_dir,
            _host: host,
        };
        wait_until(&mut app, |cx| fixture.is_online(cx));
        app.workspace(|w, cx| w.switch_scope(&fixture.scope, cx));
        make_current(&mut app, &fixture.path);
        (fixture, app, seeded)
    }

    fn is_online(&self, cx: &mut VisualTestContext) -> bool {
        cx.update(|_, cx| self.remote.read(cx).state() == &kernel::remote::LinkState::Online)
    }

    fn drop_link(&self, cx: &mut VisualTestContext) {
        self.online.set(false);
        drop(self.feed.borrow_mut().take());
        wait_until(cx, |cx| !self.is_online(cx));
    }

    fn reconnect(&self, cx: &mut VisualTestContext) {
        self.subscribe.set(true);
        self.online.set(true);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        wait_until(cx, |cx| self.is_online(cx));
    }
}

#[gpui_kit::test]
fn host_edits_survive_a_drop_and_reopen_until_saved_by_the_user(outer: &mut TestAppContext) {
    use detached_app::shell;

    let (host, mut app, loose) = RemoteHost::connect(outer, |sb, path| {
        sb.commit_files(path, "files", [("notes.txt", "host before\n")]);
        let loose = sb.path("loose.txt");
        std::fs::write(&loose, "loose before").unwrap();
        loose.canonicalize().unwrap()
    });
    open(&mut app, &host.path, None, "notes.txt", Some(1));
    shown(&mut app, "host before");
    app.input("X");
    assert_eq!(editor_text(&mut app).as_deref(), Some("Xhost before\n"));
    let notes = host.path.join("notes.txt");
    std::fs::write(&notes, "host changed\n").unwrap();
    app.press("secondary-s");
    wait_watched(&mut app, |cx| cx.find("code.changed").is_some());
    assert_eq!(editor_text(&mut app).as_deref(), Some("Xhost before\n"));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "host changed\n");
    app.click("code.keep");
    assert!(app.find("code.changed").is_none());
    app.press("secondary-s");
    wait_until(&mut app, |_| {
        std::fs::read_to_string(&notes).is_ok_and(|s| s == "Xhost before\n")
    });

    let doc = Doc::Loose(loose.display().to_string());
    app.workspace(|w, cx| w.show_tab(doc.clone(), true, cx));
    shown(&mut app, "loose before");
    app.input("Y");
    host.drop_link(&mut app);
    app.press("secondary-s");
    assert_eq!(editor_text(&mut app).as_deref(), Some("Yloose before"));
    assert_eq!(std::fs::read_to_string(&loose).unwrap(), "loose before");

    app.update(|w, _| w.remove_window());
    let draft = host.scope.draft_key(loose.clone());
    wait_until(&mut app.cx, |_| {
        draft
            .load(&app.sb.state.data_dir)
            .is_some_and(|d| d.text == "Yloose before")
    });
    let w = app.cx.cx.update(shell::open).unwrap();
    let mut next = VisualTestContext::from_window(w, &app.cx.cx);
    next.workspace(|w, cx| w.show_tab(doc, true, cx));
    shown(&mut next, "Yloose before");

    host.reconnect(&mut next);
    assert_eq!(std::fs::read_to_string(&loose).unwrap(), "loose before");
    next.press("secondary-s");
    wait_until(&mut next, |_| {
        std::fs::read_to_string(&loose).is_ok_and(|s| s == "Yloose before")
            && draft.load(&app.sb.state.data_dir).is_none()
    });
}

#[gpui_kit::test]
fn preview_tab_reloaded_after_reconnect_neither_focuses_nor_reveals(outer: &mut TestAppContext) {
    let body = todo();
    let (host, mut app, ()) = RemoteHost::connect(outer, |sb, path| {
        sb.commit_files(path, "files", [("todo.txt", body.as_str())]);
    });

    if app.find("tree.files").is_none() {
        app.click("sessions.row.main");
    }
    app.click("tree.files");
    wait_until(&mut app, |cx| !tree(cx).is_empty());
    host.drop_link(&mut app);

    let focus = app.update(|w, cx| w.focused(cx).expect("explorer or shell has focus"));
    let doc = Doc::File(Location {
        repo: host.path.display().to_string(),
        rev: None,
        path: "todo.txt".into(),
        line: Some(30),
        doc: None,
    });
    app.workspace(|w, cx| w.show_tab(doc, false, cx));
    wait_until(&mut app, |cx| cx.find("file.placeholder").is_some());
    assert!(app.update(|w, _| focus.is_focused(w)));
    assert!(!editor_focused(&mut app));

    host.reconnect(&mut app);
    wait_until(&mut app, |cx| {
        editor_text(cx).as_deref() == Some(body.as_str())
    });
    assert!(
        app.update(|w, _| focus.is_focused(w)),
        "reloaded preview tab must not steal focus"
    );
    assert!(!editor_focused(&mut app));

    app.click("doc.file.todo.txt");
    wait_until(&mut app, editor_focused);
    assert_eq!(
        rest_of_line(&mut app),
        "todo 1",
        "reloaded preview tab must not reveal its initial line"
    );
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

#[gpui_kit::test]
fn refused_markdown_links_show_a_notice_and_never_open(cx: &mut TestAppContext) {
    fn find_notice(cx: &mut VisualTestContext, after: u64, needle: &str) -> Option<u64> {
        cx.activity(|a, _| {
            a.notices
                .iter()
                .find(|n| {
                    n.id > after
                        && n.title == "Link not opened"
                        && n.body.as_deref().is_some_and(|b| b.contains(needle))
                })
                .map(|n| n.id)
        })
    }

    let cx = &mut open_app_with(cx, layout);
    let lib = cx.sb.repo("lib");
    let evil = cx.sb.path("evil.command");
    std::fs::write(&evil, "#!/bin/sh\necho hi\n").unwrap();
    let file_url = url::Url::from_file_path(&evil).unwrap();
    let unc = r"[UNC file](\\\\server\\share\\x)";
    let md = format!(
        "# Links\n\n\
         [Bad scheme](javascript:alert(1))\n\n\
         [Bidi link](https://example.invalid/\u{202E}gpj.exe)\n\n\
         [Remote file](file://server/share/x)\n\n\
         {unc}\n\n\
         [Run command]({file_url})\n"
    );
    cx.sb
        .commit_files(&lib, "links", [("docs/links.md", md.as_str())]);
    open(cx, &lib, None, "docs/links.md", None);
    wait_until(cx, |cx| {
        visible(cx, "Bad scheme")
            && visible(cx, "Bidi link")
            && visible(cx, "Remote file")
            && visible(cx, "UNC file")
            && visible(cx, "Run command")
    });

    click_text(cx, "Bad scheme", 0.5);
    assert_eq!(cx.opened_url(), None);
    let scheme_id = find_notice(cx, 0, "scheme javascript is not supported")
        .expect("refused scheme should post a notice");
    assert!(cx.find(("notice", scheme_id as usize)).unwrap().visible());

    click_text(cx, "Bidi link", 0.5);
    assert_eq!(cx.opened_url(), None);
    let bidi_id = find_notice(cx, scheme_id, "control or invisible")
        .expect("refused bidi URL should post a notice");
    assert!(cx.find(("notice", bidi_id as usize)).unwrap().visible());

    click_text(cx, "Remote file", 0.5);
    assert_eq!(cx.opened_url(), None);
    let remote_id = find_notice(cx, bidi_id, "file is not on this computer")
        .expect("remote file:// link should post a notice");

    click_text(cx, "UNC file", 0.5);
    assert_eq!(cx.opened_url(), None);
    let unc_id = find_notice(cx, remote_id, "file is not on this computer")
        .expect("UNC link should post a notice");

    click_text(cx, "Run command", 0.5);
    assert_eq!(cx.opened_url(), None);
    wait_until(cx, |cx| find_notice(cx, unc_id, "runs code").is_some());
    let run_id = find_notice(cx, unc_id, "runs code").unwrap();

    let agent_md = "[Agent remote](file://server/share/x)\n\n\
                    [Agent bidi](file:///tmp/%E2%80%AEreport.pdf)\n";
    let agent_links = Links::Agent {
        folder: lib.clone(),
        rev: None,
    };
    let win = cx
        .cx
        .add_window_view(|_, cx| {
            let opts = markdown_options(agent_links, true, cx);
            Markdown::new(agent_md, opts, cx)
        })
        .1;
    wait_until(win, |cx| {
        visible(cx, "Agent remote") && visible(cx, "Agent bidi")
    });
    click_text(win, "Agent remote", 0.5);
    assert_eq!(win.opened_url(), None);
    let agent_remote = find_notice(win, run_id, "file is not on this computer")
        .expect("agent remote file:// link should post a notice");
    click_text(win, "Agent bidi", 0.5);
    assert_eq!(win.opened_url(), None);
    assert!(
        find_notice(win, agent_remote, "control or invisible").is_some(),
        "agent bidi link should post a notice"
    );
}
