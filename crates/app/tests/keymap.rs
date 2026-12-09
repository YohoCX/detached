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
        app.update(|w, cx| {
            w.render_frame(cx);
            w.within("keymap.file.goto").click("keymap.record", cx);
        });
        settle(app);
        assert!(app.find("keymap.capture").is_some());
    };
    app.update(|_, cx| detached_app::settings::open(cx, "keymap"));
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

    app.press("escape");
    assert!(app.find("settings.keymap").is_none());
    app.press("secondary-shift-o");
    assert!(app.find("palette.query").is_none());
    app.press("ctrl-f12");
    assert!(app.find("palette.query").is_some());
}
