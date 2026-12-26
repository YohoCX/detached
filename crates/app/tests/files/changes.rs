//! The Changes tool over the main checkouts: what each repository changed.

use gpui_kit::SharedString;

use super::*;

/// The files in sight with the words beside them, by repository.
fn changes(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        let words = texts(w);
        let mut all = vec![];
        for (repo, i) in (0..9).flat_map(|repo| (0..99).map(move |i| (repo, i))) {
            let id = ElementId::from(SharedString::from(format!("changes.file.{repo}.{i}")));
            let Some(row) = w.try_find(id.clone()) else {
                continue;
            };
            let beside = ["new", "deleted", "renamed", "conflict"];
            let word = (words.iter())
                .filter(|t| t.path().contains(&id))
                .find(|t| beside.contains(&t.text()));
            let word = word.map_or(String::new(), |t| format!(" {}", t.text()));
            all.push(format!("{}{word}", row.label().unwrap_or_default()));
        }
        all
    })
}

fn says(cx: &mut VisualTestContext, words: &str) -> bool {
    !painted(cx, words).is_empty()
}

fn picked(cx: &mut VisualTestContext) -> Option<String> {
    let diff = label(cx, "changes.diff")?;
    Some(diff.split(',').next().unwrap_or_default().to_owned())
}

fn trouble(cx: &mut VisualTestContext) -> String {
    label(cx, "changes.trouble").unwrap_or_default()
}

#[gpui_kit::test]
fn changes_wait_for_the_status_and_say_why_there_is_none(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        write(&repo(sb, "dirty"), [("draft.txt", "draft\n")]);
    });
    wait_until(&mut app, |app| {
        app.update(|_, cx| !invalidate::rescanning(cx))
    });
    let dirty = app.sb.path("repos/dirty").display().to_string();
    open_changes(&mut app);
    compare(&mut app, 1);
    wait_until(&mut app, |app| changes(app) == ["draft.txt new"]);
    app.repo(&dirty, |r, cx| {
        r.status = None;
        cx.notify();
    });
    assert!(says(&mut app, "Reading the changes…"));
    app.repo(&dirty, |r, cx| {
        r.status = Some(Err("Cannot read index".into()));
        cx.notify();
    });
    assert!(trouble(&mut app).contains("dirty: Cannot read index"));
    app.click("changes.again");
    wait_until(&mut app, |app| changes(app) == ["draft.txt new"]);
    assert!(app.find("changes.trouble").is_none());
}

#[gpui_kit::test]
fn the_changes_of_a_host_stay_while_it_is_offline(cx: &mut TestAppContext) {
    use detached_core::error::Error;
    use futures::StreamExt;
    use kernel::calls::{Pipe, serve_local};
    use kernel::remote::{LinkState, Remote};

    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        write(&repo(sb, "dirty"), [("draft.txt", "draft\n")]);
    });
    let dirty = home.sb.path("repos/dirty");
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app(cx);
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
    open_changes(&mut client);
    compare(&mut client, 1);
    let draft = ["draft.txt new"];
    wait_until(&mut client, |app| changes(app) == draft);
    online.set(false);
    pipes.borrow_mut().clear();
    wait_until(&mut client, |app| !connected(app));
    assert_eq!(changes(&mut client), draft, "the last known ones");

    home.workspace(|w, cx| {
        let local = w.view(cx).local_id().clone();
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
        connected(app) && trouble(app).contains("Host index unavailable")
    });
    client.click("changes.again");
    wait_until(&mut client, |app| {
        changes(app) == draft && app.find("changes.trouble").is_none()
    });
}

#[gpui_kit::test]
fn a_changed_file_shows_its_diff_and_the_keys_go_to_the_next(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = cx.sb.repo("app");
    make_current(cx, &app);
    open_changes(cx);
    compare(cx, 1);
    let all = ["notes.txt new", "README.md", "src/new.ts renamed"];
    wait_until(cx, |cx| changes(cx) == all);
    cx.click("changes.file.1.1");
    wait_until(cx, |cx| {
        label(cx, "changes.diff").as_deref() == Some("README.md, 2 added, 2 removed")
    });
    assert_eq!(cx.find("changes.file.1.1").unwrap().selected(), Some(true));
    let place = "app / README.md";
    assert_eq!(label(cx, "changes.place").as_deref(), Some(place));
    cx.press("down");
    assert_eq!(picked(cx).as_deref(), Some("src/new.ts"));
    let place = "app / src / new.ts, was src/old.ts";
    assert_eq!(label(cx, "changes.place").as_deref(), Some(place));
    for (key, file) in [
        ("j", "src/new.ts"),
        ("k", "README.md"),
        ("k", "notes.txt"),
        ("k", "notes.txt"),
        ("down", "README.md"),
        ("up", "notes.txt"),
    ] {
        cx.press(key);
        assert_eq!(picked(cx).as_deref(), Some(file), "after {key}");
    }
    cx.press("escape");
    assert_eq!(picked(cx), None);

    // Show Diff takes the change picked last while the keyboard is in Changes.
    cx.click("changes.file.1.2");
    cx.press("secondary-d");
    wait_until(cx, |cx| cx.find("doc.diff.src/new.ts").is_some());
}

#[gpui_kit::test]
fn a_changed_picture_is_shown_as_it_was_and_as_it_is(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        let picture = api.join("dot.ppm");
        std::fs::write(&picture, b"P6\n1 1\n255\n\xff\x00\x00").unwrap();
        sb.git(&api, &["add", "."]);
        sb.git(&api, &["commit", "-qm", "picture"]);
        std::fs::write(&picture, b"P6\n1 1\n255\n\x00\xff\x00").unwrap();
    });
    open_changes(cx);
    compare(cx, 1);
    wait_until(cx, |cx| changes(cx) == ["dot.ppm"]);
    cx.click("changes.file.0.0");
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let sides = w.find_all("file.image");
            let sides: Vec<_> = sides.iter().filter_map(|side| side.label()).collect();
            sides == ["Before", "Now"]
        })
    });
    assert!(cx.find("changes.edit").is_none());
}

#[gpui_kit::test]
fn changes_are_since_the_work_began_or_since_a_picked_branch(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let lib = repo(sb, "lib");
        sb.git(&lib, &["branch", "-M", "main"]);
        sb.git(&lib, &["switch", "-qc", "feature"]);
        sb.commit(&lib, "first.txt", "one\n", "first");
        sb.git(&lib, &["branch", "middle"]);
        sb.commit(&lib, "second.txt", "two\n", "second");
    });
    open_changes(cx);
    wait_until(cx, |cx| changes(cx) == ["first.txt new", "second.txt new"]);
    let against = cx.update(|w, cx| {
        w.render_frame(cx);
        let option = w.within("changes.from").find(("option", 0usize));
        option.label().map(str::to_owned)
    });
    assert_eq!(against.as_deref(), Some("Against main"));
    compare(cx, 1);
    assert!(says(cx, "Everything is committed."));

    // To pick a branch is to compare with it.
    cx.click("changes.base");
    pick_branch(cx, "middle");
    wait_until(cx, |cx| changes(cx) == ["second.txt new"]);

    // A file saved meanwhile is in the list by itself.
    cx.update(|_, cx| invalidate::watch(cx));
    wait_until(cx, |cx| cx.update(|_, cx| invalidate::watching(cx)));
    write(&cx.sb.path("repos/lib"), [("draft.txt", "x\n")]);
    wait_watched(cx, |cx| changes(cx) == ["draft.txt new", "second.txt new"]);
}

#[gpui_kit::test]
fn changes_compare_with_any_commit_git_finds_by_what_is_typed(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let lib = repo(sb, "lib");
        sb.git(&lib, &["branch", "-M", "main"]);
        sb.commit(&lib, "first.txt", "one\n", "first");
        sb.git(&lib, &["tag", "v1"]);
        sb.commit(&lib, "second.txt", "two\n", "second");
        sb.commit(&lib, "third.txt", "three\n", "third");
        let tree = sb.git(&lib, &["rev-parse", "HEAD^{tree}"]);
        let alone = sb.git(&lib, &["commit-tree", &tree, "-m", "alone"]);
        sb.git(&lib, &["tag", "alone", &alone]);
    });
    open_changes(cx);
    wait_until(cx, |cx| says(cx, "Nothing has changed yet."));
    let row = |cx: &mut TestApp, typed: &str| {
        cx.click("changes.base");
        cx.input(typed);
        let label = format!("Compare with {typed}");
        wait_until(cx, |cx| branches_offered(cx).contains(&label));
        let n = branches_offered(cx).iter().position(|b| *b == label);
        let id = ("branch.pick.row", n.unwrap());
        let reads = |cx: &mut VisualTestContext| {
            let row = cx.find(id).unwrap();
            row.description().unwrap_or_default().to_owned()
        };
        wait_until(cx, |cx| reads(cx) != "Checking…");
        (id, reads(cx))
    };
    for (typed, says) in [
        ("HEAD~9", "There is no HEAD~9 here"),
        ("--all", "There is no --all here"),
        ("nowhere", "There is no nowhere here"),
        ("alone", "alone has no commit in common with the work"),
    ] {
        let (id, why) = row(cx, typed);
        assert_eq!(why, says);
        cx.click(id);
        cx.press("enter");
        assert!(cx.find("branch.pick").is_some(), "{typed} cannot be taken");
        cx.press("escape");
    }
    for (typed, want) in [
        ("HEAD~1", &["third.txt new"][..]),
        ("v1", &["second.txt new", "third.txt new"]),
    ] {
        row(cx, typed);
        cx.press("enter");
        wait_until(cx, |cx| changes(cx) == want);
        assert!(says(cx, &format!("Against {typed}")));
        compare(cx, 1);
        compare(cx, 0);
        wait_until(cx, |cx| changes(cx) == want);
        cx.click("changes.base");
        wait_until(cx, |cx| branches_offered(cx).iter().any(|b| b == typed));
        cx.press("escape");
    }
}

#[gpui_kit::test]
fn without_a_main_branch_changes_say_so_until_one_is_picked(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "solo");
        sb.git(&r, &["branch", "-m", "trunk"]);
    });
    open_changes(cx);
    wait_until(cx, |cx| {
        trouble(cx).contains("solo: no default branch found")
    });
    cx.click("changes.base");
    pick_branch(cx, "trunk");
    wait_until(cx, |cx| says(cx, "Nothing has changed yet."));
    assert!(cx.find("changes.trouble").is_none());
}

#[gpui_kit::test]
fn files_say_what_became_of_them_and_clean_repositories_stay_away(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "c");
        repo(sb, "clean");
        sb.commit(&r, "gone.txt", "gone\n", "gone");
        sb.git(&r, &["switch", "-qc", "side"]);
        let side = [("README.md", "side\n"), ("side.txt", "side\n")];
        sb.commit_files(&r, "side", side);
        sb.git(&r, &["switch", "-q", "main"]);
        sb.commit(&r, "README.md", "main\n", "main");
        // Exits 1 on the conflict.
        let merge = ["merge", "side"];
        run(&sb.state.env(), &r, &merge, Kind::Write, Opts::default()).unwrap();
        write(&r, [("u.txt", "u\n")]);
        std::fs::remove_file(r.join("gone.txt")).unwrap();
    });
    open_changes(cx);
    compare(cx, 1);
    let mut want = [
        "README.md conflict",
        "gone.txt deleted",
        "side.txt new",
        "u.txt new",
    ];
    want.sort();
    wait_until_or(
        cx,
        |cx| {
            let mut all = changes(cx);
            all.sort();
            all == want
        },
        |cx| format!("{:?}", changes(cx)),
    );
    assert!(cx.find(("changes.repo", 0usize)).is_some());
    assert!(cx.find(("changes.repo", 1usize)).is_none());
}

#[gpui_kit::test]
fn the_tree_shows_the_status_of_a_file_and_a_changed_file_has_its_menu(cx: &mut TestAppContext) {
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
    open_all(cx);
    open_tree(cx, "app");
    for dir in ["src", "deep"] {
        click_row(cx, dir);
    }
    wait_until(cx, |cx| {
        tree_rows(cx).iter().any(|r| r.label() == Some("widget.rs"))
    });
    let says = |cx: &mut VisualTestContext, name| {
        let (_, row) = tree_row(cx, name);
        row.description().map(str::to_owned)
    };
    assert_eq!(says(cx, "widget.rs").as_deref(), Some("Changed"));
    assert_eq!(says(cx, "z_new.rs").as_deref(), Some("Not in git yet"));

    make_current(cx, &app_path);
    open_changes(cx);
    wait_until(cx, |cx| changes(cx).len() == 2);
    let row = "changes.file.0.0";
    let pick = |cx: &mut VisualTestContext, act: &'static str| {
        cx.update(|w, cx| w.right_click(row, cx));
        wait_until(cx, |cx| cx.find(act).is_some());
        cx.click(act);
        settle(cx);
    };
    pick(cx, "copy-path");
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("src/deep/widget.rs"));
    pick(cx, "edit");
    wait_until(cx, |cx| cx.find("doc.file.src/deep/widget.rs").is_some());
    open_changes(cx);
    pick(cx, "history");
    wait_until(cx, |cx| {
        field_value(cx, "log.path").as_deref() == Some("src/deep/widget.rs")
    });
}

#[gpui_kit::test]
fn the_page_of_a_repository_has_its_own_changes(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        write(&repo(sb, "api"), [("api.txt", "api\n")]);
        write(&repo(sb, "web"), [("web.txt", "web\n")]);
    });
    let web = cx.sb.path("repos/web").display().to_string();
    cx.update(|w, cx| detached_app::repos::open_tab(&web, "changes", w, cx));
    settle(cx);
    wait_until(cx, |cx| changes(cx) == ["web.txt new"]);
    assert!(cx.find("changes.all").is_none());
    cx.click("changes.file.0.0");
    wait_until(cx, |cx| picked(cx).as_deref() == Some("web.txt"));
}

/// The count on the tab of Changes.
fn wait_count(cx: &mut VisualTestContext, count: &str) {
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let tab = ElementId::from("tool.Changes");
            let words = texts(w);
            let mut words = words.iter().filter(|t| t.path().contains(&tab));
            words.any(|t| t.text() == count)
        })
    });
}

#[gpui_kit::test]
fn the_tab_counts_a_checkout_listed_twice_once(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let repo = repo(sb, "app");
        write(&repo, [("dirty.txt", "dirty\n")]);
        let alias = repo.join("../app").display().to_string();
        detached_core::api::add_folder(&sb.state, None, alias).unwrap();
    });
    cx.workspace(|w, cx| {
        assert_eq!(w.view(cx).session_repos().len(), 2);
        assert_eq!(w.view(cx).session_checkouts().count(), 1);
    });
    open_all(cx);
    wait_count(cx, "1");
    open_changes(cx);
    compare(cx, 1);
    wait_until(cx, |cx| changes(cx) == ["dirty.txt new"]);
}

#[gpui_kit::test]
fn the_tab_counts_the_changes_of_the_mission_on_screen(cx: &mut TestAppContext) {
    use detached_core::sessions;

    let mut id = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        let outside = repo(sb, "outside");
        let files = [("one.txt", "a\n"), ("two.txt", "b\n"), ("three.txt", "c\n")];
        write(&outside, files);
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
    open_all(cx);
    wait_count(cx, "3");
    cx.workspace(|w, cx| w.switch_session(&id, cx));
    wait_count(cx, "2");
    let tree = detached_core::os::canonical(&cx.sb.path("web-tree")).unwrap();
    std::fs::remove_file(tree.join("dirty.txt")).unwrap();
    cx.update(|_, cx| invalidate::status(cx, &tree.to_string_lossy()).detach());
    wait_count(cx, "1");
}

#[gpui_kit::test]
fn changes_widens_with_tabs_folds_its_list_and_restores_width_on_close(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "app");
        sb.commit_files(
            &r,
            "init",
            [("a.rs", "fn a() {}\n"), ("b.rs", "fn b() {}\n")],
        );
        write(&r, [("a.rs", "fn a() { 1 }\n"), ("b.rs", "fn b() { 2 }\n")]);
    });
    cx.simulate_resize(gpui_kit::size(px(1400.), px(900.)));
    let root = cx.sb.path("repos/app").display().to_string();
    open_all(cx);
    cx.update(|_, cx| detached_app::chat::new_chat(root, cx));
    settle(cx);
    open_changes(cx);
    compare(cx, 1);
    wait_until(cx, |cx| changes(cx).len() == 2);
    let list_w = cx.find("mission.panel.sheet").unwrap().bounds().size.width;

    cx.click("changes.file.0.0");
    wait_until(cx, |cx| cx.find("changes.tabs").is_some());
    let wide_w = cx.find("mission.panel.sheet").unwrap().bounds().size.width;
    assert!(
        wide_w > list_w + px(150.),
        "panel widens for a diff: {list_w:?} -> {wide_w:?}"
    );
    assert!(cx.find("changes.split").is_some());

    // The next file takes the tab, unless a double click has kept it.
    let first = |cx: &mut VisualTestContext| {
        let tab = cx.find(("changes.tab", 0usize)).unwrap();
        tab.label().map(str::to_owned)
    };
    cx.click("changes.file.0.1");
    wait_until(cx, |cx| first(cx).as_deref() == Some("b.rs"));
    assert!(cx.find(("changes.tab", 1usize)).is_none());
    cx.click("changes.file.0.0");
    wait_until(cx, |cx| first(cx).as_deref() == Some("a.rs"));
    cx.update(|w, cx| w.double_click(("changes.tab", 0usize), cx));
    settle(cx);
    cx.click("changes.file.0.1");
    wait_until(cx, |cx| cx.find(("changes.tab", 1usize)).is_some());

    // A tab is dragged to another place and back.
    for (from, to, name) in [(1usize, 0usize, "b.rs"), (0, 1, "a.rs")] {
        let [from, to] = [from, to].map(|n| cx.find(("changes.tab", n)).unwrap().bounds().center());
        cx.update(|w, cx| w.drag(from, to, cx));
        wait_until(cx, |cx| first(cx).as_deref() == Some(name));
    }
    assert!(cx.find(("changes.tab", 1usize)).is_some());

    cx.click("changes.tree");
    assert!(cx.find("changes.files").is_none());
    cx.click("changes.tree");
    assert!(cx.find("changes.files").is_some());

    cx.update(|w, cx| w.within("changes.tabs").click(("close", 1usize), cx));
    settle(cx);
    assert!(cx.find(("changes.tab", 1usize)).is_none());
    cx.update(|w, cx| w.within("changes.tabs").click(("close", 0usize), cx));
    settle(cx);
    assert!(cx.find("changes.tabs").is_none());
    let back_w = cx.find("mission.panel.sheet").unwrap().bounds().size.width;
    assert!(
        (back_w - list_w).abs() <= px(2.),
        "closing the last diff gives width back: {back_w:?} vs {list_w:?}"
    );
}

#[gpui_kit::test]
fn changes_and_files_sort_numbers_as_people_count(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "parts");
        write(
            &r,
            [
                ("part_10.rs", "10\n"),
                ("part_2.rs", "2\n"),
                ("part_1.rs", "1\n"),
            ],
        );
    });
    open_all(cx);
    open_tree(cx, "parts");
    wait_until(cx, |cx| {
        tree_rows(cx)
            .iter()
            .any(|r| r.label() == Some("part_10.rs"))
    });
    let files: Vec<_> = tree_rows(cx)
        .into_iter()
        .filter_map(|r| r.label().map(str::to_owned))
        .filter(|name| name.starts_with("part_"))
        .collect();
    assert_eq!(files, ["part_1.rs", "part_2.rs", "part_10.rs"]);

    open_changes(cx);
    compare(cx, 1);
    wait_until(cx, |cx| {
        changes(cx) == ["part_1.rs new", "part_2.rs new", "part_10.rs new"]
    });
}

#[gpui_kit::test]
fn finding_opens_over_the_diff_in_sight_and_takes_the_keyboard(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        for name in ["app", "lib"] {
            let r = repo(sb, name);
            sb.commit_files(&r, "init", [("a.rs", "fn a() {}\n")]);
            write(&r, [("a.rs", "fn a() { 1 }\n")]);
        }
    });
    let [app, lib] = ["app", "lib"].map(|name| {
        let path = cx.sb.path(&format!("repos/{name}"));
        path.display().to_string()
    });
    for path in [&app, &lib, &app] {
        open_repo_tab(cx, path, "changes");
        wait_until(cx, |cx| cx.find("changes.file.0.0").is_some());
        cx.click("changes.file.0.0");
        wait_until(cx, |cx| diff_focused(cx).is_some());
        cx.update(|w, cx| w.blur(cx));
        act(cx, "find.here");
        cx.input("fn");
        assert_eq!(field_value(cx, "find.words").as_deref(), Some("fn"));
        cx.press("escape");
    }
}
