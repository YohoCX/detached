use crate::common::*;
use gpui_kit::base::test_support::snapshots;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, VisualTestContext, px, size};

fn labels(app: &mut VisualTestContext) -> Vec<(String, String)> {
    app.update(|w, cx| {
        w.render_frame(cx);
        snapshots(w)
            .into_iter()
            .filter(|node| {
                node.visible()
                    && node
                        .path()
                        .last()
                        .is_some_and(|id| id.to_string().starts_with("key-hint.label."))
            })
            .filter_map(|node| {
                Some((
                    node.label()?.into(),
                    node.description().unwrap_or("").into(),
                ))
            })
            .collect()
    })
}

#[gpui_kit::test]
fn the_leader_hints_at_the_live_bindings_and_runs_the_continuation(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"panel.review": "Ctrl+G Z K"}"#,
        )
        .unwrap();
    });
    app.press("secondary-shift-space");
    let overview = app.find("key-hint.next.panel.overview").unwrap().bounds();
    let events = app.find("key-hint.next.panel.events").unwrap().bounds();
    let changes = app.find("key-hint.next.panel.changes").unwrap().bounds();
    assert!(events.left() == overview.left() && events.top() > overview.bottom());
    assert!(changes.left() > overview.right(), "a column per group");
    assert!(app.find("key-hint.next.panel.review").is_none());
    app.simulate_resize(size(px(720.), px(480.)));
    settle(app);
    let card = app.find("key-hint.card").unwrap().bounds();
    assert!(
        card.left() >= px(0.) && card.right() <= px(720.) && card.top() >= px(0.),
        "the card fits a small window: {card:?}"
    );
    app.press("escape");
    assert!(app.find("key-hint.which").is_none());
    app.press("ctrl-g");
    let description = |app: &mut VisualTestContext| {
        app.find("key-hint.next.panel.review")
            .and_then(|row| row.description().map(str::to_ascii_lowercase))
    };
    assert_eq!(description(app).as_deref(), Some("z k"));
    app.press("z");
    assert_eq!(description(app).as_deref(), Some("k"));
    app.press("k");
    assert!(app.find("key-hint.which").is_none());
    assert!(app.find("review.page").is_some());
}

#[gpui_kit::test]
fn labels_activate_the_visible_control_and_leave_text_input_alone(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.press("f");
    let shown = labels(app);
    let review = shown.iter().find(|(_, name)| name == "Review").unwrap();
    let mut code = review.0.chars();
    let first = code.next().unwrap();
    app.press(&first.to_string());
    let narrowed = labels(app);
    assert!(!narrowed.is_empty());
    assert!(narrowed.iter().all(|(code, _)| code.starts_with(first)));
    app.press(&code.next().unwrap().to_string());
    assert!(app.find("review.page").is_some());
    assert!(labels(app).is_empty());

    app.press("secondary-p");
    assert!(app.find("palette.query").is_some());
    app.press("f");
    assert_eq!(app.find("palette.query").unwrap().value(), Some("f"));
    assert!(labels(app).is_empty());
}

#[gpui_kit::test]
fn labels_follow_the_visible_sheet_and_escape_only_cancels_the_labels(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let repo = app.workspace(|w, _| w.repos()[0].path.clone());
    app.update(|_, cx| detached_app::chat::ask(repo, "ask".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| kernel::waiting::Waiting::get(cx).entries().next().is_some())
    });
    app.press("secondary-j");
    assert!(app.find("overlay.panel").is_some());
    app.press("f");
    let sheet = labels(app);
    assert!(sheet.iter().any(|(_, name)| name == "Close"));
    assert!(sheet.iter().all(|(_, name)| name != "Review"));
    app.press("escape");
    assert!(labels(app).is_empty());
    assert!(app.find("overlay.panel").is_some());
    app.press("escape");
    assert!(app.find("overlay.panel").is_none());
}

#[gpui_kit::test]
fn recording_rejects_a_conflict_and_replaces_the_active_shortcut(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let record = |app: &mut VisualTestContext| {
        app.click("keymap.record.file.goto");
        assert!(app.find("keymap.capture").is_some());
    };
    app.update(|_, cx| detached_app::settings::open(cx, "keymap"));
    record(app);
    app.press("escape");
    assert!(app.find("keymap.capture").is_none());
    assert!(app.find("settings.keymap").is_some());
    assert!(!app.sb.state.config_dir.join("keymap.json").exists());

    record(app);
    app.press("secondary-shift-p");
    app.click("keymap.save");
    assert!(app.find("keymap.error").is_some());
    assert!(!app.sb.state.config_dir.join("keymap.json").exists());

    app.click("keymap.cancel");
    assert!(app.find("keymap.terminal.panel.project").is_some());
    record(app);
    app.press("ctrl-f12");
    app.click("keymap.save");
    wait_until(app, |app| app.find("keymap.capture").is_none());
    let keymap = app.sb.state.read_keymap().unwrap();
    assert_eq!(
        keymap.overrides.get("file.goto").map(String::as_str),
        Some("Ctrl+f12")
    );
    assert!(app.find("keymap.reset.file.goto").is_some());

    app.click("keymap.search");
    app.input("go to file");
    assert!(app.find("keymap.file.goto").is_some());
    assert!(app.find("keymap.nav.back").is_none());
    app.press("secondary-a");
    app.input("double shift");
    assert!(app.find("keymap.search.everywhere").is_some());
    assert!(app.find("keymap.file.goto").is_none());
    app.press("secondary-a");
    let leader = if cfg!(target_os = "macos") {
        "cmd+shift+space s"
    } else {
        "ctrl+shift+space s"
    };
    app.input(leader);
    assert!(app.find("keymap.session.switch").is_some());
    assert!(app.find("keymap.file.goto").is_none());
    app.press("secondary-a");
    app.input("no-such-action");
    assert!(app.find("keymap.empty").is_some());
    app.press("secondary-a");
    app.press("backspace");
    assert!(app.find("keymap.nav.back").is_some());

    app.press("escape");
    assert!(app.find("settings.keymap").is_none());
    app.press("secondary-p");
    assert!(app.find("palette.query").is_none());
    app.press("ctrl-f12");
    assert!(app.find("palette.query").is_some());
    app.press("escape");

    app.update(|_, cx| detached_app::settings::open(cx, "keymap"));
    app.click("keymap.reset.file.goto");
    wait_until(app, |app| app.find("keymap.reset.file.goto").is_none());
    assert!(
        !app.sb
            .state
            .read_keymap()
            .unwrap()
            .overrides
            .contains_key("file.goto")
    );
    app.press("escape");
    app.press("ctrl-f12");
    assert!(app.find("palette.query").is_none());
    app.press("secondary-p");
    assert!(app.find("palette.query").is_some());
}

#[gpui_kit::test]
fn reset_conflict_cancels_other_row_recording_and_shows_error(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"file.goto": "Ctrl+F12", "file.recent": "Cmd+P"}"#,
        )
        .unwrap();
    });
    app.update(|_, cx| detached_app::settings::open(cx, "keymap"));
    app.click("keymap.record.nav.back");
    assert!(app.find("keymap.capture").is_some());
    app.click("keymap.reset.file.goto");
    assert!(app.find("keymap.capture").is_none());
    let err = app.find("keymap.error").unwrap();
    assert!(err.label().is_some_and(|l| l.contains("Conflicts with")));
}

#[gpui_kit::test]
fn keymap_search_typing_over_review_does_not_trigger_review_bindings(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let bare = sb.path("api.git");
        let repo_dir = sb.path("repos/api");
        let tree = sb.path("api-worktree");
        let seed = sb.path("api-seed");
        let root = sb.dir.path();
        sb.git(root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
        sb.git(
            root,
            &[
                "clone",
                "-q",
                bare.to_str().unwrap(),
                seed.to_str().unwrap(),
            ],
        );
        sb.commit(&seed, "readme", "base", "base");
        sb.git(&seed, &["push", "-q", "origin", "main"]);
        sb.git(
            root,
            &[
                "clone",
                "-q",
                bare.to_str().unwrap(),
                repo_dir.to_str().unwrap(),
            ],
        );
        sb.git(
            &repo_dir,
            &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
        );
        sb.commit(&tree, "work", "topic", "work");
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        detached_core::sessions::adopt(&sb.state, &ws, "Topic", &[tree.display().to_string()])
            .unwrap();
    });
    app.click("rail.review");
    wait_until(app, |app| app.find("review.merge").is_some());

    app.update(|_, cx| detached_app::settings::open(cx, "keymap"));
    app.click("keymap.search");
    app.input("save");
    assert_eq!(app.find("keymap.search").unwrap().value(), Some("save"));
    assert!(app.find("keymap.file.save").is_some());

    app.press("escape");
    assert!(app.find("settings.keymap").is_none());
    assert!(app.find("review.confirmation").is_none());
}

#[gpui_kit::test]
fn keymap_recorder_keeps_buttons_on_one_row_as_chords_grow(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    app.simulate_resize(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(768.)));
    app.update(|_, cx| detached_app::settings::open(cx, "keymap"));
    wait_until(app, |app| app.find("keymap.record.file.goto").is_some());

    app.click("keymap.record.file.goto");
    wait_until(app, |app| app.find("keymap.capture").is_some());
    let page = app.find("settings.keymap").unwrap().bounds();
    let save_before = app.find("keymap.save").unwrap().bounds();
    let unbind_before = app.find("keymap.unbind").unwrap().bounds();
    let cancel_before = app.find("keymap.cancel").unwrap().bounds();
    assert_eq!(save_before.top(), cancel_before.top());
    assert_eq!(unbind_before.top(), cancel_before.top());

    for chord in [
        "ctrl-alt-shift-k",
        "ctrl-alt-shift-m",
        "ctrl-alt-shift-p",
        "ctrl-alt-shift-q",
    ] {
        app.press(chord);
    }
    settle(app);
    let save_after = app.find("keymap.save").unwrap().bounds();
    let unbind_after = app.find("keymap.unbind").unwrap().bounds();
    let cancel_after = app.find("keymap.cancel").unwrap().bounds();
    assert_eq!(save_after.top(), save_before.top());
    assert_eq!(unbind_after.top(), unbind_before.top());
    assert_eq!(cancel_after.top(), cancel_before.top());
    assert!(cancel_after.right() <= page.right() + gpui_kit::px(1.));
}

#[gpui_kit::test]
fn global_vcs_and_panel_chords_target_focused_view_repo_without_changing_current(
    cx: &mut TestAppContext,
) {
    use detached_app::actions;
    use detached_core::sessions;
    use kernel::doc::Doc;

    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let a = sb.clone_pair("api");
        let w = sb.clone_pair("web");
        detached_core::api::add_folder(&sb.state, None, a.display().to_string()).unwrap();
        detached_core::api::add_folder(&sb.state, None, w.display().to_string()).unwrap();
        sb.git(&w, &["branch", "web-only"]);
        let tree = sb.path("web-session-wt").display().to_string();
        sb.git(&w, &["worktree", "add", "-b", "wt", &tree]);
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        session = sessions::adopt(&sb.state, &ws, "WebOnly", &[tree])
            .unwrap()
            .id;
    });
    let api = app.sb.path("api").display().to_string();
    let web = app.sb.path("web").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    // On Overview with 2 repos, Cmd+9 and vcs.fetch ask via choose_checkout.
    app.press("secondary-9");
    wait_until(app, |cx| cx.find("palette").is_some());
    app.press("escape");
    wait_until(app, |cx| cx.find("palette").is_none());

    assert!(app.update(|w, cx| actions::run(w, cx, "vcs.fetch")));
    wait_until(app, |cx| cx.find("palette").is_some());
    app.press("escape");
    wait_until(app, |cx| cx.find("palette").is_none());

    // Focus Processes picked to `web` while `current` stays `api`.
    open_tab(app, "bottom.Processes");
    wait_until(app, |cx| cx.find("processes.repo").is_some());
    app.click("processes.repo");
    let web_item = (0usize..4)
        .find(|&i| {
            app.find(("menu.item", i))
                .is_some_and(|e| e.label() == Some("web"))
        })
        .expect("web menu item");
    app.click(("menu.item", web_item));
    wait_until(app, |cx| {
        cx.find("processes.repo")
            .is_some_and(|e| e.label() == Some("web"))
    });

    // VCS popup (Ctrl+V / Alt+`) -> Fetch targets `web`, not `api`.
    app.update(|w, cx| actions::dispatch(w, cx, "vcs.popup"));
    wait_until(app, |cx| cx.find("palette").is_some());
    app.input("Fetch");
    wait_until(app, |cx| {
        cx.find(("palette.row", 0usize))
            .is_some_and(|r| r.label() == Some("Fetch"))
    });
    app.press("enter");
    wait_until(app, |cx| {
        cx.activity(|a, _| a.message.as_ref().is_some_and(|m| m.text == "web: Fetched"))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // vcs.prune and vcs.checkout target `web`.
    assert!(app.update(|w, cx| actions::run(w, cx, "vcs.prune")));
    wait_until(app, |cx| {
        cx.activity(|a, _| {
            a.message
                .as_ref()
                .is_some_and(|m| m.text == "web: pruned stale remote branches")
        })
    });
    assert!(app.update(|w, cx| actions::run(w, cx, "vcs.checkout")));
    wait_until(app, |cx| {
        cx.find("branches.repo")
            .is_some_and(|r| r.label() == Some("web"))
            && (0usize..6).any(|i| {
                cx.find(("branches.picker.row", i))
                    .is_some_and(|r| r.label() == Some("web-only"))
            })
    });
    app.press("escape");
    wait_until(app, |cx| cx.find("branches.picker").is_none());

    // Cmd+9 (`panel.log`) opens Log on `web`, keeping `current == api`.
    app.press("secondary-9");
    wait_until(app, |cx| {
        cx.find("doc.log")
            .is_some_and(|e| e.label() == Some("Log · web"))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // `agent.chat` opens a chat on `web` while `web` Log is focused, keeping `current == api`.
    app.update(|w, cx| actions::dispatch(w, cx, "agent.chat"));
    wait_until(app, |cx| {
        cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { repo, .. }) if *repo == web))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // `vcs.pruneAll` acts on session repos (2 in Main, 1 in a single-repo named session).
    assert!(app.update(|w, cx| actions::run(w, cx, "vcs.pruneAll")));
    wait_until(app, |cx| {
        cx.activity(|a, _| {
            a.message
                .as_ref()
                .is_some_and(|m| m.text == "Pruned 2 of 2 repositories")
        })
    });
    app.workspace(|w, cx| w.switch_session(&session, cx));
    wait_until(app, |cx| cx.workspace(|w, _| w.session_repos().len() == 1));
    assert!(app.update(|w, cx| actions::run(w, cx, "vcs.pruneAll")));
    wait_until(app, |cx| {
        cx.activity(|a, _| {
            a.message
                .as_ref()
                .is_some_and(|m| m.text == "Pruned 1 of 1 repositories")
        })
    });

    // Switch back to Main and verify sidebar "Prune Remote Branches" on `web` keeps `current == api`.
    app.workspace(|w, cx| w.switch_session(sessions::MAIN, cx));
    settle(app);
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    open_tab(app, "tab.repos");
    let web_row = app.update(|w, cx| {
        w.render_frame(cx);
        (0usize..10)
            .find(|&i| {
                w.try_find(("sidebar.row", i))
                    .and_then(|e| e.description().map(str::to_owned))
                    .is_some_and(|d| d.lines().next() == Some(web.as_str()))
            })
            .expect("web row in sidebar")
    });
    app.update(|w, cx| w.right_click(("sidebar.row", web_row), cx));
    app.update(|w, cx| assert!(ui::menu::pick("Prune Remote Branches", w, cx)));
    wait_until(app, |cx| {
        cx.activity(|a, _| {
            a.message
                .as_ref()
                .is_some_and(|m| m.text == "web: pruned stale remote branches")
        })
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn bare_override_stays_out_of_composer_and_leader_opens_find_action(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"file.goto": "K"}"#,
        )
        .unwrap();
    });
    let repo = app.sb.path("repos/api");
    app.update(|_, cx| detached_app::chat::new_chat(repo.display().to_string(), cx));
    wait_until(app, |cx| cx.find("chat.composer").is_some());
    app.click("chat.input");
    app.input("k");
    assert!(app.find("palette.query").is_none());
    app.update(|w, cx| {
        w.render_frame(cx);
        let inputs = w
            .within("chat.composer")
            .find_all_by_role(gpui_kit::Role::MultilineTextInput);
        assert!(inputs.iter().any(|input| input.value() == Some("k")));
    });

    // Leader works from the composer.
    app.press("secondary-shift-space");
    app.press("o");
    wait_until(app, |cx| cx.find("overview.page").is_some());

    // Leader + Space opens Find Action; removed legacy aliases do not.
    app.press("secondary-shift-space");
    app.press("space");
    assert!(app.find("palette.query").is_some());
    app.press("escape");
    assert!(app.find("palette.query").is_none());
    app.press("secondary-shift-space");
    app.press("secondary-shift-space");
    assert!(app.find("palette.query").is_none());
    app.press("escape");
    app.press("secondary-shift-a");
    assert!(app.find("palette.query").is_none());
}

#[gpui_kit::test]
fn terminal_badge_toggles_between_terminal_and_shell_even_when_listed_in_app(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"terminal": {"app": ["panel.project"]}}"#,
        )
        .unwrap();
    });
    app.update(|_, cx| detached_app::settings::open(cx, "keymap"));
    app.click("keymap.search");
    app.input("panel.project");
    wait_until(app, |app| {
        app.find("keymap.terminal.panel.project").is_some()
    });
    let badge = app.find("keymap.terminal.panel.project").unwrap();
    assert_eq!(badge.role(), Some(gpui_kit::Role::Button));
    assert_eq!(badge.label(), Some("terminal"));

    app.click("keymap.terminal.panel.project");
    wait_until(app, |app| {
        app.find("keymap.terminal.panel.project")
            .is_some_and(|e| e.label() == Some("shell"))
    });
    let saved = app.sb.state.read_keymap().unwrap();
    assert!(saved.terminal.app.is_empty());
    assert_eq!(saved.terminal.shell, ["panel.project"]);

    app.click("keymap.terminal.panel.project");
    wait_until(app, |app| {
        app.find("keymap.terminal.panel.project")
            .is_some_and(|e| e.label() == Some("terminal"))
    });
    let saved = app.sb.state.read_keymap().unwrap();
    assert!(saved.terminal.app.is_empty());
    assert!(saved.terminal.shell.is_empty());
}
