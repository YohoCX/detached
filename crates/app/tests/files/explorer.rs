//! File explorer tree, nesting, ref browsing, ignored entries, and reveal tests.

use super::*;

/// Whether the row named `name` is drawn with `description`; a reload may hide it a moment.
fn described(cx: &mut VisualTestContext, name: &str, description: &str) -> bool {
    (tree_rows(cx).iter()).any(|e| e.label() == Some(name) && e.description() == Some(description))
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

/// The layout, with related files in lib's src.
fn nest_layout(sb: &Sandbox) {
    layout(sb);
    let files = [("src/a.ts", ""), ("src/a.spec.ts", ""), ("src/b.ts", "")];
    sb.commit_files(&sb.repo("lib"), "nest", files);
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
    wait_until(app, |app| {
        app.find("files.nesting.error").is_some() && app.find("files.nesting.new").is_some()
    });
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
