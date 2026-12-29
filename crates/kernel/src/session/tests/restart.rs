//! What a chat has yet to do when the app closes.

use detached_core::backend::{ChipKind, Part, Prompt};

use super::renew::{chat_in, current, done, send};
use super::*;
use crate::chat::{self, Chat, Chats, State as ChatState};
use crate::ui_state;

/// Closes the app and starts it again, on what was kept.
pub(super) fn restart(chat: &Entity<Chat>, cx: &mut TestAppContext) {
    let id = chat.read_with(cx, |c, cx| c.conversation(cx).map(String::from));
    chat.update(cx, |c, cx| c.end(cx));
    wait_until(cx, |cx| all(cx).all(|s| s.read(cx).id != id));
    cx.update(|cx| cx.set_global(Chats::default()));
    cx.update(chat::init);
}

/// The chat as its page restores it.
pub(super) fn restored(f: &Fixture, cx: &mut TestAppContext) -> Entity<Chat> {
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
    cx.update(|cx| chat::restore(&chat, cx));
    wait_until(cx, |cx| chat.read(cx).current().is_some());
    chat
}

fn queue(chat: &Entity<Chat>, cx: &App) -> Vec<Prompt> {
    let run = chat.read(cx).current().unwrap().read(cx);
    run.queue.iter().map(|s| s.prompt.clone()).collect()
}

fn said(chat: &Entity<Chat>, text: &str, cx: &App) -> bool {
    let run = chat.read(cx).current();
    run.is_some_and(|run| lines(&run.read(cx).items).iter().any(|line| line == text))
}

fn copies(f: &Fixture) -> usize {
    let files = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
    files(&f.core.data_dir.join("chats"))
        .flat_map(|chat| files(&chat.path()))
        // One that is still being written has a name of its own.
        .filter(|file| !file.file_name().to_string_lossy().starts_with('.'))
        .count()
}

#[gpui::test]
fn what_waits_comes_back_as_a_queue_with_its_files_and_goes_only_when_told(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    is_at_work(&chat, cx);
    let picture = Part::Image {
        mime: "image/png".into(),
        data: vec![1, 2, 3],
    };
    let notes = Part::File {
        path: "notes.txt".into(),
        text: Some("a note".into()),
    };
    let link = Part::File {
        path: Path::new(&f.repo).join("a.txt"),
        text: None,
    };
    let parts = vec![picture, notes, link];
    let with_files = Prompt {
        parts: parts.clone(),
        ..Prompt::default()
    };
    assert!(chat.update(cx, |c, cx| c.queue(with_files, cx)));
    assert!(chat.update(cx, |c, cx| c.queue("say later", cx)));
    wait_until(cx, |_| copies(&f) == 2);

    restart(&chat, cx);
    let chat = restored(&f, cx);
    wait_until(cx, |cx| queue(&chat, cx).len() == 2);
    cx.run_until_parked();
    chat.read_with(cx, |c, cx| {
        assert!(!c.busy(cx) && c.live(cx).is_none());
        let queue = queue(&chat, cx);
        assert_eq!(queue[0].parts, parts);
        let kinds: Vec<_> = queue[0].chips.iter().map(|c| c.kind).collect();
        assert_eq!(kinds, [ChipKind::Image, ChipKind::Text, ChipKind::Link]);
        assert_eq!(queue[1].text, "say later");
    });

    send(&chat, "say now", cx);
    wait_until(cx, |cx| queue(&chat, cx).is_empty());
    done(&chat, cx).read_with(cx, |s, _| {
        let said = lines(&s.items);
        let at = |line: &str| said.iter().position(|l| l == line).unwrap();
        assert!(at("> say now") < at("> say later"), "{said:?}");
    });
    let key = chat.read_with(cx, |c, _| c.ui_key("chat.queue"));
    assert!(cx.read(|cx| ui_state::value(&key, cx).is_none()));
    // Nothing waits any more, so the next start clears the copies.
    restart(&chat, cx);
    wait_until(cx, |_| copies(&f) == 0);
}

/// The agent has the message and works on it.
fn is_at_work(chat: &Entity<Chat>, cx: &mut TestAppContext) {
    send(chat, "say begun; wait never", cx);
    wait_until(cx, |cx| said(chat, "begun", cx));
}

/// A chat that was closed with the app while "say later" waited in it, and its conversation.
fn closed_with_a_queue(f: &Fixture, chat: &Entity<Chat>, cx: &mut TestAppContext) -> String {
    send(chat, "say first", cx);
    done(chat, cx);
    is_at_work(chat, cx);
    assert!(chat.update(cx, |c, cx| c.queue("say later", cx)));
    let id = current(chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    wait_until(cx, |_| {
        let index = detached_core::chat_index::index(&f.core);
        index.get(&id).is_some_and(|e| e.home.is_some())
    });
    restart(chat, cx);
    id
}

#[gpui::test]
fn what_waits_goes_to_an_agent_a_report_wakes(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let old = chat_in(&f, Mode::Ask, cx);
    let id = closed_with_a_queue(&f, &old, cx);
    cx.update(|cx| {
        inbox::set_wake(cx, &id, true);
        let told = inbox::report_as(cx, inbox::DETACHED, &id, "a".into(), "Done".into());
        crate::spawn(cx, async move |cx| {
            told.await.unwrap();
            cx.update(|cx| chat::open_conductor(cx, id));
        })
        .detach();
    });
    wait_until(cx, |cx| {
        let chat = chat::locals(cx).next();
        chat.is_some_and(|c| !c.read(cx).busy(cx) && said(c, "later", cx))
    });
}

#[gpui::test]
fn what_waits_comes_back_when_another_machine_opens_the_mission(cx: &mut TestAppContext) {
    use crate::calls::OpenChat;
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).id().unwrap().to_owned()));
    let open = |open: OpenChat, cx: &mut TestAppContext| {
        let opened = cx.read(|cx| scope.open_chat(cx, open));
        let at = cx.foreground_executor().block_test(opened).unwrap();
        let chat = cx.read(|cx| chat::by_id(scope.id(), &at.id, cx).unwrap());
        (at.workset, chat)
    };
    let (workset, old) = open(OpenChat::Mission, cx);
    closed_with_a_queue(&f, &old, cx);
    wait_until(cx, |cx| {
        !chat::placed(&scope.id().workspace, &workset, cx).is_empty()
    });
    let again = OpenChat::New {
        workset,
        repo: None,
        prompt: None,
    };
    let (_, chat) = open(again, cx);
    wait_until(cx, |cx| queue(&chat, cx).len() == 1);
    assert!(cx.read(|cx| chat.read(cx).live(cx).is_none()));
}

#[gpui::test]
fn a_closed_chat_takes_its_queue_and_its_files_with_it(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "wait never", cx);
    let picture = Prompt {
        parts: vec![Part::Image {
            mime: "image/png".into(),
            data: vec![1],
        }],
        ..Prompt::default()
    };
    assert!(chat.update(cx, |c, cx| c.queue(picture, cx)));
    wait_until(cx, |_| copies(&f) == 1);
    let key = chat.read_with(cx, |c, _| c.ui_key("chat.queue"));
    assert!(cx.read(|cx| ui_state::value(&key, cx).is_some()));
    cx.update(|cx| chat::close(&chat, cx));
    assert!(cx.read(|cx| ui_state::value(&key, cx).is_none()));
    wait_until(cx, |_| copies(&f) == 0);
}

#[gpui::test]
fn what_waits_stays_with_a_conversation_in_history_and_goes_with_a_deleted_one(
    cx: &mut TestAppContext,
) {
    use crate::calls::HistoryEdit;
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).id().unwrap().to_owned()));
    let shown = chat_in(&f, Mode::Ask, cx);
    send(&shown, "say first", cx);
    done(&shown, cx);
    send(&shown, "say Begun; wait never", cx);
    // One it has not heard comes back too.
    wait_until(cx, |cx| said(&shown, "Begun", cx));
    let picture = Prompt {
        text: "say later".into(),
        parts: vec![Part::Image {
            mime: "image/png".into(),
            data: vec![1],
        }],
        ..Prompt::default()
    };
    assert!(shown.update(cx, |c, cx| c.queue(picture, cx)));
    wait_until(cx, |_| copies(&f) == 1);
    let id = current(&shown, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    let mut edit = HistoryEdit {
        provider: "claude".into(),
        repo: f.repo.clone(),
        id: id.clone(),
        archived: Some(false),
    };
    let host_id = shown.read_with(cx, |c, _| c.id().to_owned());
    let ended = cx.read(|cx| scope.end_chat(cx, host_id, None));
    cx.foreground_executor().block_test(ended).unwrap();
    let all = |cx: &App| chat::locals(cx).cloned().collect::<Vec<_>>();
    assert!(cx.read(|cx| all(cx).is_empty()));

    let back = cx.read(|cx| scope.edit_chat_history(cx, edit.clone()));
    cx.foreground_executor().block_test(back).unwrap();
    let chat = chat_in(&f, Mode::Ask, cx);
    chat.update(cx, |c, cx| c.open_past(&adapters::CLAUDE, id, cx));
    wait_until(cx, |cx| queue(&chat, cx).len() == 1);
    assert_eq!(cx.read(|cx| queue(&chat, cx)[0].parts.len()), 1);
    assert!(cx.read(|cx| chat.read(cx).live(cx).is_none()));

    edit.archived = Some(true);
    let away = cx.read(|cx| scope.edit_chat_history(cx, edit.clone()));
    cx.foreground_executor().block_test(away).unwrap();
    assert_eq!(copies(&f), 1);
    edit.archived = None;
    let gone = cx.read(|cx| scope.edit_chat_history(cx, edit));
    cx.foreground_executor().block_test(gone).unwrap();
    wait_until(cx, |_| copies(&f) == 0);
}

#[gpui::test]
fn a_conversation_taken_back_out_of_history_has_its_place_again(cx: &mut TestAppContext) {
    use crate::calls::{HistoryEdit, OpenChat};
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).id().unwrap().to_owned()));
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "say first", cx);
    done(&chat, cx);
    let id = current(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    let n = chat.read_with(cx, |c, _| c.number);
    let edit = HistoryEdit {
        provider: "claude".into(),
        repo: f.repo.clone(),
        id: id.clone(),
        archived: Some(true),
    };
    let away = cx.read(|cx| scope.edit_chat_history(cx, edit));
    cx.foreground_executor().block_test(away).unwrap();
    wait_until(cx, |cx| {
        chat::placed(&scope.id().workspace, sessions::MAIN, cx).is_empty()
    });
    detached_core::chat_index::archive(&f.core, &id, false).unwrap();
    // The index is read once for each, one after another, and knows of it only after the last.
    for _ in 0..50 {
        cx.update(crate::session::history_changed);
    }
    let open = OpenChat::Resume {
        workset: sessions::MAIN.into(),
        repo: f.repo.clone(),
        provider: "claude".into(),
        id,
    };
    let opened = cx.read(|cx| scope.open_chat(cx, open));
    let at = cx.foreground_executor().block_test(opened).unwrap();
    let back = cx.read(|cx| chat::by_id(scope.id(), &at.id, cx).unwrap());
    assert_eq!(back.read_with(cx, |c, _| c.number), n);
}

#[gpui::test]
fn a_chat_that_waits_for_a_reset_waits_again_and_goes_on(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Auto, cx);
    let at = detached_core::os::now_ms() / 1000 + 600;
    send(&chat, &format!("limited-until {at}"), cx);
    wait_until(cx, |cx| {
        let run = chat.read(cx).current().unwrap();
        run.read(cx).resume_at.is_some()
    });
    assert!(chat.update(cx, |c, cx| c.queue("say later", cx)));

    restart(&chat, cx);
    let waits = |cx: &App| {
        let chat = chat::locals(cx).next()?.read(cx);
        chat.current()?.read(cx).resume_at
    };
    wait_until(cx, |cx| waits(cx).is_some());
    let chat = cx.read(|cx| chat::locals(cx).next().unwrap().clone());
    wait_until(cx, |cx| {
        let run = chat.read(cx).current().unwrap().read(cx);
        run.state == State::Idle && run.resume_at == Some(at * 1000)
    });
    assert_eq!(
        chat.read_with(cx, |c, cx| c.queued(cx).join("")),
        "say later"
    );

    // The limit resets while the app is closed.
    let key = chat.read_with(cx, |c, _| c.ui_key("chat.queue"));
    restart(&chat, cx);
    cx.update(|cx| {
        let mut kept: Value = ui_state::get(&key, cx).unwrap();
        kept["goes_on"]["at"] = 1.into();
        ui_state::set(&key, kept, cx);
    });
    wait_until(cx, |cx| {
        chat::locals(cx).next().is_some_and(|c| {
            c.read(cx).state(cx) == ChatState::Done && c.read(cx).queued(cx).is_empty()
        })
    });
    let chat = cx.read(|cx| chat::locals(cx).next().unwrap().clone());
    current(&chat, cx).read_with(cx, |s, _| {
        let said = lines(&s.items);
        assert!(said.contains(&"later".into()), "{said:?}");
    });
}

#[gpui::test]
fn a_turn_to_be_tried_again_is_tried_after_a_restart(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(
        &chat,
        "fake: first once api-error 529 API Error: Overloaded",
        cx,
    );
    let retry = |cx: &App| {
        let chat = chat::locals(cx).next()?.read(cx);
        chat.current()?.read(cx).retry_at
    };
    wait_until(cx, |cx| retry(cx).is_some());
    let due = cx.read(retry).unwrap().due;

    restart(&chat, cx);
    wait_until(cx, |cx| retry(cx).is_some());
    let chat = cx.read(|cx| chat::locals(cx).next().unwrap().clone());
    wait_until(cx, |cx| {
        let run = chat.read(cx).current().unwrap().read(cx);
        run.state == State::Idle && run.retry_at.is_some()
    });
    current(&chat, cx).read_with(cx, |s, _| {
        assert_eq!((s.retry_at.unwrap().due, s.retries), (due, 1));
    });
    crate::clock::pass(cx, Duration::from_secs(31));
    let s = done(&chat, cx);
    s.read_with(cx, |s, _| {
        assert!(s.items.contains(&Item::User(CONTINUE.into())));
        assert_eq!(s.retries, 0);
    });
}

#[gpui::test]
fn a_waiting_chat_reopens_after_its_tab_was_reused(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Auto, cx);
    let at = detached_core::os::now_ms() / 1000 + 600;
    send(&chat, &format!("limited-until {at}"), cx);
    wait_until(cx, |cx| {
        let run = chat.read(cx).current().unwrap();
        run.read(cx).resume_at == Some(at * 1000)
    });
    assert!(chat.update(cx, |c, cx| c.queue("say later", cx)));
    let id = current(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    wait_until(cx, |_| {
        detached_core::chat_index::index(&f.core)
            .get(&id)
            .is_some_and(|e| e.home.is_some())
    });
    let home = detached_core::chat_index::index(&f.core)
        .get(&id)
        .and_then(|e| e.home.clone())
        .unwrap();
    // Another conversation takes tab 0, clearing `id`'s `home.tab`.
    detached_core::chat_index::place(&f.core, "other-tab-0", &f.repo, home).unwrap();

    // First restart: tab 0 restores before `open_waiting` finishes and must not clobber `id`.
    restart(&chat, cx);
    let tab0 = restored(&f, cx);
    let reopened_chat = |cx: &App| {
        chat::locals(cx)
            .find(|c| c.read(cx).conversation(cx) == Some(id.as_str()))
            .cloned()
    };
    wait_until(cx, |cx| reopened_chat(cx).is_some());
    let reopened = cx.read(reopened_chat).unwrap();
    wait_until(cx, |cx| {
        reopened.read(cx).current().is_some_and(|s| {
            let s = s.read(cx);
            s.state == State::Idle && s.resume_at == Some(at * 1000)
        })
    });
    assert!(tab0.read_with(cx, |c, cx| c.queued(cx).is_empty()));
    assert_eq!(
        reopened.read_with(cx, |c, cx| c.queued(cx).join("")),
        "say later"
    );

    // Second restart: tab 1 is reused and not restored, so `open_waiting` moves the queue itself.
    let slot = reopened.read_with(cx, |c, _| c.number);
    wait_until(cx, |_| {
        detached_core::chat_index::index(&f.core)
            .get(&id)
            .and_then(|e| e.home.as_ref())
            .and_then(|h| h.tab)
            == Some(slot)
    });
    let home = detached_core::chat_index::index(&f.core)
        .get(&id)
        .and_then(|e| e.home.clone())
        .unwrap();
    detached_core::chat_index::place(&f.core, "other-tab-1", &f.repo, home).unwrap();
    restart(&reopened, cx);
    wait_until(cx, |cx| reopened_chat(cx).is_some());
    let again = cx.read(reopened_chat).unwrap();
    wait_until(cx, |cx| {
        again.read(cx).current().is_some_and(|s| {
            let s = s.read(cx);
            s.state == State::Idle && s.resume_at == Some(at * 1000)
        })
    });
    assert_eq!(
        again.read_with(cx, |c, cx| c.queued(cx).join("")),
        "say later"
    );
}
