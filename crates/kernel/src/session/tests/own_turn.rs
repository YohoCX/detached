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
fn a_self_started_turn_accepts_gate_work_and_the_plan_actions(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let work = json!({"action": "work", "args": {"repo": checkout, "brief": "fake: say Worker finished."}});
    approve_chat_assignments(&chat, std::slice::from_ref(&work), cx);
    let gate = json!({"action": "gate", "args": {"repo": checkout}});
    let resume = json!({"action": "resume_loop", "args": {"plan": "none"}});
    let launch = json!({"action": "loop", "args": {"repo": checkout, "steps": []}});
    let steps = [&gate, &work, &resume, &launch].map(act_prompt).join("; ");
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
    assert!(!text.contains("active turn"), "{text}");
    assert!(chat.read_with(cx, |s, _| s.turn_at().is_none()));
}

#[cfg(unix)]
#[gpui::test]
fn a_self_started_turn_launches_a_plan_the_owner_approves(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [
            {"item": "fake: write result.txt done; commit result", "check": "result.txt exists"},
            {"item": "fake: write second.txt done; commit second; report-step Second", "check": "true"},
        ]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    own_turn(&chat, &format!("say own; {}", act_prompt(&plan)), &f, cx);
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        chat.read(cx).state == State::Idle && reported(cx, &conductor, "without report_step")
    });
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

#[cfg(unix)]
#[gpui::test]
fn a_self_started_turn_records_a_mission_brief(cx: &mut TestAppContext) {
    use detached_core::sessions::mission::{self, Proposal};

    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let owner = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let work = json!({"action": "work", "args": {"repo": checkout, "brief": "fake: say Worker."}});
    let brief = fixture_mission_brief(&[work]);
    let propose = Act::Mission(Proposal {
        brief,
        request_approval: false,
    });
    let propose = act_prompt(&serde_json::to_value(propose).unwrap());
    own_turn(&chat, &format!("say own; wait go; {propose}"), &f, cx);
    release(&f, "go");
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Idle && ends(s) == 2
    });
    let text = said(&chat, 0, cx);
    assert!(!text.contains("Open the mission conversation"), "{text}");
    assert_eq!(mission::get(&f.core, &owner).unwrap().stage(), "DRAFT");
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
