//! What is chosen for the next message, and the agent that takes it.

use detached_core::backend::{Exit, Setting};

use super::limit_out::{limited, out_until, waits};
use super::renew::{chat_in, current, done, send};
use super::restart::{restart, restored};
use super::*;
use crate::chat::{self, Chat, State as ChatState};

fn set(chat: &Entity<Chat>, to: Setting, cx: &mut TestAppContext) {
    chat.update(cx, |c, cx| c.set(to, cx)).unwrap();
}

fn works_on(chat: &Entity<Chat>, cx: &TestAppContext) -> (Option<String>, Option<String>) {
    chat.read_with(cx, |c, cx| {
        let (model, effort) = c.works_on(cx);
        (model.map(String::from), effort.map(String::from))
    })
}

fn goes_on_with(chat: &Entity<Chat>, p: &'static Provider, cx: &mut TestAppContext) {
    assert!(chat.update(cx, |c, cx| c.go_on_with(p, cx)));
}

fn heard(chat: &Entity<Chat>, cx: &mut TestAppContext) -> String {
    done(chat, cx).read_with(cx, |s, _| lines(&s.items).join("\n"))
}

/// Codex is there, but its program is none.
fn broken_codex(f: &Fixture, cx: &mut TestAppContext) {
    let no_codex = detached_core::testutil::claude::fake();
    let breaks = |c: &mut Config| {
        c.cli
            .insert(CODEX.id.into(), no_codex.display().to_string());
    };
    f.core.change_block(BLOCK, breaks).unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| {
        let config = chat::provider_config(cx);
        config.shows(&CODEX) && config.cli.contains_key(CODEX.id)
    });
}

#[gpui::test]
fn a_talk_stays_with_its_agent_when_another_fails_to_take_it(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    broken_codex(&f, cx);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "say hi", cx);
    let id = done(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    goes_on_with(&chat, &CODEX, cx);
    for _ in 0..2 {
        send(&chat, "say on", cx);
        wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
        assert_eq!(current(&chat, cx).read_with(cx, |s, _| s.id.clone()), None);
    }
    let agent = |f: &Fixture| {
        let entry = detached_core::chat_index::index(&f.core)
            .remove(&id)
            .unwrap();
        (entry.owner.unwrap(), entry.home.unwrap().provider.unwrap())
    };
    assert_eq!(agent(&f), (CLAUDE.id.into(), CLAUDE.id.into()));

    goes_on_with(&chat, &CLAUDE, cx);
    send(&chat, "session", cx);
    let said = heard(&chat, cx);
    assert!(said.contains(&format!("resumed {id}")), "{said}");
}

#[gpui::test]
fn a_talk_filed_under_another_agent_comes_back_with_its_own(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "say hi", cx);
    let id = done(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    let entry = detached_core::chat_index::index(&f.core)
        .remove(&id)
        .unwrap();
    let home = detached_core::chat_index::Home {
        provider: Some(CODEX.id.into()),
        ..entry.home.unwrap()
    };
    detached_core::chat_index::place(&f.core, &id, &f.repo, home).unwrap();
    cx.update(history_changed);
    restart(&chat, cx);
    let chat = restored(&f, cx);
    assert_eq!(chat.read_with(cx, |c, _| c.provider.id), CLAUDE.id);
}

#[gpui::test]
fn what_is_picked_while_the_agent_is_gone_or_busy_is_shown(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    let opus = || Setting::Model("opus".into());
    send(&chat, "say hi", cx);
    set(&chat, opus(), cx);
    assert_eq!(
        works_on(&chat, cx).0.as_deref(),
        Some("opus"),
        "while it starts"
    );
    done(&chat, cx);
    let low = Setting::Effort("low".into());
    set(&chat, low, cx);
    wait_until(cx, |cx| chat.read(cx).works_on(cx).1 == Some("low"));

    send(&chat, "die", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    assert_eq!(
        works_on(&chat, cx),
        (Some("opus".into()), Some("low".into()))
    );
    set(&chat, Setting::Model("sonnet".into()), cx);
    set(&chat, Setting::Effort("high".into()), cx);
    let picked = (Some("sonnet".into()), Some("high".into()));
    assert_eq!(works_on(&chat, cx), picked);
    send(&chat, "model", cx);
    let said = heard(&chat, cx);
    assert!(said.contains("sonnet default"), "{said}");
    assert_eq!(works_on(&chat, cx), picked);
}

#[gpui::test]
fn a_model_without_the_effort_of_before_opens_after_a_restart(cx: &mut TestAppContext) {
    let f = boot_codex(cx);
    f.list(cx);
    let chat = chat_in(&f, Mode::Ask, cx);
    set(&chat, Setting::Model("gpt-5.5".into()), cx);
    set(&chat, Setting::Effort("xhigh".into()), cx);
    send(&chat, "say hi", cx);
    done(&chat, cx);
    set(&chat, Setting::Model("gpt-5.5-mini".into()), cx);
    cx.update(history_changed);
    restart(&chat, cx);
    let chat = restored(&f, cx);
    send(&chat, "say on", cx);
    let said = heard(&chat, cx);
    assert!(said.contains("on"), "{said}");
}

/// A saved effort or model that the agent has no more neither stops a start nor goes unsaid.
fn what_the_agent_lacks_is_left_out_and_told(fake: Fake, cx: &mut TestAppContext) {
    let f = boot_fake(cx, fake);
    let mut spec = f.spec(Kind::Chat);
    spec.effort = Some("endless".into());
    let s = open_spec(spec.clone(), None, cx);
    assert_eq!(turn(&s, "say hi", cx), "hi");
    let told = |s: &Entity<Session>, words: &str, cx: &mut TestAppContext| {
        let said = s.read_with(cx, |s, _| lines(&s.items));
        assert!(said.iter().any(|l| l.contains(words)), "{words}: {said:?}");
    };
    told(&s, "Asked for the effort endless", cx);
    (spec.model, spec.effort) = (Some("gone".into()), None);
    spec.validate_choices = true;
    let s = open_spec(spec, None, cx);
    told(&s, "Asked for the model gone", cx);
}

both!(what_the_agent_lacks_is_left_out_and_told);

#[gpui::test]
fn trying_now_after_a_crash_does_not_wait_again(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, _) = limited(&f, Mode::Auto, cx);
    let exit = Exit {
        code: Some(3),
        stderr: String::new(),
    };
    let crashed = current(&chat, cx);
    crashed.update(cx, |s, cx| {
        s.on(Event::Exited(exit), cx);
        s.try_now(cx);
    });
    wait_until(cx, |cx| chat.read(cx).current() != Some(&crashed));
    let s = current(&chat, cx);
    wait_until(cx, |cx| s.read(cx).state != State::Starting);
    assert!(!waits(&chat, cx));
    done(&chat, cx);
    let said = s.read_with(cx, |s, _| users(s).contains(&CONTINUE));
    assert!(said);
}

#[gpui::test]
fn a_chat_told_to_work_alone_while_closed_goes_on_after_the_reset(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let (chat, until) = limited(&f, Mode::Ask, cx);
    cx.update(history_changed);
    restart(&chat, cx);
    let chat = restored(&f, cx);
    wait_until(cx, |cx| out_until(&chat, cx) == Some(until));
    set(&chat, Setting::Mode(Mode::Auto.as_str().into()), cx);
    assert!(waits(&chat, cx));
    set(&chat, Setting::Mode(Mode::Ask.as_str().into()), cx);
    assert!(!waits(&chat, cx));
    assert_eq!(cx.read(|cx| out_until(&chat, cx)), Some(until));
}

/// A Council that the conversation started ends, which wakes its agent.
fn reports(s: &Entity<Session>, cx: &mut TestAppContext) {
    let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
    let sent = cx.update(|cx| {
        inbox::join(cx, &id, None);
        inbox::set_wake(cx, &id, true);
        inbox::report(cx, "council", &id, "It ended".into())
    });
    cx.foreground_executor().block_test(sent).unwrap();
}

#[gpui::test]
fn only_words_of_the_person_hand_the_chat_over(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "say hi", cx);
    let s = done(&chat, cx);
    goes_on_with(&chat, &CODEX, cx);
    reports(&s, cx);
    wait_until(cx, |cx| {
        let s = s.read(cx);
        s.items.contains(&Item::Woken) && s.state == State::Idle
    });
    assert_eq!(current(&chat, cx), s);
    chat.read_with(cx, |c, _| {
        assert_eq!(c.next().unwrap().provider.id, CODEX.id)
    });
    goes_on_with(&chat, &CLAUDE, cx);
    send(&chat, "/clear", cx);
    done(&chat, cx);
    assert_eq!(current(&chat, cx), s);
}

#[gpui::test]
fn what_is_picked_while_the_agent_reads_a_report_is_shown(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "fake: say hi\nfake-wake: wait go", cx);
    let s = done(&chat, cx);
    reports(&s, cx);
    wait_until(cx, |cx| s.read(cx).woken);
    set(&chat, Setting::Model("opus".into()), cx);
    set(&chat, Setting::Mode(Mode::Plan.as_str().into()), cx);
    assert_eq!(works_on(&chat, cx).0.as_deref(), Some("opus"));
    assert_eq!(chat.read_with(cx, |c, cx| c.way(cx)), Mode::Plan);
    let mirror = s.read_with(cx, |s, cx| Snapshot::capture(s, None, cx));
    let sent = serde_json::to_value(mirror).unwrap();
    assert!(
        sent["config"].to_string().contains(r#""value":"opus""#),
        "{sent}"
    );
}

#[gpui::test]
fn how_full_the_context_is_goes_by_the_model_in_use(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let small = json!({"totalTokens": 1000, "maxTokens": 50_000, "categories": []});
    std::fs::write(
        f.dir.path().join("claude-config/fake.json"),
        json!({"contexts": {"haiku": small}}).to_string(),
    )
    .unwrap();
    let s = open(&f, Kind::Chat, cx);
    turn(&s, "say hi", cx);
    assert_eq!(s.read_with(cx, |s, _| s.usage), Some((1200, 200_000)));
    s.update(cx, |s, _| s.set(Setting::Model("haiku".into())))
        .unwrap();
    wait_until(cx, |cx| s.read(cx).usage == Some((1000, 50_000)));
}

#[gpui::test]
fn whether_images_go_along_is_asked_of_the_model_in_use(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, _| {
        for m in &mut s.models {
            m.images = Some(m.value == "opus");
        }
        assert!(!s.takes_images());
        s.set(Setting::Model("opus".into())).unwrap();
    });
    wait_until(cx, |cx| s.read(cx).takes_images());
}
