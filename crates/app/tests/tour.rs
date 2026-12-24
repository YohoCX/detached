//! The welcome tour and What's new over the real window.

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
fn the_welcome_tour_steps_through_its_targets_in_a_wide_and_the_smallest_window(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    // Tour never starts on its own in tests.
    assert!(app.find("tour.card").is_none());

    let steps = [
        "Start a mission",
        "Home",
        "One search",
        "Workspaces",
        "Settings",
    ];
    assert_eq!(walk_welcome(app, 1280., 800.), steps);
    assert_eq!(
        app.update(|_, cx| tour::seen_version(cx)),
        Some(tour::latest_version())
    );
    assert_eq!(walk_welcome(app, 800., 600.), steps);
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
        Some(tour::latest_version())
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
fn whats_new_starts_once_after_an_update_and_gives_the_page_back(cx: &mut TestAppContext) {
    use detached_app::pages;

    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
        let ws = &sb.state.get_settings().workspaces[0].id;
        detached_core::sessions::new_mission(&sb.state, Some(ws)).unwrap();
    });
    app.simulate_resize(size(px(1280.), px(800.)));
    app.update(|w, cx| {
        ui_state::set(tour::SEEN_VERSION_KEY, "0.10.0", cx);
        ui_state::set(tour::COMPLETED_KEY, vec![tour::WELCOME_ID], cx);
        pages::open(pages::MACHINES, w, cx);
    });
    app.update(tour::auto_start_in);
    assert_eq!(
        walk_all_steps(app, 10),
        [
            "One mission, one chat",
            "Home",
            "The panel beside the chat",
            "One search",
            "Backgrounds",
        ]
    );
    assert!(app.update(|w, cx| pages::is_open(pages::MACHINES, w, cx)));
    assert_eq!(
        app.update(|_, cx| tour::seen_version(cx)),
        Some(tour::latest_version())
    );
    app.update(tour::auto_start_in);
    settle(app);
    assert!(app.find("tour.card").is_none());
}

#[gpui_kit::test]
fn a_missing_target_skips_its_step(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let steps = vec![
        tour::Step {
            target: "page.today",
            title: "First",
            body: "Present target.",
            key: None,
            prepare: tour::over_the_page,
        },
        tour::Step {
            target: "tour.nonexistent.target",
            title: "Missing",
            body: "Should be skipped.",
            key: None,
            prepare: tour::over_the_page,
        },
        tour::Step {
            target: "rail.settings",
            title: "Third",
            body: "Present after missing.",
            key: None,
            prepare: tour::over_the_page,
        },
    ];
    app.update(|w, cx| tour::start_steps("missing-test", steps, None, w, cx));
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
        target: "mission.panel.hide",
        title: "The panel",
        body: "Stands beside the chat.",
        key: None,
        prepare: tour::in_mission,
    }];
    app.update(|w, cx| tour::start_steps("resize-test", steps, None, w, cx));
    let (_, wide_highlight, _) = card_and_highlight(app);
    let wide_target = app
        .find("mission.panel.hide")
        .expect("wide target")
        .bounds();
    let tol = px(1.);
    assert!(
        wide_highlight.left() <= wide_target.left() + tol
            && wide_highlight.right() >= wide_target.right() - tol,
        "wide highlight {wide_highlight:?} should surround {wide_target:?}"
    );
    assert_card_in_window_and_next_to_target(app, "wide before resize");

    // Shrink the window while the tour is open without stepping.
    app.simulate_resize(size(px(800.), px(600.)));
    settle(app);
    let (_, narrow_highlight, vp) = card_and_highlight(app);
    let narrow_target = app
        .find("mission.panel.hide")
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
        .find("mission.panel.hide")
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
fn the_tour_shows_a_hidden_menu_and_enter_presses_the_button_tab_is_on(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    app.simulate_resize(size(px(1280.), px(800.)));
    app.update(|w, cx| actions::dispatch(w, cx, "panel.sessions"));
    wait_until(app, |app| app.find("mission.panel.hide").is_none());
    app.update(|w, cx| actions::dispatch(w, cx, "tour.welcome"));
    wait_until(app, |app| current_title(app) == "Start a mission");
    let overlay = app.update(|w, cx| w.focused(cx));
    app.press("tab");
    assert_ne!(app.update(|w, cx| w.focused(cx)), overlay);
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
