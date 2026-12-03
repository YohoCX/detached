//! Crashes, failed turns and limits in chats and workers left to run by themselves.

use detached_core::backend::Setting;

use super::*;
use crate::chat::{self, Chat, State as ChatState};

fn chat_in(f: &Fixture, mode: Mode, cx: &mut TestAppContext) -> Entity<Chat> {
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
    chat.update(cx, |c, cx| c.set(Setting::Mode(mode.as_str().into()), cx))
        .unwrap();
    chat
}

fn chat_state(chat: &Entity<Chat>, cx: &mut TestAppContext) -> ChatState {
    chat.read_with(cx, |c, cx| c.state(cx))
}

fn send(chat: &Entity<Chat>, prompt: &str, cx: &mut TestAppContext) {
    assert!(chat.update(cx, |c, cx| c.send(prompt, cx)));
}

#[gpui::test]
fn a_crash_or_failed_turn_shows_failed_and_a_stop_stopped(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "die", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    assert!(chat.read_with(cx, |c, cx| c.can_restart(cx)));

    chat.update(cx, |c, cx| c.restart(cx));
    send(&chat, "say back", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    send(&chat, "die", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) != ChatState::Working);
    assert_eq!(chat_state(&chat, cx), ChatState::Failed);

    chat.update(cx, |c, cx| c.restart(cx));
    send(&chat, "fail boom", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) != ChatState::Working);
    assert_eq!(chat_state(&chat, cx), ChatState::Failed);

    send(&chat, "stall", cx);
    wait_until(cx, |cx| {
        let c = chat.read(cx);
        c.current().is_some_and(|s| s.read(cx).turn_at().is_some())
    });
    chat.update(cx, |c, cx| c.stop(cx));
    wait_until(cx, |cx| chat.read(cx).state(cx) != ChatState::Working);
    assert_eq!(chat_state(&chat, cx), ChatState::Stopped);
}
