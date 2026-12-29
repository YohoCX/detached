//! A limit that is out, and the ways on before it resets.

use detached_core::backend::{Exit, Setting};

use super::renew::{chat_in, current, done, send, swapped};
use super::resilience::restarted;
use super::restart::{restart, restored};
use super::*;
use crate::chat::{Chat, State as ChatState};

/// A chat whose turn a limit stopped, and when that resets.
pub(super) fn limited(f: &Fixture, mode: Mode, cx: &mut TestAppContext) -> (Entity<Chat>, u64) {
    std::fs::write(
        f.dir.path().join("claude-config/fake.json"),
        r#"{"lacks":["get_usage"]}"#,
    )
    .unwrap();
    let chat = chat_in(f, mode, cx);
    let until = detached_core::os::now_ms() / 1000 + 600;
    send(&chat, &format!("limited-until {until}"), cx);
    wait_until(cx, |cx| out_until(&chat, cx).is_some());
    (chat, until * 1000)
}

pub(super) fn out_until(chat: &Entity<Chat>, cx: &App) -> Option<u64> {
    chat.read(cx).current()?.read(cx).limited_until()
}

fn full(f: &Fixture, chat: &Entity<Chat>, name: &str, of: &[&str], cx: &mut TestAppContext) {
    let account = current(chat, cx).read_with(cx, |s, _| s.account.clone());
    let now = detached_core::os::now_ms();
    let window = Limit {
        name: name.into(),
        used: 100.,
        resets: Some(now + 600_000),
        read_at: now,
        of: of.iter().map(|m| m.to_string()).collect(),
        disabled: false,
    };
    quota::record(&f.core, f.provider.id, account.as_ref(), &[window]).unwrap();
}

fn said(chat: &Entity<Chat>, cx: &mut TestAppContext) -> Vec<String> {
    current(chat, cx).read_with(cx, |s, _| lines(&s.items))
}

pub(super) fn waits(chat: &Entity<Chat>, cx: &mut TestAppContext) -> bool {
    current(chat, cx).read_with(cx, |s, _| s.waits_for_reset())
}

/// Picks `model` and waits until its limits are looked up.
fn pick(chat: &Entity<Chat>, model: &str, cx: &mut TestAppContext) {
    chat.update(cx, |c, cx| c.set(Setting::Model(model.into()), cx))
        .unwrap();
    let looked = cx.update(|cx| crate::blocking::run(cx, || ()));
    cx.foreground_executor().block_test(looked);
    cx.run_until_parked();
}

#[gpui::test]
fn step_by_step_says_when_its_limit_resets_and_does_not_wait(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, until) = limited(&f, Mode::Ask, cx);
    assert_eq!(cx.read(|cx| out_until(&chat, cx)), Some(until));
    assert!(!waits(&chat, cx));
    let s = current(&chat, cx);
    cx.read(|cx| {
        assert_eq!(chat.read(cx).state(cx), ChatState::Failed);
        assert!(!chat.read(cx).busy(cx) && s.read(cx).can_hand_over(cx));
    });
    send(&chat, "say anyway", cx);
    done(&chat, cx);
    assert!(said(&chat, cx).contains(&"anyway".into()));
    assert_eq!(cx.read(|cx| out_until(&chat, cx)), None);
}

#[gpui::test]
fn the_way_of_working_says_whether_a_chat_waits(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, until) = limited(&f, Mode::Auto, cx);
    assert!(waits(&chat, cx));
    assert!(chat.update(cx, |c, cx| c.queue("say later", cx)));
    let way = |chat: &Entity<Chat>, mode: Mode, cx: &mut TestAppContext| {
        chat.update(cx, |c, cx| c.set(Setting::Mode(mode.as_str().into()), cx))
            .unwrap();
    };
    chat.update(cx, |c, _| c.has_box = true);
    way(&chat, Mode::Ask, cx);
    cx.run_until_parked();
    assert!(!waits(&chat, cx) && !chat.read_with(cx, |c, cx| c.busy(cx)));
    assert_eq!(cx.read(|cx| out_until(&chat, cx)), Some(until));
    let back = chat.update(cx, |c, cx| c.take_returned(cx)).unwrap();
    assert_eq!(back.text, "say later");
    way(&chat, Mode::Auto, cx);
    assert!(waits(&chat, cx));
}

#[gpui::test]
fn a_held_chat_goes_on_when_asked_to_try_now(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, _) = limited(&f, Mode::Auto, cx);
    assert!(chat.update(cx, |c, cx| c.queue("say later", cx)));
    current(&chat, cx).update(cx, Session::try_now);
    wait_until(cx, |cx| {
        chat.read(cx).state(cx) == ChatState::Done && !chat.read(cx).busy(cx)
    });
    let s = current(&chat, cx);
    s.read_with(cx, |s, _| {
        let at = |text: &str| users(s).iter().position(|u| *u == text).unwrap();
        assert!(at(CONTINUE) < at("say later"));
        assert_eq!(s.limited_until(), None);
    });
}

#[gpui::test]
fn a_chat_can_be_asked_to_try_now_while_its_agent_starts_again(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, _) = limited(&f, Mode::Auto, cx);
    let exit = Exit {
        code: Some(3),
        stderr: String::new(),
    };
    current(&chat, cx).update(cx, |s, cx| s.on(Event::Exited(exit), cx));
    let s = restarted(&chat, 5, cx);
    assert_eq!(s.read_with(cx, |s, _| s.state.clone()), State::Starting);
    s.update(cx, Session::try_now);
    done(&chat, cx);
    assert!(!waits(&chat, cx));
}

#[gpui::test]
fn a_message_that_waits_for_the_reset_can_be_sent_now(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, _) = limited(&f, Mode::Auto, cx);
    for text in ["say first", "say second"] {
        assert!(chat.update(cx, |c, cx| c.queue(text, cx)));
    }
    let s = current(&chat, cx);
    let second = s.read_with(cx, |s, _| s.queue[1].queue_key);
    chat.update(cx, |c, cx| c.edit_queue(second, QueueEdit::Send, cx))
        .unwrap();
    wait_until(cx, |cx| {
        chat.read(cx).state(cx) == ChatState::Done && !chat.read(cx).busy(cx)
    });
    s.read_with(cx, |s, _| {
        assert!(users(s).ends_with(&["say second", "say first"]));
    });
}

#[gpui::test]
fn another_model_goes_on_at_once_unless_its_limit_is_out_too(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, until) = limited(&f, Mode::Auto, cx);
    full(&f, &chat, "Week Opus", &["opus"], cx);
    pick(&chat, "opus", cx);
    assert!(waits(&chat, cx));
    assert_eq!(cx.read(|cx| out_until(&chat, cx)), Some(until));
    pick(&chat, "sonnet", cx);
    done(&chat, cx);
    assert!(!waits(&chat, cx));
    current(&chat, cx).read_with(cx, |s, _| assert!(users(s).contains(&CONTINUE)));
}

#[gpui::test]
fn a_free_model_picked_step_by_step_takes_the_limit_away_and_sends_nothing(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, _) = limited(&f, Mode::Ask, cx);
    pick(&chat, "sonnet", cx);
    wait_until(cx, |cx| out_until(&chat, cx).is_none());
    current(&chat, cx).read_with(cx, |s, _| assert!(!users(s).contains(&CONTINUE)));
}

#[gpui::test]
fn a_restart_keeps_the_time_and_another_agent_can_still_go_on(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let (chat, until) = limited(&f, Mode::Ask, cx);
    cx.update(history_changed);
    restart(&chat, cx);
    let chat = restored(&f, cx);
    wait_until(cx, |cx| out_until(&chat, cx) == Some(until));
    let past = current(&chat, cx);
    chat.read_with(cx, |c, cx| {
        assert!(c.live(cx).is_none(), "nothing starts by itself");
        assert!(past.read(cx).can_hand_over(cx));
    });
    past.update(cx, Session::try_now);
    let new = swapped(&chat, &past, cx);
    wait_until(cx, |cx| {
        new.read(cx).items.contains(&Item::User(CONTINUE.into()))
    });
}

#[gpui::test]
fn the_time_of_an_older_host_shows_without_a_try(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, until) = limited(&f, Mode::Auto, cx);
    let s = current(&chat, cx);
    let mirror = |older: bool, cx: &mut TestAppContext| {
        let mut sent = s.read_with(cx, |s, cx| {
            serde_json::to_value(Snapshot::capture(s, None, cx)).unwrap()
        });
        if older {
            sent.as_object_mut().unwrap().remove("out_until");
        }
        let got: Snapshot = serde_json::from_value(sent).unwrap();
        cx.update(|cx| {
            got.project(&ScopeId::local(String::new()), None, cx)
                .unwrap()
        })
    };
    for older in [false, true] {
        mirror(older, cx).read_with(cx, |s, _| {
            assert_eq!(s.limited_until(), Some(until));
            assert_eq!((s.waits_for_reset(), s.can_try_now()), (true, !older));
        });
    }
}

#[gpui::test]
fn a_free_model_picked_for_a_moment_takes_no_limit_away(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, until) = limited(&f, Mode::Ask, cx);
    full(&f, &chat, "Week Opus", &["opus"], cx);
    chat.update(cx, |c, cx| c.set(Setting::Model("sonnet".into()), cx))
        .unwrap();
    pick(&chat, "opus", cx);
    assert_eq!(cx.read(|cx| out_until(&chat, cx)), Some(until));
}
