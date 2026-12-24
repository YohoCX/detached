//! File explorer tree, nesting, ref browsing, ignored entries, and reveal tests.

use super::*;

const IGNORED: &str = "Ignored by git: search does not look in it";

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
    wide_files(app);
    open_root(app, "beta");
    let filename = "заметки 1.md";
    wait_until(app, |app| {
        tree(app).iter().filter(|n| *n == filename).count() == 2
    });
    let rows: Vec<_> = tree_lines(app)
        .into_iter()
        .filter(|(_, row)| row.label() == Some(filename))
        .map(|(i, _)| i)
        .collect();
    let current = app.workspace(|w, _| w.session_current().map(String::from));
    let selected = selected_row(app);
    for (i, root) in rows.into_iter().zip(&roots) {
        pick_on_line(app, i, "copy-full-path");
        let copied = app.read_from_clipboard().unwrap().text().unwrap();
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

/// The number of the line of the repository `name`.
fn root(cx: &mut VisualTestContext, name: &str) -> usize {
    let line = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.try_find("tree.files")?;
            (0usize..200).find(|i| {
                let line = w.within("tree.files").try_find(("line", *i));
                line.is_some_and(|e| {
                    e.label() == Some(name)
                        && e.description()
                            .is_some_and(|d| d.contains("repos") || d.contains("-tree"))
                })
            })
        })
    };
    wait_until(cx, |cx| line(cx).is_some());
    line(cx).unwrap()
}

fn line(cx: &mut VisualTestContext, i: usize) -> ElementSnapshot {
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.within("tree.files").find(("line", i))
    })
}

fn open_root(cx: &mut VisualTestContext, name: &str) {
    let i = root(cx, name);
    if line(cx, i).expanded() != Some(true) {
        cx.update(|w, cx| w.within("tree.files").click(("line", i), cx));
        settle(cx);
    }
}

/// The line the keyboard is at, by the menu it opens there.
fn at_line(cx: &mut VisualTestContext) -> Option<String> {
    cx.press("shift-f10");
    if cx.find("copy-path").is_none() {
        cx.press("escape");
        return None;
    }
    cx.click("copy-path");
    let path = cx.read_from_clipboard()?.text()?;
    Some(path.rsplit('/').next()?.to_string())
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
    cx.update(|w, cx| w.within("tree.files").double_click(("line", i), cx));
    settle(cx);
    wait_until(cx, editor_focused);
    click_row(cx, "folder");
    cx.press("down");
    cx.press("enter");
    wait_until(cx, editor_focused);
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

/// Folds or unfolds what is under a file; a click on its line opens the file.
fn click_arrow(cx: &mut VisualTestContext, name: &str) {
    let i = tree_row(cx, name).0;
    cx.update(|w, cx| {
        (w.within("tree.files").within(("line", i))).click("fold", cx);
    });
    settle(cx);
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

    click_arrow(cx, "a.ts");
    assert_eq!(&tree(cx)[2..5], ["a.ts", "a.spec.ts", "b.ts"]);

    cx.click("tree.more");
    cx.click("nesting");
    let flat = ["src", "components", "a.spec.ts", "a.ts", "b.ts"];
    assert_eq!(&tree(cx)[..5], flat);
    let saved = cx.update(|_, cx| ui_state::get::<bool>("tree.nesting", cx));
    assert_eq!(saved, Some(false));

    click_row(cx, "b.ts");
    wait_until(cx, editor_focused);
    assert!(cx.find("viewer.name").is_none());
    assert_eq!(label(cx, "doc.file.src/b.ts").as_deref(), Some("b.ts"));
    let loc = shown_file(cx).unwrap();
    assert_eq!((loc.path.as_str(), loc.rev), ("src/b.ts", None));
    assert_eq!(selected_row(cx).as_deref(), Some("b.ts"));
}

#[gpui_kit::test]
fn arrows_move_right_expands_left_collapses_or_goes_to_the_parent_and_enter_opens(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, nest_layout);
    open_tree(cx, "lib");
    click_row(cx, "src");
    let step = |cx: &mut VisualTestContext, key: &str, want: &str| {
        cx.press(key);
        assert_eq!(at_line(cx).as_deref(), Some(want), "after {key}");
    };
    step(cx, "down", "components");
    step(cx, "right", "components");
    step(cx, "right", "comp-01.ts");
    step(cx, "left", "components");
    step(cx, "left", "components");
    assert_eq!(tree(cx)[2], "a.ts", "Left closed components");
    step(cx, "down", "a.ts");
    step(cx, "right", "a.ts");
    step(cx, "down", "a.spec.ts");
    step(cx, "left", "a.ts");
    step(cx, "left", "a.ts");
    assert_eq!(tree(cx)[3], "b.ts", "Left closed a.ts");
    step(cx, "left", "src");
    step(cx, "left", "src");
    assert_eq!(tree(cx), ["src", "feature.txt", "README.md"]);
    cx.press("up");
    assert_eq!(at_line(cx), None, "at the repository");
    for _ in 0..4 {
        cx.press("down");
    }
    assert_eq!(at_line(cx).as_deref(), Some("README.md"), "the last one");
    cx.press("up");
    cx.press("enter");
    wait_until(cx, editor_focused);
    assert!(cx.find("viewer.name").is_none());
    assert_eq!(
        label(cx, "doc.file.feature.txt").as_deref(),
        Some("feature.txt")
    );
}

#[gpui_kit::test]
fn repositories_on_one_branch_do_not_repeat_it(cx: &mut TestAppContext) {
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
    settle(&app);
    wide_files(&mut app);
    let api = root(&mut app, "health-application/api");
    root(&mut app, "health-application/web");
    let tip = line(&mut app, api).description().unwrap().to_string();
    assert!(tip.ends_with("api-tree"), "no branch in {tip}");
}

#[gpui_kit::test]
fn a_branch_or_a_commit_is_browsed_and_the_way_back_is_one_click(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, nest_layout);
    let lib = cx.sb.repo("lib").display().to_string();
    cx.update(|w, cx| detached_app::repos::open(&lib, w, cx));
    settle(cx);
    wait_until(cx, |cx| !tree(cx).is_empty());
    click_row(cx, "src");
    assert_eq!(label(cx, "tree.ref").as_deref(), Some("Working tree"));
    assert!(cx.find("tree.back").is_none());

    // Fields say they have the keyboard only in an active window.
    cx.update(|w, _| w.activate_window());
    let names = |cx: &mut VisualTestContext| -> Vec<String> {
        (0usize..)
            .map_while(|i| cx.find(("tree.refs.row", i)))
            .filter_map(|e| e.label().map(String::from))
            .collect()
    };
    cx.click("tree.ref");
    wait_until(cx, |cx| names(cx).contains(&"feature".to_string()));
    assert!(names(cx).contains(&"origin/main".to_string()));
    cx.input("nope");
    cx.press("enter");
    let failed = |cx: &mut VisualTestContext| tree(cx).iter().any(|row| row.contains("nope"));
    wait_until(cx, failed);
    cx.click("tree.back");
    wait_until(cx, |cx| tree(cx).first().is_some_and(|r| r == "src"));
    assert!(cx.find("tree.back").is_none());
    assert!(cx.repo(&lib, |r, _| r.tree_ref.is_none()));

    cx.click("tree.ref");
    cx.input("main");
    cx.press("enter");
    // main has the upstream CHANGELOG.md and not the branch's feature.txt; src stays open.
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
    assert_eq!(label(cx, "tree.ref").as_deref(), Some("main"));
    // lib's branch changed it; main has the original.
    click_row(cx, "index.ts");
    wait_until(cx, |cx| {
        editor_text(cx).is_some_and(|text| text.contains("export {}"))
    });
    let loc = shown_file(cx).unwrap();
    assert_eq!(
        (loc.path.as_str(), loc.rev.as_deref()),
        ("src/index.ts", Some("main"))
    );
    cx.click("tree.back");
    wait_until(cx, |cx| tree(cx).contains(&"feature.txt".to_string()));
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
            let status = e.description().unwrap_or("as it was");
            format!("{} {status}", e.label().unwrap_or_default())
        })
        .collect::<Vec<_>>()
    };
    let want = [
        "src Changed",
        "components as it was",
        "index.ts as it was",
        "new.ts Renamed",
        "CHANGELOG.md as it was",
        "notes.txt Not in git yet",
        "README.md Changed",
    ];
    assert_eq!(statuses(cx), want);

    let app = cx.sb.repo("app");
    write(&app, [("fresh.txt", "x\n")]);
    let repo = app.display().to_string();
    cx.update(|_, cx| invalidate::status(cx, &repo).detach());
    wait_until(cx, |cx| {
        statuses(cx).contains(&"fresh.txt Not in git yet".to_string())
    });
}

#[gpui_kit::test]
fn open_folders_outlive_the_tool(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_tree(cx, "lib");
    click_row(cx, "src");
    assert_eq!(tree(cx)[1], "components");
    click_row(cx, "README.md");
    cx.click("files.tree");
    assert!(cx.find("tree").is_none());
    cx.click("files.tree");
    wait_until(cx, |cx| tree(cx).get(1).is_some_and(|r| r == "components"));
    assert_eq!(tree_row(cx, "src").1.expanded(), Some(true));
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
    assert_eq!(folder.description(), Some(IGNORED));
    assert!(!tree(cx).contains(&"worktrees".into()));
    click_row(cx, ".claude");
    wait_until(cx, |cx| tree(cx).contains(&"worktrees".into()));
    assert_eq!(tree_row(cx, ".claude").1.description(), Some(IGNORED));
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
    wait_until(cx, |cx| described(cx, "note.log", "Not in git yet"));
    write(&cx.sb.repo("app"), [(".gitignore", ".claude/\n")]);
    cx.update(|_, cx| invalidate::status(cx, &repo).detach());
    wait_until(cx, |cx| described(cx, ".claude", IGNORED));
    let i = tree_row(cx, ".claude").0;
    pick_on_line(cx, i, "hide");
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
fn a_renamed_nesting_rule_moves_its_children_in_the_tree(cx: &mut TestAppContext) {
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
    let change = |app: &mut TestApp, original: Option<&str>, pattern: &str, children: &str| {
        let edit = kernel::calls::FileSettingsEdit::ChangeNesting {
            original: original.map(Into::into),
            pattern: pattern.into(),
            children: vec![children.into()],
        };
        app.workspace(|w, cx| w.scope().edit_file_settings(cx, edit))
            .detach();
    };
    let shut = |app: &mut VisualTestContext, name: &str| {
        tree_rows(app)
            .iter()
            .any(|r| r.label() == Some(name) && r.expanded() == Some(false))
    };
    open_tree(app, "lib");
    change(app, None, ".css", ".map");
    wait_until(app, |app| shut(app, "widget.css"));
    click_arrow(app, "widget.css");
    let nested = |app: &mut TestApp, pair: [&str; 2]| tree(app).windows(2).any(|w| w == pair);
    assert!(nested(app, ["widget.css", "widget.map"]));
    change(app, Some(".css"), ".scss", ".map");
    wait_until(app, |app| shut(app, "next.scss"));
    click_arrow(app, "next.scss");
    assert!(nested(app, ["next.scss", "next.map"]));
    assert_ne!(tree_row(app, "widget.css").1.expanded(), Some(true));
}

#[gpui_kit::test]
fn the_tree_of_a_mission_never_changes_the_current_repository(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        sb.commit(&api, "api.txt", "api\n", "api");
        let web = repo(sb, "web");
        sb.commit(&web, "base.txt", "base\n", "base");
        sb.git(&web, &["checkout", "-q", "-b", "web-feat"]);
        sb.commit(&web, "extra.txt", "extra\n", "extra");
    });
    let web = cx.sb.path("repos").join("web").display().to_string();
    let api = cx.sb.path("repos/api");
    make_current(cx, &api);
    wide_files(cx);
    let current = |cx: &mut TestApp| cx.workspace(|w, _| w.current().map(String::from));
    let api = current(cx);
    open_root(cx, "web");
    wait_until(cx, |cx| tree(cx).contains(&"extra.txt".to_string()));
    click_row(cx, "extra.txt");
    wait_until(cx, |cx| {
        editor_text(cx).is_some_and(|text| text.contains("extra"))
    });
    assert_eq!(current(cx), api);

    // Only the picked repository is shown at the branch.
    cx.update(|w, _| w.activate_window());
    let i = root(cx, "web");
    pick_on_line(cx, i, "browse");
    cx.input("main");
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.repo(&web, |r, _| r.tree_ref.as_deref() == Some("main"))
    });
    wait_until(cx, |cx| !tree(cx).contains(&"extra.txt".to_string()));
    assert!(tree(cx).contains(&"api.txt".to_string()));
    let i = root(cx, "web");
    pick_on_line(cx, i, "back");
    wait_until(cx, |cx| tree(cx).contains(&"extra.txt".to_string()));
    assert_eq!(current(cx), api);
}

#[gpui_kit::test]
fn a_late_file_does_not_close_the_choice_of_a_branch(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let web = repo(sb, "web");
        sb.commit(&web, "extra.txt", "extra\n", "extra");
    });
    let web = cx.sb.path("repos").join("web").display().to_string();
    open_tree(cx, "web");
    let (started, release) = detached_core::testutil::hold_file_read(&web, "extra.txt");
    click_row(cx, "extra.txt");
    wait_until(cx, |_| started.try_recv().is_ok());
    cx.click("tree.ref");
    release.send(()).unwrap();
    wait_until(cx, |cx| {
        editor_text(cx).is_some_and(|text| text.contains("extra"))
    });
    assert!(cx.find("chooser.find").is_some());
}

#[gpui_kit::test]
fn the_menu_keys_open_the_menu_of_the_line(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.commit_files(&r, "files", [("docs/a.md", "a\n"), ("hello.txt", "hi\n")]);
    });
    open_tree(cx, "app");
    wait_until(cx, |cx| tree(cx).contains(&"docs".into()));
    click_row(cx, "docs");
    click_row(cx, "docs");
    cx.press("down");
    assert_eq!(at_line(cx).as_deref(), Some("hello.txt"));
    let copied = |cx: &mut VisualTestContext| cx.read_from_clipboard()?.text();
    cx.press("shift-f10");
    cx.click("copy-path");
    assert_eq!(copied(cx).as_deref(), Some("hello.txt"));
    cx.press("menu");
    cx.click("copy-full-path");
    assert!(copied(cx).is_some_and(|p| Path::new(&p).ends_with("app/hello.txt")));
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
    cx.click("reveal");
    assert_eq!(take(cx), hello);

    cx.press("secondary-shift-r");
    assert_eq!(take(cx), hello);

    // File viewer tab menu: right-click reveals the tab's file.
    wait_until(cx, |cx| cx.find("doc.file.hello.txt").is_some());
    cx.update(|w, cx| w.right_click("doc.file.hello.txt", cx));
    settle(cx);
    cx.click("reveal");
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
