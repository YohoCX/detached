//! The window over other apps where an ask is answered while Detached is behind.

use crate::common::*;
use detached_app::chat;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, TestAppContext, VisualTestContext};
use kernel::waiting::Waiting;

const ASK: &str = r#"ask Bash {"command":"rm -rf build"}"#;

fn behind(cx: &mut TestAppContext, window: bool) -> TestApp {
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        step_by_step(sb);
    });
    start_alerts(&mut app, window);
    app.deactivate_window();
    app
}

fn say(app: &mut VisualTestContext, words: &str) {
    app.update(|_, cx| {
        let repo = kernel::workspace::Workspace::get(cx).repos()[0].path.clone();
        chat::ask(repo, words.into(), cx);
    });
}

fn over(app: &mut VisualTestContext) -> Option<AnyWindowHandle> {
    app.update(|w, cx| {
        let main = w.window_handle();
        cx.windows().into_iter().find(|w| *w != main)
    })
}

fn opened(app: &mut VisualTestContext) -> VisualTestContext {
    wait_until(app, |app| over(app).is_some());
    let window = over(app).unwrap();
    let mut window = VisualTestContext::from_window(window, app);
    settle(&mut window);
    window
}

fn waits(app: &mut VisualTestContext) -> usize {
    app.update(|_, cx| Waiting::get(cx).entries().count())
}

#[gpui_kit::test]
fn a_permission_is_given_in_the_window_and_it_goes(cx: &mut TestAppContext) {
    let app = &mut behind(cx, true);
    say(app, ASK);
    let mut window = opened(app);
    assert!(app.shown_system_notifications().is_empty());
    let card = window.find("ask.window.allow.0").unwrap().bounds();
    let high = window.update(|w, _| w.viewport_size().height);
    assert!(card.bottom() < high, "the window is as high as its card");
    assert!(high < gpui_kit::px(400.));
    window.press("1");
    assert_eq!(waits(app), 1, "no key alone gives a permission");
    window.click("ask.window.allow.0");
    wait_until(app, |app| over(app).is_none());
    assert_eq!(waits(app), 0);
}

#[gpui_kit::test]
fn a_question_takes_a_digit_or_words_of_ones_own(cx: &mut TestAppContext) {
    let app = &mut behind(cx, true);
    say(app, "question");
    let mut window = opened(app);
    window.press("2");
    wait_until(app, |app| over(app).is_none());

    say(app, "question");
    let mut window = opened(app);
    window.click("ask.window.own.0.0");
    window.input("2 of them");
    settle(&mut window);
    assert_eq!(waits(app), 1, "digits are part of the words");
    window.press("enter");
    wait_until(app, |app| over(app).is_none());
    assert_eq!(waits(app), 0);
}

#[gpui_kit::test]
fn a_closed_window_comes_back_with_the_next_ask_and_opens_the_mission(cx: &mut TestAppContext) {
    let app = &mut behind(cx, true);
    say(app, ASK);
    let mut window = opened(app);
    window.click("ask.window.close");
    wait_until(app, |app| over(app).is_none());
    assert_eq!(waits(app), 1, "it goes on waiting");

    say(app, "question");
    let mut window = opened(app);
    assert!(window.find("ask.window.option.0.0.0").is_some(), "the new one");
    window.click("ask.window.next");
    assert!(window.find("ask.window.allow.0").is_some());
    window.click("ask.window.open");
    wait_until(app, |app| over(app).is_none() && app.find("chat").is_some());
    assert_eq!(waits(app), 2);
}

#[gpui_kit::test]
fn the_window_goes_when_detached_is_in_front_and_can_be_turned_off(cx: &mut TestAppContext) {
    let app = &mut behind(cx, true);
    say(app, ASK);
    opened(app);
    app.update(|w, _| w.activate_window());
    wait_until(app, |app| over(app).is_none());

    start_alerts(app, false);
    app.deactivate_window();
    say(app, ASK);
    wait_until(app, |app| !app.shown_system_notifications().is_empty());
    assert!(over(app).is_none());
}
