//! What a chat has yet to do when the app closes.

use detached_core::backend::{ChipKind, Prompt};
use detached_core::chat_index;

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
    restart_known(f, chat, cx)
}

/// `restart` once the conversation has its place in the index.
fn restart_known(f: &Fixture, chat: &Entity<Chat>, cx: &mut TestAppContext) -> String {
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
    // Nothing of the app runs meanwhile: once the agent answers, the queue goes with its conversation.
    let begun = std::time::Instant::now();
    while copies(&f) == 0 {
        assert!(begun.elapsed().as_secs() < 30);
        std::thread::yield_now();
    }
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
    let projects = f.dir.path().join("claude-config/projects");
    let aside = f.dir.path().join("aside");
    std::fs::rename(&projects, &aside).unwrap();
    std::fs::write(&projects, "").unwrap();
    let kept = cx.read(|cx| scope.edit_chat_history(cx, edit.clone()));
    cx.foreground_executor().block_test(kept).unwrap_err();
    assert_eq!(copies(&f), 1);
    std::fs::remove_file(&projects).unwrap();
    std::fs::rename(&aside, &projects).unwrap();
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
    let waits = move |chat: &Entity<Chat>, cx: &App| {
        let run = chat.read(cx).current();
        run.is_some_and(|s| s.read(cx).resume_at == Some(at * 1000))
    };
    wait_until(cx, |cx| waits(&chat, cx));
    assert!(chat.update(cx, |c, cx| c.queue("say later", cx)));
    let id = current(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());

    // Another conversation takes its number, and first is on screen after the restart, then not.
    let mut chat = chat;
    for (other, shown) in [("one", true), ("two", false)] {
        let number = chat.read_with(cx, |c, _| c.number);
        let home = || chat_index::index(&f.core).remove(&id)?.home;
        wait_until(cx, |_| home().is_some_and(|h| h.tab == Some(number)));
        chat_index::place(&f.core, other, &f.repo, home().unwrap()).unwrap();
        restart(&chat, cx);
        let instead = shown.then(|| restored(&f, cx));
        let reopened = |cx: &App| {
            chat::locals(cx)
                .find(|c| c.read(cx).shows(&id, cx))
                .cloned()
        };
        wait_until(cx, |cx| reopened(cx).is_some_and(|c| waits(&c, cx)));
        chat = cx.read(reopened).unwrap();
        cx.read(|cx| assert_eq!(chat.read(cx).queued(cx), ["say later"]));
        if let Some(instead) = instead {
            assert!(instead.read_with(cx, |c, cx| c.queued(cx).is_empty()));
        }
    }
}

fn stop(chat: &Entity<Chat>, cx: &mut TestAppContext) {
    chat.update(cx, |c, cx| c.stop(cx));
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Stopped);
}

fn picture(text: &str) -> Prompt {
    Prompt {
        text: text.into(),
        parts: vec![Part::Image {
            mime: "image/png".into(),
            data: vec![1],
        }],
        ..Prompt::default()
    }
}

/// What the box of `chat` gets, as the page takes it.
fn box_gets(chat: &Entity<Chat>, cx: &mut TestAppContext) -> Prompt {
    wait_until(cx, |cx| chat.read(cx).has_returned());
    chat.update(cx, |c, cx| c.take_returned(cx)).unwrap()
}

#[gpui::test]
fn a_message_to_a_conversation_open_elsewhere_comes_back_to_the_box(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let elsewhere = open(&f, Kind::Chat, cx);
    turn(&elsewhere, "say hello", cx);
    let id = elsewhere.read_with(cx, |s, _| s.id.clone().unwrap());
    let chat = chat_in(&f, Mode::Ask, cx);
    chat.update(cx, |c, cx| {
        c.has_box = true;
        c.open_past(&adapters::CLAUDE, id, cx);
    });
    assert!(chat.update(cx, |c, cx| c.send(picture("say lost"), cx)));
    let back = box_gets(&chat, cx);
    assert_eq!((&*back.text, back.parts.len()), ("say lost", 1));
}

#[gpui::test]
fn what_a_stop_gives_back_waits_for_the_box_over_a_restart(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Ask, cx);
    chat.update(cx, |c, _| c.has_box = true);
    is_at_work(&chat, cx);
    for message in [picture("say one"), picture("")] {
        assert!(chat.update(cx, |c, cx| c.queue(message, cx)));
    }
    stop(&chat, cx);
    is_at_work(&chat, cx);
    assert!(chat.update(cx, |c, cx| c.queue("say two", cx)));
    stop(&chat, cx);
    wait_until(cx, |_| copies(&f) == 2);

    restart_known(&f, &chat, cx);
    let chat = chat_in(&f, Mode::Ask, cx);
    chat.update(cx, |c, _| c.has_box = true);
    cx.update(|cx| chat::restore(&chat, cx));
    let back = box_gets(&chat, cx);
    assert_eq!((&*back.text, back.parts.len()), ("say one\n\nsay two", 2));
    let key = chat.read_with(cx, |c, _| c.ui_key("chat.queue"));
    assert!(cx.read(|cx| ui_state::value(&key, cx).is_none()));
}

#[gpui::test]
fn without_a_box_what_a_stop_gives_back_waits_in_the_queue(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    is_at_work(&chat, cx);
    assert!(chat.update(cx, |c, cx| c.queue("say later", cx)));
    stop(&chat, cx);
    assert_eq!(cx.read(|cx| queue(&chat, cx)[0].text.clone()), "say later");
    assert!(!cx.read(|cx| chat.read(cx).busy(cx)));

    let run = current(&chat, cx);
    let key = run.read_with(cx, |s, _| s.queue[0].queue_key);
    run.update(cx, |s, cx| s.edit_queue(key, QueueEdit::Send, cx));
    wait_until(cx, |cx| said(&chat, "later", cx));
}

#[gpui::test]
fn a_steer_and_a_stop_lose_nothing(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    chat.update(cx, |c, _| c.has_box = true);
    is_at_work(&chat, cx);
    assert!(chat.update(cx, |c, cx| c.queue("say later", cx)));
    send(&chat, "say now", cx);
    let run = current(&chat, cx);
    let going = run.read_with(cx, |s, _| s.queue.iter().map(|s| s.queue_key).max());
    run.update(cx, |s, cx| {
        s.edit_queue(going.unwrap(), QueueEdit::Send, cx)
    });
    assert!(run.read_with(cx, |s, _| s.is_steering()));
    chat.update(cx, |c, cx| c.stop(cx));
    cx.run_until_parked();
    let key = chat.read_with(cx, |c, _| c.ui_key("chat.queue"));
    let kept = cx.read(|cx| ui_state::value(&key, cx).unwrap().to_string());
    // An agent that took it before the stop has it in the chat.
    let now = |i: &Item| matches!(i, Item::User(text) if text == "say now");
    let has = run.read_with(cx, |s, _| s.items.iter().any(now));
    assert!(kept.contains("say later"), "{kept}");
    assert!(kept.contains("say now") != has, "{kept}");
}

#[gpui::test]
fn a_chat_begun_with_a_file_alone_comes_back(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Ask, cx);
    assert!(chat.update(cx, |c, cx| c.send(picture(""), cx)));
    done(&chat, cx);
    chat.read_with(cx, |c, cx| {
        assert!(c.conversation(cx).is_some());
        assert_eq!(c.topic(cx), Some("image.png"));
    });
    let id = restart_known(&f, &chat, cx);

    let chat = restored(&f, cx);
    chat.read_with(cx, |c, cx| {
        assert_eq!(c.conversation(cx), Some(id.as_str()))
    });
}

/// Takes the last of what waits out of the queue and writes `text` over it.
fn change(chat: &Entity<Chat>, text: &str, cx: &mut TestAppContext) {
    let key = current(chat, cx).read_with(cx, |s, _| s.queue.back().unwrap().queue_key);
    chat.update(cx, |c, cx| {
        assert!(c.take_queued(key, cx));
        c.edit_text(text.into(), cx);
    });
}

#[gpui::test]
fn a_message_that_is_changed_outlives_the_app_once_with_its_files(cx: &mut TestAppContext) {
    for prompt in [picture("say later"), picture(""), "say later".into()] {
        let f = boot_fake(cx, Fake::Claude);
        let chat = chat_in(&f, Mode::Ask, cx);
        is_at_work(&chat, cx);
        assert!(chat.update(cx, |c, cx| c.queue(prompt.clone(), cx)));
        change(&chat, "say changed", cx);
        wait_until(cx, |_| copies(&f) == prompt.parts.len());

        restart(&chat, cx);
        let chat = restored(&f, cx);
        wait_until(cx, |cx| !queue(&chat, cx).is_empty());
        let queue = chat.read_with(cx, |_, cx| queue(&chat, cx));
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].text, "say changed");
        assert_eq!(queue[0].parts, prompt.parts);
    }
}

#[gpui::test]
fn a_stop_gives_back_what_is_changed_and_nothing_goes(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    is_at_work(&chat, cx);
    for text in ["say one", "say two"] {
        assert!(chat.update(cx, |c, cx| c.queue(text, cx)));
    }
    change(&chat, "say changed", cx);
    chat.update(cx, |c, _| c.has_box = true);
    stop(&chat, cx);
    assert_eq!(box_gets(&chat, cx).text, "say one\n\nsay changed");
    chat.update(cx, |c, cx| {
        assert!(c.editing(cx).is_none());
        c.put_back_edited(cx);
        assert!(!c.busy(cx));
    });
}

#[gpui::test]
fn a_removed_message_that_cannot_wait_again_comes_to_the_box_whole(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    is_at_work(&chat, cx);
    let prompt = Prompt {
        text: "say later".into(),
        parts: vec![Part::File {
            path: "/notes.txt".into(),
            text: Some("notes".into()),
        }],
        ..Prompt::default()
    };
    let key = chat.update(cx, |c, cx| {
        assert!(c.queue(prompt.clone(), cx));
        let key = c.current().unwrap().read(cx).queue[0].queue_key;
        c.edit_queue(key, QueueEdit::Remove, cx).unwrap();
        c.terminal = true;
        assert!(c.edit_queue(key, QueueEdit::Restore, cx).is_err());
        c.removed_to_box(key, cx);
        key
    });
    let back = chat.update(cx, |c, cx| c.take_returned(cx)).unwrap();
    assert_eq!((back.text, back.parts), (prompt.text, prompt.parts));
    chat.update(cx, |c, cx| c.removed_to_box(key, cx));
    assert!(!chat.read_with(cx, |c, _| c.has_returned()));
}

#[gpui::test]
fn what_waits_for_its_owner_is_changed_and_removed_without_being_sent(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    is_at_work(&chat, cx);
    assert!(chat.update(cx, |c, cx| c.queue("say later", cx)));
    stop(&chat, cx);
    wait_until(cx, |cx| queue(&chat, cx).len() == 1);
    change(&chat, "say changed", cx);
    let key = chat.update(cx, |c, cx| {
        c.put_back_edited(cx);
        c.current().unwrap().read(cx).queue[0].queue_key
    });
    chat.update(cx, |c, cx| {
        c.edit_queue(key, QueueEdit::Remove, cx).unwrap();
        c.edit_queue(key, QueueEdit::Restore, cx).unwrap();
        assert!(!c.busy(cx));
    });
    let queue = chat.read_with(cx, |_, cx| queue(&chat, cx));
    assert_eq!(queue, [Prompt::from("say changed")]);
}

#[gpui::test]
fn a_message_that_was_not_heard_before_a_crash_goes_again_on_restart(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "say hello", cx);
    done(&chat, cx);
    send(&chat, "lost once; say Refunds go", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    chat.update(cx, |c, cx| c.restart(cx));
    wait_until(cx, |cx| said(&chat, "Refunds go", cx));
}

#[gpui::test]
fn what_is_said_again_in_the_same_words_is_not_taken_for_heard(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let s = open(&f, Kind::Chat, cx);
    // The log of some agents does not say where a turn ends.
    let before = [Item::User("continue".into()), Item::Text("Done".into())];
    s.update(cx, |s, _| {
        *s.items = before.to_vec();
        let again = s.to_give(Prompt::from("continue").into());
        assert!(!again.is_heard(&s.items));
        s.items.push(Item::User("continue".into()));
        assert!(again.is_heard(&s.items));

        // The first one stands there without an answer, as after an error.
        let ended = Item::PastTurn(Default::default());
        let unanswered = [ended.clone(), Item::User("continue".into())];
        *s.items = unanswered.to_vec();
        let again = s.to_give(Prompt::from("continue").into());
        assert!(!again.is_heard(&unanswered));

        // The conversation was made shorter since.
        *s.items = [&before[..], &before[..]].concat();
        let again = s.to_give(Prompt::from("continue").into());
        assert!(again.is_heard(&unanswered));
        assert!(!again.is_heard(&[ended]));

        *s.items = before.to_vec();
        s.history = s.items.len();
        s.discard_replayed();
        let again = s.to_give(Prompt::from("continue").into());
        assert!(!again.is_heard(&before));
    });
}

#[gpui::test]
fn a_file_alone_is_known_by_its_name(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let s = open(&f, Kind::Chat, cx);
    let picture = |name: &str| {
        let mut prompt = picture("");
        prompt.chips = vec![prompt.parts[0].chip().named(Some(name.into()))];
        prompt
    };
    s.update(cx, |s, _| {
        *s.items = vec![Item::Attached(picture("Image 1").chips())];
        s.items.push(Item::PastTurn(Default::default()));
        let sent = s.to_give(picture("Image 2").into());
        s.items.push(Item::Attached(picture("Image 3").chips()));
        assert!(!sent.is_heard(&s.items));
        s.items.push(Item::Attached(picture("Image 2").chips()));
        assert!(sent.is_heard(&s.items));
    });
}

#[gpui::test]
fn what_was_stopped_does_not_go_again_after_a_crash(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| {
        s.prompt("unheard once; say one".into(), cx);
    });
    let once = f.dir.path().join("claude-config/once");
    wait_until(cx, |_| once.exists());
    s.update(cx, |s, cx| {
        assert_eq!(s.unheard().count(), 1);
        s.cancel(cx);
        s.close(End::Crashed("gone".into()), cx);
        assert_eq!(s.unheard().count(), 0);
    });
}

#[gpui::test]
fn a_message_that_the_next_agent_got_after_a_crash_is_not_given_back(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    chat.update(cx, |c, _| c.has_box = true);
    send(&chat, "say hello", cx);
    done(&chat, cx);
    let run = current(&chat, cx);
    chat.update(cx, |c, cx| {
        c.send("say Refunds go", cx);
        // Before the snapshots of the turn are taken.
        run.update(cx, |s, cx| s.close(End::Crashed("gone".into()), cx));
        c.restart(cx);
    });
    wait_until(cx, |cx| said(&chat, "Refunds go", cx));
    cx.run_until_parked();
    chat.read_with(cx, |c, _| assert!(!c.has_returned()));
}

#[gpui::test]
fn receipts_are_kept_until_the_chat_is_closed(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    let from_afar = |text: &str, receipt: &str| Submission::new(text.into(), Some(receipt.into()));
    chat.update(cx, |c, cx| {
        c.submit(from_afar("say hello", "one"), cx).ok().unwrap()
    });
    done(&chat, cx);
    chat.read_with(cx, |c, cx| {
        assert!(ui_state::has(&c.ui_key("chat.heard"), "one", cx));
        assert!(ui_state::value(&c.ui_key("chat.queue"), cx).is_none());
    });
    cx.update(|cx| chat::close(&chat, cx));
    chat.read_with(cx, |c, cx| {
        assert!(ui_state::value(&c.ui_key("chat.heard"), cx).is_none());
    });
}

#[gpui::test]
fn what_waits_comes_to_the_box_of_a_chat_that_went_on_with_another_conversation(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let other = open(&f, Kind::Chat, cx);
    turn(&other, "say hello", cx);
    let other = other.read_with(cx, |s, _| s.id.clone().unwrap());
    let chat = chat_in(&f, Mode::Ask, cx);
    closed_with_a_queue(&f, &chat, cx);
    let chat = chat_in(&f, Mode::Ask, cx);
    chat.update(cx, |c, _| c.has_box = true);
    cx.update(|cx| {
        chat::restore(&chat, cx);
        let chat = chat.clone();
        chat::when_indexed(cx, move |cx| {
            chat.update(cx, |c, cx| c.open_past(&adapters::CLAUDE, other, cx));
        });
    });
    assert_eq!(box_gets(&chat, cx).text, "say later");
}

#[gpui::test]
fn a_crashed_auto_chat_restarts_after_app_restart_within_its_cap(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "fake: say hi\nfake-resume: say recovered", cx);
    done(&chat, cx);

    send(&chat, "fake: first c1 die", cx);
    wait_until(cx, |cx| {
        chat.read(cx)
            .current()
            .unwrap()
            .read(cx)
            .crash_restart()
            .is_some()
    });
    restart_known(&f, &chat, cx);
    let waiting = |cx: &App| {
        chat::locals(cx)
            .next()
            .filter(|c| {
                c.read(cx)
                    .current()
                    .is_some_and(|s| s.read(cx).crash_restart().is_some())
            })
            .cloned()
    };
    wait_until(cx, |cx| waiting(cx).is_some());
    let chat = cx.read(waiting).unwrap();
    assert!(chat.read_with(cx, |c, cx| c.live(cx).is_none()));
    crate::clock::pass(cx, Duration::from_secs(6));
    wait_until(cx, |cx| {
        chat.read(cx).state(cx) == ChatState::Done && said(&chat, "recovered", cx)
    });
    current(&chat, cx).read_with(cx, |s, _| {
        let count = s
            .items
            .iter()
            .filter(|i| **i == Item::User(CONTINUE.into()))
            .count();
        assert_eq!(count, 1, "{:?}", s.items);
    });

    // Crash cap carries across app restarts so a failing agent stops after three restarts.
    send(&chat, "fake: first c2 die", cx);
    wait_until(cx, |cx| {
        chat.read(cx)
            .current()
            .unwrap()
            .read(cx)
            .crash_restart()
            .is_some()
    });
    restart_known(&f, &chat, cx);
    wait_until(cx, |cx| waiting(cx).is_some());
    let chat = cx.read(waiting).unwrap();
    crate::clock::pass(cx, Duration::from_secs(11));
    wait_until(cx, |cx| {
        chat.read(cx).state(cx) == ChatState::Done && !chat.read(cx).busy(cx)
    });

    send(&chat, "fake: first c3 die", cx);
    wait_until(cx, |cx| {
        chat.read(cx)
            .current()
            .unwrap()
            .read(cx)
            .crash_restart()
            .is_some()
    });
    cx.executor().advance_clock(Duration::from_secs(21));
    wait_until(cx, |cx| {
        chat.read(cx).state(cx) == ChatState::Done && !chat.read(cx).busy(cx)
    });

    send(&chat, "fake: die", cx);
    wait_until(cx, |cx| {
        chat.read(cx).state(cx) == ChatState::Failed && !chat.read(cx).busy(cx)
    });
    current(&chat, cx).read_with(cx, |s, _| {
        assert!(s.crash_restart().is_none());
        let said = lines(&s.items);
        assert!(
            said.iter().any(|l| l.contains("3 times in 10 minutes")),
            "{said:?}"
        );
    });
    let key = chat.read_with(cx, |c, _| c.ui_key("chat.queue"));
    assert!(cx.read(|cx| ui_state::value(&key, cx).is_none_or(|v| v.get("goes_on").is_none())));
}

#[gpui::test]
fn a_woken_turn_keeps_wake_mode_over_limit_retry_crash_and_take_over(cx: &mut TestAppContext) {
    // 1. Woken turn transient API retry across app restart.
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(
        &chat,
        "fake: say init\nfake-wake: first err api-error 529 API Error: Overloaded; \
         query { inbox { text } }; say woke-retry\nfake-resume: say WRONG-CONTINUE",
        cx,
    );
    done(&chat, cx);
    let id = current(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    cx.update(|cx| {
        inbox::set_wake(cx, &id, true);
        inbox::report_as(cx, inbox::DETACHED, &id, "r1".into(), "report".into()).detach();
    });
    wait_until(cx, |cx| {
        chat.read(cx).current().unwrap().read(cx).retry_at.is_some()
    });
    assert!(current(&chat, cx).read_with(cx, |s, _| s.retry_at.unwrap().wake));
    restart_known(&f, &chat, cx);
    let retrying = |cx: &App| {
        let chat = chat::locals(cx).next()?;
        let run = chat.read(cx).current()?.read(cx);
        (run.state == State::Idle && run.retry_at.is_some()).then(|| chat.clone())
    };
    wait_until(cx, |cx| retrying(cx).is_some());
    let chat = cx.read(retrying).unwrap();
    assert!(current(&chat, cx).read_with(cx, |s, _| s.retry_at.unwrap().wake));
    crate::clock::pass(cx, Duration::from_secs(31));
    wait_until(cx, |cx| {
        !chat.read(cx).busy(cx) && said(&chat, "woke-retry", cx)
    });
    current(&chat, cx).read_with(cx, |s, _| {
        assert!(s.items.contains(&Item::Woken), "{:?}", s.items);
        assert!(!s.items.contains(&Item::User(CONTINUE.into())));
    });

    // 2. Woken turn rate-limit wait across session takeover and app restart.
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Auto, cx);
    let at = cx.read(crate::clock::now) / 1000 + 600;
    send(
        &chat,
        &format!(
            "fake: say init\nfake-wake: first lim limited-until {at}; \
             query {{ inbox {{ text }} }}; say woke-limit\nfake-resume: say WRONG-CONTINUE"
        ),
        cx,
    );
    done(&chat, cx);
    let id = current(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    cx.update(|cx| {
        inbox::set_wake(cx, &id, true);
        inbox::report_as(cx, inbox::DETACHED, &id, "r2".into(), "report".into()).detach();
    });
    wait_until(cx, |cx| {
        chat.read(cx)
            .current()
            .unwrap()
            .read(cx)
            .resume_at
            .is_some()
    });
    assert!(current(&chat, cx).read_with(cx, |s, _| s.resume_wakes));
    // Another report upgrades wake_due to Report, so takeover must carry resume_wakes itself.
    cx.update(|cx| {
        inbox::report_as(cx, inbox::DETACHED, &id, "r2b".into(), "second".into()).detach();
    });
    wait_until(cx, |cx| {
        chat.read(cx).current().unwrap().read(cx).wake_due == Some(crate::inbox::Wake::Report)
    });
    let before = current(&chat, cx);
    before.update(cx, Session::renew_now);
    wait_until(cx, |cx| {
        let cur = chat.read(cx).current().unwrap();
        cur.entity_id() != before.entity_id()
            && cur.read(cx).state == State::Idle
            && cur.read(cx).resume_at.is_some()
    });
    assert!(current(&chat, cx).read_with(cx, |s, _| s.resume_wakes));
    restart_known(&f, &chat, cx);
    let limited = |cx: &App| {
        let chat = chat::locals(cx).next()?;
        let run = chat.read(cx).current()?.read(cx);
        (run.state == State::Idle && run.resume_at.is_some()).then(|| chat.clone())
    };
    wait_until(cx, |cx| limited(cx).is_some());
    let chat = cx.read(limited).unwrap();
    assert!(current(&chat, cx).read_with(cx, |s, _| s.resume_wakes));
    crate::clock::pass(cx, Duration::from_secs(605));
    wait_until(cx, |cx| {
        !chat.read(cx).busy(cx) && said(&chat, "woke-limit", cx)
    });
    current(&chat, cx).read_with(cx, |s, _| {
        assert!(s.items.contains(&Item::Woken), "{:?}", s.items);
        assert!(!s.items.contains(&Item::User(CONTINUE.into())));
    });

    // 3. Woken turn crash across app restart.
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(
        &chat,
        "fake: say init\nfake-wake: first die1 die; query { inbox { text } }; say woke-crash\n\
         fake-resume: say WRONG-CONTINUE",
        cx,
    );
    done(&chat, cx);
    let id = current(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    cx.update(|cx| {
        inbox::set_wake(cx, &id, true);
        inbox::report_as(cx, inbox::DETACHED, &id, "r3".into(), "report".into()).detach();
    });
    wait_until(cx, |cx| {
        chat.read(cx)
            .current()
            .unwrap()
            .read(cx)
            .crash_restart()
            .is_some()
    });
    restart_known(&f, &chat, cx);
    let crashing = |cx: &App| {
        chat::locals(cx)
            .next()
            .filter(|c| {
                c.read(cx)
                    .current()
                    .is_some_and(|s| s.read(cx).crash_restart().is_some())
            })
            .cloned()
    };
    wait_until(cx, |cx| crashing(cx).is_some());
    let chat = cx.read(crashing).unwrap();
    crate::clock::pass(cx, Duration::from_secs(6));
    wait_until(cx, |cx| {
        !chat.read(cx).busy(cx) && said(&chat, "woke-crash", cx)
    });
    current(&chat, cx).read_with(cx, |s, _| {
        assert!(s.items.contains(&Item::Woken), "{:?}", s.items);
        assert!(!s.items.contains(&Item::User(CONTINUE.into())));
    });
}

#[gpui::test]
fn a_cut_off_reason_survives_restart_and_reaches_mirrors(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    use detached_core::backend::StopReason;

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "fake: say Half; max-tokens", cx);
    done(&chat, cx);
    assert_eq!(
        chat.read_with(cx, |c, _| c.cut()),
        Some(chat::Cut::Stop(StopReason::MaxTokens))
    );

    restart_known(&f, &chat, cx);
    let chat = restored(&f, cx);
    wait_until(cx, |cx| {
        chat.read(cx).cut() == Some(chat::Cut::Stop(StopReason::MaxTokens))
    });

    let there = ScopeId {
        machine: crate::calls::Machine::Host("host".into()),
        workspace: cx.read(|cx| Workspace::get(cx).local_id().workspace.clone()),
    };
    let captured = cx.read(|cx| {
        let here = Workspace::get(cx).local_id().clone();
        chat::capture(&here, &mut Transcripts::default(), cx)
    });
    let patch = captured
        .iter()
        .map(|(k, v)| (k.clone(), Some(v.clone())))
        .collect();
    cx.update(|cx| chat::project(&there, patch, true, cx).unwrap());
    assert_eq!(
        cx.read(|cx| chat::all(&there, cx).next().unwrap().read(cx).cut()),
        Some(chat::Cut::Stop(StopReason::MaxTokens))
    );

    // A 0.11.3 host sends no `cut` field: mirrors stay None without guessing.
    let mut legacy = serde_json::to_value(&captured).unwrap();
    for snap in legacy.as_object_mut().unwrap().values_mut() {
        snap.as_object_mut().unwrap().remove("cut");
    }
    let legacy: BTreeMap<String, chat::Snapshot> = serde_json::from_value(legacy).unwrap();
    let patch = legacy.into_iter().map(|(k, v)| (k, Some(v))).collect();
    cx.update(|cx| chat::project(&there, patch, true, cx).unwrap());
    assert_eq!(
        cx.read(|cx| chat::all(&there, cx).next().unwrap().read(cx).cut()),
        None
    );
}
