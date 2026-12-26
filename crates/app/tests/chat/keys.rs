//! What is done in a chat with the keyboard alone.

use super::*;

#[gpui_kit::test]
fn an_ask_is_reached_and_answered_with_the_keyboard_alone(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, step_by_step);
    say(cx, "ask");
    let i = index_of(cx, "Allow Write: notes.txt waiting");
    cx.click("page.today");
    cx.press("secondary-j");
    wait_until(cx, |cx| cx.find(("chat.allow", i)).is_some());

    let focused = |cx: &mut VisualTestContext| cx.find(("chat.allow", i)).unwrap().focused();
    let reached = (0..40).any(|_| {
        cx.press("tab");
        focused(cx) == Some(true)
    });
    assert!(reached, "Tab comes to Allow");
    cx.press("enter");
    wait_for_item(cx, "picked allow");
}
