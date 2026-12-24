//! Chat sidebar, past conversations, replay, notifications, and chats list tests.

use super::*;

#[gpui_kit::test]
fn the_new_chat_command_requires_a_selected_checkout(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "agent.chat"));
    assert!(!app.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { .. }))));
    assert!(app.activity(|s, _| s.message().is_some()));
}

#[gpui_kit::test]
fn a_past_conversation_shows_and_the_next_message_resumes_it(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        _ = past(sb, &sb.solo(), "old1", "Fix the build", 60)
    });
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo.clone(), &CLAUDE, "old1".into(), cx));
    wait_for_item(cx, "fixed");
    assert_eq!(items(cx), ["You: fix it", "fixed"]);
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
    say(cx, "session; more");
    wait_for_item(cx, "resumed old1");
    wait_for_item(cx, "said more");
    idle(cx);
    cx.update(|_, cx| {
        assert_eq!(kernel::session::all(cx).count(), 1);
        assert_eq!(chat::find(&repo, 0, cx).unwrap().read(cx).sessions.len(), 1);
    });
    let shown = items(cx);
    for text in ["You: fix it", "fixed", "resumed old1"] {
        assert_eq!(shown.iter().filter(|item| item.as_str() == text).count(), 1);
    }
}

#[gpui_kit::test]
fn a_failed_resume_keeps_history_visible_through_a_retry(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        past(sb, &sb.solo(), "old1", "Fix the build", 60);
        fake(sb, json!({"init_wait": "go"}));
    });
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo, &CLAUDE, "old1".into(), cx));
    wait_for_item(cx, "fixed");
    set_cli(cx, Path::new("/nowhere/claude"));
    say(cx, "session; more");
    let typed = |cx: &mut VisualTestContext| try_composer(cx)?.value().map(String::from);
    wait_until_or(
        cx,
        |cx| typed(cx).as_deref() == Some("session; more"),
        |cx| format!("{:?} {:?}", typed(cx), items(cx)),
    );
    wait_for_item(cx, "is not installed");
    assert_eq!(items(cx)[..2], ["You: fix it", "fixed"]);

    set_cli(cx, &detached_core::testutil::claude::fake());
    cx.press("enter");
    assert_eq!(items(cx)[..2], ["You: fix it", "fixed"]);
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_for_item(cx, "said more");
    idle(cx);
    let shown = items(cx);
    for text in ["You: fix it", "fixed", "resumed old1"] {
        assert_eq!(shown.iter().filter(|item| item.as_str() == text).count(), 1);
    }
}

#[gpui_kit::test]
fn a_resume_without_replay_keeps_the_history_already_shown(cx: &mut TestAppContext) {
    let mut file = None;
    let cx = &mut open_seeded(cx, |sb| {
        file = Some(past(sb, &sb.solo(), "old1", "Fix the build", 60));
    });
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo, &CLAUDE, "old1".into(), cx));
    wait_for_item(cx, "fixed");
    std::fs::remove_file(file.unwrap()).unwrap();
    say(cx, "session; more");
    wait_for_item(cx, "said more");
    idle(cx);
    assert_eq!(items(cx)[..2], ["You: fix it", "fixed"]);
}

#[gpui_kit::test]
fn a_missing_transcript_shows_an_error_without_starting_the_agent(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo, &CLAUDE, "missing".into(), cx));
    wait_for_item(cx, "The transcript is unavailable.");
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
}

#[gpui_kit::test]
fn message_group_and_wake_survive_closing_and_reopening_a_chat(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        past(sb, &sb.solo(), "old1", "Fix the build", 60);
    });
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo.clone(), &CLAUDE, "old1".into(), cx));
    wait_for_item(cx, "fixed");
    cx.update(|_, cx| kernel::inbox::join(cx, "old1", Some("Group 1".into())));
    cx.click("mission.more");
    cx.click("chat.wake");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let messages = kernel::inbox::Messages::get(cx);
            messages.group("old1").is_some_and(|g| g.name == "Group 1")
        })
    });
    cx.update(|_, cx| {
        assert!(!kernel::inbox::Messages::get(cx).saved.wake.contains("old1"));
    });
    cx.press("escape");
    cx.click("chat.input");
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    cx.click("mission.more");
    cx.click("chat.wake");
    wait_until(cx, |cx| {
        cx.update(|_, cx| kernel::inbox::Messages::get(cx).saved.wake.contains("old1"))
    });
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "tab.close"));
    let open = cx.update(|_, cx| chat::find(&repo, 0, cx).unwrap());
    assert!(
        cx.update(|_, cx| open.read(cx).shows("old1", cx)),
        "the closed tab's chat goes on"
    );
    cx.update(|_, cx| kernel::chat::close(&open, cx));
    cx.update(|_, cx| chat::resume(repo, &CLAUDE, "old1".into(), cx));
    wait_for_item(cx, "said hello");
    cx.update(|_, cx| {
        assert!(
            kernel::inbox::Messages::get(cx)
                .group("old1")
                .is_some_and(|g| g.name == "Group 1")
        );
    });
    cx.click("mission.more");
    assert_eq!(cx.find("chat.wake").unwrap().checked(), Some(true));
}

#[gpui_kit::test]
fn past_tools_with_unknown_outcomes_show_a_neutral_status(cx: &mut TestAppContext) {
    use detached_core::adapters::CODEX;
    let id = "38d60b10-15d8-4def-a954-2ffb285421d1";
    let cx = &mut open_seeded(cx, |sb| {
        codex(sb);
        let dir = sb.path("codex-home/sessions/2026/11/23");
        std::fs::create_dir_all(&dir).unwrap();
        let rows = [
            json!({"type":"session_meta", "payload":{"id":id, "cwd":sb.solo()}}),
            json!({"type":"response_item", "payload":{"type":"function_call", "name":"lookup", "call_id":"a"}}),
            json!({"type":"response_item", "payload":{"type":"function_call_output", "call_id":"a", "output":"recorded output"}}),
            json!({"type":"response_item", "payload":{"type":"message", "role":"assistant", "content":[{"text":"Found it"}]}}),
            json!({"type":"response_item", "payload":{"type":"function_call", "name":"check", "call_id":"b"}}),
            json!({"type":"response_item", "payload":{"type":"function_call", "name":"verify", "call_id":"c"}}),
        ];
        std::fs::write(
            dir.join(format!("rollout-2026-11-23T12-00-00-{id}.jsonl")),
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
    });
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo, &CODEX, id.into(), cx));
    wait_for_item(cx, "Found it");
    cx.click(("chat.group", 0usize));
    assert!(items(cx)[0].contains("lookup outcome unknown"));
    cx.click(("chat.step", 0usize));
    assert_eq!(
        label(cx, ("chat.output", 0usize)).as_deref(),
        Some("recorded output")
    );
    assert!(cx.find(("chat.item", 2usize)).is_none());
    assert_eq!(index_of(cx, "check outcome unknown"), 2);
}

#[gpui_kit::test]
fn replay_uses_the_model_from_each_turn_and_leaves_unknown_fields_blank(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let file = past(sb, &sb.solo(), "old1", "Fix the build", 60);
        let mut lines: Vec<serde_json::Value> = std::fs::read_to_string(&file)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        lines[1]["message"]["model"] = json!("claude-opus-4-5-20251101");
        lines.extend([
            json!({"type": "user", "uuid": "old1-3", "parentUuid": "old1-2",
                "message": {"role": "user", "content": "check it"}}),
            json!({"type": "assistant", "uuid": "old1-4", "parentUuid": "old1-3",
                "message": {"role": "assistant", "model": "vendor-model-x", "content": "checked"}}),
            json!({"type": "user", "uuid": "old1-5", "parentUuid": "old1-4",
                "message": {"role": "user", "content": "finish it"}}),
            json!({"type": "assistant", "uuid": "old1-6", "parentUuid": "old1-5",
                "message": {"role": "assistant", "content": "finished"}}),
        ]);
        std::fs::write(
            file,
            lines.iter().map(|l| format!("{l}\n")).collect::<String>(),
        )
        .unwrap();
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {
                    "claude": {"model": "haiku", "effort": "high", "mode": "plan"}
                }}),
            )
            .unwrap();
    });
    wait_until(cx, |cx| cx.find(("chat.past", 0usize)).is_some());
    cx.click(("chat.past", 0usize));
    wait_for_item(cx, "finished");
    assert_eq!(
        items(cx),
        [
            "You: fix it",
            "fixed",
            "Opus 4.5",
            "You: check it",
            "checked",
            "vendor-model-x",
            "You: finish it",
            "finished",
        ]
    );
    say(cx, "model");
    wait_for_item(cx, "fallback-opus auto");
}

#[gpui_kit::test]
fn an_empty_chat_brings_forward_the_chat_that_already_shows_a_past_conversation(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        _ = past(sb, &sb.solo(), "old1", "Fix the build", 60)
    });
    assert!(cx.find("chat.empty").is_some());
    wait_until(cx, |cx| cx.find(("chat.past", 0usize)).is_some());
    cx.click(("chat.past", 0usize));
    wait_for_item(cx, "fixed");
    assert!(cx.find("chat.empty").is_none());

    new_chat(cx);
    wait_until(cx, |cx| cx.find(("chat.past", 0usize)).is_some());
    cx.click(("chat.past", 0usize));
    let repo = cx.sb.solo().display().to_string();
    assert_eq!(
        cx.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat { repo, n: 0 })
    );
    assert_eq!(items(cx), ["You: fix it", "fixed"]);
}

#[gpui_kit::test]
fn a_chat_that_needs_you_while_the_window_is_away_notifies_and_the_notice_shows_it(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, step_by_step);
    cx.update(|w, cx| {
        detached_app::shell::start_waiting_alerts(cx);
        w.activate_window();
    });
    settle(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    assert!(
        cx.shown_system_notifications().is_empty(),
        "the window has focus"
    );
    cx.deactivate_window();
    say(cx, ASK);
    wait_until(cx, |cx| !cx.shown_system_notifications().is_empty());
    let notice = cx.shown_system_notifications().remove(0);
    assert_eq!(notice.title, format!("{} is waiting for you", CLAUDE.name));
    assert_eq!(notice.body, "solo · hello");

    let solo = cx.sb.solo().display().to_string();
    cx.workspace(|w, cx| {
        w.show(
            Doc::Mr {
                repo: solo,
                number: 1,
            },
            cx,
        )
    });
    settle(cx);
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag: notice.tag,
        action_id: None,
    });
    settle(cx);
    assert!(cx.find("chat").is_some());
}
