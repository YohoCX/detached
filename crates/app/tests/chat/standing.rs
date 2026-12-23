//! What stands over the box, and what outlives the app.

use super::*;

#[gpui_kit::test]
fn the_draft_outlives_the_app_and_a_cut_off_turn_goes_on(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    say(app, "hello");
    wait_for_item(app, "said hello");
    idle(app);
    say(app, HANG);
    working(app);
    say(app, "then this");
    wait_until(app, |cx| cx.find("chat.queue.0").is_some());
    app.input("half a thought");
    app.update(|w, cx| {
        kernel::ui_state::flush(cx);
        w.remove_window();
    });
    settle(app);
    let solo = app.sb.solo().display().to_string();
    app.cx.cx.update(|cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        kernel::chat::close(&chat, cx);
    });
    settle(app);
    let mut again = TestAppContext::single();
    let cx = &mut boot_app(&mut again, &app.sb);
    cx.click("sessions.row.main");
    wait_until(cx, |cx| cx.find("chat").is_some());
    assert_eq!(composer(cx).value(), Some("then this\n\nhalf a thought"));
    wait_until(cx, |cx| cx.find("chat.cut").is_some());
    cx.click("chat.goOn");
    wait_for_item(cx, "You: Go on from where you stopped.");
    assert!(cx.find("chat.cut").is_none());
    assert_eq!(composer(cx).value(), Some("then this\n\nhalf a thought"));
}

#[gpui_kit::test]
fn a_limit_that_is_out_says_when_the_chat_goes_on(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let until = detached_core::os::now_ms() / 1000 + 5000;
    say(cx, &format!("limited-until {until}"));
    wait_until(cx, |cx| cx.find("chat.limited").is_some());
    let words = label(cx, "chat.limited").unwrap();
    assert!(
        words.starts_with("Claude's limit is out until ")
            && words.ends_with("The mission goes on by itself then."),
        "{words}"
    );
}

#[gpui_kit::test]
fn a_newer_agent_is_a_quiet_line_and_restart_moves_the_chat_to_it(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, step_by_step);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    assert!(cx.find("chat.newer").is_none());
    std::fs::write(cx.sb.path("claude/fake-version"), "2.1.401").unwrap();
    let scan = cx.update(|_, cx| {
        kernel::calls::Scope::local(String::new()).edit_agents(cx, kernel::agents::Edit::Scan)
    });
    cx.foreground_executor().block_test(scan).unwrap();
    wait_until(cx, |cx| cx.find("chat.newer").is_some());
    assert_eq!(
        label(cx, "chat.newer").as_deref(),
        Some("Claude 2.1.401 is ready")
    );
    cx.click("chat.renew");
    wait_for_item(cx, "Restarted on Claude 2.1.401.");
    assert!(cx.find("chat.newer").is_none());
}
