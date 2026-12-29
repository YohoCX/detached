use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use detached_core::adapters::CLAUDE;
use detached_core::backend::{Kind, Mode, Setting, Spec, StopReason};
use detached_core::host::{Act, WatchAct};
use detached_core::inbox::Store;
use detached_core::testutil::claude;
use detached_forge_fake::{Kind as Forge, Pipeline as Seeded, Project, Seed, Status};
use gpui::TestAppContext;
use serde_json::{Value, json};

use super::store::ACTIVITY_DEBOUNCE;
use super::*;
use crate::activity::Activity;
use crate::host::Identity;
use crate::session::tests::{Fixture, boot_on, turn};
use crate::session::{Answer, Item};
use crate::{clock, forge, proc, wait_for, wait_until};

fn boot(cx: &mut TestAppContext) -> Fixture {
    boot_on(cx, &claude::fake(), &[], &CLAUDE, |_| {})
}

/// A chat session in `mode` after its first turn, `first`, whose `fake-wake:` line its woken
/// turns run; with its id.
fn open(
    f: &Fixture,
    mode: &str,
    first: &str,
    cx: &mut TestAppContext,
) -> (Entity<Session>, String) {
    let mut spec = Spec::new(&CLAUDE, &f.repo, Kind::Chat);
    spec.mode = mode.into();
    let s = cx.update(|cx| Session::open(spec, None, cx));
    wait_for(cx, Duration::from_secs(60), |cx| {
        s.read(cx).state == State::Idle
    });
    turn(&s, first, cx);
    let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
    (s, id)
}

fn group(ids: &[&str], wake: &[&str], cx: &mut TestAppContext) {
    let done = cx.update(|cx| {
        ids.iter()
            .for_each(|id| join(cx, id, Some("Group 1".into())));
        wake.iter().for_each(|id| set_wake(cx, id, true));
        written(cx)
    });
    finish(cx, done);
}

fn send(to: &str, text: &str) -> String {
    let args = json!({"action": "send", "args": {"to": to, "text": text}});
    format!("act {args}")
}

/// Waits until no session turns or waits to be woken.
fn settled(all: &[&Entity<Session>], cx: &mut TestAppContext) {
    wait_until(cx, |cx| {
        all.iter().all(|s| {
            let s = s.read(cx);
            s.state == State::Idle && s.wake_due.is_none()
        })
    });
}

fn woken(s: &Entity<Session>, cx: &App) -> usize {
    s.read(cx)
        .items
        .iter()
        .filter(|i| **i == Item::Woken)
        .count()
}

fn said_since_woken(s: &Entity<Session>, cx: &TestAppContext) -> String {
    s.read_with(cx, |s, _| {
        let at = s.items.iter().rposition(|i| *i == Item::Woken).unwrap();
        let text = s.items[at..].iter().filter_map(|i| match i {
            Item::Text(t) => Some(t.as_str()),
            _ => None,
        });
        text.collect()
    })
}

fn inbox_of(id: &str, cx: &TestAppContext) -> Vec<Message> {
    cx.read(|cx| Messages::get(cx).inbox(id).to_vec())
}

fn finish<T: 'static>(cx: &TestAppContext, task: Task<T>) -> T {
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(task)
}

#[gpui::test]
fn reloading_messages_keeps_groups_wake_and_ordered_inboxes(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    cx.update(|cx| {
        join(cx, "sender", Some("First".into()));
        join(cx, "other", Some("Second".into()));
    });
    group(&["sender", "receiver"], &["receiver"], cx);
    let (one, two) = cx.update(|cx| {
        let mut msg = SendAct {
            to: "receiver".into(),
            text: "one".into(),
            reply_to: None,
        };
        let one = super::send(cx, "sender", &msg);
        msg.text = "two".into();
        let two = super::send(cx, "sender", &msg);
        (one, two)
    });
    finish(cx, one).unwrap();
    finish(cx, two).unwrap();
    let first = inbox_of("receiver", cx)[0].id.clone();
    let read = cx.update(|cx| mark_read(cx, "receiver".into(), [(first, 3)].into()));
    finish(cx, read).unwrap();
    let original = inbox_of("receiver", cx);
    assert_eq!(
        original.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        ["one", "two"]
    );
    assert!(original[0].read && !original[1].read);

    cx.update(init);
    wait_until(cx, |cx| Messages::global(cx).read(cx).loaded);
    assert_eq!(inbox_of("receiver", cx), original);
    cx.read(|cx| {
        let messages = Messages::get(cx);
        assert_eq!(
            messages.group("sender").unwrap().members,
            ["sender", "receiver"]
        );
        assert_eq!(messages.group("other").unwrap().name, "Second");
        assert!(messages.saved.wake.contains("receiver"));
    });
}

#[gpui::test]
fn a_generation_precondition_refuses_stale_sends_and_keeps_the_conversation(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    let (_receiver, to) = open(&f, "default", "fake: say ready", cx);
    group(&["sender", &to], &[], cx);
    let text = SendAct {
        to: to.clone(),
        text: "deliver".into(),
        reply_to: None,
    };
    let stale = cx.update(|cx| {
        send_checked(
            cx,
            "sender",
            &text,
            Some(Generation {
                conversation: to.clone(),
                runtime: "old instance".into(),
            }),
        )
    });
    assert!(
        finish(cx, stale)
            .unwrap_err()
            .to_string()
            .contains("runtime changed")
    );
    assert!(inbox_of(&to, cx).is_empty());

    let valid = cx.update(|cx| {
        let generation = shell_generation(cx, &to).unwrap();
        send_checked(
            cx,
            "sender",
            &text,
            Some(Generation {
                conversation: to.clone(),
                runtime: generation,
            }),
        )
    });
    finish(cx, valid).unwrap();
    assert_eq!(inbox_of(&to, cx)[0].text, "deliver");
}

#[gpui::test]
fn a_worker_report_survives_a_failed_write_and_wakes_off_the_cap(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (s, y) = open(
        &f,
        "default",
        "fake: say ready\nfake-wake: query { inbox { text report } }",
        cx,
    );
    group(&["worker", &y], &[&y], cx);
    wait_until(cx, |cx| Messages::get(cx).saved.wake.contains(&y));
    let go = f.dir.path().join("claude-config/finish-work");
    s.update(cx, |s, cx| s.prompt("say busy;wait finish-work".into(), cx));
    wait_until(cx, |cx| {
        crate::session::tests::said_from(&s, 0, cx).contains("busy")
    });
    cx.update(|cx| {
        assert!(spend(cx, &y, Wake::Report, Mode::Ask));
        for _ in 0..CAP {
            assert!(spend(cx, &y, Wake::Message, Mode::Auto));
        }
        assert!(!spend(cx, &y, Wake::Message, Mode::Auto));
    });

    let file = f.core.data_dir.join("messages.json");
    let backup = file.with_extension("bak");
    std::fs::rename(&file, &backup).unwrap();
    std::fs::create_dir(&file).unwrap();
    let submit = |cx: &mut App| report(cx, "worker", &y, "worker's result".into());
    let notice = |cx: &App| {
        Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .any(|n| n.title == "Worker report received")
    };
    let failed = cx.update(submit);
    assert!(finish(cx, failed).is_err());
    assert!(inbox_of(&y, cx).is_empty());
    assert!(!cx.read(notice));
    assert_eq!(cx.read(|cx| woken(&s, cx)), 0);
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&backup, &file).unwrap();

    let store = Store::open(&f.core).unwrap();
    let to = y.clone();
    let checked = Rc::new(Cell::new(false));
    let observed = checked.clone();
    let _watch = cx.update(|cx| {
        cx.observe(&Activity::global(cx), move |_, cx| {
            if notice(cx) {
                let saved = store.load().unwrap();
                assert_eq!(saved.inboxes[&to].messages[0].text, "worker's result");
                observed.set(true);
            }
        })
    });
    let kept = cx.update(submit);
    finish(cx, kept).unwrap();
    assert_eq!(cx.read(|cx| woken(&s, cx)), 0);
    std::fs::write(go, "").unwrap();
    wait_until(cx, |cx| {
        woken(&s, cx) == 1 && Messages::get(cx).inbox(&y).first().is_some_and(|m| m.read)
    });
    settled(&[&s], cx);
    assert!(checked.get());
    let read: Value = serde_json::from_str(&said_since_woken(&s, cx)).unwrap();
    assert_eq!(
        read["data"]["inbox"],
        json!([{"report": true, "text": "worker's result"}])
    );

    let retry = cx.update(submit);
    finish(cx, retry).unwrap();
    assert_eq!(inbox_of(&y, cx).len(), 1);
    assert_eq!(cx.read(|cx| woken(&s, cx)), 1);
    cx.update(|cx| {
        assert!(!spend(cx, &y, Wake::Message, Mode::Auto));
        assert!(!spend(cx, &y, Wake::Watch, Mode::Ask));
        assert!(spend(cx, &y, Wake::Watch, Mode::Full));
        stop(cx, &s);
        assert!(!spend(cx, &y, Wake::Report, Mode::Ask));
        assert!(!spend(cx, &y, Wake::Watch, Mode::Full));
    });
}

#[gpui::test]
fn finish_report_stays_unread_without_waking_its_conductor(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (conductor, to) = open(&f, "default", "fake: say ready\nfake-wake: say woke", cx);
    let (worker, from) = open(&f, "default", "say ready", cx);

    // An earlier unread report must not make the Finish report wake the conductor.
    let earlier = cx.update(|cx| report(cx, "earlier", &to, "Earlier report".into()));
    finish(cx, earlier).unwrap();
    let dispatched = cx.update(|cx| {
        dispatch(
            cx,
            from.clone(),
            Dispatch {
                conductor: to.clone(),
                ..Dispatch::default()
            },
        )
    });
    finish(cx, dispatched).unwrap();
    let saved = cx.update(|cx| {
        stop_for_finish(cx, &worker);
        let from = from.clone();
        let to = to.clone();
        cx.spawn(async move |cx| {
            save_report(cx, &from, &to, "Stopped".into(), WorkerOutcome::Cancelled).await;
        })
    });
    finish(cx, saved);
    let messages = inbox_of(&to, cx);
    assert_eq!(messages.len(), 2);
    assert!(messages.iter().all(|message| !message.read));
    assert!(report_wake_suppressed(&messages[1]));
    cx.read(|cx| {
        assert!(pending_report(cx, &to));
        assert_eq!(conductor.read(cx).state, State::Idle);
        assert_eq!(woken(&conductor, cx), 0);
    });

    let read_earlier = cx.update(|cx| {
        mark_read(
            cx,
            to.clone(),
            HashMap::from([(messages[0].id.clone(), messages[0].text.len())]),
        )
    });
    finish(cx, read_earlier).unwrap();
    assert!(!cx.read(|cx| pending_report(cx, &to)));
    assert!(!inbox_of(&to, cx)[1].read);

    let ordinary = cx.update(|cx| report(cx, "ordinary", &to, "Normal report".into()));
    finish(cx, ordinary).unwrap();
    wait_until(cx, |cx| woken(&conductor, cx) == 1);
    settled(&[&conductor], cx);
}

#[gpui::test]
fn resuming_a_closed_receiver_wakes_it_for_the_kept_report(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (s, id) = open(
        &f,
        "default",
        "fake: say ready\nfake-wake: query { inbox { text } }",
        cx,
    );
    s.update(cx, |s, cx| s.end(cx));
    group(&["worker", &id], &[&id], cx);
    let kept = cx.update(|cx| report(cx, "worker", &id, "done while away".into()));
    finish(cx, kept).unwrap();
    assert!(!inbox_of(&id, cx)[0].read);

    let resumed = cx.update(|cx| {
        init(cx);
        Session::open(
            Spec::new(&CLAUDE, &f.repo, Kind::Chat),
            Some(id.clone()),
            cx,
        )
    });
    wait_for(cx, Duration::from_secs(60), |cx| woken(&resumed, cx) == 1);
    settled(&[&resumed], cx);
    assert!(said_since_woken(&resumed, cx).contains("done while away"));
    assert!(inbox_of(&id, cx)[0].read);
}

#[gpui::test]
fn a_message_reaches_the_receiver_as_a_tool_result_never_as_prompt_text(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (a, x) = open(&f, "default", "say here", cx);
    let wake = "fake: say ready\nfake-wake: query { inbox { from text } }";
    let (b, y) = open(&f, "default", wake, cx);
    group(&[&x, &y], &[&y], cx);
    turn(&a, &send(&y, "the parser is in, check notes"), cx);
    settled(&[&a, &b], cx);
    assert_eq!(cx.read(|cx| woken(&b, cx)), 1);
    let read: Value = serde_json::from_str(said_since_woken(&b, cx).trim()).unwrap();
    assert_eq!(
        read["data"]["inbox"],
        json!([{"from": x, "text": "the parser is in, check notes"}])
    );
    b.read_with(cx, |s, _| {
        let prompts = s.items.iter().filter_map(|i| match i {
            Item::User(t) => Some(t),
            _ => None,
        });
        assert!(
            prompts.clone().all(|t| !t.contains("parser")),
            "{:?}",
            s.items
        );
    });
    let transcript = std::fs::read_dir(f.dir.path().join("claude-config/projects"))
        .unwrap()
        .flatten()
        .map(|d| d.path().join(format!("{y}.jsonl")))
        .find_map(|p| std::fs::read_to_string(p).ok())
        .unwrap();
    let prompts: Vec<Value> = (transcript.lines())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|l| l["type"] == "user")
        .collect();
    assert!(prompts.iter().any(|p| p["message"]["content"] == WAKE));
    assert!(
        prompts.iter().all(|p| !p.to_string().contains("parser")),
        "{prompts:?}"
    );
    assert_eq!(
        turn(&b, "query { inbox { text } }", cx),
        r#"{"data":{"inbox":[]}} "#,
        "read once returned"
    );
    let all = turn(&b, "query { inbox(all: true) { id read replyTo } }", cx);
    assert!(all.contains(r#""read":true,"replyTo":null"#), "{all}");
}

#[gpui::test]
fn a_message_wakes_a_hibernated_receiver_when_it_resumes(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (s, id) = open(
        &f,
        "default",
        "fake: say ready\nfake-wake: query { inbox { text } }",
        cx,
    );
    s.update(cx, |s, cx| s.set_visible(false, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(30 * 60));
    assert!(s.read_with(cx, |s, _| s.state == State::Ended(session::End::Hibernated)));

    group(&["sender", &id], &[&id], cx);
    let sent = cx.update(|cx| {
        super::send(
            cx,
            "sender",
            &SendAct {
                to: id.clone(),
                text: "Ready while away".into(),
                reply_to: None,
            },
        )
    });
    finish(cx, sent).unwrap();
    assert!(s.read_with(cx, |s, _| s.wake_requested()));
    let resumed = cx.update(|cx| {
        let resumed = Session::open(
            Spec::new(&CLAUDE, &f.repo, Kind::Chat),
            Some(id.clone()),
            cx,
        );
        resumed.update(cx, |resumed, cx| resumed.take_over(&s, cx));
        resumed
    });
    wait_until(cx, |cx| woken(&resumed, cx) == 1);
    settled(&[&resumed], cx);
    assert!(said_since_woken(&resumed, cx).contains("Ready while away"));
}

#[gpui::test]
fn wake_sends_the_fixed_line_only_with_wake_on_and_to_a_busy_one_after_its_turn(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    let (a, x) = open(&f, "default", "say here", cx);
    let (b, y) = open(&f, "default", "fake: say ready\nfake-wake: say woke", cx);
    group(&[&x, &y], &[], cx);
    turn(&a, &send(&y, "one"), cx);
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| woken(&b, cx)), 0);
    assert_eq!(inbox_of(&y, cx).len(), 1);
    cx.update(|cx| set_wake(cx, &y, true));
    b.update(cx, |s, cx| s.prompt("say busy;wait go".into(), cx));
    wait_until(cx, |cx| {
        crate::session::tests::said_from(&b, 0, cx).contains("busy")
    });
    turn(&a, &send(&y, "two"), cx);
    assert_eq!(cx.read(|cx| woken(&b, cx)), 0, "not while it works");
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    settled(&[&a, &b], cx);
    assert_eq!(cx.read(|cx| woken(&b, cx)), 1);
    assert_eq!(said_since_woken(&b, cx), "woke");
    assert_eq!(inbox_of(&y, cx).len(), 2);
    let sent = a.read_with(cx, |s, _| {
        s.items
            .iter()
            .filter(|i| matches!(i, Item::Act(Act::Send(_))))
            .count()
    });
    assert_eq!(sent, 2, "each send is in the sender's feed");
}

#[gpui::test]
fn a_wake_the_agent_never_confirmed_is_retried_until_the_report_is_read(cx: &mut TestAppContext) {
    let f = boot(cx);
    let config = f.dir.path().join("claude-config");
    std::fs::write(config.join("fake.json"), r#"{"mode_ack_wait":"go"}"#).unwrap();
    let (s, id) = open(&f, "edits", "fake: say ready\nfake-wake: say woke", cx);
    group(&["worker", &id], &[&id], cx);
    let kept = cx.update(|cx| report(cx, "worker", &id, "done".into()));
    finish(cx, kept).unwrap();
    wait_until(cx, |_| config.join("mode-ack-pending").exists());
    for _ in 0..2 {
        cx.executor().advance_clock(Duration::from_secs(11));
    }
    wait_until(cx, |cx| {
        let items = &s.read(cx).items;
        items
            .iter()
            .any(|i| matches!(i, Item::Note(t) if t.contains("two attempts")))
    });
    assert_eq!(cx.read(|cx| woken(&s, cx)), 0);
    std::fs::write(config.join("go"), "").unwrap();
    cx.executor().advance_clock(Duration::from_secs(31));
    wait_until(cx, |cx| {
        woken(&s, cx) == 1 && s.read(cx).state == State::Idle
    });
    assert_eq!(said_since_woken(&s, cx), "woke");
}

#[gpui::test]
fn a_wake_for_a_report_the_owner_read_meanwhile_is_skipped(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (s, id) = open(&f, "default", "fake: say ready\nfake-wake: say woke", cx);
    group(&["worker", &id], &[&id], cx);
    s.update(cx, |s, cx| s.prompt("say busy;wait go".into(), cx));
    wait_until(cx, |cx| {
        crate::session::tests::said_from(&s, 0, cx).contains("busy")
    });
    let kept = cx.update(|cx| report(cx, "worker", &id, "done".into()));
    finish(cx, kept).unwrap();
    let m = inbox_of(&id, cx).remove(0);
    let read = cx.update(|cx| mark_read(cx, id.clone(), HashMap::from([(m.id, m.text.len())])));
    finish(cx, read).unwrap();
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    wait_until(cx, |cx| {
        s.read(cx).state == State::Idle && s.read(cx).wake_due.is_none()
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| woken(&s, cx)), 0);
}

#[gpui::test]
fn the_sixth_woken_turn_is_stopped_until_a_user_turn(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (a, x) = open(&f, "default", "fake: say here\nfake-wake: reply ping", cx);
    let (b, y) = open(&f, "default", "fake: say ready\nfake-wake: reply pong", cx);
    group(&[&x, &y], &[&x, &y], cx);
    let held = |s: &Entity<Session>, cx: &App| {
        let notes = s.read(cx).items.iter();
        notes.filter(|i| **i == Item::Note(HELD.into())).count()
    };
    turn(&a, &format!("fake: {}", send(&y, "ping")), cx);
    wait_until(cx, |cx| held(&a, cx) == 1);
    settled(&[&a, &b], cx);
    assert_eq!(
        (cx.read(|cx| woken(&b, cx)), cx.read(|cx| woken(&a, cx))),
        (3, 2)
    );
    turn(&a, &format!("fake: {}", send(&y, "ping")), cx);
    wait_until(cx, |cx| held(&a, cx) == 2);
    settled(&[&a, &b], cx);
    assert_eq!(
        (cx.read(|cx| woken(&b, cx)), cx.read(|cx| woken(&a, cx))),
        (6, 4),
        "a user turn lets five more run"
    );
}

#[gpui::test]
fn always_rules_are_suspended_in_a_woken_turn(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (a, x) = open(&f, "default", "say here", cx);
    let (b, y) = open(&f, "default", "fake: say ready\nfake-wake: ask", cx);
    b.update(cx, |s, cx| s.prompt("ask".into(), cx));
    let id = waiting(&b, 0, cx);
    b.update(cx, |s, cx| s.answer(&id, Answer::Always, cx))
        .unwrap();
    settled(&[&b], cx);
    assert_eq!(asked(&b, "ask", cx), Answer::Always, "the rule holds");
    group(&[&x, &y], &[&y], cx);
    let from = b.read_with(cx, |s, _| s.items.len());
    turn(&a, &send(&y, "go"), cx);
    let id = waiting(&b, from, cx);
    assert!(b.read_with(cx, |s, _| s.items[from..].contains(&Item::Woken)));
    b.update(cx, |s, cx| s.answer(&id, Answer::Once, cx))
        .unwrap();
    settled(&[&a, &b], cx);
    assert_eq!(asked(&b, "ask", cx), Answer::Always, "and holds after it");
}

/// The id of the first waiting ask from `from` on, once there is one.
fn waiting(s: &Entity<Session>, from: usize, cx: &mut TestAppContext) -> String {
    let at = |cx: &App| {
        s.read(cx).items.iter().skip(from).find_map(|it| match it {
            Item::Ask {
                id,
                answer: Answer::Waiting,
                ..
            } => Some(id.clone()),
            _ => None,
        })
    };
    wait_until(cx, |cx| at(cx).is_some());
    cx.read(at).unwrap()
}

/// How the ask of a user turn running `prompt` was answered.
fn asked(s: &Entity<Session>, prompt: &str, cx: &mut TestAppContext) -> Answer {
    let from = s.read_with(cx, |s, _| s.items.len());
    turn(s, prompt, cx);
    s.read_with(cx, |s, _| {
        s.items[from..].iter().find_map(|i| match i {
            Item::Ask { answer, .. } => Some(*answer),
            _ => None,
        })
    })
    .unwrap()
}

#[gpui::test]
fn a_receiver_in_edits_is_woken_asking_and_edits_is_back_after_the_turn(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (a, x) = open(&f, "default", "say here", cx);
    let (b, y) = open(&f, "edits", "fake: say ready\nfake-wake: bash touch y", cx);
    let mode = |cx: &App| b.read(cx).option("mode").map(String::from);
    assert_eq!(cx.read(mode).as_deref(), Some("edits"));
    group(&[&x, &y], &[&y], cx);
    let from = b.read_with(cx, |s, _| s.items.len());
    turn(&a, &send(&y, "go"), cx);
    let id = waiting(&b, from, cx);
    assert_eq!(cx.read(mode).as_deref(), Some("ask"));
    b.update(cx, |s, cx| s.answer(&id, Answer::Once, cx))
        .unwrap();
    settled(&[&a, &b], cx);
    wait_until(cx, |cx| mode(cx).as_deref() == Some("edits"));
    assert_eq!(turn(&b, "fake: model", cx), "default acceptEdits");
    b.read_with(cx, |s, _| {
        let notes = s
            .items
            .iter()
            .filter(|i| matches!(i, Item::Note(_) | Item::Error(_)));
        assert_eq!(notes.count(), 0, "{:?}", s.items);
    });
}

#[gpui::test]
fn back_to_back_woken_turns_both_ask_and_a_model_picked_meanwhile_waits_for_their_end(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    let (a, x) = open(&f, "default", "say here", cx);
    let (b, y) = open(
        &f,
        "edits",
        "fake: say ready\nfake-wake: bash touch y;model",
        cx,
    );
    group(&[&x, &y], &[&y], cx);
    let from = b.read_with(cx, |s, _| s.items.len());
    turn(&a, &send(&y, "one"), cx);
    let first = waiting(&b, from, cx);
    b.update(cx, |s, _| s.set(Setting::Model("haiku".into())))
        .unwrap();
    turn(&a, &send(&y, "two"), cx);
    b.update(cx, |s, cx| s.answer(&first, Answer::Once, cx))
        .unwrap();
    let second = waiting(&b, from, cx);
    b.update(cx, |s, cx| s.answer(&second, Answer::Once, cx))
        .unwrap();
    settled(&[&a, &b], cx);
    let ran = b.read_with(cx, |s, _| {
        let said = s.items[from..]
            .iter()
            .filter(|i| matches!(i, Item::Text(t) if t == "default default"));
        said.count()
    });
    assert_eq!(cx.read(|cx| woken(&b, cx)), 2);
    assert_eq!(ran, 2, "both in default, on the model they began with");
    let now = |cx: &App| {
        let s = b.read(cx);
        (
            s.option("model").map(String::from),
            s.option("mode").map(String::from),
        )
    };
    wait_until(cx, |cx| {
        now(cx) == (Some("haiku".into()), Some("edits".into()))
    });
    assert_eq!(turn(&b, "fake: model", cx), "haiku acceptEdits");
}

#[gpui::test]
fn a_receiver_in_auto_is_woken_in_auto_and_its_actions_are_allowed_at_once(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    f.list(cx);
    let (a, x) = open(&f, "default", "say here", cx);
    let define = json!({"action": "define",
        "args": {"repo": f.repo, "name": "dev", "command": "echo up", "ready": "up"}});
    let first = format!("fake: say ready\nfake-wake: bash touch y;act {define}");
    let (b, y) = open(&f, "auto", &first, cx);
    group(&[&x, &y], &[&y], cx);
    turn(&a, &send(&y, "go"), cx);
    wait_until(cx, |cx| woken(&b, cx) == 1);
    settled(&[&a, &b], cx);
    assert!(said_since_woken(&b, cx).starts_with("ran touch y"));
    b.read_with(cx, |s, _| {
        assert_eq!(s.option("mode"), Some("auto"));
        let at = s.items.iter().position(|i| *i == Item::Woken).unwrap();
        let allowed = s.items[at..].iter().any(|i| {
            matches!(i, Item::Ask { tool, answer: Answer::Auto, .. }
                if tool.kind.as_deref() == Some(crate::proc::DEFINE))
        });
        assert!(allowed, "{:?}", s.items);
    });
    let repo = Path::new(&f.repo);
    assert!(detached_core::processes::get(&f.core, repo, "dev").is_ok());
}

#[gpui::test]
fn two_grouped_sessions_finish_one_change_by_messages_and_one_stop_ends_both(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    let (a, x) = open(
        &f,
        "default",
        "fake: say here\nfake-wake: query { inbox { text } };say done",
        cx,
    );
    let first = "fake: say ready\nfake-wake: write b.txt two;reply b.txt is in";
    let (b, y) = open(&f, "default", first, cx);
    group(&[&x, &y], &[&x, &y], cx);
    let start = send(&y, "a.txt is in, write b.txt");
    turn(&a, &format!("fake: write a.txt one;{start}"), cx);
    wait_until(cx, |cx| woken(&a, cx) == 1);
    settled(&[&a, &b], cx);
    let repo = Path::new(&f.repo);
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "one");
    assert_eq!(std::fs::read_to_string(repo.join("b.txt")).unwrap(), "two");
    assert!(said_since_woken(&b, cx).contains("a.txt is in, write b.txt"));
    let a_said = said_since_woken(&a, cx);
    assert!(
        a_said.contains("b.txt is in") && a_said.ends_with("done"),
        "{a_said}"
    );

    let first = "fake: say ready\nfake-wake: say on it;wait never";
    let (c, z) = open(&f, "default", first, cx);
    cx.update(|cx| {
        join(cx, &z, Some("Group 1".into()));
        set_wake(cx, &z, true);
    });
    a.update(cx, |s, cx| {
        s.prompt(format!("fake: {};wait never", send(&z, "start")), cx)
    });
    wait_until(cx, |cx| {
        c.read(cx)
            .items
            .iter()
            .any(|i| matches!(i, Item::Text(t) if t == "on it"))
    });
    cx.update(|cx| super::stop(cx, &a));
    settled(&[&a, &b, &c], cx);
    for s in [&a, &c] {
        let stop = s.read_with(cx, |s, _| {
            s.items.iter().rev().find_map(|i| match i {
                Item::End { stop, .. } => Some(*stop),
                _ => None,
            })
        });
        assert_eq!(stop, Some(Some(StopReason::Cancelled)));
    }
    let late = cx.update(|cx| {
        super::send(
            cx,
            &x,
            &SendAct {
                to: z.clone(),
                text: "late".into(),
                reply_to: None,
            },
        )
    });
    finish(cx, late).unwrap();
    assert_eq!(cx.read(|cx| woken(&c, cx)), 1, "no woken turn after a Stop");
    assert!(c.read_with(cx, |s, _| s.items.contains(&Item::Note(HELD.into()))));
}

#[gpui::test]
fn a_process_becoming_ready_puts_one_message_into_the_watcher_s_inbox(cx: &mut TestAppContext) {
    use detached_core::processes::{self, Agents, Definition};
    let f = boot(cx);
    f.list(cx);
    let (chat, watcher) = open(&f, "auto", "fake: say ready\nfake-wake: say awake", cx);
    let command = if cfg!(windows) {
        "powershell -NoProfile -Command \"while (-not (Test-Path go)) { Start-Sleep -Milliseconds 50 }; Write-Output listening; Write-Output listening; Start-Sleep -Seconds 30\""
    } else {
        "while [ ! -f go ]; do sleep 0.05; done; echo listening; echo listening; sleep 30"
    };
    let def = Definition {
        name: "dev".into(),
        command: command.into(),
        ready: Some("listening".into()),
        agents: Agents::Read,
        ..Default::default()
    };
    processes::save(&f.core, Path::new(&f.repo), &def).unwrap();
    let w = |process: Option<&str>| WatchAct {
        repo: Some(f.repo.clone()),
        process: process.map(String::from),
        ..WatchAct::default()
    };
    let refused = cx.update(|cx| watch(cx, &watcher, &Identity::owner(), &w(Some("dev"))));
    assert!(refused.unwrap_err().to_string().contains("does not run"));
    let started = cx.update(|cx| proc::start(cx, &f.repo, "dev", false));
    cx.foreground_executor().block_test(started).unwrap();
    cx.update(|cx| watch(cx, &watcher, &Identity::owner(), &w(Some("dev"))))
        .unwrap();
    cx.run_until_parked();
    assert!(inbox_of(&watcher, cx).is_empty());
    cx.read(|cx| {
        let active: Vec<_> = Messages::get(cx).watches().collect();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].watcher, watcher);
        assert_eq!(active[0].target, "process: dev");
    });
    cx.update(|cx| {
        for _ in 0..CAP {
            assert!(spend(cx, &watcher, Wake::Message, Mode::Auto));
        }
    });
    std::fs::write(Path::new(&f.repo).join("go"), "").unwrap();
    wait_until(cx, |cx| !Messages::get(cx).inbox(&watcher).is_empty());
    wait_until(cx, |cx| {
        woken(&chat, cx) == 1 && chat.read(cx).state == State::Idle
    });
    assert!(cx.read(|cx| Messages::get(cx).watches().next().is_none()));
    assert!(cx.read(|cx| Messages::get(cx).saved.wake.contains(&watcher)));
    let stopped = cx.update(|cx| proc::stop(cx, &f.repo, "dev", false));
    cx.foreground_executor().block_test(stopped).unwrap();
    cx.run_until_parked();
    let got = inbox_of(&watcher, cx);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].from, DETACHED);
    assert!(got[0].text.ends_with("is ready."), "{}", got[0].text);
}

#[gpui::test]
fn watching_a_process_without_a_ready_pattern_says_so_at_once_and_watches_its_exit(
    cx: &mut TestAppContext,
) {
    use detached_core::processes::{self, Agents, Definition};
    let f = boot(cx);
    f.list(cx);
    let (chat, watcher) = open(&f, "auto", "fake: say ready\nfake-wake: say awake", cx);
    let command = if cfg!(windows) {
        "powershell -NoProfile -Command \"while (-not (Test-Path stop-plain)) { Start-Sleep -Milliseconds 50 }; exit 2\""
    } else {
        "while [ ! -f stop-plain ]; do sleep 0.05; done; exit 2"
    };
    processes::save(
        &f.core,
        Path::new(&f.repo),
        &Definition {
            name: "plain".into(),
            command: command.into(),
            ready: None,
            agents: Agents::Read,
            ..Default::default()
        },
    )
    .unwrap();
    processes::save(
        &f.core,
        Path::new(&f.repo),
        &Definition {
            name: "with-ready".into(),
            command: command.into(),
            ready: Some("up".into()),
            agents: Agents::Read,
            ..Default::default()
        },
    )
    .unwrap();
    let started = cx.update(|cx| proc::start(cx, &f.repo, "plain", false));
    cx.foreground_executor().block_test(started).unwrap();

    let q = format!(
        r#"{{ repo(path: {:?}) {{ processes {{ name state ready }} }} }}"#,
        f.repo
    );
    let read = cx.update(|cx| crate::host::query(cx, &Identity::owner(), &q));
    let out = finish(cx, read).unwrap();
    let procs = out["data"]["repo"]["processes"].as_array().unwrap();
    let plain = procs.iter().find(|p| p["name"] == "plain").unwrap();
    let with_ready = procs.iter().find(|p| p["name"] == "with-ready").unwrap();
    assert_eq!(plain["state"], "RUNNING");
    assert!(plain["ready"].is_null(), "{plain}");
    assert_eq!(with_ready["ready"], json!(false), "{with_ready}");

    let w = WatchAct {
        repo: Some(f.repo.clone()),
        process: Some("plain".into()),
        ..WatchAct::default()
    };
    let reply = cx
        .update(|cx| watch(cx, &watcher, &Identity::owner(), &w))
        .unwrap();
    assert!(
        reply.contains("no `ready` pattern") && reply.contains("exit"),
        "{reply}"
    );
    cx.run_until_parked();
    assert!(inbox_of(&watcher, cx).is_empty());
    assert_eq!(cx.read(|cx| Messages::get(cx).watches().count()), 1);

    std::fs::write(Path::new(&f.repo).join("stop-plain"), "").unwrap();
    wait_until(cx, |cx| !Messages::get(cx).inbox(&watcher).is_empty());
    wait_until(cx, |cx| {
        woken(&chat, cx) == 1 && chat.read(cx).state == State::Idle
    });
    assert!(cx.read(|cx| Messages::get(cx).watches().next().is_none()));
    let got = inbox_of(&watcher, cx);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].from, DETACHED);
    assert!(
        got[0].text.ends_with("exited with code 2."),
        "{}",
        got[0].text
    );
}

#[gpui::test]
fn an_agent_hears_after_a_restart_that_its_process_is_no_longer_watched(cx: &mut TestAppContext) {
    let f = boot_on(cx, &claude::fake(), &[], &CLAUDE, |core| {
        let watched = detached_core::inbox::Watched {
            watcher: "w".into(),
            workspace: String::new(),
            repo: "/gone/app".into(),
            name: "app".into(),
            process: Some("dev".into()),
            pipeline: None,
            since: 1,
            from: None,
            active: vec![],
        };
        let saved = Saved {
            watches: [(5, watched)].into(),
            ..Saved::default()
        };
        Store::open(core).unwrap().save(&saved).unwrap();
    });
    wait_until(cx, |cx| !Messages::get(cx).inbox("w").is_empty());
    let got = inbox_of("w", cx);
    assert!(
        got[0].text.contains("dev in app is no longer watched"),
        "{got:?}"
    );
    assert_eq!(got.len(), 1);
    assert!(
        Store::open(&f.core)
            .unwrap()
            .load()
            .unwrap()
            .watches
            .is_empty()
    );
}

#[gpui::test]
fn a_pipeline_ending_after_the_watch_puts_one_message_into_the_watcher_s_inbox(
    cx: &mut TestAppContext,
) {
    use detached_core::git::runner::{Kind as Git, out};

    let (_dir, forge, a, _) = crate::host::tests::boot(cx);
    let env = cx.read(|cx| crate::core(cx).env());
    for args in [
        &["update-ref", "refs/remotes/origin/main", "HEAD"][..],
        &["branch", "-q", "--set-upstream-to=origin/main"][..],
    ] {
        out(&env, Path::new(&a), args, Git::Write).unwrap();
    }
    cx.update(|cx| crate::invalidate::status(cx, &a).detach());
    wait_until(cx, |cx| {
        crate::repo::Repo::get(cx, &a)
            .and_then(crate::repo::Repo::status)
            .is_some_and(|s| s.upstream.as_deref() == Some("origin/main"))
    });
    let sha = cx.read(|cx| crate::repo::Repo::get(cx, &a).unwrap().status.clone());
    let sha = match sha {
        Some(Ok(s)) => s.head.unwrap_or_default(),
        _ => String::new(),
    };
    let pipeline = |id, status| Seeded {
        id,
        r#ref: "main".into(),
        sha: sha.clone(),
        status,
        jobs: vec![],
        source: None,
    };
    let seed = |pipelines| Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: Forge::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![],
            pipelines,
            issues: vec![],
            git: None,
        }],
    };
    // A view loaded the branch's pipelines before: the newest of them has ended.
    forge.reset(seed(vec![pipeline(6, Status::Success)]));
    let held = cx.update(|cx| {
        let scope = crate::workspace::Workspace::get(cx).scope().clone();
        Interest::new(forge::pipelines(cx, scope, &a, None, false, None), cx)
    });
    wait_until(cx, |cx| held.loaded(cx).is_some_and(|r| r.value.is_some()));
    let w = WatchAct {
        repo: Some(a.clone()),
        ..WatchAct::default()
    };
    let tick = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_secs(10));
        wait_until(cx, |cx| !held.read(cx).loading());
    };
    cx.update(|cx| watch(cx, "w", &Identity::owner(), &w))
        .unwrap();
    cx.read(|cx| {
        let active: Vec<_> = Messages::get(cx).watches().collect();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].watcher, "w");
        assert_eq!(active[0].target, "pipeline");
    });
    tick(cx);
    assert!(inbox_of("w", cx).is_empty(), "the pipeline that had ended");
    // The app quits, and the new pipeline comes and ends before it starts again.
    let store = Store::open(&cx.read(|cx| crate::core(cx).clone())).unwrap();
    wait_until(cx, |_| {
        let watches = store.load().unwrap().watches;
        watches.values().any(|w| w.from == Some(7))
    });
    let restart = |cx: &mut TestAppContext| {
        let saved = store.load().unwrap().watches;
        cx.update(|cx| {
            Messages::global(cx).update(cx, |m, _| {
                m.watches.clear();
                m.local.watches.clear();
            });
            super::watch::restore(cx, saved);
        });
    };
    let wait_held = |loads, cx: &mut TestAppContext| {
        wait_until(cx, |cx| {
            held.read(cx).loads() > loads && !held.read(cx).loading()
        });
    };
    let loads = cx.read(|cx| held.read(cx).loads());
    restart(cx);
    wait_held(loads, cx);
    cx.read(|cx| assert_eq!(Messages::get(cx).watches().count(), 1));
    forge.reset(seed(vec![
        pipeline(7, Status::Running),
        pipeline(6, Status::Success),
    ]));
    tick(cx);
    assert!(inbox_of("w", cx).is_empty(), "the new one runs");
    let exact = WatchAct {
        pipeline: Some("7".into()),
        ..w.clone()
    };
    cx.update(|cx| watch(cx, "exact", &Identity::owner(), &exact))
        .unwrap();
    wait_until(cx, |cx| {
        Messages::get(cx).saved.wake.contains("exact") && !held.read(cx).loading()
    });
    let outage = || {
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![],
        })
    };
    outage();
    tick(cx);
    assert!(cx.read(|cx| held.read(cx).error.is_some()));
    assert!(inbox_of("exact", cx).is_empty());
    forge.reset(seed(vec![
        pipeline(8, Status::Success),
        pipeline(7, Status::Running),
    ]));
    tick(cx);
    wait_until(cx, |cx| !Messages::get(cx).inbox("w").is_empty());
    assert_eq!(
        inbox_of("w", cx)[0].text,
        "Pipeline 8 on main in a: success."
    );
    assert!(inbox_of("exact", cx).is_empty());
    wait_until(cx, |_| store.load().unwrap().watches.len() == 1);
    // One that runs is waited for however long it takes.
    cx.update(|cx| clock::sleep(cx, Duration::from_secs(3 * 3600)));
    tick(cx);
    assert!(inbox_of("exact", cx).is_empty());
    restart(cx);
    forge.reset(seed(vec![
        pipeline(8, Status::Success),
        pipeline(7, Status::Success),
    ]));
    tick(cx);
    wait_until(cx, |cx| !Messages::get(cx).inbox("exact").is_empty());
    let got = inbox_of("exact", cx);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].text, "Pipeline 7 on main in a: success.");

    let loads = cx.read(|cx| held.read(cx).loads());
    cx.update(|cx| watch(cx, "late", &Identity::owner(), &w))
        .unwrap();
    wait_held(loads, cx);
    tick(cx);
    cx.update(|cx| clock::sleep(cx, Duration::from_secs(3500)));
    tick(cx);
    assert!(inbox_of("late", cx).is_empty());
    cx.update(|cx| clock::sleep(cx, Duration::from_secs(101)));
    tick(cx);
    wait_until(cx, |cx| !Messages::get(cx).inbox("late").is_empty());
    assert_eq!(
        inbox_of("late", cx)[0].text,
        "No new pipeline came in a within an hour, so it is no longer watched."
    );
    wait_until(cx, |_| store.load().unwrap().watches.is_empty());

    outage();
    let exact_res = cx.update(|cx| {
        let scope = crate::workspace::Workspace::get(cx).scope().clone();
        forge::pipelines(cx, scope, &a, None, true, None)
    });
    cx.update(|cx| watch(cx, "failed", &Identity::owner(), &exact))
        .unwrap();
    wait_until(cx, |cx| {
        exact_res.read(cx).error.is_some() && !exact_res.read(cx).loading()
    });
    let loads = cx.read(|cx| exact_res.read(cx).loads());
    cx.executor().advance_clock(Duration::from_secs(10));
    wait_until(cx, |cx| {
        exact_res.read(cx).loads() > loads && !exact_res.read(cx).loading()
    });
    assert!(inbox_of("failed", cx).is_empty());
    cx.executor().advance_clock(Duration::from_secs(10));
    wait_until(cx, |cx| !Messages::get(cx).inbox("failed").is_empty());
    assert!(
        inbox_of("failed", cx)[0]
            .text
            .contains("pipelines did not load")
    );
    assert!(cx.read(|cx| Messages::get(cx).watches().next().is_none()));
}

#[gpui::test]
fn a_woken_turn_that_reports_another_mode_than_asking_is_stopped(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (a, x) = open(&f, "default", "say here", cx);
    let (b, y) = open(
        &f,
        "edits",
        "fake: say ready\nfake-wake: say started;wait never",
        cx,
    );
    group(&[&x, &y], &[&y], cx);
    turn(&a, &send(&y, "go"), cx);
    wait_until(cx, |cx| {
        b.read(cx)
            .items
            .iter()
            .any(|i| matches!(i, Item::Text(t) if t == "started"))
    });
    b.update(cx, |s, cx| {
        s.update(detached_core::backend::Update::Mode("auto".into()), cx)
    });
    settled(&[&a, &b], cx);
    b.read_with(cx, |s, _| {
        let note = Item::Note("The woken turn stopped when the agent reported mode auto.".into());
        assert!(s.items.contains(&note), "{:?}", s.items);
        let last = s.items.iter().rev().find_map(|i| match i {
            Item::End { stop, .. } => Some(*stop),
            _ => None,
        });
        assert_eq!(last, Some(Some(StopReason::Cancelled)));
    });
}

#[gpui::test]
fn a_claude_receiver_in_full_is_woken_in_full(cx: &mut TestAppContext) {
    let f = boot(cx);
    detached_core::council::marks::mark_repo(&f.core, &f.repo).unwrap();
    let (a, x) = open(&f, "default", "say here", cx);
    let (b, y) = open(&f, "full", "fake: say ready\nfake-wake: bash touch y", cx);
    let mode = |cx: &App| b.read(cx).option("mode").map(String::from);
    assert_eq!(cx.read(mode).as_deref(), Some("full"));
    group(&[&x, &y], &[&y], cx);
    turn(&a, &send(&y, "go"), cx);
    wait_until(cx, |cx| woken(&b, cx) == 1);
    settled(&[&a, &b], cx);
    assert!(said_since_woken(&b, cx).starts_with("ran touch y"));
    assert_eq!(cx.read(mode).as_deref(), Some("full"));
}

/// A Codex chat in `mode`, on the fake app server, after its first turn; with its id.
fn codex_receiver(f: &Fixture, mode: Mode, cx: &mut TestAppContext) -> (Entity<Session>, String) {
    use detached_core::adapters::{BLOCK, CODEX, Config};
    let home = f.core.data_dir.join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    {
        let mut env = f.core.env.write().unwrap();
        env.vars.retain(|(name, _)| name != "CODEX_HOME");
        env.vars
            .push(("CODEX_HOME".into(), home.display().to_string()));
    }
    let fake = detached_core::testutil::codex::fake();
    let config = Config {
        cli: [
            (CLAUDE.id.into(), claude::fake().display().to_string()),
            (CODEX.id.into(), fake.display().to_string()),
        ]
        .into(),
        codex: true,
        ..Config::default()
    };
    f.core.set_block(BLOCK, config).unwrap();
    let mut spec = Spec::new(&CODEX, &f.repo, Kind::Chat);
    spec.mode = mode.as_str().into();
    let b = cx.update(|cx| Session::open(spec, None, cx));
    wait_for(cx, Duration::from_secs(60), |cx| {
        b.read(cx).state == State::Idle
    });
    turn(&b, "say ready", cx);
    let y = b.read_with(cx, |s, _| s.id.clone().unwrap());
    (b, y)
}

#[gpui::test]
fn a_codex_receiver_is_woken_read_only_and_its_mode_is_back_after_the_turn(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    let (a, x) = open(&f, "default", "say here", cx);
    let (b, y) = codex_receiver(&f, Mode::Edits, cx);
    group(&[&x, &y], &[&y], cx);
    let report = cx.update(|cx| report(cx, &x, &y, "the result".into()));
    finish(cx, report).unwrap();
    wait_until(cx, |cx| woken(&b, cx) == 1);
    settled(&[&a, &b], cx);
    assert_eq!(said_since_woken(&b, cx), "gpt-5.5-mini medium readOnly");
    let mode = |cx: &App| b.read(cx).option("mode").map(String::from);
    wait_until(cx, |cx| mode(cx).as_deref() == Some("edits"));
    b.read_with(cx, |s, _| {
        let notes = s
            .items
            .iter()
            .filter(|i| matches!(i, Item::Note(_) | Item::Error(_)));
        assert_eq!(notes.count(), 0, "{:?}", s.items);
    });

    let home = f.core.data_dir.join("codex-home");
    std::fs::write(home.join("refuse-setting"), "").unwrap();
    turn(&a, &send(&y, "again"), cx);
    wait_until(cx, |cx| {
        b.read(cx)
            .items
            .iter()
            .any(|i| matches!(i, Item::Error(e) if e.contains("could not set its mode")))
    });
    assert_eq!(cx.read(|cx| woken(&b, cx)), 1);
    assert_eq!(cx.read(mode).as_deref(), Some("edits"));
}

#[gpui::test]
fn a_codex_receiver_in_auto_is_woken_in_auto(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (b, y) = codex_receiver(&f, Mode::Auto, cx);
    group(&["worker", &y], &[&y], cx);
    let report = cx.update(|cx| report(cx, "worker", &y, "the result".into()));
    finish(cx, report).unwrap();
    wait_until(cx, |cx| woken(&b, cx) == 1);
    settled(&[&b], cx);
    assert_eq!(
        said_since_woken(&b, cx),
        "gpt-5.5-mini medium workspaceWrite"
    );
    assert_eq!(
        b.read_with(cx, |s, _| s.option("mode").map(String::from))
            .as_deref(),
        Some("auto")
    );
}

#[gpui::test]
fn a_missing_wake_ack_retries_once_then_leaves_the_message_pending_and_the_session_usable(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::{BLOCK, CODEX, Config};
    let f = boot(cx);
    let fake = detached_acp::testutil::fake();
    detached_acp::testutil::install_as(&f.core, CODEX.adapter().unwrap(), &fake, "2.6.0");
    let mut config: Config = f.core.get_settings().block(BLOCK).unwrap_or_default();
    config
        .cli
        .insert(CODEX.id.into(), fake.display().to_string());
    config.codex = true;
    config.codex_acp = true;
    f.core.set_block(BLOCK, config).unwrap();
    let mut spec = Spec::new(&CODEX, &f.repo, Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let b = cx.update(|cx| Session::open(spec, None, cx));
    wait_for(cx, Duration::from_secs(60), |cx| {
        b.read(cx).state != State::Starting
    });
    assert_eq!(b.read_with(cx, |s, _| s.state.clone()), State::Idle);
    // The agent runs in Auto while the owner's pick is Ask, so the wake has to switch.
    b.update(cx, |s, _| s.spec.mode = Mode::Ask.as_str().into());
    let y = b.read_with(cx, |s, _| s.id.clone().unwrap());
    group(&["sender", &y], &[&y], cx);
    let hold = Path::new(&f.repo).join("hold-config");
    std::fs::write(&hold, "").unwrap();
    let report = cx.update(|cx| report(cx, "sender", &y, "the result".into()));
    finish(cx, report).unwrap();
    wait_until(cx, |_| !hold.exists());
    b.update(cx, |s, cx| s.prompt("my next prompt".into(), cx));
    assert_eq!(cx.read(|cx| woken(&b, cx)), 0);
    std::fs::write(&hold, "").unwrap();
    cx.executor().advance_clock(Duration::from_secs(11));
    wait_until(cx, |_| !hold.exists());
    assert_eq!(cx.read(|cx| woken(&b, cx)), 0);
    cx.executor().advance_clock(Duration::from_secs(11));
    wait_until(cx, |cx| b.read(cx).state == State::Idle);
    assert_eq!(cx.read(|cx| woken(&b, cx)), 0);
    let back = |s: &Session, _: &App| crate::session::tests::returned(s) == ["my next prompt"];
    assert!(b.read_with(cx, back));
    assert!(
        inbox_of(&y, cx)
            .iter()
            .any(|m| !m.read && m.text == "the result")
    );
    assert!(b.read_with(cx, |s, _| {
        s.items
            .iter()
            .any(|i| matches!(i, Item::Note(t) if t.contains("two attempts")))
    }));
    assert_eq!(
        turn(&b, "acp: say still here\nacp-wake: say awake", cx),
        "still here"
    );

    std::fs::write(&hold, "").unwrap();
    let kept = cx.update(|cx| report_as(cx, "sender", &y, "next report".into(), "done".into()));
    finish(cx, kept).unwrap();
    wait_until(cx, |_| !hold.exists());
    cx.executor().advance_clock(Duration::from_secs(11));
    wait_until(cx, |cx| {
        woken(&b, cx) == 1 && b.read(cx).state == State::Idle
    });
}

#[gpui::test]
fn an_antigravity_receiver_wakes_asking_from_edits_and_in_auto_from_auto(cx: &mut TestAppContext) {
    use detached_core::adapters::{ANTIGRAVITY, BLOCK, Config};
    let f = boot(cx);
    let fake = detached_acp::testutil::fake();
    let mut config: Config = f.core.get_settings().block(BLOCK).unwrap_or_default();
    config
        .cli
        .insert(ANTIGRAVITY.id.into(), fake.display().to_string());
    config.antigravity = true;
    f.core.set_block(BLOCK, config).unwrap();
    for (mode, woken_in) in [("edits", "default"), ("auto", "auto")] {
        let mut spec = Spec::new(&ANTIGRAVITY, &f.repo, Kind::Chat);
        spec.mode = mode.into();
        let s = cx.update(|cx| Session::open(spec, None, cx));
        wait_for(cx, Duration::from_secs(60), |cx| {
            s.read(cx).state == State::Idle
        });
        turn(&s, "acp: say ready\nacp-wake: model", cx);
        let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
        let worker = format!("worker-{mode}");
        group(&[&worker, &id], &[&id], cx);
        let kept = cx.update(|cx| report(cx, &worker, &id, "the result".into()));
        finish(cx, kept).unwrap();
        wait_until(cx, |cx| woken(&s, cx) == 1);
        settled(&[&s], cx);
        assert_eq!(
            said_since_woken(&s, cx),
            format!("gemini-4-neon {woken_in}")
        );
        wait_until(cx, |cx| s.read(cx).option("mode") == Some(mode));
    }
}

#[gpui::test]
fn startup_reports_an_interrupted_worker_once(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let saved = cx.update(|cx| {
        dispatch(
            cx,
            "worker".into(),
            Dispatch {
                conductor: "conductor".into(),
                checkout: "/tree".into(),
                brief: "finish the fix".into(),
                ..Dispatch::default()
            },
        )
    });
    finish(cx, saved).unwrap();
    cx.update(init);
    wait_until(cx, |cx| !Messages::get(cx).inbox("conductor").is_empty());
    let first = inbox_of("conductor", cx);
    assert_eq!(first.len(), 1);
    let m = &first[0];
    assert!(m.report && !m.read && m.from == "worker");
    for text in ["interrupted", "worker", "/tree", "finish the fix"] {
        assert!(m.text.contains(text));
    }
    cx.update(init);
    wait_until(cx, |cx| Messages::global(cx).read(cx).loaded);
    assert_eq!(inbox_of("conductor", cx), first);
    assert!(cx.read(|cx| Messages::get(cx).saved.dispatches.is_empty()));
}

#[gpui::test]
fn a_failed_wake_retries_an_unread_report_under_the_group_cap(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (s, id) = open(
        &f,
        "auto",
        "fake: say ready\nfake-wake: fail unavailable",
        cx,
    );
    group(&[&id], &[&id], cx);
    wait_until(cx, |cx| Messages::get(cx).saved.wake.contains(&id));
    cx.update(|cx| {
        for _ in 1..CAP {
            assert!(spend(cx, &id, Wake::Message, Mode::Auto));
        }
    });
    let saved = cx.update(|cx| report(cx, "worker", &id, "done".into()));
    finish(cx, saved).unwrap();
    wait_until(cx, |cx| s.read(cx).items.contains(&Item::Note(HELD.into())));
    assert_eq!(cx.read(|cx| woken(&s, cx)), 2);
    assert!(!inbox_of(&id, cx)[0].read);
}

#[gpui::test]
fn a_limited_wake_waits_for_reset_before_retrying_the_unread_report(cx: &mut TestAppContext) {
    let f = boot(cx);
    let reset = cx.read(clock::now) / 1000 + 600;
    let first = format!(
        "fake: say ready\nfake-wake: first limited limited-until {reset}; query {{ inbox {{ text }} }}"
    );
    let (s, id) = open(&f, "auto", &first, cx);
    group(&[&id], &[&id], cx);
    let saved = cx.update(|cx| report(cx, "worker", &id, "done".into()));
    finish(cx, saved).unwrap();
    wait_until(cx, |cx| {
        s.read(cx).state == State::Idle && s.read(cx).busy()
    });
    assert_eq!(cx.read(|cx| woken(&s, cx)), 1);
    assert!(!inbox_of(&id, cx)[0].read);
    clock::pass(cx, Duration::from_secs(600));
    wait_until(cx, |cx| {
        Messages::get(cx).inbox(&id).first().is_some_and(|m| m.read)
    });
    assert_eq!(cx.read(|cx| woken(&s, cx)), 2);
}

#[gpui::test]
fn a_woken_turn_failed_by_the_api_gives_its_wake_back_and_is_woken_again(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (a, x) = open(&f, "default", "fake: say here", cx);
    let wake =
        "fake-wake: first once api-error 529 API Error: Overloaded; query { inbox { text } }";
    let (b, y) = open(&f, "default", &format!("fake: say ready\n{wake}"), cx);
    group(&[&x, &y], &[&y], cx);
    let spent = |cx: &App| {
        let m = Messages::global(cx).read(cx);
        m.woken.values().map(|b| b.turns).sum::<u32>()
    };
    turn(&a, &format!("fake: {}", send(&y, "ping")), cx);
    wait_until(cx, |cx| {
        let mut notes = b.read(cx).items.iter();
        notes.any(|i| matches!(i, Item::Note(n) if n.contains("tried again")))
    });
    assert_eq!((cx.read(|cx| woken(&b, cx)), cx.read(spent)), (1, 0));
    assert!(!inbox_of(&y, cx)[0].read);
    crate::clock::pass(cx, Duration::from_secs(30));
    wait_until(cx, |cx| {
        Messages::get(cx).inbox(&y).first().is_some_and(|m| m.read)
    });
    settled(&[&a, &b], cx);
    assert_eq!((cx.read(|cx| woken(&b, cx)), cx.read(spent)), (2, 1));
}

#[gpui::test]
fn mark_read_prunes_oldest_read_messages_past_100_and_never_prunes_unread(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let read_total = detached_core::inbox::READ_CAP + 15;
    let seed = cx.update(|cx| {
        write(
            cx,
            move |saved| {
                let inbox = Arc::make_mut(saved.inboxes.entry("chat-1".into()).or_default());
                for i in 0..read_total {
                    inbox.messages.push(Message {
                        id: format!("r-{i}"),
                        from: "worker".into(),
                        text: "ok".into(),
                        reply_to: None,
                        read: false,
                        read_bytes: 0,
                        report: false,
                        worker: None,
                        at: None,
                    });
                }
                for i in 0..5 {
                    inbox.messages.push(Message {
                        id: format!("u-{i}"),
                        from: "worker".into(),
                        text: "unread".into(),
                        reply_to: None,
                        read: false,
                        read_bytes: 0,
                        report: false,
                        worker: None,
                        at: None,
                    });
                }
                Ok(true)
            },
            None,
        )
    });
    finish(cx, seed).unwrap();

    let reads: HashMap<String, usize> = (0..read_total).map(|i| (format!("r-{i}"), 2)).collect();
    let done = cx.update(|cx| mark_read(cx, "chat-1".into(), reads));
    finish(cx, done).unwrap();

    let kept = inbox_of("chat-1", cx);
    let read_ids: Vec<&str> = kept
        .iter()
        .filter(|m| m.read)
        .map(|m| m.id.as_str())
        .collect();
    let unread_ids: Vec<&str> = kept
        .iter()
        .filter(|m| !m.read)
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(read_ids.len(), detached_core::inbox::READ_CAP);
    assert_eq!(read_ids.first().copied(), Some("r-15"));
    assert_eq!(unread_ids, ["u-0", "u-1", "u-2", "u-3", "u-4"]);

    let on_disk = Store::open(&cx.read(|cx| crate::core(cx).clone()))
        .unwrap()
        .load()
        .unwrap();
    assert_eq!(on_disk.inboxes["chat-1"].messages, kept);
}

#[gpui::test]
fn record_activity_debounces_disk_writes_until_timer_fires(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let started = cx.update(|cx| {
        dispatch(
            cx,
            "w1".into(),
            Dispatch {
                conductor: "c1".into(),
                checkout: "/repo".into(),
                brief: "task".into(),
                ..Dispatch::default()
            },
        )
    });
    finish(cx, started).unwrap();

    let disk_title = |cx: &TestAppContext| {
        Store::open(&cx.read(|cx| crate::core(cx).clone()))
            .unwrap()
            .load()
            .unwrap()
            .dispatches["w1"]
            .activity
            .as_ref()
            .map(|a| a.title.clone())
    };

    let first = cx.update(|cx| record_activity(cx, "w1".into(), "step 1".into()));
    finish(cx, first).unwrap();
    assert_eq!(
        cx.read(|cx| dispatch_info(cx, "w1")
            .and_then(|d| d.activity)
            .map(|a| a.title)),
        Some("step 1".into())
    );
    assert_eq!(disk_title(cx), None);

    cx.executor().advance_clock(ACTIVITY_DEBOUNCE / 2);
    let second = cx.update(|cx| record_activity(cx, "w1".into(), "step 2".into()));
    finish(cx, second).unwrap();
    assert_eq!(
        cx.read(|cx| dispatch_info(cx, "w1")
            .and_then(|d| d.activity)
            .map(|a| a.title)),
        Some("step 2".into())
    );
    assert_eq!(disk_title(cx), None);

    cx.executor().advance_clock(ACTIVITY_DEBOUNCE);
    wait_until(cx, |cx| {
        Store::open(crate::core(cx))
            .unwrap()
            .load()
            .unwrap()
            .dispatches["w1"]
            .activity
            .as_ref()
            .is_some_and(|a| a.title == "step 2")
    });

    // A regular write saves any pending debounced activity immediately.
    let third = cx.update(|cx| record_activity(cx, "w1".into(), "step 3".into()));
    finish(cx, third).unwrap();
    assert_eq!(disk_title(cx), Some("step 2".into()));
    let regular = cx.update(|cx| action(cx, "c1", MessageAction::Wake(false)));
    finish(cx, regular).unwrap();
    assert_eq!(disk_title(cx), Some("step 3".into()));
}

#[gpui::test]
fn a_finished_worker_leaves_its_group(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    for w in ["w1", "w2"] {
        let started = cx.update(|cx| {
            dispatch(
                cx,
                w.into(),
                Dispatch {
                    conductor: "conductor".into(),
                    checkout: "/repo".into(),
                    brief: format!("task {w}"),
                    ..Dispatch::default()
                },
            )
        });
        finish(cx, started).unwrap();
    }
    cx.read(|cx| {
        assert_eq!(
            Messages::get(cx).group("conductor").unwrap().members,
            ["conductor", "w1", "w2"]
        );
    });

    let done = cx.update(|cx| {
        cx.spawn(async move |cx| {
            save_report(
                cx,
                "w1",
                "conductor",
                "w1 done".into(),
                WorkerOutcome::Completed,
            )
            .await;
        })
    });
    finish(cx, done);
    cx.read(|cx| {
        assert!(Messages::get(cx).group("w1").is_none());
        assert_eq!(
            Messages::get(cx).group("conductor").unwrap().members,
            ["conductor", "w2"]
        );
    });

    let done = cx.update(|cx| {
        cx.spawn(async move |cx| {
            save_report(
                cx,
                "w2",
                "conductor",
                "w2 done".into(),
                WorkerOutcome::Completed,
            )
            .await;
        })
    });
    finish(cx, done);
    cx.read(|cx| {
        assert!(Messages::get(cx).group("w2").is_none());
        assert_eq!(
            Messages::get(cx).group("conductor").unwrap().members,
            ["conductor"]
        );
    });

    let gone = cx.update(|cx| forget(cx, "conductor".into()));
    finish(cx, gone).unwrap();
    assert!(cx.read(|cx| Messages::get(cx).saved.groups.is_empty()));
    let on_disk = Store::open(&cx.read(|cx| crate::core(cx).clone()))
        .unwrap()
        .load()
        .unwrap();
    assert!(on_disk.groups.is_empty());
}

#[gpui::test]
fn an_archived_session_removes_its_group(cx: &mut TestAppContext) {
    use crate::calls::{EditSession, Scope};
    use detached_core::sessions;

    let f = boot(cx);
    f.list(cx);
    let ws = cx.read(|cx| Workspace::get(cx).id().unwrap().to_string());
    let (_, set) = sessions::new_mission(&f.core, Some(&ws)).unwrap();
    cx.update(|cx| crate::workset::publish(&ScopeId::local(ws.clone()), Some(&set), cx));
    let spec = Spec::new(&CLAUDE, &f.repo, Kind::Chat);
    let chat = cx.update(|cx| {
        Session::open_in_workset(spec, None, vec![], (ws.clone(), set.id.clone()), cx)
    });
    wait_for(cx, Duration::from_secs(60), |cx| {
        chat.read(cx).state == State::Idle
    });
    turn(&chat, "say ready", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());

    let started = cx.update(|cx| {
        dispatch(
            cx,
            "w1".into(),
            Dispatch {
                conductor: conductor.clone(),
                checkout: f.repo.clone(),
                brief: "work".into(),
                ..Dispatch::default()
            },
        )
    });
    finish(cx, started).unwrap();
    cx.read(|cx| {
        let g = Messages::get(cx).group(&conductor).unwrap();
        assert_eq!(g.name, format!("session:{ws}:{}", set.id));
        assert_eq!(g.members, [conductor.as_str(), "w1"]);
    });

    let off = cx.update(|cx| action(cx, &conductor, MessageAction::Wake(false)));
    finish(cx, off).unwrap();
    let saved = cx.update(|cx| {
        let conductor = conductor.clone();
        cx.spawn(async move |cx| {
            save_report(
                cx,
                "w1",
                &conductor,
                "done".into(),
                WorkerOutcome::Completed,
            )
            .await;
        })
    });
    finish(cx, saved);
    chat.update(cx, Session::end);
    let archive = cx
        .read(|cx| Scope::local(ws.clone()).edit_session(cx, EditSession::Archive(set.id.clone())));
    finish(cx, archive).unwrap();
    wait_until(cx, |cx| {
        Messages::get(cx).group(&conductor).is_none() && Messages::get(cx).saved.groups.is_empty()
    });
    let on_disk = Store::open(&f.core).unwrap().load().unwrap();
    assert!(on_disk.groups.is_empty());

    let (standalone, solo_id) = open(&f, "default", "say ready", cx);
    let started = cx.update(|cx| {
        dispatch(
            cx,
            "w2".into(),
            Dispatch {
                conductor: solo_id.clone(),
                checkout: f.repo.clone(),
                brief: "solo".into(),
                ..Dispatch::default()
            },
        )
    });
    finish(cx, started).unwrap();
    let off = cx.update(|cx| action(cx, &solo_id, MessageAction::Wake(false)));
    finish(cx, off).unwrap();
    let saved = cx.update(|cx| {
        let solo_id = solo_id.clone();
        cx.spawn(async move |cx| {
            save_report(cx, "w2", &solo_id, "done".into(), WorkerOutcome::Completed).await;
        })
    });
    finish(cx, saved);
    standalone.update(cx, Session::end);
    let archived = cx.read(|cx| session::archive(solo_id.clone(), true, cx));
    finish(cx, archived).unwrap();
    wait_until(cx, |cx| Messages::get(cx).group(&solo_id).is_none());
    let on_disk = Store::open(&f.core).unwrap().load().unwrap();
    assert!(on_disk.groups.is_empty());
}

#[gpui::test]
fn loading_messages_prunes_empty_and_dead_groups(cx: &mut TestAppContext) {
    use detached_core::{chat_index, sessions};

    let _dir = crate::boot(cx);
    wait_until(cx, |cx| Messages::global(cx).read(cx).loaded);
    let core = cx.read(|cx| crate::core(cx).clone());
    let (ws, archived_set) = sessions::new_mission(&core, None).unwrap();
    sessions::archive(&core, &ws, &archived_set.id).unwrap();
    chat_index::archive(&core, "archived-chat", true).unwrap();

    let mut seeded = Saved::default();
    seeded.groups.push(Group {
        name: "Group 1".into(),
        members: vec![],
    });
    seeded.groups.push(Group {
        name: "Group 2".into(),
        members: vec!["archived-chat".into()],
    });
    seeded.groups.push(Group {
        name: format!("session:{ws}:{}", archived_set.id),
        members: vec!["ghost-conductor".into()],
    });
    seeded.groups.push(Group {
        name: "Group 3".into(),
        members: vec![
            "live-chat".into(),
            "archived-chat".into(),
            "old-worker".into(),
        ],
    });
    let inbox = Arc::make_mut(seeded.inboxes.entry("live-chat".into()).or_default());
    inbox.messages.push(Message {
        id: "report:old-worker".into(),
        from: "old-worker".into(),
        text: "finished".into(),
        reply_to: None,
        read: true,
        read_bytes: 8,
        report: true,
        worker: None,
        at: None,
    });
    for i in 0..detached_core::inbox::READ_CAP {
        inbox.messages.push(Message {
            id: format!("m-{i}"),
            from: "other".into(),
            text: "hi".into(),
            reply_to: None,
            read: true,
            read_bytes: 2,
            report: false,
            worker: None,
            at: None,
        });
    }
    let store = Store::open(&core).unwrap();
    store.save(&seeded).unwrap();

    cx.update(init);
    wait_until(cx, |cx| Messages::global(cx).read(cx).loaded);
    let expected = vec![Group {
        name: "Group 3".into(),
        members: vec!["live-chat".into()],
    }];
    cx.read(|cx| {
        assert_eq!(Messages::get(cx).saved.groups, expected);
        assert_eq!(
            Messages::get(cx).inbox("live-chat").len(),
            detached_core::inbox::READ_CAP
        );
    });
    assert_eq!(store.load().unwrap().groups, expected);
}

#[gpui::test]
fn wake_prefers_the_open_session_over_a_starting_or_ended_duplicate(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (live_chat, id) = open(
        &f,
        "auto",
        "fake: say ready\nfake-wake: query { inbox { text } }",
        cx,
    );
    let scope = live_chat.read_with(cx, |s, _| s.workspace().clone());
    // A starting decoy placed before the open session must not swallow wakes.
    let decoy = cx.update(|cx| {
        let mut spec = Spec::new(&CLAUDE, &f.repo, Kind::Chat);
        spec.mode = Mode::Auto.as_str().into();
        let decoy = Session::past(scope.clone(), spec, id.clone(), cx);
        decoy.update(cx, |s, _| s.state = State::Starting);
        session::tests::push_for_test(&decoy, true, cx);
        decoy
    });
    group(&["worker", &id], &[&id], cx);
    let saved = cx.update(|cx| report(cx, "worker", &id, "worker done".into()));
    finish(cx, saved).unwrap();
    wait_until(cx, |cx| {
        Messages::get(cx).inbox(&id).first().is_some_and(|m| m.read)
    });
    assert_eq!(cx.read(|cx| woken(&live_chat, cx)), 1);
    assert!(decoy.read_with(cx, |s, _| s.wake_due.is_none()));

    // A non-wakeable closed decoy after a hibernated session must not shadow it.
    let closed_decoy = cx.update(|cx| {
        live_chat.update(cx, |s, _| s.state = State::Ended(session::End::Hibernated));
        decoy.update(cx, |s, _| s.state = State::Ended(session::End::Closed));
        let closed = Session::past(
            scope.clone(),
            Spec::new(&CLAUDE, &f.repo, Kind::Chat),
            id.clone(),
            cx,
        );
        session::tests::push_for_test(&closed, false, cx);
        closed
    });
    let second = cx.update(|cx| report_as(cx, "worker", &id, "report:w2".into(), "again".into()));
    finish(cx, second).unwrap();
    assert!(live_chat.read_with(cx, |s, _| s.wake_requested()));
    assert!(closed_decoy.read_with(cx, |s, _| s.wake_due.is_none()));

    // Between two Starting sessions, wake_target keeps the first (active loader) over a later waiter.
    let (loader, waiter) = cx.update(|cx| {
        live_chat.update(cx, |s, _| s.state = State::Ended(session::End::Closed));
        let loader = Session::past(
            scope.clone(),
            Spec::new(&CLAUDE, &f.repo, Kind::Chat),
            id.clone(),
            cx,
        );
        loader.update(cx, |s, _| s.state = State::Starting);
        let waiter = Session::past(
            scope,
            Spec::new(&CLAUDE, &f.repo, Kind::Chat),
            id.clone(),
            cx,
        );
        waiter.update(cx, |s, _| s.state = State::Starting);
        session::tests::push_for_test(&loader, false, cx);
        session::tests::push_for_test(&waiter, false, cx);
        (loader, waiter)
    });
    assert_eq!(cx.read(|cx| session::wake_target(cx, &id)), Some(loader));
    drop(waiter);
    drop(decoy);
    drop(closed_decoy);
}

#[gpui::test]
fn a_workers_words_reach_a_mirror_without_the_inboxes(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (worker, id) = open(&f, "default", "fake: say ready", cx);
    group(&[&id, "lead"], &[], cx);
    let sent = cx.update(|cx| report(cx, "lead", &id, "read this".into()));
    finish(cx, sent).unwrap();
    let mut transcripts = session::Transcripts::default();
    let mut look = |cx: &App| {
        let s = worker.read(cx);
        let mut view = Messages::get(cx).clone();
        view.working = [(s.entry_id().into(), transcripts.capture("worker", s, cx))].into();
        view
    };
    let far = ScopeId {
        machine: crate::calls::Machine::Host("home".into()),
        workspace: "ws".into(),
    };
    let first = cx.read(&mut look);
    cx.update(|cx| project(&far, first.clone(), cx)).unwrap();

    worker.update(cx, |s, cx| {
        s.record_test_update(backend::Update::Text(" and working".into()), cx);
    });
    let next = cx.read(&mut look);
    let patch = next.patch(&first);
    assert!(patch.rest.is_none() && patch.inboxes.is_empty() && patch.working.is_empty());
    assert_eq!(patch.words.len(), 1);
    cx.update(|cx| apply(&far, patch, cx)).unwrap();
    cx.read(|cx| {
        let mirror = workers(&far, cx).next().unwrap();
        assert_eq!(*mirror.read(cx).items, *worker.read(cx).items);
        let inbox = Messages::in_scope(&far, cx).unwrap().inbox(&id);
        assert_eq!(inbox[0].text, "read this");
    });

    let mut gone = next.clone();
    gone.working.clear();
    gone.saved.inboxes.clear();
    cx.update(|cx| apply(&far, gone.patch(&next), cx)).unwrap();
    cx.read(|cx| {
        assert_eq!(workers(&far, cx).count(), 0);
        assert!(Messages::in_scope(&far, cx).unwrap().inbox(&id).is_empty());
    });
}

#[gpui::test]
fn who_leads_a_worker_reaches_a_mirror_without_its_steps(cx: &mut TestAppContext) {
    let f = boot(cx);
    f.list(cx);
    let (lead, lead_id) = open(&f, "default", "fake: say ready", cx);
    let here = cx.read(|cx| Workspace::get(cx).local_id().clone());
    let main = detached_core::sessions::MAIN.to_owned();
    let chat = cx.update(|cx| {
        crate::chat::local(here.workspace.clone(), main, f.repo.clone(), 0, vec![], cx)
    });
    chat.update(cx, |chat, _| chat.sessions.push(lead.clone()));
    let given = |conductor: &str| Dispatch {
        conductor: conductor.into(),
        brief: "Index the files".into(),
        ..Dispatch::default()
    };
    let (ours, other) = (given(&lead_id), given("elsewhere"));
    let saved = cx.update(|cx| {
        let put = move |s: &mut Saved| {
            s.dispatches.insert("ours".into(), ours);
            s.dispatches.insert("other".into(), other);
            Ok(true)
        };
        write(cx, put, None)
    });
    finish(cx, saved).unwrap();

    let mut kept = session::Transcripts::default();
    let before = cx.read(|cx| capture(&here, &mut kept, cx));
    let all = &before.saved.dispatches;
    assert_eq!(all.keys().collect::<Vec<_>>(), ["ours"]);
    let far = ScopeId {
        machine: crate::calls::Machine::Host("home".into()),
        workspace: here.workspace.clone(),
    };
    cx.update(|cx| project(&far, View::default(), cx)).unwrap();
    let patch = before.patch(&View::default());
    cx.update(|cx| apply(&far, patch, cx)).unwrap();
    cx.read(|cx| assert_eq!(&Messages::in_scope(&far, cx).unwrap().saved.dispatches, all));

    let step = cx.update(|cx| record_activity(cx, "ours".into(), "Read a file".into()));
    finish(cx, step).unwrap();
    let after = cx.read(|cx| capture(&here, &mut kept, cx));
    assert!(after.patch(&before).is_empty(), "each step is sent");
}

#[gpui::test]
fn a_worker_that_asks_is_one_session_on_a_mirror(cx: &mut TestAppContext) {
    let f = boot(cx);
    let (worker, _) = open(&f, "default", "fake: say ready", cx);
    let from = worker.read_with(cx, |s, _| s.items.len());
    worker.update(cx, |s, cx| s.prompt("ask".into(), cx));
    let ask = waiting(&worker, from, cx);
    wait_until(cx, |cx| {
        crate::waiting::Waiting::get(cx).ask(&ask).is_some()
    });
    let here = cx.read(|cx| Workspace::get(cx).local_id().clone());
    let (mut one, mut two) = <(session::Transcripts, session::Transcripts)>::default();
    let (view, asks) = cx.read(|cx| {
        let s = worker.read(cx);
        let mut view = Messages::get(cx).clone();
        view.working = [(s.entry_id().into(), one.capture("worker", s, cx))].into();
        (view, crate::waiting::capture(&here, &mut two, cx))
    });
    let far = ScopeId {
        machine: crate::calls::Machine::Host("home".into()),
        ..here
    };
    cx.update(|cx| {
        project(&far, view, cx).unwrap();
        crate::waiting::project(&far, asks, cx).unwrap();
    });
    cx.read(|cx| {
        let waiting = crate::waiting::Waiting::get(cx);
        let crate::waiting::Kind::Ask { session, .. } = &waiting.ask_in(&far, &ask).unwrap().kind
        else {
            panic!("it asks");
        };
        assert_eq!(workers(&far, cx).next(), session.upgrade());
    });
    worker.update(cx, Session::end);
}

/// One thread is free, and only as the app quits, so what is saved twice is saved in the order it came.
#[gpui::test]
fn the_quit_puts_no_older_list_over_a_newer_one(cx: &mut TestAppContext) {
    use crate::blocking::{THREADS, idle, run};
    use std::sync::mpsc;
    let f = boot(cx);
    wait_until(cx, |cx| Messages::global(cx).read(cx).loaded && idle(cx));
    let edit = |cx: &App, id: &'static str, debounced| {
        let edit = move |saved: &mut detached_core::inbox::Saved| Ok(saved.wake.insert(id.into()));
        match debounced {
            true => super::store::write_debounced(cx, edit),
            false => super::store::write(cx, edit, None),
        }
    };
    let first = cx.update(|cx| edit(cx, "first", true));
    finish(cx, first).unwrap();
    let (mut gates, held): (Vec<_>, Vec<_>) = (0..THREADS).map(|_| mpsc::channel::<()>()).unzip();
    cx.update(|cx| {
        for gate in held {
            run(cx, move || _ = gate.recv()).detach();
        }
        edit(cx, "second", false).detach();
        let mut free = gates.pop();
        cx.on_app_quit(move |_| {
            drop(free.take());
            std::future::ready(())
        })
        .detach();
    });
    cx.run_until_parked();
    cx.update(|cx| cx.shutdown());
    drop(gates);
    let saved = Store::open(&f.core).unwrap().load().unwrap();
    assert!(saved.wake.contains("first") && saved.wake.contains("second"));
}

#[gpui::test]
fn watch_refuses_both_process_and_pipeline(cx: &mut TestAppContext) {
    let (_dir, _forge, a, _) = crate::host::tests::boot(cx);
    let both = WatchAct {
        repo: Some(a),
        process: Some("dev".into()),
        pipeline: Some("7".into()),
        ..WatchAct::default()
    };
    let err = cx
        .update(|cx| watch(cx, "w", &Identity::owner(), &both))
        .unwrap_err()
        .to_string();
    assert!(err.contains("process") && err.contains("pipeline"), "{err}");
    assert!(cx.read(|cx| Messages::get(cx).watches().next().is_none()));
}

#[gpui::test]
fn pipeline_watch_covers_mr_other_branch_concurrent_runs_and_quiet_backoff(
    cx: &mut TestAppContext,
) {
    use detached_core::git::runner::{Kind as Git, out};
    use detached_forge_fake::{Mr, MrState};

    let (_dir, forge, a, _) = crate::host::tests::boot(cx);
    let env = cx.read(|cx| crate::core(cx).env());
    for args in [
        &["checkout", "-q", "-b", "feature-1"][..],
        &["update-ref", "refs/remotes/origin/feature-1", "HEAD"][..],
        &["branch", "--set-upstream-to=origin/feature-1"][..],
    ] {
        out(&env, Path::new(&a), args, Git::Write).unwrap();
    }
    cx.update(crate::invalidate::rescan);
    let status = |cx: &App| {
        crate::repo::Repo::get(cx, &a)
            .and_then(crate::repo::Repo::status)
            .cloned()
    };
    wait_until(cx, |cx| {
        status(cx).is_some_and(|s| {
            s.branch.as_deref() == Some("feature-1")
                && s.upstream.as_deref() == Some("origin/feature-1")
        })
    });
    let sha = cx.read(|cx| status(cx).and_then(|s| s.head.clone()).unwrap());
    let mr = Mr {
        number: 1,
        title: "One".into(),
        description: String::new(),
        author: "tester".into(),
        state: MrState::Open,
        draft: false,
        source_branch: "feature-1".into(),
        target_branch: "main".into(),
        base_sha: sha.clone(),
        head_sha: sha.clone(),
        source: None,
    };
    let seed = |pipelines| Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: Forge::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![mr.clone()],
            pipelines,
            issues: vec![],
            git: None,
        }],
    };
    let settle = |cx: &mut TestAppContext| {
        for _ in 0..3 {
            cx.run_until_parked();
            wait_until(cx, crate::blocking::idle);
        }
        cx.run_until_parked();
    };
    let tick = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_secs(10));
        settle(cx);
    };
    let run = |id, r#ref: &str, sha: &str, status, source: Option<&str>| Seeded {
        id,
        r#ref: r#ref.into(),
        sha: sha.into(),
        status,
        jobs: vec![],
        source: source.map(Into::into),
    };
    let start = |who: &str, pipeline: Option<&str>, cx: &mut TestAppContext| {
        let act = WatchAct {
            repo: Some(a.clone()),
            pipeline: pipeline.map(Into::into),
            ..WatchAct::default()
        };
        cx.update(|cx| watch(cx, who, &Identity::owner(), &act))
            .unwrap();
    };
    let first =
        |who: &str, cx: &TestAppContext| inbox_of(who, cx).into_iter().next().map(|m| m.text);

    forge.reset(seed(vec![run(
        20,
        "main",
        "other-sha",
        Status::Running,
        None,
    )]));
    start("other", Some("20"), cx);
    settle(cx);
    assert!(inbox_of("other", cx).is_empty());
    forge.reset(seed(vec![run(
        20,
        "main",
        "other-sha",
        Status::Success,
        None,
    )]));
    tick(cx);
    assert_eq!(
        first("other", cx).as_deref(),
        Some("Pipeline 20 on main in a: success.")
    );

    let mr_run = |id, status| {
        run(
            id,
            "refs/merge-requests/1/head",
            &sha,
            status,
            Some("merge_request_event"),
        )
    };
    forge.reset(seed(vec![
        mr_run(100, Status::Success),
        mr_run(99, Status::Running),
    ]));
    start("mr", None, cx);
    settle(cx);
    assert!(inbox_of("mr", cx).is_empty());
    forge.reset(seed(vec![
        mr_run(100, Status::Success),
        mr_run(99, Status::Success),
    ]));
    tick(cx);
    assert_eq!(
        first("mr", cx).as_deref(),
        Some("Pipeline 99 on refs/merge-requests/1/head in a: success.")
    );

    forge.rate_limit(120);
    start("quiet", Some("200"), cx);
    settle(cx);
    forge.rate_limit(0);
    (0..7).for_each(|_| tick(cx));
    assert!(
        inbox_of("quiet", cx).is_empty(),
        "{:?}",
        inbox_of("quiet", cx)
    );
    assert!(cx.read(|cx| Messages::get(cx).watches().any(|w| w.watcher == "quiet")));
    cx.update(|cx| clock::sleep(cx, Duration::from_secs(3601)));
    tick(cx);
    wait_until(cx, |cx| !Messages::get(cx).inbox("quiet").is_empty());
    let msg = first("quiet", cx).unwrap();
    assert!(
        msg.contains("pipelines did not load") && detached_core::forge::is_backoff(&msg),
        "{msg}"
    );
}

#[gpui::test]
fn stops_with_names_other_agents_stopped_with_a_session(cx: &mut TestAppContext) {
    use detached_core::adapters::{BLOCK, Config, CouncilStart};

    let f = boot(cx);
    detached_core::council::marks::mark_repo(&f.core, &f.repo).unwrap();
    f.core
        .change_block(BLOCK, |c: &mut Config| c.council = CouncilStart::Free)
        .unwrap();
    f.list(cx);
    wait_until(cx, |cx| {
        crate::settings::Settings::get(cx)
            .block::<Config>(BLOCK)
            .is_some_and(|c| c.council == CouncilStart::Free)
    });
    let ws = cx.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    let checkout = f.dir.path().join("topic");
    detached_core::git::runner::out(
        &f.core.env(),
        Path::new(&f.repo),
        &["worktree", "add", "-b", "topic", checkout.to_str().unwrap()],
        detached_core::git::runner::Kind::Write,
    )
    .unwrap();
    let set =
        detached_core::sessions::adopt(&f.core, &ws, "Stop", &[checkout.to_str().unwrap().into()])
            .unwrap();
    let member = set.members[0].path.clone();
    let cwd = detached_core::sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("chat");
    let mut spec = Spec::new(&CLAUDE, cwd.to_str().unwrap(), Kind::Chat);
    spec.mode = "auto".into();
    let lead = cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.session_saved(&ws, set.clone(), false, cx));
        Session::open_in_workset(spec, None, vec![], (ws.clone(), set.id.clone()), cx)
    });
    wait_for(cx, Duration::from_secs(60), |cx| {
        lead.read(cx).state == State::Idle
    });
    turn(&lead, "fake: say ready", cx);
    let lead_id = lead.read_with(cx, |s, _| s.id.clone().unwrap());
    let scope = lead.read_with(cx, |s, _| s.workspace().clone());
    let start_worker = |gate: &str, cx: &mut TestAppContext| {
        let act = json!({
            "action": "work",
            "args": {"repo": member, "brief": format!("fake: say working;wait {gate}")}
        })
        .to_string()
        .replace(';', "\\u003b");
        let reply = turn(&lead, &format!("fake: act {act}"), cx);
        assert!(!reply.contains("error:"), "{reply}");
    };

    start_worker("w1-gate", cx);
    wait_until(cx, |cx| {
        workers(&scope, cx).any(|w| {
            let w = w.read(cx);
            w.id.is_some() && w.state == State::Running
        }) && Messages::get(cx)
            .group(&lead_id)
            .is_some_and(|g| g.members.len() >= 2)
    });
    let w1 = cx.read(|cx| workers(&scope, cx).next().unwrap());
    let w1_id = w1.read_with(cx, |s, _| s.id.clone().unwrap());

    // Stopping a sole worker while the lead is idle stops no other agent.
    assert_eq!(
        cx.read(|cx| stops_with(cx, w1.read(cx))),
        Vec::<String>::new()
    );
    assert_eq!(
        cx.read(|cx| stops_with(cx, lead.read(cx))),
        vec![w1_id.clone()]
    );

    // While the lead's turn runs, stopping the worker also stops the lead (and not itself).
    lead.update(cx, |s, cx| {
        s.prompt("fake: say busy;wait lead-gate".into(), cx)
    });
    wait_until(cx, |cx| {
        lead.read(cx).state == State::Running
            && crate::session::tests::said_from(&lead, 0, cx).contains("busy")
    });
    assert_eq!(
        cx.read(|cx| stops_with(cx, w1.read(cx))),
        vec![lead_id.clone()]
    );
    assert_eq!(
        cx.read(|cx| stops_with(cx, lead.read(cx))),
        vec![w1_id.clone()]
    );

    // Release the lead and start a second worker: stopping w1 lists only w2 (not w1 or idle lead).
    std::fs::write(f.dir.path().join("claude-config/lead-gate"), "").unwrap();
    wait_until(cx, |cx| lead.read(cx).state == State::Idle);
    start_worker("w2-gate", cx);
    wait_until(cx, |cx| {
        workers(&scope, cx)
            .filter(|w| {
                let w = w.read(cx);
                w.id.is_some() && w.state == State::Running
            })
            .count()
            == 2
            && Messages::get(cx)
                .group(&lead_id)
                .is_some_and(|g| g.members.len() >= 3)
    });
    let w2 = cx.read(|cx| workers(&scope, cx).find(|w| w != &w1).unwrap());
    let w2_id = w2.read_with(cx, |s, _| s.id.clone().unwrap());
    let mut both_workers = vec![w1_id.clone(), w2_id.clone()];
    both_workers.sort();
    assert_eq!(
        cx.read(|cx| stops_with(cx, w1.read(cx))),
        vec![w2_id.clone()]
    );
    assert_eq!(cx.read(|cx| stops_with(cx, lead.read(cx))), both_workers);

    // With both workers and a running lead, stopping w1 lists both the lead and w2.
    lead.update(cx, |s, cx| {
        s.prompt("fake: say busy2;wait lead-gate2".into(), cx)
    });
    wait_until(cx, |cx| {
        lead.read(cx).state == State::Running
            && crate::session::tests::said_from(&lead, 0, cx).contains("busy2")
    });
    let mut lead_and_w2 = vec![lead_id.clone(), w2_id.clone()];
    lead_and_w2.sort();
    assert_eq!(cx.read(|cx| stops_with(cx, w1.read(cx))), lead_and_w2);

    cx.update(|cx| stop(cx, &w1));
    wait_until(cx, |cx| {
        matches!(w1.read(cx).state, State::Ended(_))
            && matches!(w2.read(cx).state, State::Ended(_))
            && lead.read(cx).state == State::Idle
    });
}

#[cfg(unix)]
#[gpui::test]
fn shell_peers_and_send_find_a_mission_conductor_from_its_terminal_tab(cx: &mut TestAppContext) {
    use detached_core::owner::ShellMessage;
    use detached_core::proc::pty::CommandBuilder;
    use detached_core::sessions::{self, MAIN};

    use crate::pty::{Emulator, Place, Ptys};

    let f = boot(cx);
    f.list(cx);
    let ws = cx.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    let checkout = f.dir.path().join("topic");
    detached_core::git::runner::out(
        &f.core.env(),
        Path::new(&f.repo),
        &["worktree", "add", "-b", "topic", checkout.to_str().unwrap()],
        detached_core::git::runner::Kind::Write,
    )
    .unwrap();
    let set = sessions::adopt(&f.core, &ws, "Msg", &[checkout.to_str().unwrap().into()]).unwrap();
    let cwd = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("chat");
    let spec = Spec::new(&CLAUDE, cwd.to_str().unwrap(), Kind::Chat);
    let lead = cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.session_saved(&ws, set.clone(), false, cx));
        Session::open_in_workset(spec, None, vec![], (ws.clone(), set.id.clone()), cx)
    });
    wait_for(cx, Duration::from_secs(60), |cx| {
        lead.read(cx).state == State::Idle
    });
    turn(&lead, "fake: say ready", cx);
    let lead_id = lead.read_with(cx, |s, _| s.id.clone().unwrap());

    let (_peer, peer_id) = open(&f, "default", "fake: say ready", cx);
    group(&[&lead_id, &peer_id], &[], cx);

    let ptys = cx.read(Ptys::get).clone();
    ptys.set_emulator(|_| {
        Ok(Emulator {
            change: Box::new(|_| {}),
            snapshot: None,
        })
    });
    let mut cmd = CommandBuilder::new("sleep");
    cmd.arg("30");
    let tab = ptys
        .open_shell(
            Place::new(ws.clone(), checkout).of_session(Some(set.id.clone())),
            Some(cmd),
            None,
        )
        .unwrap();
    let mut main_cmd = CommandBuilder::new("sleep");
    main_cmd.arg("30");
    let other_dir = f.dir.path().join("elsewhere");
    std::fs::create_dir(&other_dir).unwrap();
    let main_tab = ptys
        .open_shell(
            Place::new(ws.clone(), other_dir).of_session(Some(MAIN.into())),
            Some(main_cmd),
            None,
        )
        .unwrap();

    let of_tab = |cx: &App| shell_peers(cx, tab.as_u64(), None).unwrap();
    crate::wait_until(cx, |cx| !of_tab(cx).is_empty());
    let groups = cx.read(of_tab);
    assert_eq!(groups.len(), 1, "{groups:?}");
    assert_eq!(groups[0].from, lead_id);
    assert_eq!(groups[0].peers.len(), 1);
    assert_eq!(groups[0].peers[0].conversation, peer_id);

    let sent = cx.update(|cx| {
        shell_send(
            cx,
            tab.as_u64(),
            ShellMessage {
                from: lead_id.clone(),
                to: peer_id.clone(),
                text: "hello from mission shell".into(),
                generation: None,
            },
        )
    });
    finish(cx, sent).unwrap();
    assert_eq!(inbox_of(&peer_id, cx)[0].text, "hello from mission shell");

    let main_groups = cx.read(|cx| shell_peers(cx, main_tab.as_u64(), None).unwrap());
    assert!(main_groups.is_empty(), "{main_groups:?}");

    ptys.close(&ws, tab).unwrap();
    ptys.close(&ws, main_tab).unwrap();
}

#[gpui::test]
fn a_stuck_running_pipeline_watch_ends_after_its_limit(cx: &mut TestAppContext) {
    let (_dir, forge, a, _) = crate::host::tests::boot(cx);
    let sha = cx.read(|cx| crate::repo::Repo::get(cx, &a).unwrap().status.clone());
    let sha = match sha {
        Some(Ok(s)) => s.head.unwrap_or_default(),
        _ => String::new(),
    };
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: Forge::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![],
            pipelines: vec![Seeded {
                id: 42,
                r#ref: "main".into(),
                sha,
                status: Status::Running,
                jobs: vec![],
                source: None,
            }],
            issues: vec![],
            git: None,
        }],
    });
    let w = WatchAct {
        repo: Some(a),
        pipeline: Some("42".into()),
        ..WatchAct::default()
    };
    cx.update(|cx| watch(cx, "stuck", &Identity::owner(), &w))
        .unwrap();
    wait_until(cx, |cx| {
        !forge.requests().is_empty()
            && Messages::get(cx).watches().any(|w| w.watcher == "stuck")
            && crate::blocking::idle(cx)
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    wait_until(cx, crate::blocking::idle);
    cx.run_until_parked();
    assert!(inbox_of("stuck", cx).is_empty());

    cx.update(|cx| clock::sleep(cx, Duration::from_secs(12 * 3600 + 1)));
    cx.executor().advance_clock(Duration::from_secs(10));
    wait_until(cx, |cx| !Messages::get(cx).inbox("stuck").is_empty());
    assert!(
        inbox_of("stuck", cx)[0]
            .text
            .contains("did not finish within 12 hours")
    );
    wait_until(cx, |cx| {
        Messages::get(cx).watches().next().is_none() && crate::blocking::idle(cx)
    });
    let before = forge.requests().len();
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    wait_until(cx, crate::blocking::idle);
    assert_eq!(forge.requests().len(), before);
}

#[gpui::test]
fn save_report_stops_on_permanent_duplicate_error_without_looping(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let first = cx.update(|cx| report(cx, "w1", "lead", "first report".into()));
    finish(cx, first).unwrap();

    let duplicate = cx.update(|cx| {
        cx.spawn(async move |cx| {
            save_report(
                cx,
                "w1",
                "lead",
                "other text".into(),
                WorkerOutcome::Completed,
            )
            .await;
        })
    });
    finish(cx, duplicate);

    let msgs = inbox_of("lead", cx);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].text, "first report");
}

#[gpui::test]
fn report_notices_match_the_message_kind(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let cases = [
        ("ask:tool-1", "Worker asked the lead"),
        ("report:worker-1", "Worker report received"),
        ("council:run-1", "Council result received"),
        ("council:run-1:paused:1", "Council paused"),
    ];
    for (id, want) in cases {
        let sent = cx.read(|cx| report_as(cx, "worker-1", "lead-1", id.into(), "body".into()));
        finish(cx, sent).unwrap();
        let last = cx.read(|cx| {
            Activity::global(cx)
                .read(cx)
                .notices
                .last()
                .map(|n| n.title.clone())
        });
        assert_eq!(last.as_deref(), Some(want), "for {id}");
    }
}

#[gpui::test]
fn awaited_and_mirror_councils_follow_the_sessions_scope(cx: &mut TestAppContext) {
    use detached_core::inbox::ActiveCouncil;

    let f = boot(cx);
    let (local, id) = open(&f, "default", "fake: say ready", cx);
    let far = ScopeId {
        machine: crate::calls::Machine::Host("far".into()),
        workspace: "ws".into(),
    };
    let mirror = cx.update(|cx| {
        let mut transcripts = session::Transcripts::default();
        let snap = transcripts.capture("lead", local.read(cx), cx);
        snap.project(&far, None, cx).unwrap()
    });
    cx.read(|cx| assert!(mirror.read(cx).can_hand_over(cx)));

    // A dispatch on the remote machine blocks handover on the mirror, not on the local session.
    let mut dispatched = View::default();
    dispatched.saved.dispatches.insert(
        "worker-1".into(),
        Dispatch {
            conductor: id.clone(),
            ..Dispatch::default()
        },
    );
    cx.update(|cx| project(&far, dispatched.clone(), cx).unwrap());
    cx.read(|cx| {
        assert!(!mirror.read(cx).can_hand_over(cx));
        assert!(local.read(cx).can_hand_over(cx));
    });

    // An active council awaiting the remote chat also mirrors only the asker ids and blocks handover.
    let mut host_saved = Saved::default();
    host_saved.councils.insert(
        "run-1".into(),
        ActiveCouncil {
            workspace: "secret-ws".into(),
            repo: "/secret/repo".into(),
            task: "secret-task".into(),
            title: "Secret".into(),
            askers: vec![id.clone(), "other-chat".into()],
        },
    );
    let mirrored_councils = mirror::councils(&host_saved, |chat| *chat == id);
    assert_eq!(mirrored_councils["run-1"].askers, [id.as_str()]);
    assert!(mirrored_councils["run-1"].repo.is_empty());
    let mut with_council = View::default();
    with_council.saved.councils = mirrored_councils;
    let patch = with_council.patch(&dispatched);
    cx.update(|cx| apply(&far, patch, cx).unwrap());
    cx.read(|cx| assert!(!mirror.read(cx).can_hand_over(cx)));

    // A remote watch blocks handover until cleared.
    let mut with_watch = View::default();
    with_watch.watches.push(Watch {
        id: 1,
        watcher: id.clone(),
        repo: "/host/repo".into(),
        target: "dev".into(),
    });
    let patch = with_watch.patch(&with_council);
    cx.update(|cx| apply(&far, patch, cx).unwrap());
    cx.read(|cx| assert!(!mirror.read(cx).can_hand_over(cx)));

    let empty = View::default();
    let patch = empty.patch(&with_watch);
    cx.update(|cx| apply(&far, patch, cx).unwrap());
    cx.read(|cx| assert!(mirror.read(cx).can_hand_over(cx)));
}
