//! What stands over the box, and what outlives the app.

use super::*;

/// Quits the app, whose agents end with it.
fn quit(app: &mut TestApp) {
    app.update(|w, cx| {
        kernel::ui_state::flush(cx);
        w.remove_window();
    });
    settle(app);
    app.cx.cx.update(|cx| {
        for chat in kernel::chat::locals(cx).cloned().collect::<Vec<_>>() {
            chat.update(cx, |chat, cx| chat.end(cx));
        }
    });
    settle(app);
}

fn queued(cx: &mut VisualTestContext) -> Vec<String> {
    (0..)
        .map_while(|i| label(cx, SharedString::from(format!("chat.queue.{i}"))))
        .collect()
}

#[gpui_kit::test]
fn the_draft_and_the_queue_outlive_the_app_and_a_cut_off_turn_goes_on(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    say(app, "hello");
    wait_for_item(app, "said hello");
    idle(app);
    say(app, HANG);
    working(app);
    say(app, "then this");
    wait_until(app, |cx| cx.find("chat.queue.0").is_some());
    app.input("half a thought");
    quit(app);
    let mut again = TestAppContext::single();
    let cx = &mut boot_app(&mut again, &app.sb);
    open_all(cx);
    wait_until(cx, |cx| {
        cx.find("chat.cut").is_some() && cx.find("chat.queue.0").is_some()
    });
    assert_eq!(composer(cx).value(), Some("half a thought"));
    assert_eq!(queued(cx), ["then this"]);
    cx.click("chat.goOn");
    wait_for_item(cx, "said then this");
    let go_on = index_of(cx, "You: Go on from where you stopped.");
    assert!(go_on < index_of(cx, "You: then this"));
    assert!(cx.find("chat.cut").is_none() && queued(cx).is_empty());
    assert_eq!(composer(cx).value(), Some("half a thought"));
}

#[gpui_kit::test]
fn pictures_and_files_of_the_draft_and_the_queue_outlive_the_app(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    let chats = app.sb.state.data_dir.join("chats");
    let copies = || {
        let all = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
        all(&chats)
            .map(|chat| all(&chat.path()).count())
            .sum::<usize>()
    };
    let picture = |n| ClipboardEntry::Image(Image::from_bytes(ImageFormat::Png, vec![n, 2, 3]));
    let shows = |cx: &mut VisualTestContext| {
        let ids = ["chat.attached.0", "chat.attached.1", "chat.attached.2"];
        ids.map(|id| label(cx, id).unwrap_or_default())
    };
    let notes = app.sb.path("notes.txt");
    std::fs::write(&notes, "hi").unwrap();
    say(app, HANG);
    working(app);
    paste_item(app, picture(1));
    app.press("enter");
    wait_until(app, |cx| cx.find("chat.queue.0").is_some());
    paste_item(app, picture(2));
    paste_files(app, &[&notes]);
    paste_item(app, picture(3));
    let held = ["Image 2", "File 3 · notes.txt", "Image 4"];
    wait_until(app, |cx| shows(cx) == held);
    wait_until(app, |_| copies() == 3);
    quit(app);

    let mut again = TestAppContext::single();
    let cx = &mut boot_app(&mut again, &app.sb);
    open_all(cx);
    wait_until(cx, |cx| shows(cx) == held && queued(cx) == ["Image 1"]);
    cx.click("chat.queue.0.now");
    wait_for_item(cx, "Attached: Image 1");
    idle(cx);
    say(cx, "parts");
    wait_for_item(cx, "Attached: Image 2, File 3 · notes.txt, Image 4");
    wait_for_item(
        cx,
        "text,text,image:image/png,text,text,text,image:image/png",
    );
    // The chat's own copies stay for a look at them, the draft's are gone.
    wait_until(cx, |_| copies() == 4);
}

#[gpui_kit::test]
fn why_an_answer_is_not_whole_outlives_the_app(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    say(app, "say half;max-tokens");
    idle(app);
    quit(app);
    let mut again = TestAppContext::single();
    let cx = &mut boot_app(&mut again, &app.sb);
    open_all(cx);
    wait_for_item(cx, "half");
    let end = items(cx).len() - 1;
    let line = label(cx, ("chat.short", end)).unwrap();
    assert!(line.contains("limit of its length"), "{line}");
    cx.click(("chat.short.goOn", end));
    wait_for_item(cx, "You: Go on from where you stopped.");
    idle(cx);
    assert!(cx.find(("chat.short", end)).is_none());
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
    assert!(cx.find("chat.working").is_none(), "nothing goes on");
    cx.click("chat.tryNow");
    wait_for_item(cx, "Went on from where it stopped");
    wait_until(cx, |cx| cx.find("chat.limited").is_none());
}

#[gpui_kit::test]
fn step_by_step_has_the_ways_past_a_limit_too_and_after_a_restart(cx: &mut TestAppContext) {
    let app = &mut open_seeded(cx, |sb| {
        codex(sb);
        step_by_step(sb);
    });
    let until = detached_core::os::now_ms() / 1000 + 5000;
    say(app, &format!("say Half of it;limited-until {until}"));
    let banner = |cx: &mut VisualTestContext| {
        wait_until(cx, |cx| cx.find("chat.goOnWith").is_some());
        assert!(!label(cx, "chat.limited").unwrap().contains("by itself"));
        assert_ne!(cx.find("chat.tryNow").unwrap().disabled(), Some(true));
    };
    banner(app);
    assert!(app.find("chat.stop").is_none(), "nothing holds the chat");
    quit(app);
    let mut again = TestAppContext::single();
    let cx = &mut boot_app(&mut again, &app.sb);
    open_all(cx);
    banner(cx);
    cx.click("chat.goOnWith");
    wait_for_item(cx, "Went on with Codex");
    wait_until(cx, |cx| cx.find("chat.limited").is_none());
    idle(cx);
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

#[gpui_kit::test]
fn another_agent_goes_on_while_a_limit_is_out(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, codex);
    say(cx, "say The plan is ready");
    wait_for_item(cx, "The plan is ready");
    idle(cx);
    let until = detached_core::os::now_ms() / 1000 + 5000;
    say(cx, &format!("limited-until {until}"));
    wait_until(cx, |cx| cx.find("chat.goOnWith").is_some());
    assert_eq!(
        label(cx, "chat.goOnWith").as_deref(),
        Some("Go on with Codex")
    );
    cx.click("chat.goOnWith");
    wait_for_item(cx, "Went on with Codex");
    wait_until(cx, |cx| cx.find("chat.limited").is_none());
    idle(cx);
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let chat = chat.read(cx);
        assert_eq!(chat.provider.id, "codex");
        assert_eq!(chat.sessions.len(), 2, "one chat, two conversations");
    });
    wait_for_item(cx, "The plan is ready");
}

#[gpui_kit::test]
fn an_agent_whose_limit_is_out_too_does_not_go_on(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        codex(sb);
        let week = detached_core::backend::Limit {
            name: "Week".into(),
            used: 100.,
            resets: None,
            read_at: detached_core::os::now_ms(),
            of: vec![],
            disabled: false,
        };
        detached_core::limits::record(&sb.state, "codex", None, &[week]).unwrap();
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| kernel::agents::Agents::global(cx).read(cx).loaded())
    });
    let until = detached_core::os::now_ms() / 1000 + 5000;
    say(cx, &format!("limited-until {until}"));
    wait_until(cx, |cx| cx.find("chat.limited").is_some());
    settle(cx);
    assert!(cx.find("chat.goOnWith").is_none());
}

#[gpui_kit::test]
fn an_agent_that_is_not_logged_in_says_so_and_logs_in(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        std::fs::write(sb.path("claude/fake-logged-out"), "").unwrap();
    });
    wait_until(cx, |cx| cx.find("chat.loggedOut").is_some());
    assert_eq!(
        label(cx, "chat.loggedOut").as_deref(),
        Some("Claude is not logged in")
    );
    cx.click("chat.logIn");
    wait_until(cx, |cx| cx.find("agents.claude.row").is_some());
    wait_until(cx, |cx| cx.find("console").is_some());
}
