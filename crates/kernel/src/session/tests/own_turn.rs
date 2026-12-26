//! Turns the agent's CLI starts by itself, as on a task notification.

use super::*;

/// The chat's first prompt, then its own turn once `own` exists: `steps` run in that turn.
fn own_turn(chat: &Entity<Session>, steps: &str, f: &Fixture, cx: &mut TestAppContext) {
    let prompt = format!("fake: say first\nfake-own: {steps}");
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && ends(s) == 1
    });
    assert!(chat.read_with(cx, |s, _| s.turn_at().is_none()));
    release(f, "own");
    wait_until(cx, |cx| chat.read(cx).state == State::Running);
    assert!(chat.read_with(cx, |s, _| s.turn_at().is_some()));
}

fn release(f: &Fixture, name: &str) {
    std::fs::write(f.dir.path().join("claude-config").join(name), "").unwrap();
}

#[cfg(unix)]
#[gpui::test]
fn a_self_started_turn_accepts_gate_and_work_and_refuses_an_old_plan(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let work = json!({"action": "work", "args": {"repo": checkout, "brief": "fake: say Worker finished."}});
    let gate = json!({"action": "gate", "args": {"repo": checkout}});
    let plan = json!({"action": "loop", "args": {"repo": checkout, "steps": []}});
    let steps = [&gate, &work, &plan].map(act_prompt).join("; ");
    own_turn(
        &chat,
        &format!("say own; wait go; {steps}; say done"),
        &f,
        cx,
    );
    release(&f, "go");
    // The spawned worker can wake the conductor for a third turn before Idle is observed.
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && ends(s) >= 2
    });
    let text = said(&chat, 0, cx);
    assert!(text.contains(r#""passed":true"#), "{text}");
    assert!(text.contains(r#""worker""#), "{text}");
    assert!(text.contains("from the task list alone"), "{text}");
    assert!(!text.contains("active turn"), "{text}");
    assert!(chat.read_with(cx, |s, _| s.turn_at().is_none()));
}

#[gpui::test]
fn stop_cancels_a_self_started_turn(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = open(&f, Kind::Chat, cx);
    own_turn(&chat, "say own; wait never", &f, cx);
    chat.update(cx, |s, cx| s.cancel(cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    chat.read_with(cx, |s, _| {
        assert_eq!(ends(s), 2);
        assert!(matches!(
            s.items.last(),
            Some(Item::End {
                stop: Some(StopReason::Cancelled),
                ..
            })
        ));
        assert!(s.turn_at().is_none());
    });
}

#[gpui::test]
fn a_prompt_and_a_wake_during_a_self_started_turn_wait_for_its_end(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = open(&f, Kind::Chat, cx);
    own_turn(&chat, "say own; wait go; say done", &f, cx);
    let id = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let report = cx.update(|cx| {
        inbox::join(cx, &id, None);
        inbox::set_wake(cx, &id, true);
        inbox::report_as(cx, &id, &id, "report:1".into(), "done".into())
    });
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(report).unwrap();
    chat.update(cx, |s, cx| {
        s.prompt("say queued".into(), cx);
        assert!(s.wake_due.is_some() && !s.items.contains(&Item::Woken));
    });
    release(&f, "go");
    wait_until(cx, |cx| chat.read(cx).items.contains(&Item::Woken));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    chat.read_with(cx, |s, _| {
        assert!(users(s).contains(&"say queued"));
        let woken = s.items.iter().position(|i| *i == Item::Woken).unwrap();
        let before = s.items[..woken]
            .iter()
            .filter(|i| matches!(i, Item::End { .. }));
        assert_eq!(before.count(), 2);
        assert!(s.wake_due.is_none());
    });
}

#[gpui::test]
fn a_self_started_turn_lists_its_file_changes_from_the_previous_turn_end(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = open(&f, Kind::Chat, cx);
    let prompt = "fake: write first.txt one; say first\nfake-own: write second.txt two; say own";
    chat.update(cx, |s, cx| s.prompt(prompt.into(), cx));
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && ends(s) == 1
    });
    release(&f, "own");
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && ends(s) == 2
    });
    let changes = |s: &Session| -> Vec<(String, String, Vec<String>)> {
        s.items
            .iter()
            .filter_map(|item| match item {
                Item::Changes {
                    start, end, files, ..
                } => Some((
                    start.clone(),
                    end.clone(),
                    files.iter().map(|f| f.path.clone()).collect(),
                )),
                _ => None,
            })
            .collect()
    };
    let listed = chat.read_with(cx, |s, _| changes(s));
    assert_eq!(listed.len(), 2, "{listed:?}");
    assert_eq!(listed[0].2, vec!["first.txt"]);
    assert_eq!(listed[1].0, listed[0].1);
    assert_eq!(listed[1].2, vec!["second.txt"]);

    let _ = std::fs::remove_file(f.dir.path().join("claude-config/own"));
    let clean = "fake: say clean\nfake-own: write third.txt three; say own2";
    chat.update(cx, |s, cx| s.prompt(clean.into(), cx));
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && ends(s) == 3
    });
    assert_eq!(chat.read_with(cx, |s, _| changes(s).len()), 2);

    release(&f, "own");
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && ends(s) == 4
    });
    let listed = chat.read_with(cx, |s, _| changes(s));
    assert_eq!(listed.len(), 3, "{listed:?}");
    assert_eq!(listed[2].2, vec!["third.txt"]);
}
