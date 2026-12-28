//! A chat moves to a newer agent under the same conversation.

use detached_core::adapters::{ANTIGRAVITY, Catalog, CliRule, Provider, Version};
use detached_core::backend::Setting;

use super::claude::untrust;
use super::*;
use crate::agents::{Agents, Edit};
use crate::calls::Machine;
use crate::chat::{self, Chat, State as ChatState};
use crate::session::recovery::Retry;
use crate::session::turns::STOP_WAIT;

pub(super) fn chat_in(f: &Fixture, mode: Mode, cx: &mut TestAppContext) -> Entity<Chat> {
    let chat = cx.update(|cx| {
        let workspace = Workspace::get(cx).local_id().workspace.clone();
        chat::local(
            workspace,
            sessions::MAIN.into(),
            f.repo.clone(),
            0,
            vec![],
            cx,
        )
    });
    chat.update(cx, |c, cx| {
        c.set_provider(f.provider, cx);
        c.set(Setting::Mode(mode.as_str().into()), cx).unwrap();
    });
    chat
}

pub(super) fn send(chat: &Entity<Chat>, prompt: &str, cx: &mut TestAppContext) {
    assert!(chat.update(cx, |c, cx| c.send(prompt, cx)));
}

pub(super) fn current(chat: &Entity<Chat>, cx: &mut TestAppContext) -> Entity<Session> {
    chat.read_with(cx, |c, _| c.current().unwrap().clone())
}

pub(super) fn done(chat: &Entity<Chat>, cx: &mut TestAppContext) -> Entity<Session> {
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    current(chat, cx)
}

fn scan(cx: &mut TestAppContext) {
    let scan = cx.update(|cx| Scope::local(String::new()).edit_agents(cx, Edit::Scan));
    cx.foreground_executor().block_test(scan).unwrap();
}

fn install_claude(f: &Fixture, version: &str, cx: &mut TestAppContext) {
    std::fs::write(f.dir.path().join("claude-config/fake-version"), version).unwrap();
    scan(cx);
}

/// The chat's session after `old`, once it is ready.
pub(super) fn swapped(
    chat: &Entity<Chat>,
    old: &Entity<Session>,
    cx: &mut TestAppContext,
) -> Entity<Session> {
    wait_until(cx, |cx| {
        let now = chat.read(cx).current().unwrap();
        now != old && !matches!(now.read(cx).state, State::Starting)
    });
    let new = current(chat, cx);
    assert_eq!(
        new.read_with(cx, |s, _| s.id.clone()),
        old.read_with(cx, |s, _| s.id.clone())
    );
    new
}

#[gpui::test]
fn a_restart_waits_for_the_turn_and_keeps_the_queue_model_and_mode(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    let returned = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = returned.clone();
    cx.update(|cx| {
        cx.subscribe(&chat, move |_, _: &chat::Returned, _| seen.set(true))
            .detach();
    });
    chat.update(cx, |c, cx| c.set(Setting::Model("opus".into()), cx))
        .unwrap();
    send(&chat, "wait go; say first", cx);
    send(&chat, "say queued", cx);
    let old = current(&chat, cx);
    wait_until(cx, |cx| old.read(cx).turn_at().is_some());

    install_claude(&f, "2.1.401", cx);
    wait_until(cx, |cx| old.read(cx).newer() == Some("2.1.401"));
    assert!(old.read_with(cx, |s, _| !s.renewing()));
    chat.update(cx, |c, cx| c.restart(cx));
    assert!(old.read_with(cx, |s, _| s.renewing() && s.state == State::Running));
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();

    let new = swapped(&chat, &old, cx);
    done(&chat, cx);
    assert!(old.read_with(cx, |s, _| lines(&s.items).contains(&"first".into())));
    new.read_with(cx, |s, _| {
        let said = lines(&s.items);
        assert!(said.contains(&"queued".into()), "{said:?}");
        assert!(
            said.contains(&"Restarted on Claude 2.1.401.".into()),
            "{said:?}"
        );
        assert_eq!(s.version.as_deref(), Some("2.1.401"));
        assert_eq!(
            (s.option("mode"), s.option("model")),
            (Some("ask"), Some("opus"))
        );
        assert!(s.newer().is_none() && !s.renewing());
    });
    assert!(!returned.get());
}

#[gpui::test]
fn a_restart_waits_for_background_commands(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "background server", cx);
    wait_until(cx, |cx| {
        let s = chat.read(cx).current().unwrap().read(cx);
        s.state == State::Idle && !s.tasks.is_empty()
    });
    let old = current(&chat, cx);
    install_claude(&f, "2.1.401", cx);
    wait_until(cx, |cx| old.read(cx).renewing());
    cx.run_until_parked();
    assert_eq!(current(&chat, cx), old);

    let task = old.read_with(cx, |s, _| s.tasks[0].id.clone());
    old.read_with(cx, |s, _| s.stop_task(&task));
    swapped(&chat, &old, cx);
}

#[gpui::test]
fn a_restart_now_stops_the_turn_and_the_queue_goes_on(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "stall", cx);
    let old = current(&chat, cx);
    wait_until(cx, |cx| old.read(cx).turn_at().is_some());
    assert!(chat.update(cx, |c, cx| c.queue("say queued", cx)));
    chat.update(cx, |c, cx| c.restart_now(cx));
    let new = swapped(&chat, &old, cx);
    done(&chat, cx);
    let said = new.read_with(cx, |s, _| lines(&s.items));
    assert!(said.contains(&"queued".into()), "{said:?}");
    assert!(said.iter().any(|l| l.starts_with("Restarted on Claude")));
}

#[gpui::test]
fn a_restart_now_ends_a_deaf_agent_and_opens_the_next(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "hang", cx);
    let old = current(&chat, cx);
    wait_until(cx, |cx| old.read(cx).turn_at().is_some());
    chat.update(cx, |c, cx| c.restart_now(cx));
    cx.executor().advance_clock(STOP_WAIT);
    let new = swapped(&chat, &old, cx);
    assert!(new.read_with(cx, |s, _| s.state == State::Idle));
}

#[gpui::test]
fn a_restart_now_ends_background_commands_and_keeps_the_wait(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "background server", cx);
    wait_until(cx, |cx| {
        let s = chat.read(cx).current().unwrap().read(cx);
        s.state == State::Idle && !s.tasks.is_empty()
    });
    let old = current(&chat, cx);
    let until = detached_core::os::now_ms() + 3_600_000;
    old.update(cx, |s, cx| s.wait_for_reset(until, false, cx));
    let retry = Retry {
        due: until,
        wake: false,
    };
    old.update(cx, |s, cx| s.wait_to_retry(retry, cx));
    chat.update(cx, |c, cx| c.restart_now(cx));
    let new = swapped(&chat, &old, cx);
    new.read_with(cx, |s, _| {
        assert!(s.tasks.is_empty());
        assert_eq!(s.limited_until(), Some(until));
        assert!(s.retry_at.is_some());
    });
}

#[gpui::test]
fn a_free_chat_in_auto_moves_by_itself_but_never_to_a_blocked_version(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "say hi", cx);
    let old = done(&chat, cx);
    cx.update(|cx| {
        Agents::global(cx).update(cx, |a, _| {
            a.catalog = Some(Catalog {
                serial: 1,
                adapters: vec![],
                cli: vec![CliRule {
                    name: CLAUDE.cli.into(),
                    min_cli: None,
                    blocked_cli: vec![Version::new(2, 1, 401)],
                }],
            });
        });
    });
    install_claude(&f, "2.1.401", cx);
    wait_until(cx, |cx| {
        let row = Agents::global(cx).read(cx).row(CLAUDE.id).unwrap();
        row.cli
            .as_ref()
            .is_some_and(|c| c.version == Some(Version::new(2, 1, 401)))
    });
    cx.run_until_parked();
    assert!(old.read_with(cx, |s, _| s.newer().is_none()));
    assert_eq!(current(&chat, cx), old);

    install_claude(&f, "2.1.402", cx);
    let new = swapped(&chat, &old, cx);
    send(&chat, "session", cx);
    done(&chat, cx);
    new.read_with(cx, |s, _| {
        let said = lines(&s.items);
        assert!(said.iter().any(|l| l.starts_with("resumed")), "{said:?}");
    });
}

#[gpui::test]
fn a_restart_that_fails_keeps_the_conversation_and_queue_for_another_try(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "wait go; say first", cx);
    send(&chat, "say queued", cx);
    let old = current(&chat, cx);
    wait_until(cx, |cx| old.read(cx).turn_at().is_some());
    let fake = f.dir.path().join("claude-config/fake.json");
    std::fs::write(&fake, r#"{"init_exit":true}"#).unwrap();
    chat.update(cx, |c, cx| c.restart(cx));
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();

    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    let failed = current(&chat, cx);
    assert_ne!(failed, old);
    chat.read_with(cx, |c, cx| {
        assert_eq!(c.queued(cx), ["say queued"]);
        let feed: Vec<_> = c.feed(cx).map(|(_, i)| i.clone()).collect();
        assert!(lines(&feed).contains(&"first".into()));
        assert!(matches!(feed.last(), Some(Item::Error(_))), "{feed:?}");
        assert!(c.can_restart(cx) && !c.busy(cx));
    });

    std::fs::remove_file(fake).unwrap();
    chat.update(cx, |c, cx| c.restart(cx));
    let new = swapped(&chat, &old, cx);
    done(&chat, cx);
    assert!(new.read_with(cx, |s, _| lines(&s.items).contains(&"queued".into())));
}

#[gpui::test]
fn restart_all_moves_codex_chats(cx: &mut TestAppContext) {
    let f = boot_codex(cx);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "say hi", cx);
    let old = done(&chat, cx);
    std::fs::write(f.core.data_dir.join("codex-home/fake-version"), "0.167.0").unwrap();
    scan(cx);
    wait_until(cx, |cx| {
        chat::outdated(&Machine::Local, &CODEX, cx) == [chat.clone()]
    });
    let all =
        cx.update(|cx| Scope::local(String::new()).edit_agents(cx, Edit::Restart(CODEX.id.into())));
    cx.foreground_executor().block_test(all).unwrap();
    let new = swapped(&chat, &old, cx);
    assert_eq!(
        new.read_with(cx, |s, _| s.version.clone()).as_deref(),
        Some("0.167.0")
    );
}

#[gpui::test]
fn an_acp_chat_moves_to_the_adapter_installed_since(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Acp);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "say hi", cx);
    let old = done(&chat, cx);
    install(&f.core, "1.0.1");
    scan(cx);
    wait_until(cx, |cx| old.read(cx).newer() == Some("1.0.1"));
    chat.update(cx, |c, cx| c.restart(cx));
    let new = swapped(&chat, &old, cx);
    assert_eq!(
        new.read_with(cx, |s, _| s.version.clone()).as_deref(),
        Some("1.0.1")
    );
}

#[gpui::test]
fn the_next_agent_keeps_the_mode_or_takes_a_stricter_one(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Acp);
    let on = |c: &mut Config| c.antigravity = true;
    f.core.change_block(BLOCK, on).unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| chat::provider_config(cx).shows(&ANTIGRAVITY));
    let chat = chat_in(&f, Mode::Full, cx);
    send(&chat, "say hi", cx);
    done(&chat, cx);
    let goes_on = |p: &'static Provider, cx: &mut TestAppContext| {
        chat.update(cx, |c, cx| {
            assert!(c.go_on_with(p, cx), "{}", p.id);
            assert!(c.ways(cx).contains(&c.way(cx)));
            c.way(cx)
        })
    };
    for p in [&CLAUDE, &ANTIGRAVITY, &CODEX] {
        assert_eq!(goes_on(p, cx), Mode::Full, "{}", p.id);
    }
    untrust(&f);
    chat.update(cx, |c, cx| c.check_trust(cx));
    wait_until(cx, |cx| chat.read(cx).review.is_some());
    for (p, who) in [(&CLAUDE, "Claude"), (&ANTIGRAVITY, "Antigravity")] {
        assert_eq!(goes_on(p, cx), Mode::Auto);
        let told = format!("{who} does not offer “Never asks” here. It goes on with “On its own”.");
        let s = current(&chat, cx);
        assert!(s.read_with(cx, |s, _| lines(&s.items).contains(&told)));
        goes_on(&CODEX, cx);
    }
}

#[gpui::test]
fn a_mode_picked_while_the_agent_is_gone_is_shown(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "die", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    let plan = Setting::Mode(Mode::Plan.as_str().into());
    chat.update(cx, |c, cx| c.set(plan, cx)).unwrap();
    assert_eq!(chat.read_with(cx, |c, cx| c.way(cx)), Mode::Plan);
}
