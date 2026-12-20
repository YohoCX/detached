//! Local changes, branch compare, and explorer changes tests.

use super::*;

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
