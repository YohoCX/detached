//! Chat sidebar, past conversations, replay, notifications, and chats list tests.

use super::*;

#[gpui_kit::test]
fn a_clipped_tab_title_shows_whole_in_its_tooltip(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let line = "hello there, this first line runs long";
    say(cx, line);
    wait_for_item(cx, &format!("said {line}"));
    assert_eq!(
        label(cx, "doc.chat").as_deref(),
        Some("hello there, this first…")
    );
    let tip = format!("{line}\n{} · solo", CLAUDE.name);
    assert_eq!(description(cx, "doc.chat"), Some(tip));
}

#[gpui_kit::test]
fn the_sidebar_opens_another_chat_beside_and_ending_one_stops_its_session(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let first = id(cx, 0);
    cx.click("sessions.fold");
    cx.update(|w, cx| w.hover("sessions.row.main", cx));
    cx.click("sessions.newChat.main");
    settle(cx);
    assert!(cx.find("palette").is_none());
    assert!(!items(cx).iter().any(|i| i.starts_with("You:")));
    assert!(cx.find("doc.chat.1").is_some() && cx.find("doc.chat").is_some());
    assert_eq!(
        label(cx, "doc.chat").as_deref(),
        Some("hello"),
        "named by what was said"
    );
    let tip = format!("{} · solo", CLAUDE.name);
    assert_eq!(description(cx, "doc.chat"), Some(tip));
    say(cx, "again");
    wait_for_item(cx, "said again");
    idle(cx);
    let second = id(cx, 1);
    let dir = cx.sb.path("claude");
    let live = |id: &str| dir.join(format!("{id}.live"));
    let (first, second) = (live(&first), live(&second));
    wait_until(cx, |_| second.exists());
    let row = |n| SharedString::from(format!("sessions.chat.main.{}.{n}", cx.sb.solo().display()));
    let (first_row, second_row) = (row(0), row(1));
    assert!(cx.find(second_row.clone()).is_some());
    cx.update(|w, cx| w.right_click(first_row.clone(), cx));
    cx.update(|w, cx| assert!(menu::pick("End chat", w, cx)));
    settle(cx);
    assert!(cx.find("doc.chat").is_none() && cx.find(first_row).is_none());
    assert!(cx.find(second_row).is_some());
    // Its own CLI ends, and the other's runs on.
    wait_until(cx, |_| !first.exists());
    assert!(second.exists());
    let solo = cx.sb.solo().display().to_string();
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            chat::find(&solo, 1, cx)
                .and_then(|chat| chat.read(cx).current().cloned())
                .is_some_and(|s| s.read(cx).state == Run::Idle)
        })
    });
}

#[gpui_kit::test]
fn the_chats_plus_offers_the_current_repo_then_each_folder_above_it(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |_| {});
    let api = cx.sb.repo("group/api").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(api), cx));
    cx.click("tab.chats");
    cx.click("chats.new");
    let labels: Vec<_> = (0..12usize)
        .filter_map(|n| label(cx, ("menu.item", n)))
        .collect();
    assert_eq!(labels.first().map(String::as_str), Some("group/api"));
    assert!(labels.iter().any(|l| l == "group/web"), "{labels:?}");
    assert!(labels.iter().any(|l| l == "solo"), "{labels:?}");
    assert_eq!(
        &labels[labels.len() - 3..],
        ["group/", "ws/", "Refresh"],
        "{labels:?}"
    );
    cx.press("escape");
    pick(cx, "chats.new", "group/");
    let repo = cx.sb.ws().join("group").display().to_string();
    let shown = cx.workspace(|w, _| w.shown().cloned());
    assert_eq!(shown, Some(Doc::Chat { repo, n: 0 }));
}

#[gpui_kit::test]
fn an_active_chat_archives_or_deletes_its_conversation_and_ends(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.click("sessions.fold");
    let index = cx.sb.state.data_dir.join("sessions.json");
    let read = |f: &Path| std::fs::read_to_string(f).unwrap_or_default();
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let first = id(cx, 0);
    let row = SharedString::from(format!("sessions.chat.main.{}.0", cx.sb.solo().display()));
    cx.update(|w, cx| w.right_click(row.clone(), cx));
    cx.update(|w, cx| assert!(menu::pick("Archive conversation", w, cx)));
    wait_until(cx, |_| {
        let index: serde_json::Value = serde_json::from_str(&read(&index)).unwrap_or_default();
        index[&first]["archived"] == true
    });
    wait_until(cx, |cx| {
        cx.find(row.clone()).is_none() && cx.find("doc.chat").is_none()
    });

    new_chat(cx);
    say(cx, "again");
    wait_for_item(cx, "said again");
    idle(cx);
    let second = id(cx, 0);
    let transcript = project(&cx.sb, &cx.sb.solo()).join(format!("{second}.jsonl"));
    assert!(transcript.exists());
    cx.update(|w, cx| w.right_click(row.clone(), cx));
    cx.update(|w, cx| assert!(menu::pick("Delete conversation…", w, cx)));
    assert!(cx.cx.has_pending_prompt() && transcript.exists());
    cx.cx.simulate_prompt_answer("Delete");
    wait_until(cx, |_| !transcript.exists());
    assert!(cx.find(row).is_none());
}

#[gpui_kit::test]
fn the_new_chat_command_requires_a_selected_checkout(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "agent.chat"));
    assert!(!app.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { .. }))));
    assert!(app.activity(|s, _| s.message.is_some()));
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
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("session; more"))
    });
    wait_for_item(cx, "has no CLI");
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
    pick(cx, "chat.more", "Wake on messages");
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
    pick(cx, "chat.more", "Wake on messages");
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
    cx.click("chat.more");
    assert!(menu_item(cx, "Leave Group 1").is_none());
    let wake = menu_item(cx, "Wake on messages").unwrap();
    assert_eq!(
        cx.find(("menu.item", wake)).and_then(|e| e.checked()),
        Some(true)
    );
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
    assert!(items(cx)[0].contains("lookup outcome unknown"));
    cx.click(("chat.item", 0usize));
    assert_eq!(
        label(cx, ("chat.output", 0usize)).as_deref(),
        Some("recorded output")
    );
    let group = ("chat.group", 2usize);
    assert_eq!(description(cx, group).as_deref(), Some("outcome unknown"));
    assert!(cx.find(("chat.item", 2usize)).is_none());
    cx.click(group);
    assert!(items(cx)[2].contains("check outcome unknown"));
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
    assert_eq!(label(cx, "chat.checkout").as_deref(), Some("solo"));
    wait_until(cx, |cx| cx.find(("chat.past", 0usize)).is_some());
    cx.click(("chat.past", 0usize));
    wait_for_item(cx, "fixed");
    assert!(cx.find("chat.empty").is_none());
    assert_eq!(label(cx, "chat.checkout").as_deref(), Some("solo"));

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
fn a_chat_s_tab_shows_while_it_works_or_waits_for_you(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    assert!(cx.find("doc.chat.state").is_none());
    say(cx, HANG);
    working(cx);
    assert_eq!(label(cx, "doc.chat.state").as_deref(), Some("Working"));
    cx.click("chat.stop");
    idle(cx);
    assert!(cx.find("doc.chat.state").is_none(), "stopped");
    say(cx, ASK);
    wait_for_item(cx, "waiting");
    assert_eq!(label(cx, "doc.chat.state").as_deref(), Some("Waiting"));
}

#[gpui_kit::test]
fn a_chat_that_needs_you_while_the_window_is_away_notifies_and_the_notice_shows_it(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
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

#[gpui_kit::test]
fn a_chat_that_needs_you_while_the_window_is_away_opens_a_hud_with_the_ask(
    cx: &mut TestAppContext,
) {
    let app = &mut open(cx);
    let main = app.update(|w, cx| {
        detached_app::shell::start_waiting_alerts(cx);
        w.activate_window();
        w.window_handle()
    });
    let hud = |app: &mut VisualTestContext| {
        app.update(|_, cx| cx.windows().into_iter().find(|w| *w != main))
    };
    say(app, ASK);
    wait_for_item(app, "waiting");
    assert!(hud(app).is_none(), "the window has focus");
    app.press("secondary-j");
    app.click("ask.sheet.deny");
    idle(app);
    if app.find("ask.sheet").is_some() {
        app.press("escape");
    }

    app.click("chat.composer");
    say(app, &format!("wait hud-go; {ASK}"));
    wait_until(app, |app| app.find("chat.stop").is_some());
    app.deactivate_window();
    std::fs::write(app.sb.path("claude/hud-go"), "").unwrap();
    wait_until(app, |app| hud(app).is_some());
    let mut popup = VisualTestContext::from_window(hud(app).unwrap(), cx);
    assert_eq!(
        label(&mut popup, "ask.sheet.command").as_deref(),
        Some("rm -rf build")
    );
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| {
        w.show(
            Doc::Mr {
                repo: solo,
                number: 1,
            },
            cx,
        )
    });
    popup.click("waiting.hud.open");
    wait_until(app, |app| {
        label(app, "ask.sheet.command").as_deref() == Some("rm -rf build")
    });
    app.click("ask.sheet.open");
    assert!(app.find("chat").is_some());
    assert!(hud(app).is_none());
}

#[gpui_kit::test]
fn the_chats_search_keeps_the_rows_that_match_and_escape_clears_it(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "a", "Fix the build", 60);
        past(sb, &sb.solo(), "b", "Add tests", 120);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 1usize)).is_some());
    cx.click("chats.search");
    cx.input("TESTS");
    assert_eq!(
        label(cx, ("chats.past", 0usize)).as_deref(),
        Some("Add tests")
    );
    assert!(cx.find(("chats.past", 1usize)).is_none());
    assert!(
        cx.find(("chats.open", 0usize)).is_none(),
        "solo says nothing of tests"
    );
    cx.press("escape");
    assert!(cx.find(("chats.past", 1usize)).is_some() && cx.find(("chats.open", 0usize)).is_some());
}

#[gpui_kit::test]
fn the_chats_app_lists_open_chats_and_past_ones_in_the_workspace(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "old1", "Fix the build", 60);
        let far = sb.path("far");
        std::fs::create_dir_all(&far).unwrap();
        past(sb, &far, "far", "Elsewhere", 30);
        let other = detached_core::api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        let far = far.display().to_string();
        detached_core::api::add_folder(&sb.state, Some(other), far).unwrap();
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 0usize)).is_some());
    assert_eq!(
        label(cx, ("chats.past", 0usize)).as_deref(),
        Some("Fix the build")
    );
    assert!(
        cx.find(("chats.past", 1usize)).is_none(),
        "outside the current workspace"
    );
    assert_eq!(
        label(cx, ("chats.open", 0usize)).as_deref(),
        Some("New chat")
    );
    assert_eq!(
        description(cx, ("chats.open", 0usize)).as_deref(),
        Some("Idle · solo")
    );
    let at = gpui_kit::point(gpui_kit::px(12.), gpui_kit::px(9.));
    cx.update(|w, cx| w.click_at(("chats.past", 0usize), at, cx));
    settle(cx);
    wait_for_item(cx, "fixed");
    cx.click("tab.chats");
    pick(cx, "chats.new", "Refresh");
    wait_until(cx, |cx| {
        label(cx, ("chats.open", 0usize)).as_deref() == Some("Fix the build")
    });
    assert!(cx.find(("chats.past", 0usize)).is_none(), "shown once");

    let original = cx.workspace(|w, _| w.id().unwrap().to_string());
    let all = cx.settings(|s| s.workspaces.clone());
    let other = all.into_iter().find(|w| w.name == "Other").unwrap().id;
    cx.workspace(|w, cx| w.switch(other.clone(), cx));
    wait_until(cx, |cx| cx.workspace(|w, _| w.id() == Some(other.as_str())));
    cx.click("tab.chats");
    wait_until(cx, |cx| {
        label(cx, ("chats.past", 0usize)).as_deref() == Some("Elsewhere")
    });
    assert!(cx.find(("chats.past", 1usize)).is_none());
    assert!(
        cx.find(("chats.open", 0usize)).is_none(),
        "the other workspace's open chat"
    );
    cx.workspace(|w, cx| w.switch(original.clone(), cx));
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.id() == Some(original.as_str()))
    });
    cx.click("tab.chats");
    cx.update(|w, cx| w.click_at(("chats.open", 0usize), at, cx));
    let repo = cx.sb.solo().display().to_string();
    wait_until(cx, |cx| {
        cx.workspace(|w, _| {
            w.id() == Some(original.as_str())
                && w.shown()
                    == Some(&Doc::Chat {
                        repo: repo.clone(),
                        n: 0,
                    })
        })
    });
    wait_for_item(cx, "fixed");
}

#[gpui_kit::test]
fn earlier_chats_archive_and_return_to_search_without_a_saved_tab(cx: &mut TestAppContext) {
    let titles = [
        "Release notes for the desktop client A",
        "Release notes for the desktop client B",
    ];
    let mut files = vec![];
    let app = &mut open_seeded(cx, |sb| {
        for (id, title, age) in [
            ("a", titles[0], 60),
            ("b", titles[1], 120),
            ("other", "Unrelated", 180),
        ] {
            files.push(past(sb, &sb.solo(), id, title, age));
        }
    });
    app.click("sessions.fold");
    let earlier = "sessions.earlier.main";
    wait_until(app, |cx| {
        label(cx, earlier).as_deref() == Some("Chat history (3)")
    });
    app.click(earlier);
    let query = "Release notes";
    app.input(query);
    let row = |i: usize| ("palette.row", i);
    let action = |i: usize| ("palette.history.action", i);
    let first = label(app, row(0)).unwrap();
    let second = label(app, row(1)).unwrap();
    assert!(
        titles.contains(&first.as_str()) && titles.contains(&second.as_str()) && first != second
    );
    assert!(app.find(row(2)).is_none());
    let back_at = |cx: &mut VisualTestContext, i, title: &str| {
        let query_field = cx.find("palette.query").unwrap();
        assert_eq!(query_field.value(), Some(query));
        assert_eq!(query_field.focused(), Some(true));
        let selected = cx.find(row(i)).unwrap();
        assert_eq!(selected.label(), Some(title));
        assert_eq!(selected.selected(), Some(true));
        assert!(cx.find("palette.history").is_none());
    };

    app.press("down");
    app.press("shift-f10");
    assert!(app.find("palette.query").is_none());
    assert_eq!(
        label(app, "palette.history.title").as_deref(),
        Some(second.as_str())
    );
    app.press("escape");
    back_at(app, 1, &second);

    let more = ("palette.chat.actions", 1usize);
    app.press("tab");
    assert_eq!(app.find(more).unwrap().focused(), Some(true));
    app.press("enter");
    app.click(action(2));
    app.press("enter");
    assert_eq!(app.find(more).unwrap().focused(), Some(true));
    app.press("shift-tab");
    back_at(app, 1, &second);

    app.update(|w, cx| w.right_click(row(0), cx));
    assert_eq!(
        label(app, "palette.history.title").as_deref(),
        Some(first.as_str())
    );
    assert_eq!(
        label(app, action(1)).as_deref(),
        Some("Archive conversation")
    );
    app.click(action(1));
    wait_until(app, |cx| {
        cx.find(row(1)).is_none() && label(cx, row(0)) == Some(second.clone())
    });
    back_at(app, 0, &second);

    app.click(("palette.chat.actions", 0usize));
    assert_eq!(
        label(app, action(2)).as_deref(),
        Some("Delete conversation…")
    );
    app.click(action(2));
    assert_eq!(
        label(app, "palette.history.title").as_deref(),
        Some(second.as_str())
    );
    assert_eq!(label(app, action(0)).as_deref(), Some("Cancel"));
    assert_eq!(app.find(action(0)).unwrap().focused(), Some(true));
    app.press("enter");
    back_at(app, 0, &second);
    assert!(files.iter().all(|f| f.exists()));

    app.press("shift-f10");
    app.press("down");
    app.press("down");
    app.press("enter");
    app.press("tab");
    assert_eq!(label(app, action(1)).as_deref(), Some("Delete"));
    assert_eq!(app.find(action(1)).unwrap().focused(), Some(true));
    app.press("enter");
    let deleted = titles.iter().position(|s| *s == second).unwrap();
    wait_until(app, |cx| {
        !files[deleted].exists() && cx.find("palette.empty").is_some()
    });
    assert!(files[1 - deleted].exists() && files[2].exists());
    assert_eq!(app.find("palette.query").unwrap().value(), Some(query));
    assert_eq!(app.find("palette.query").unwrap().focused(), Some(true));

    app.press("escape");
    app.click("sessions.archive");
    let archived = ("archive.pastChat", 0usize);
    wait_until(app, |cx| {
        label(cx, archived).as_deref() == Some(first.as_str())
    });
    app.update(|w, cx| w.right_click(archived, cx));
    app.update(|w, cx| assert!(menu::pick("Unarchive conversation", w, cx)));
    wait_until(app, |cx| {
        label(cx, earlier).as_deref() == Some("Chat history (2)")
    });
    app.click(earlier);
    app.input(query);
    assert_eq!(label(app, row(0)), Some(first));
}

#[gpui_kit::test]
fn a_past_chat_archives_unarchives_and_deletes_after_a_confirm(cx: &mut TestAppContext) {
    let files = std::cell::RefCell::new(None);
    let cx = &mut with_saved_chats(cx, |sb| {
        let keep = past(sb, &sb.solo(), "a", "Keep me", 60);
        let drop = past(sb, &sb.solo(), "b", "Drop me", 120);
        *files.borrow_mut() = Some((keep, drop));
    });
    let (keep, drop) = files.into_inner().unwrap();
    let on_hover = |cx: &mut VisualTestContext, row: usize, button: &'static str| {
        cx.update(|w, cx| w.hover(("chats.past", row), cx));
        cx.click((button, row));
    };
    let title = |cx: &mut VisualTestContext, row: usize| label(cx, ("chats.past", row));
    cx.click("tab.chats");
    wait_until(cx, |cx| title(cx, 1).is_some());

    on_hover(cx, 0, "chats.archive");
    wait_until(cx, |cx| {
        label(cx, "chats.archived").as_deref() == Some("Archived (1)")
    });
    assert_eq!(title(cx, 0).as_deref(), Some("Drop me"));
    cx.click("chats.archived");
    assert_eq!(
        title(cx, 1).as_deref(),
        Some("Keep me"),
        "shown under Archived"
    );
    on_hover(cx, 1, "chats.archive");
    wait_until(cx, |cx| cx.find("chats.archived").is_none());
    assert_eq!(title(cx, 0).as_deref(), Some("Keep me"), "back in place");

    on_hover(cx, 1, "chats.delete");
    assert!(title(cx, 1).is_none(), "asks first");
    cx.click(("chats.delete.confirm", 1usize));
    assert!(title(cx, 1).is_none() && title(cx, 0).is_some());
    wait_until(cx, |_| keep.exists() && !drop.exists());
}

fn group(cx: &mut VisualTestContext, i: usize) -> (Option<String>, Option<bool>) {
    let e = cx.find(("chats.group", i));
    let label = e.as_ref().and_then(|e| e.label().map(String::from));
    (label, e.and_then(|e| e.expanded()))
}

/// Chats group `i`'s open state once the window is closed and another opened, as after a restart.
fn group_after_restart(cx: &mut VisualTestContext, i: usize) -> Option<bool> {
    cx.update(|w, _| w.remove_window());
    settle(cx);
    let w = cx.cx.update(detached_app::shell::open).unwrap();
    settle(cx);
    cx.update_window(w, |_, w, cx| w.click("sessions.row.main", cx))
        .unwrap();
    settle(cx);
    cx.update_window(w, |_, w, cx| w.click("tab.chats", cx))
        .unwrap();
    let open = move |cx: &mut VisualTestContext| {
        cx.update_window(w, |_, w, cx| {
            w.render_frame(cx);
            w.try_find(("chats.group", i)).and_then(|e| e.expanded())
        })
        .unwrap()
    };
    // The chats load after the tab opens, late on a busy runner.
    wait_until(cx, |cx| open(cx).is_some());
    open(cx)
}

#[gpui_kit::test]
fn the_chats_group_by_place_open_ones_first_and_the_newest_groups_start_open(
    cx: &mut TestAppContext,
) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "s", "In solo", 30);
        past(sb, &sb.repo("app"), "a", "In app", 60);
        past(sb, &sb.ws(), "w", "In ws", 90);
        past(sb, &sb.repo("lib"), "l", "In lib", 120);
        past(sb, &sb.repo("group/api"), "g", "In api", 240);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| group(cx, 4).0.is_some());
    // Solo has the open chat; then newest first, a folder's own chats as a group of their own.
    assert_eq!(group(cx, 0), (Some("solo".into()), Some(true)));
    assert_eq!(group(cx, 1), (Some("app".into()), Some(true)));
    assert_eq!(group(cx, 2), (Some("ws/".into()), Some(true)));
    assert_eq!(
        group(cx, 3),
        (Some("lib".into()), Some(false)),
        "not in the 3 newest"
    );
    assert_eq!(group(cx, 4).1, Some(false));
    let titles: Vec<_> = (0usize..3).map(|i| label(cx, ("chats.past", i))).collect();
    let want = ["In solo", "In app", "In ws"].map(|t| Some(t.to_string()));
    assert_eq!(titles, want);
    assert_eq!(
        description(cx, ("chats.group", 3usize)).as_deref(),
        Some("1 chat")
    );

    cx.click(("chats.group", 2usize));
    assert_eq!(
        group(cx, 2).1,
        Some(false),
        "the folder's chats close alone"
    );
    assert_eq!(group(cx, 1).1, Some(true));
    cx.click(("chats.group", 0usize));
    assert_eq!(
        description(cx, ("chats.group", 0usize)).as_deref(),
        Some("2 chats")
    );
    assert_eq!(label(cx, ("chats.past", 0usize)).as_deref(), Some("In app"));
}

#[gpui_kit::test]
fn places_of_the_same_name_are_told_apart_by_their_parent(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        let mut folders = vec![];
        for (side, age) in [("a", 30), ("b", 60)] {
            let dir = sb.path(side).join("shared");
            std::fs::create_dir_all(&dir).unwrap();
            past(sb, &dir, side, side, age);
            folders.push(dir.display().to_string());
        }
        let ws = detached_core::api::save_workspace(&sb.state, "Twins".into(), None).unwrap();
        for f in folders {
            detached_core::api::add_folder(&sb.state, Some(ws.clone()), f).unwrap();
        }
    });
    let all = cx.settings(|s| s.workspaces.clone());
    let twins = all.into_iter().find(|w| w.name == "Twins").unwrap().id;
    cx.workspace(|w, cx| w.switch(twins.clone(), cx));
    wait_until(cx, |cx| cx.workspace(|w, _| w.id() == Some(twins.as_str())));
    cx.click("tab.chats");
    let names = |cx: &mut VisualTestContext| -> Vec<String> {
        (0..3usize).filter_map(|i| group(cx, i).0).collect()
    };
    wait_until(cx, |cx| {
        let names = names(cx);
        names.contains(&"a/shared/".into()) && names.contains(&"b/shared/".into())
    });
    assert!(!names(cx).contains(&"shared/".into()));
}

#[gpui_kit::test]
fn a_chat_s_title_takes_the_row_s_width_and_keeps_it_on_hover(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        let long = "A title long enough to want the whole width of the row and more";
        past(sb, &sb.solo(), "a", long, 60);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 0usize)).is_some());
    let title =
        |cx: &mut VisualTestContext| cx.find(("chats.past.title", 0usize)).unwrap().bounds();
    let row = cx.find(("chats.past", 0usize)).unwrap().bounds();
    assert!(
        (row.size.height - ui::theme::control::height()).abs() <= px(1.),
        "past row is one line: {row:?}"
    );
    let rest = title(cx);
    let padding = ui::space::MD;
    assert_eq!(rest.left() - row.left(), padding);
    assert!(rest.right() <= row.right() - padding);
    cx.update(|w, cx| w.hover(("chats.past", 0usize), cx));
    assert_eq!(title(cx), rest);
}

#[gpui_kit::test]
fn chats_rows_are_one_line_and_carry_state_and_place_in_tooltips(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "old1", "Saved topic", 60);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 0usize)).is_some());
    let expected = ui::theme::control::height();
    let open = cx.find(("chats.open", 0usize)).unwrap().bounds();
    let past_row = cx.find(("chats.past", 0usize)).unwrap().bounds();
    assert!((open.size.height - expected).abs() <= px(1.), "{open:?}");
    assert!(
        (past_row.size.height - expected).abs() <= px(1.),
        "{past_row:?}"
    );
    assert_eq!(
        description(cx, ("chats.past", 0usize)).as_deref(),
        Some("solo")
    );

    cx.update(|w, cx| w.hover(("chats.open", 0usize), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains("Idle · solo")),
            "open row tooltip carries state and place"
        );
    });

    cx.update(|w, cx| w.hover(("chats.past", 0usize), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|t| t.visible()
                && t.text().contains("Saved topic")
                && t.text().contains("solo")),
            "past row tooltip carries title and place"
        );
    });
}

#[gpui_kit::test]
fn chats_filter_hides_when_a_bucket_is_empty_and_resets_safely(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |_| {});
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.open", 0usize)).is_some());
    assert!(
        cx.find("chats.filter").is_none(),
        "filter hides when only open chats exist"
    );

    past(&cx.sb, &cx.sb.solo(), "p1", "Past one", 60);
    pick(cx, "chats.new", "Refresh");
    wait_until(cx, |cx| cx.find(("chats.past", 0usize)).is_some());
    assert!(
        cx.find("chats.filter").is_some(),
        "filter shows once both open and past chats exist"
    );

    cx.update(|w, cx| w.within("chats.filter").click(1usize, cx));
    settle(cx);
    assert!(cx.find(("chats.past", 0usize)).is_none());

    cx.update(|w, cx| w.hover(("chats.open", 0usize), cx));
    cx.click(("chats.open.end", 0usize));
    wait_until(cx, |cx| cx.find(("chats.open", 0usize)).is_none());
    assert!(
        cx.find("chats.filter").is_none(),
        "filter hides again once open bucket is empty"
    );
    assert!(
        cx.find(("chats.past", 0usize)).is_some(),
        "resetting filter leaves past chats reachable"
    );
}

#[gpui_kit::test]
fn a_group_starts_as_the_old_tree_left_its_place(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "s", "In solo", 30);
        past(sb, &sb.ws(), "w", "In ws", 60);
        past(sb, &sb.repo("app"), "a", "In app", 90);
    });
    let (solo, ws) = (cx.sb.solo(), cx.sb.ws());
    let (solo, ws) = (solo.display().to_string(), ws.display().to_string());
    cx.update(|_, cx| {
        kernel::ui_state::set(&format!("chats.tree.{solo}"), false, cx);
        // The folder's node held app: it says nothing of the folder's own chats.
        kernel::ui_state::set(&format!("chats.tree.{ws}"), false, cx);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| group(cx, 2).0.is_some());
    assert_eq!(group(cx, 0), (Some("solo".into()), Some(false)));
    assert_eq!(group(cx, 1), (Some("ws/".into()), Some(true)));
    assert_eq!(group(cx, 2), (Some("app".into()), Some(true)));

    let here = format!("chats.tree.{ws}#here");
    cx.update(|_, cx| kernel::ui_state::set(&here, false, cx));
    settle(cx);
    assert_eq!(group(cx, 1).1, Some(false), "its own chats were under here");
    cx.click(("chats.group", 1usize));
    assert_eq!(group(cx, 1).1, Some(true), "a click outranks the old tree");
    assert_eq!(group_after_restart(cx, 1), Some(true));
}

#[gpui_kit::test]
fn a_group_closes_and_opens_by_click_and_arrows_and_stays_so_after_a_restart(
    cx: &mut TestAppContext,
) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "a", "First", 60);
        past(sb, &sb.solo(), "b", "Second", 120);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 1usize)).is_some());
    assert_eq!(group(cx, 0), (Some("solo".into()), Some(true)));

    cx.click(("chats.group", 0usize));
    assert_eq!(group(cx, 0).1, Some(false));
    assert!(cx.find(("chats.past", 0usize)).is_none());
    cx.press("right");
    assert_eq!(group(cx, 0).1, Some(true));
    cx.press("down");
    cx.press("left");
    assert_eq!(
        group(cx, 0).1,
        Some(true),
        "left on a chat goes up to its group"
    );
    cx.press("left");
    assert_eq!(group(cx, 0).1, Some(false));
    assert_eq!(group_after_restart(cx, 0), Some(false));
}

#[gpui_kit::test]
fn the_chats_search_opens_the_groups_it_matches_in_and_hides_the_rest(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "s", "Fix the build", 60);
        past(sb, &sb.repo("app"), "a", "In app", 120);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| group(cx, 1).0.is_some());
    cx.click(("chats.group", 0usize));
    assert_eq!(group(cx, 0), (Some("solo".into()), Some(false)));
    cx.click("chats.search");
    cx.input("build");
    assert_eq!(group(cx, 0), (Some("solo".into()), Some(true)));
    assert!(group(cx, 1).0.is_none(), "app matches nothing");
    assert_eq!(
        label(cx, ("chats.past", 0usize)).as_deref(),
        Some("Fix the build")
    );
    cx.press("escape");
    assert_eq!(
        group(cx, 0),
        (Some("solo".into()), Some(false)),
        "closed again"
    );
}

#[gpui_kit::test]
fn a_group_s_chats_past_five_wait_behind_show_more(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        for i in 0..7u64 {
            past(
                sb,
                &sb.solo(),
                &format!("c{i}"),
                &format!("Chat {i}"),
                60 * (i + 1),
            );
        }
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 4usize)).is_some());
    assert!(cx.find(("chats.past", 5usize)).is_none());
    assert_eq!(
        label(cx, ("chats.more", 0usize)).as_deref(),
        Some("Show 2 more")
    );
    cx.click(("chats.more", 0usize));
    assert_eq!(label(cx, ("chats.past", 6usize)).as_deref(), Some("Chat 6"));
    assert!(cx.find(("chats.more", 0usize)).is_none());
}

#[gpui_kit::test]
fn the_keys_walk_the_chats_archive_and_delete_and_the_filter_splits_active_from_past(
    cx: &mut TestAppContext,
) {
    let file = std::cell::RefCell::new(None);
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "a", "First", 60);
        *file.borrow_mut() = Some(past(sb, &sb.solo(), "b", "Second", 120));
    });
    let second = file.into_inner().unwrap();
    let title = |cx: &mut VisualTestContext, row: usize| label(cx, ("chats.past", row));
    cx.click("tab.chats");
    wait_until(cx, |cx| title(cx, 1).is_some());
    let open = cx.find(("chats.open", 0usize)).unwrap();
    assert_eq!(open.description(), Some("Idle · solo"), "no turn yet");

    cx.click("chats.list");
    for _ in 0..3 {
        cx.press("down");
    }
    cx.press("e");
    wait_until(cx, |cx| {
        label(cx, "chats.archived").as_deref() == Some("Archived (1)")
    });
    assert_eq!(title(cx, 0).as_deref(), Some("Second"));

    cx.press("backspace");
    assert!(
        cx.find(("chats.confirm", 0usize)).is_some(),
        "asks in the row's place"
    );
    cx.press("escape");
    assert_eq!(title(cx, 0).as_deref(), Some("Second"));
    cx.press("backspace");
    cx.press("enter");
    wait_until(cx, |_| !second.exists());

    let pick = |cx: &mut VisualTestContext, option: usize| {
        cx.update(|w, cx| w.within("chats.filter").click(option, cx));
        settle(cx);
    };
    pick(cx, 1);
    assert!(cx.find(("chats.open", 0usize)).is_some() && cx.find("chats.archived").is_none());
    pick(cx, 2);
    assert!(cx.find(("chats.open", 0usize)).is_none() && cx.find("chats.archived").is_some());

    pick(cx, 1);
    cx.click("chats.list");
    cx.press("down");
    cx.press("down");
    cx.press("enter");
    say(cx, "continue from the list");
    wait_for_item(cx, "said continue from the list");
}

#[gpui_kit::test]
fn an_open_chat_shows_whether_it_waits_for_you_or_is_done(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |_| {});
    let state = |cx: &mut VisualTestContext| {
        cx.find(("chats.open", 0usize))
            .and_then(|e| e.description().map(String::from))
    };
    say(cx, ASK);
    wait_for_item(cx, "waiting");
    cx.click("tab.chats");
    assert_eq!(state(cx).as_deref(), Some("Waiting · solo"));
    cx.update(|w, cx| w.right_click(("chats.open", 0usize), cx));
    cx.update(|w, cx| assert!(!menu::pick("Archive", w, cx)));
    cx.press("escape");
    cx.click("chats.list");
    cx.press("down");
    cx.press("down");
    cx.press("e");
    assert_eq!(state(cx).as_deref(), Some("Waiting · solo"));
    back_to_chat(cx);
    let i = index_of(cx, "waiting");
    cx.click(("chat.allow", i));
    idle(cx);
    cx.click("tab.chats");
    assert_eq!(state(cx).as_deref(), Some("Done · solo"));
}
