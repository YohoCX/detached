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
        let r = repo(sb, "api");
        write(
            &r,
            [
                (
                    "docs/INDEX.md",
                    "- docs/src.md — src — read when changing core.\n",
                ),
                (
                    "docs/src.md",
                    "---\ncovers:\n  - src\n---\n# src\n\n## Purpose\nCore.\n",
                ),
                ("src/w.rs", "1\n"),
            ],
        );
        sb.git(&r, &["add", "."]);
        sb.git(&r, &["commit", "-qm", "docs"]);
        sb.commit(&r, "src/w.rs", "1\n2\n", "touch src");
    });
    wait_until(app, |app| app.find("overview.needs").is_some());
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
