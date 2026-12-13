mod common;

use common::*;
use gpui_kit::base::test_support::snapshots;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, VisualTestContext};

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
    assert!(app.find("key-hint.next.panel.overview").is_some());
    assert!(app.find("key-hint.next.panel.review").is_none());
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

    app.press("secondary-shift-o");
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
    app.press("secondary-shift-a");
    app.click("keymap.save");
    assert!(app.find("keymap.error").is_some());
    assert!(!app.sb.state.config_dir.join("keymap.json").exists());

    app.click("keymap.cancel");
    record(app);
    app.press("ctrl-f12");
    app.click("keymap.save");
    wait_until(app, |app| app.find("keymap.capture").is_none());
    let overrides = app.sb.state.read_keymap().unwrap();
    assert_eq!(
        overrides.get("file.goto").map(String::as_str),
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
    app.press("secondary-shift-o");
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
            .contains_key("file.goto")
    );
    app.press("escape");
    app.press("ctrl-f12");
    assert!(app.find("palette.query").is_none());
    app.press("secondary-shift-o");
    assert!(app.find("palette.query").is_some());
}

#[gpui_kit::test]
fn reset_conflict_cancels_other_row_recording_and_shows_error(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"file.goto": "Ctrl+F12", "file.recent": "Cmd+Shift+O"}"#,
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
