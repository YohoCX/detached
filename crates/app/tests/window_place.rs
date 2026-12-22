use std::time::Duration;

use crate::common::*;
use detached_app::shell;
use gpui_kit::{
    AnyWindowHandle, Bounds, DisplayId, Pixels, QuitMode, Size, TestAppContext, VisualTestContext,
    point, px, size,
};
use kernel::ui_state;
use serde_json::{Value, json};

const KEY: &str = "window.place";

fn saved(app: &mut TestApp) -> Option<Value> {
    app.update(|_, cx| ui_state::value(KEY, cx).cloned())
}

fn pass(app: &mut TestApp, millis: u64) {
    app.executor().advance_clock(Duration::from_millis(millis));
    app.run_until_parked();
}

/// Closes the window and opens it again; what the new one saves at once is in.
fn reopen(app: &mut TestApp) {
    app.update(|w, _| w.remove_window());
    app.run_until_parked();
    let window: AnyWindowHandle = app.cx.cx.update(shell::open).unwrap();
    app.cx = VisualTestContext::from_window(window, &app.cx);
    pass(app, 2_000);
}

fn open(cx: &mut TestAppContext) -> TestApp {
    let mut app = open_app(cx);
    app.update(|_, cx| cx.set_quit_mode(QuitMode::Explicit));
    pass(&mut app, 2_000);
    app
}

fn bounds(app: &mut TestApp) -> Bounds<Pixels> {
    app.update(|w, _| w.bounds())
}

fn centered(size: Size<Pixels>) -> Bounds<Pixels> {
    Bounds::centered_at(point(px(960.), px(540.)), size)
}

#[gpui_kit::test]
fn a_closed_window_opens_where_it_was(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    let first = centered(size(px(1400.), px(900.)));
    assert_eq!(bounds(app), first);
    reopen(app);
    assert_eq!((bounds(app), saved(app)), (first, None));

    let size = size(px(1100.), px(701.));
    app.simulate_resize(size);
    // Closed before it rested.
    reopen(app);
    let place = Bounds::new(first.origin, size);
    let value = saved(app).unwrap();
    for _ in 0..10 {
        reopen(app);
        assert_eq!(bounds(app), place);
        assert_eq!(saved(app).as_ref(), Some(&value));
    }

    pass(app, 500);
    let (file, _) = ui_state::load(&app.sb.state.config_dir);
    app.update(|_, cx| ui_state::install(file, cx));
    assert_eq!(saved(app), Some(value));
}

#[gpui_kit::test]
fn full_screen_comes_back_with_the_size_before_it(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    app.simulate_resize(size(px(1100.), px(700.)));
    pass(app, 500);
    let before = bounds(app);
    app.update(|w, _| w.toggle_fullscreen());
    app.simulate_resize(size(px(1920.), px(1080.)));
    pass(app, 500);
    let value = saved(app).unwrap();
    assert_eq!(value["mode"], "Fullscreen");
    assert_eq!(value["bounds"], json!(before));

    reopen(app);
    assert!(app.update(|w, _| w.is_fullscreen()));
    assert_eq!(bounds(app), before);
    assert_eq!(saved(app), Some(value));
}

#[gpui_kit::test]
fn a_gone_display_keeps_its_place_until_the_window_moves(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    let small = size(px(1000.), px(700.));
    app.simulate_resize(small);
    pass(app, 500);
    let value = saved(app).unwrap();

    app.simulate_display_added(DisplayId::new(2), None);
    app.simulate_display_removed(DisplayId::new(1));
    reopen(app);
    assert_eq!(bounds(app), centered(small));
    assert_eq!(saved(app).as_ref(), Some(&value));

    app.simulate_resize(size(px(1200.), px(700.)));
    pass(app, 500);
    assert_ne!(saved(app).unwrap()["display"], value["display"]);
}

#[gpui_kit::test]
fn a_damaged_place_opens_as_the_first_time(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    let first = bounds(app);
    app.simulate_resize(size(px(1000.), px(700.)));
    pass(app, 500);
    let good = saved(app).unwrap();
    for bad in [json!(null), json!(-700), json!(1e300), json!("700")] {
        let mut value = good.clone();
        value["bounds"]["size"]["height"] = bad;
        app.update(|w, cx| {
            w.remove_window();
            ui_state::set(KEY, value, cx);
        });
        app.run_until_parked();
        let window = app.cx.cx.update(shell::open).unwrap();
        app.cx = VisualTestContext::from_window(window, &app.cx);
        assert_eq!(bounds(app), first);
    }
}
