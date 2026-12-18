//! Guided tour and What's new tests: stepping, placement at 1280x800 and 720x480, skip/Esc,
//! command & Help restarts, What's new version filtering & persistence, and missing target skipping.

use crate::common::*;
use detached_app::{actions, settings, tour};
use gpui_kit::{Bounds, Pixels, TestAppContext, VisualTestContext, px, size};
use kernel::ui_state;

fn card_and_highlight(
    app: &mut VisualTestContext,
) -> (Bounds<Pixels>, Bounds<Pixels>, gpui_kit::Size<Pixels>) {
    wait_until(app, |app| {
        app.find("tour.card").is_some() && app.find("tour.highlight").is_some()
    });
    // One extra settle so `on_prepaint` card-size measurement stabilizes before checking geometry.
    settle(app);
    let card = app.find("tour.card").expect("tour card").bounds();
    let highlight = app.find("tour.highlight").expect("tour highlight").bounds();
    let vp = app.update(|w, _| w.viewport_size());
    (card, highlight, vp)
}

fn assert_card_in_window_and_next_to_target(app: &mut VisualTestContext, step_title: &str) {
    let (card, highlight, vp) = card_and_highlight(app);
    let tol = px(1.);
    assert!(
        card.size.width > px(0.) && card.size.height > px(0.),
        "{step_title}: empty card bounds {card:?}"
    );
    assert!(
        card.left() >= -tol
            && card.top() >= -tol
            && card.right() <= vp.width + tol
            && card.bottom() <= vp.height + tol,
        "{step_title}: card {card:?} outside viewport {vp:?}"
    );
    let separated = card.left() >= highlight.right() - tol
        || card.right() <= highlight.left() + tol
        || card.top() >= highlight.bottom() - tol
        || card.bottom() <= highlight.top() + tol;
    assert!(
        separated,
        "{step_title}: card {card:?} overlaps target highlight {highlight:?} in {vp:?}"
    );
}

fn current_title(app: &mut VisualTestContext) -> String {
    app.find("tour.title")
        .and_then(|e| e.label().map(String::from))
        .unwrap_or_default()
}

fn walk_welcome(app: &mut TestApp, width: f32, height: f32) -> Vec<String> {
    app.simulate_resize(size(px(width), px(height)));
    settle(app);
    app.update(|w, cx| actions::dispatch(w, cx, "tour.welcome"));
    wait_until(app, |app| app.find("tour.card").is_some());

    let mut titles = Vec::new();
    for step_ix in 0..20 {
        wait_until(app, |app| app.find("tour.title").is_some());
        let title = current_title(app);
        assert_card_in_window_and_next_to_target(app, &format!("{width}x{height} {title}"));
        titles.push(title.clone());
        if step_ix == 1 {
            // Exercise Back via keyboard and return via Next button.
            app.press("left");
            wait_until(app, |app| current_title(app) == titles[0]);
            app.click("tour.next");
            wait_until(app, |app| current_title(app) == titles[1]);
        }
        let is_done = app
            .find("tour.next")
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Done");
        if step_ix % 2 == 0 {
            app.click("tour.next");
        } else {
            app.press("right");
        }
        if is_done {
            wait_until(app, |app| app.find("tour.card").is_none());
            break;
        }
        wait_until(app, |app| {
            app.find("tour.card").is_none()
                || app
                    .find("tour.title")
                    .and_then(|e| e.label().map(String::from))
                    .as_deref()
                    != Some(title.as_str())
        });
        if app.find("tour.card").is_none() {
            break;
        }
    }
    titles
}

#[gpui_kit::test]
fn welcome_tour_steps_through_targets_at_1280x800_and_720x480(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    // Tour never starts on its own in tests.
    assert!(app.find("tour.card").is_none());

    let wide_titles = walk_welcome(app, 1280., 800.);
    assert_eq!(
        wide_titles.len(),
        11,
        "all 11 welcome steps: {wide_titles:?}"
    );
    assert_eq!(wide_titles[0], "Repositories");
    assert!(wide_titles.contains(&"Chat composer & controls".into()));
    assert!(wide_titles.contains(&"Settings & Help".into()));
    assert_eq!(
        app.update(|_, cx| tour::seen_version(cx)),
        Some(app.update(|_, cx| tour::latest_version(cx)))
    );

    let narrow_titles = walk_welcome(app, 720., 480.);
    assert_eq!(
        narrow_titles.len(),
        11,
        "all 11 welcome steps at 720x480: {narrow_titles:?}"
    );
}

#[gpui_kit::test]
fn skip_and_escape_end_the_tour_and_do_not_come_back(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    assert!(app.find("tour.card").is_none());

    // Fresh config auto-starts the welcome tour once.
    app.update(tour::auto_start_in);
    wait_until(app, |app| app.find("tour.card").is_some());
    app.click("tour.skip");
    wait_until(app, |app| app.find("tour.card").is_none());
    assert_eq!(
        app.update(|_, cx| tour::seen_version(cx)),
        Some(app.update(|_, cx| tour::latest_version(cx)))
    );
    assert!(
        app.update(|_, cx| tour::completed(cx))
            .iter()
            .any(|id| id == tour::WELCOME_ID)
    );

    // Auto-start does not reopen after Skip.
    app.update(tour::auto_start_in);
    settle(app);
    assert!(app.find("tour.card").is_none());

    // Restarting from the command works; Esc ends it and it stays dismissed.
    app.update(|w, cx| actions::dispatch(w, cx, "tour.welcome"));
    wait_until(app, |app| app.find("tour.card").is_some());
    app.press("escape");
    wait_until(app, |app| app.find("tour.card").is_none());
    app.update(tour::auto_start_in);
    settle(app);
    assert!(app.find("tour.card").is_none());
}

#[gpui_kit::test]
fn restarting_from_command_and_help_settings_works(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let all = app.update(|_, cx| actions::all(cx));
    assert!(all.iter().any(|(a, on)| a.id == "tour.welcome" && *on));
    assert!(all.iter().any(|(a, on)| a.id == "tour.whatsNew" && *on));

    app.update(|_, cx| settings::open(cx, "help"));
    wait_until(app, |app| app.find("tour.settings.welcome").is_some());
    app.click("tour.settings.welcome");
    wait_until(app, |app| app.find("tour.card").is_some());
    assert!(app.find("settings").is_none());
    app.press("escape");
    wait_until(app, |app| app.find("tour.card").is_none());
}

#[gpui_kit::test]
fn whats_new_shows_only_newer_guides_and_stores_version(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.update(|_, cx| {
        ui_state::set(tour::SEEN_VERSION_KEY, "0.9.0", cx);
        ui_state::set(tour::COMPLETED_KEY, vec![tour::WELCOME_ID], cx);
        tour::register_guide(
            cx,
            tour::Guide {
                id: "test-old",
                since: "0.8.0",
                welcome: false,
                order: 1,
                title: "Old feature",
                steps: vec![tour::Step {
                    target: "rail.repos",
                    title: "Old feature",
                    body: "Should not appear after upgrading from 0.9.0.",
                    chord: None,
                    prepare: Some(tour::prepare_overview),
                }],
            },
        );
        tour::register_guide(
            cx,
            tour::Guide {
                id: "test-new",
                since: "0.9.1",
                welcome: false,
                order: 20,
                title: "New feature",
                steps: vec![tour::Step {
                    target: "rail.settings",
                    title: "New feature",
                    body: "Added in 0.9.1.",
                    chord: None,
                    prepare: Some(tour::prepare_overview),
                }],
            },
        );
    });

    app.update(tour::auto_start_in);
    wait_until(app, |app| app.find("tour.card").is_some());

    let mut seen = Vec::new();
    for _ in 0..60 {
        wait_until(app, |app| app.find("tour.title").is_some());
        let title = current_title(app);
        assert_card_in_window_and_next_to_target(app, &title);
        seen.push(title.clone());
        let is_done = app
            .find("tour.next")
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Done");
        app.press("enter");
        if is_done {
            wait_until(app, |app| app.find("tour.card").is_none());
            break;
        }
        wait_until(app, |app| {
            app.find("tour.card").is_none()
                || app
                    .find("tour.title")
                    .and_then(|e| e.label().map(String::from))
                    .as_deref()
                    != Some(title.as_str())
        });
        if app.find("tour.card").is_none() {
            break;
        }
    }

    assert!(seen.contains(&"Port forwarding".into()), "{seen:?}");
    assert!(seen.contains(&"New feature".into()), "{seen:?}");
    assert!(!seen.contains(&"Old feature".into()), "{seen:?}");
    assert_eq!(
        app.update(|_, cx| tour::seen_version(cx)),
        Some(app.update(|_, cx| tour::latest_version(cx)))
    );

    // Auto-start does not trigger again once the version is stored.
    app.update(tour::auto_start_in);
    settle(app);
    assert!(app.find("tour.card").is_none());
}

#[gpui_kit::test]
fn a_missing_target_skips_its_step(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let steps = vec![
        tour::Step {
            target: "rail.repos",
            title: "First",
            body: "Present target.",
            chord: None,
            prepare: Some(tour::prepare_overview),
        },
        tour::Step {
            target: "tour.nonexistent.target",
            title: "Missing",
            body: "Should be skipped.",
            chord: None,
            prepare: None,
        },
        tour::Step {
            target: "rail.settings",
            title: "Third",
            body: "Present after missing.",
            chord: None,
            prepare: Some(tour::prepare_overview),
        },
    ];
    app.update(|w, cx| tour::start_steps(vec!["missing-test"], steps, None, w, cx));
    wait_until(app, |app| current_title(app) == "First");

    app.press("right");
    wait_until(app, |app| current_title(app) == "Third");

    app.press("left");
    wait_until(app, |app| current_title(app) == "First");

    app.press("enter");
    wait_until(app, |app| current_title(app) == "Third");
    app.press("enter");
    wait_until(app, |app| app.find("tour.card").is_none());
}

#[gpui_kit::test]
fn resizing_mid_tour_snaps_highlight_and_card_to_moved_target(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    app.simulate_resize(size(px(1280.), px(800.)));
    settle(app);

    let steps = vec![tour::Step {
        target: "title.newMission",
        title: "New mission",
        body: "Start a mission from the title bar.",
        chord: None,
        prepare: Some(tour::prepare_overview),
    }];
    app.update(|w, cx| tour::start_steps(vec!["resize-test"], steps, None, w, cx));
    let (_, wide_highlight, _) = card_and_highlight(app);
    let wide_target = app.find("title.newMission").expect("wide target").bounds();
    let tol = px(1.);
    assert!(
        wide_highlight.left() <= wide_target.left() + tol
            && wide_highlight.right() >= wide_target.right() - tol,
        "wide highlight {wide_highlight:?} should surround {wide_target:?}"
    );
    assert_card_in_window_and_next_to_target(app, "wide before resize");

    // Shrink the window while the tour is open without stepping.
    app.simulate_resize(size(px(720.), px(480.)));
    settle(app);
    let (_, narrow_highlight, vp) = card_and_highlight(app);
    let narrow_target = app
        .find("title.newMission")
        .expect("narrow target")
        .bounds();
    assert!(
        narrow_target.left() < wide_target.left() - px(100.),
        "target should move left on shrink: {wide_target:?} -> {narrow_target:?}"
    );
    assert!(
        narrow_highlight.left() <= narrow_target.left() + tol
            && narrow_highlight.right() >= narrow_target.right() - tol
            && narrow_highlight.right() <= vp.width + tol,
        "highlight {narrow_highlight:?} should snap to moved target {narrow_target:?} in {vp:?}"
    );
    assert_card_in_window_and_next_to_target(app, "narrow after mid-tour resize");

    // Grow the window back while the tour stays open; probe's paint check must snap highlight right.
    app.simulate_resize(size(px(1280.), px(800.)));
    settle(app);
    let (_, regrown_highlight, vp) = card_and_highlight(app);
    let regrown_target = app
        .find("title.newMission")
        .expect("regrown target")
        .bounds();
    assert!(
        regrown_target.left() > narrow_target.left() + px(100.),
        "target should move right on grow: {narrow_target:?} -> {regrown_target:?}"
    );
    assert!(
        regrown_highlight.left() <= regrown_target.left() + tol
            && regrown_highlight.right() >= regrown_target.right() - tol
            && regrown_highlight.right() <= vp.width + tol,
        "highlight {regrown_highlight:?} should snap to regrown target {regrown_target:?} in {vp:?}"
    );
    assert_card_in_window_and_next_to_target(app, "wide after mid-tour regrow");
}

#[gpui_kit::test]
fn tab_enter_activates_focused_button_and_folded_rail_keeps_go_to_file(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    app.simulate_resize(size(px(1280.), px(800.)));
    settle(app);

    // Fold the Sessions rail while Explorer is open in Session view; Go to file must still appear.
    app.update(|w, cx| {
        actions::dispatch(w, cx, "panel.sessions");
        tour::prepare_session(w, cx);
    });
    wait_until(app, |app| app.find("session.explorer").is_some());
    let titles = walk_welcome(app, 1280., 800.);
    assert!(
        titles.contains(&"Go to file".into()),
        "folded rail + open explorer should not skip Go to file: {titles:?}"
    );

    // Tabbing to Skip tour and pressing Enter skips instead of advancing.
    app.update(|w, cx| actions::dispatch(w, cx, "tour.welcome"));
    wait_until(app, |app| app.find("tour.card").is_some());
    let overlay_focus = app.update(|w, cx| w.focused(cx));
    app.press("tab");
    let skip_focus = app.update(|w, cx| w.focused(cx));
    assert_ne!(
        skip_focus, overlay_focus,
        "Tab must focus Skip tour inside tour overlay"
    );
    app.press("enter");
    wait_until(app, |app| app.find("tour.card").is_none());
}

fn walk_all_steps(app: &mut TestApp, limit: usize) -> Vec<String> {
    let mut seen = Vec::new();
    for _ in 0..limit {
        wait_until(app, |app| app.find("tour.title").is_some());
        let title = current_title(app);
        assert_card_in_window_and_next_to_target(app, &title);
        seen.push(title.clone());
        let is_done = app
            .find("tour.next")
            .and_then(|e| e.label().map(String::from))
            .as_deref()
            == Some("Done");
        app.press("right");
        if is_done {
            wait_until(app, |app| app.find("tour.card").is_none());
            break;
        }
        wait_until(app, |app| {
            app.find("tour.card").is_none()
                || app
                    .find("tour.title")
                    .and_then(|e| e.label().map(String::from))
                    .as_deref()
                    != Some(title.as_str())
        });
        if app.find("tour.card").is_none() {
            break;
        }
    }
    seen
}

#[gpui_kit::test]
fn update_from_0_9_2_to_0_9_3_lists_all_new_guides_in_order(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    app.simulate_resize(size(px(1280.), px(800.)));
    settle(app);

    let guides = app.update(|_, cx| tour::whats_new_guides(cx, Some("0.9.2")));
    let ids_093: Vec<&str> = guides
        .iter()
        .filter(|g| g.since == "0.9.3")
        .map(|g| g.id)
        .collect();
    assert_eq!(
        ids_093,
        vec![
            "jira",
            "council-ci",
            "rail-events",
            "main-chat",
            "knowledge-base",
            "antigravity-usage",
            "finish-session",
        ]
    );
    for g in &guides {
        assert!(
            matches!(g.since, "0.9.3" | "0.9.4"),
            "unexpected release {} for guide {}",
            g.since,
            g.id
        );
        assert!(
            (2..=4).contains(&g.steps.len()),
            "guide {} should have 2..=4 steps, got {}",
            g.id,
            g.steps.len()
        );
    }
    let expected_titles: Vec<String> = guides
        .iter()
        .flat_map(|g| g.steps.iter().map(|s| s.title.to_string()))
        .collect();

    assert!(app.find("right.events").is_none());
    app.update(|_, cx| {
        ui_state::set(tour::SEEN_VERSION_KEY, "0.9.2", cx);
        ui_state::set(tour::COMPLETED_KEY, vec![tour::WELCOME_ID], cx);
    });
    app.update(tour::auto_start_in);
    wait_until(app, |app| app.find("tour.card").is_some());

    let seen = walk_all_steps(app, expected_titles.len() + 2);
    assert_eq!(seen, expected_titles);
    assert_eq!(
        app.update(|_, cx| tour::seen_version(cx)).as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert!(app.find("right.events").is_none());
    assert_eq!(
        app.update(|_, cx| ui_state::get::<bool>("shell.right.open", cx)),
        None
    );
    assert_eq!(
        app.update(|_, cx| ui_state::get::<bool>("shell.left", cx)),
        None
    );

    // Escaping on a Settings-backed step closes both the tour and Settings.
    let jira_steps = guides
        .iter()
        .find(|g| g.id == "jira")
        .expect("jira guide")
        .steps
        .clone();
    app.update(|w, cx| tour::start_steps(vec!["jira"], jira_steps, None, w, cx));
    wait_until(app, |app| {
        app.find("tour.card").is_some() && app.find("settings").is_some()
    });
    app.press("escape");
    wait_until(app, |app| app.find("tour.card").is_none());
    assert!(app.find("settings").is_none());

    // Escaping while a step previews the right rail restores it to closed without persisting.
    let rail_steps = guides
        .iter()
        .find(|g| g.id == "rail-events")
        .expect("rail-events guide")
        .steps
        .clone();
    app.update(|w, cx| tour::start_steps(vec!["rail-events"], rail_steps, None, w, cx));
    wait_until(app, |app| {
        app.find("tour.card").is_some() && app.find("right.events").is_some()
    });
    app.press("escape");
    wait_until(app, |app| app.find("tour.card").is_none());
    assert!(app.find("right.events").is_none());
    assert_eq!(
        app.update(|_, cx| ui_state::get::<bool>("shell.right.open", cx)),
        None
    );

    // Escaping while a step previews a folded left rail restores it to folded without persisting.
    app.update(|w, cx| actions::dispatch(w, cx, "panel.sessions"));
    wait_until(app, |app| app.find("rail.quota").is_none());
    let usage_steps = guides
        .iter()
        .find(|g| g.id == "antigravity-usage")
        .expect("antigravity-usage guide")
        .steps
        .clone();
    app.update(|w, cx| tour::start_steps(vec!["antigravity-usage"], usage_steps, None, w, cx));
    wait_until(app, |app| {
        app.find("tour.card").is_some() && app.find("rail.quota").is_some()
    });
    app.press("escape");
    wait_until(app, |app| app.find("tour.card").is_none());
    assert!(app.find("rail.quota").is_none());
    assert_eq!(
        app.update(|_, cx| ui_state::get::<bool>("shell.left", cx)),
        Some(false)
    );

    app.update(tour::auto_start_in);
    settle(app);
    assert!(app.find("tour.card").is_none());
}

#[gpui_kit::test]
fn update_from_0_9_3_to_0_9_4_lists_all_new_guides_in_order(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    app.simulate_resize(size(px(1280.), px(800.)));
    settle(app);

    let guides = app.update(|_, cx| tour::whats_new_guides(cx, Some("0.9.3")));
    let ids: Vec<&str> = guides.iter().map(|g| g.id).collect();
    assert_eq!(
        ids,
        vec![
            "usage-report",
            "places-switcher",
            "project-settings",
            "plugins-v2",
        ]
    );
    for g in &guides {
        assert_eq!(g.since, "0.9.4", "guide {}", g.id);
        assert!(
            (2..=4).contains(&g.steps.len()),
            "guide {} should have 2..=4 steps, got {}",
            g.id,
            g.steps.len()
        );
    }
    let expected_titles: Vec<String> = guides
        .iter()
        .flat_map(|g| g.steps.iter().map(|s| s.title.to_string()))
        .collect();

    app.update(|_, cx| {
        ui_state::set(tour::SEEN_VERSION_KEY, "0.9.3", cx);
        ui_state::set(tour::COMPLETED_KEY, vec![tour::WELCOME_ID], cx);
    });
    app.update(tour::auto_start_in);
    wait_until(app, |app| app.find("tour.card").is_some());

    let seen = walk_all_steps(app, expected_titles.len() + 2);
    assert_eq!(seen, expected_titles);
    assert_eq!(
        app.update(|_, cx| tour::seen_version(cx)).as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert!(app.find("settings").is_none());
    assert!(app.find("usage").is_none());

    // Reopening What's new after 0.9.4 replays the 0.9.4 set and Escape closes its screen.
    app.update(|w, cx| actions::dispatch(w, cx, "tour.whatsNew"));
    wait_until(app, |app| {
        app.find("tour.card").is_some() && app.find("usage").is_some()
    });
    app.press("escape");
    wait_until(app, |app| app.find("tour.card").is_none());
    assert!(app.find("usage").is_none());

    app.update(tour::auto_start_in);
    settle(app);
    assert!(app.find("tour.card").is_none());
}
