//! A stop, and the end of an agent deaf to it.

use super::renew::{chat_in, current, done, send, swapped};
use super::*;
use crate::calls::EditSession;
use crate::chat::Chat;
use crate::session::turns::STOP_WAIT;

fn running(chat: &Entity<Chat>, cx: &mut TestAppContext) -> Entity<Session> {
    wait_until(cx, |cx| {
        let s = chat.read(cx).current().unwrap().read(cx);
        s.turn_at().is_some()
    });
    current(chat, cx)
}

fn ends_and_goes_on(f: &Fixture, deaf: &str, cx: &mut TestAppContext) {
    let chat = chat_in(f, Mode::Ask, cx);
    send(&chat, "say first", cx);
    done(&chat, cx);
    send(&chat, deaf, cx);
    let old = running(&chat, cx);

    chat.update(cx, |c, cx| c.stop(cx));
    assert!(old.read_with(cx, |s, _| s.stopping()));
    cx.executor()
        .advance_clock(STOP_WAIT - Duration::from_millis(1));
    cx.run_until_parked();
    assert!(old.read_with(cx, |s, _| s.stopping()));
    cx.executor().advance_clock(Duration::from_millis(1));
    wait_until(cx, |cx| matches!(old.read(cx).state, State::Ended(_)));
    chat.read_with(cx, |c, cx| {
        assert_eq!(c.state(cx), crate::chat::State::Stopped);
        assert!(!c.busy(cx));
        let said = lines(&old.read(cx).items);
        assert!(said.iter().any(|l| l.contains("did not stop")), "{said:?}");
    });

    send(&chat, "say again", cx);
    let new = swapped(&chat, &old, cx);
    done(&chat, cx);
    assert!(new.read_with(cx, |s, _| lines(&s.items).contains(&"again".into())));
}

#[gpui::test]
fn a_claude_deaf_to_stop_loses_its_process_and_the_next_message_goes_on(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    ends_and_goes_on(&f, "hang", cx);
}

#[gpui::test]
fn a_codex_deaf_to_stop_loses_its_process_and_the_next_message_goes_on(cx: &mut TestAppContext) {
    let f = boot_codex(cx);
    std::fs::write(f.core.data_dir.join("codex-home/ignore-interrupt"), "").unwrap();
    ends_and_goes_on(&f, "stall", cx);
}

#[gpui::test]
fn an_adapter_deaf_to_stop_loses_its_process_and_the_next_message_goes_on(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Acp);
    std::fs::write(Path::new(&f.repo).join("deaf-cancel"), "").unwrap();
    ends_and_goes_on(&f, "stall", cx);
}

#[gpui::test]
fn a_message_sent_while_a_deaf_agent_stops_goes_out_in_the_next_process(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "hang", cx);
    let old = running(&chat, cx);
    chat.update(cx, |c, cx| c.stop(cx));
    send(&chat, "say later", cx);
    cx.executor().advance_clock(STOP_WAIT);
    let new = swapped(&chat, &old, cx);
    done(&chat, cx);
    assert!(new.read_with(cx, |s, _| lines(&s.items).contains(&"later".into())));
}

#[gpui::test]
fn only_a_stopped_turn_can_lose_its_process(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "stall", cx);
    let s = running(&chat, cx);
    chat.update(cx, |c, cx| c.stop(cx));
    send(&chat, "wait go; say slow", cx);
    wait_until(cx, |cx| {
        let s = s.read(cx);
        !s.stopping() && s.turn_at().is_some()
    });
    cx.executor().advance_clock(STOP_WAIT * 10);
    cx.run_until_parked();
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    assert_eq!(done(&chat, cx), s);
    assert!(s.read_with(cx, |s, _| lines(&s.items).contains(&"slow".into())));
}

/// A mission whose chat runs `prompt`.
fn mission_at_work(
    f: &Fixture,
    prompt: &str,
    cx: &mut TestAppContext,
) -> (Scope, String, Entity<Session>) {
    f.list(cx);
    let ws = cx.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    let (_, set) = sessions::new_mission(&f.core, Some(&ws)).unwrap();
    let id = set.id.clone();
    let repo = sessions::chat_root(&f.core, &ws, &id).unwrap().join("chat");
    let chat = cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.session_saved(&ws, set, false, cx));
        let repo = repo.display().to_string();
        crate::chat::local(ws.clone(), id.clone(), repo, 0, vec![], cx)
    });
    send(&chat, prompt, cx);
    wait_until(cx, |cx| {
        let s = chat.read(cx).current().unwrap().read(cx);
        s.turn_at().is_some() || !s.tasks.is_empty()
    });
    (Scope::local(ws), id, current(&chat, cx))
}

fn goes_away(prompt: &str, edit: fn(String) -> EditSession, cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (scope, id, s) = mission_at_work(&f, prompt, cx);
    let done = cx.read(|cx| scope.edit_session(cx, edit(id.clone())));
    cx.foreground_executor().block_test(done).unwrap();
    assert_eq!(state(&s, cx), State::Ended(End::Closed));
    let left = sessions::get(&f.core, &scope.id().workspace, &id);
    assert!(left.is_err() || left.unwrap().archived.is_some());
}

#[gpui::test]
fn an_archive_stops_the_agent_even_a_deaf_one(cx: &mut TestAppContext) {
    goes_away("hang", EditSession::Archive, cx);
}

#[gpui::test]
fn an_archive_ends_the_agent_s_background_command(cx: &mut TestAppContext) {
    goes_away("background server", EditSession::Archive, cx);
}

#[gpui::test]
fn a_delete_stops_the_agent_even_a_deaf_one(cx: &mut TestAppContext) {
    goes_away("hang", |id| EditSession::Delete(vec![id]), cx);
}

#[gpui::test]
fn an_archive_refused_for_other_work_leaves_the_agent_at_work(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (scope, id, s) = mission_at_work(&f, "stall", cx);
    cx.update(|cx| crate::workset::register_shell_blocker(cx, |_, _| Some("vim".into())));
    let done = cx.read(|cx| scope.edit_session(cx, EditSession::Archive(id)));
    let refused = cx.foreground_executor().block_test(done).unwrap_err();
    assert!(refused.to_string().contains("vim is running"), "{refused}");
    assert!(s.read_with(cx, |s, _| s.state == State::Running && !s.stopping()));
}
