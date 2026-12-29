//! Crashes, failed turns and limits in chats and workers left to run by themselves.

use detached_core::adapters::CouncilStart;
use detached_core::backend::{Exit, Setting};
use detached_core::council::marks;
use detached_core::git::runner::{Kind as Git, out};

use super::*;
use crate::activity::Activity;
use crate::chat::{self, Chat, State as ChatState};
use crate::waiting::Waiting;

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
    let logged = cx.read(|cx| Activity::global(cx).read(cx).log.clone());
    assert!(
        logged.iter().any(|e| e.text.contains("exited with code 3")),
        "the code is for the log"
    );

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

fn current(chat: &Entity<Chat>, cx: &mut TestAppContext) -> Entity<Session> {
    chat.read_with(cx, |c, _| c.current().unwrap().clone())
}

/// The crashed session's backoff passes and its chat reopens the conversation.
pub(super) fn restarted(
    chat: &Entity<Chat>,
    secs: u64,
    cx: &mut TestAppContext,
) -> Entity<Session> {
    let crashed = current(chat, cx);
    wait_until(cx, |cx| {
        matches!(crashed.read(cx).state, State::Ended(End::Crashed(_)))
    });
    assert_eq!(chat_state(chat, cx), ChatState::Working);
    cx.executor().advance_clock(Duration::from_secs(secs));
    wait_until(cx, |cx| chat.read(cx).current() != Some(&crashed));
    let s = current(chat, cx);
    assert_eq!(
        s.read_with(cx, |s, _| s.id.clone()),
        crashed.read_with(cx, |s, _| s.id.clone())
    );
    s
}

#[gpui::test]
fn an_auto_chat_restarts_after_a_crash_keeps_its_queue_and_stops_after_three(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "wait go; die", cx);
    // Queued while the session starts, so it is not steered into the turn.
    send(&chat, "say queued", cx);
    wait_until(cx, |cx| {
        let c = chat.read(cx);
        c.current().is_some_and(|s| s.read(cx).turn_at().is_some())
    });
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    let s = restarted(&chat, 5, cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let said = s.read_with(cx, |s, _| lines(&s.items[s.history..]));
    assert!(said.contains(&"queued".to_string()), "{said:?}");
    assert!(s.read_with(cx, |s, _| s.returned.is_empty()));

    send(&chat, "die", cx);
    let s = restarted(&chat, 10, cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let said = s.read_with(cx, |s, _| lines(&s.items[s.history..]));
    assert!(said.contains(&format!("> {CONTINUE}")), "{said:?}");

    send(&chat, "die", cx);
    restarted(&chat, 20, cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    send(&chat, "die", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    let s = current(&chat, cx);
    assert!(s.read_with(cx, |s, _| {
        s.items
            .iter()
            .any(|i| matches!(i, Item::Note(n) if n.contains("stays stopped")))
    }));
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(current(&chat, cx), s);
}

/// An agent whose process is gone.
struct Gone;

impl backend::Session for Gone {
    fn process_tree(&self) -> Option<detached_core::os::ProcessTree> {
        None
    }
    fn prompt(&self, _: &Prompt) -> detached_core::error::Result<()> {
        Err(detached_core::error::Error::said("gone".into()))
    }
    fn cancel(&self) {}
    fn kill(&self) {}
    fn set_with_ack(
        &self,
        _: Setting,
        _: Option<backend::SettingAck>,
    ) -> detached_core::error::Result<()> {
        Ok(())
    }
    fn stop_task(&self, _: &str) {}
}

#[gpui::test]
fn a_message_that_already_stands_in_the_chat_does_not_come_back_to_the_box(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "say hello", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let s = current(&chat, cx);
    chat.update(cx, |c, _| c.has_box = true);
    let returned = |cx: &mut TestAppContext| {
        wait_until(cx, |cx| s.read(cx).state == State::Idle);
        cx.run_until_parked();
        let back = chat.update(cx, |c, cx| c.take_returned(cx));
        back.map(|prompt| prompt.text)
    };

    // As after a crash: its row is in the run before.
    let _alive = s.update(cx, |s, cx| {
        let alive = s.open.replace(Box::new(Gone));
        s.give(Prompt::from("Mend it").into(), cx);
        alive
    });
    assert_eq!(returned(cx), None);
    let kept = |s: &Session, _: &App| s.unheard().map(|m| m.prompt.text.clone()).collect();
    let kept: Vec<_> = s.read_with(cx, kept);
    assert_eq!(kept, ["Mend it"]);

    s.update(cx, |s, cx| s.submit(Prompt::from("Test it").into(), cx));
    assert_eq!(returned(cx).as_deref(), Some("Test it"));
    assert!(!s.read_with(cx, |s, _| lines(&s.items).contains(&"> Test it".into())));
}

#[gpui::test]
fn a_message_that_failed_to_go_goes_before_the_next_one(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "say hello", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let s = current(&chat, cx);
    let alive = s.update(cx, |s, cx| {
        let alive = s.open.replace(Box::new(Gone));
        s.give(Prompt::from("say one").into(), cx);
        alive
    });
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    s.update(cx, |s, cx| {
        s.open = alive;
        s.submit(Prompt::from("say two").into(), cx);
    });
    wait_until(cx, |cx| s.read(cx).queue.is_empty() && s.read(cx).quiet());
    let said = s.read_with(cx, |s, _| lines(&s.items));
    let at = |text: &str| said.iter().position(|line| line == text);
    assert!(at("one").is_some() && at("one") < at("two"), "{said:?}");
}

#[gpui::test]
fn what_did_not_go_is_taken_out_alone(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "say hello", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let s = current(&chat, cx);
    let _alive = s.update(cx, |s, cx| {
        // As in a run that goes on from an earlier one.
        s.history = s.items.len();
        let alive = s.open.replace(Box::new(Gone));
        s.give(Prompt::from("say hello").into(), cx);
        alive
    });
    let there = |s: &Session, _: &App| lines(&s.items).contains(&"> say hello".into());
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    assert!(s.read_with(cx, there));

    s.update(cx, |s, cx| {
        s.given = None;
        let with_file = Prompt {
            text: "Look".into(),
            parts: vec![detached_core::backend::Part::File {
                path: "/a.txt".into(),
                text: Some("a".into()),
            }],
            ..Prompt::default()
        };
        s.submit(with_file.into(), cx);
    });
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    s.read_with(cx, |s, _| assert!(s.whole <= s.items.len()));
}

#[gpui::test]
fn a_report_whose_wake_failed_is_told_later(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (s, _) = conductor(&f, cx);
    turn(
        &s,
        "fake: say ready\nfake-wake: query { inbox { text } }",
        cx,
    );
    let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
    let on = cx.update(|cx| inbox::action(cx, &id, inbox::MessageAction::Wake(true)));
    cx.foreground_executor().block_test(on).unwrap();
    let alive = s.update(cx, |s, _| s.open.replace(Box::new(Gone)));
    let saved = cx.update(|cx| inbox::report(cx, "worker", &id, "ready for review".into()));
    cx.foreground_executor().block_test(saved).unwrap();
    wait_until(cx, |cx| {
        let s = s.read(cx);
        s.items.iter().any(|i| matches!(i, Item::Error(_))) && s.state == State::Idle
    });
    s.update(cx, |s, _| s.open = alive);
    cx.executor().advance_clock(Duration::from_secs(31));
    wait_until(cx, |cx| {
        inbox::Messages::get(cx).inbox(&id).iter().any(|m| m.read)
    });
}

#[gpui::test]
fn a_manual_chat_waits_for_restart_and_gets_its_queue_back(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "wait go; die", cx);
    wait_until(cx, |cx| {
        let c = chat.read(cx);
        c.current().is_some_and(|s| s.read(cx).turn_at().is_some())
    });
    send(&chat, "say queued", cx);
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    let s = current(&chat, cx);
    assert!(s.read_with(cx, |s, _| s.queue.is_empty()));
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(current(&chat, cx), s);
}

/// A mission's conductor in Auto on a worktree it may start workers in.
pub(super) fn conductor(f: &Fixture, cx: &mut TestAppContext) -> (Entity<Session>, String) {
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let checkout = f.dir.path().join("worker-tree");
    let checkout = checkout.to_str().unwrap();
    let add = ["worktree", "add", "-b", "worker-tree", checkout];
    out(&f.core.env(), Path::new(&f.repo), &add, Git::Write).unwrap();
    let set = sessions::adopt(&f.core, &ws, "Work", &[checkout.into()]).unwrap();
    marks::mark_repo(&f.core, &set.members[0].repo).unwrap();
    let member = set.members[0].path.clone();
    let root = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("chat");
    let mut spec = Spec::new(f.provider, root.to_str().unwrap(), Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let chat = cx.update(|cx| Session::open_in_workset(spec, None, vec![], (ws, set.id), cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let free = cx.update(|cx| crate::agents::set_council(cx, CouncilStart::Free));
    assert!(cx.foreground_executor().block_test(free));
    (chat, member)
}

pub(super) fn work(checkout: &str, brief: &str) -> Value {
    json!({"action": "work", "args": {"repo": checkout, "brief": brief}})
}

fn report(conductor: &Entity<Session>, cx: &App) -> Option<String> {
    let id = conductor.read(cx).id.clone()?;
    let messages = inbox::Messages::get(cx);
    let report = messages.inbox(&id).iter().rev().find(|m| m.report)?;
    Some(report.text.clone())
}

#[gpui::test]
fn an_auto_worker_restarts_after_a_crash_and_reports(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    let brief = "fake: first crashed die\nfake-resume: say Worker done.";
    let act = work(&checkout, brief);
    let result: Value = serde_json::from_str(&turn(&conductor, &act_prompt(&act), cx)).unwrap();
    let id = result["worker"].as_str().unwrap().to_owned();
    let crashed = |cx: &App| {
        all(cx).any(|s| {
            let s = s.read(cx);
            s.id.as_deref() == Some(&*id) && matches!(s.state, State::Ended(End::Crashed(_)))
        })
    };
    wait_until(cx, crashed);
    assert!(cx.read(|cx| report(&conductor, cx)).is_none());
    cx.executor().advance_clock(Duration::from_secs(5));
    wait_until(cx, |cx| report(&conductor, cx).is_some());
    assert!(
        cx.read(|cx| report(&conductor, cx))
            .unwrap()
            .contains("\nWorker done.\n")
    );
}

/// A crashed worker that waits to restart ends in the same moment it is stopped.
#[gpui::test]
fn the_report_of_a_worker_says_who_stopped_it_however_soon_it_ends(cx: &mut TestAppContext) {
    for (finish, by) in [(true, Some("Finish work")), (false, None)] {
        let f = boot_fake(cx, Fake::Claude);
        let (conductor, checkout) = conductor(&f, cx);
        let act = work(&checkout, "fake: first crashed die");
        let result = turn(&conductor, &act_prompt(&act), cx);
        let result: Value = serde_json::from_str(&result).unwrap();
        let id = result["worker"].as_str().unwrap();
        let find = |cx: &App| all(cx).find(|s| s.read(cx).id.as_deref() == Some(id));
        wait_until(cx, |cx| {
            find(cx).is_some_and(|s| s.read(cx).restart_at.is_some())
        });
        cx.update(|cx| {
            let worker = find(cx).unwrap();
            match finish {
                true => inbox::stop_for_finish(cx, &worker),
                false => inbox::stop(cx, &worker),
            }
        });
        wait_until(cx, |cx| report(&conductor, cx).is_some());
        let said = cx.read(|cx| report(&conductor, cx)).unwrap();
        let stopped = format!("Stop requested by the owner from {} at", by.unwrap_or(id));
        assert!(said.contains(&stopped), "{said}");
    }
}

#[gpui::test]
fn an_auto_chat_waits_for_a_saved_limit_reset_then_goes_on(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    std::fs::write(
        f.dir.path().join("claude-config/fake.json"),
        r#"{"lacks":["get_usage"]}"#,
    )
    .unwrap();
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "say hi", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let s = current(&chat, cx);
    let now = cx.read(crate::clock::now);
    let window = |read_at, resets| Limit {
        name: "5h".into(),
        used: 100.,
        resets: Some(resets),
        read_at,
        of: vec![],
        disabled: false,
    };
    let account = s.read_with(cx, |s, _| s.account.clone());
    quota::record(
        &f.core,
        f.provider.id,
        account.as_ref(),
        &[window(now, now + 600_000)],
    )
    .unwrap();
    send(&chat, "fail rate limit exceeded", cx);
    wait_until(cx, |cx| s.read(cx).resume_at.is_some());
    assert_eq!(chat_state(&chat, cx), ChatState::Working);
    assert!(cx.read(crate::keep_awake::requested));
    assert_eq!(
        s.read_with(cx, |s, _| s.limited_until()),
        Some(now + 600_000)
    );
    send(&chat, "say after reset", cx);
    crate::clock::pass(cx, Duration::from_secs(600));
    wait_until(cx, |cx| {
        s.read(cx)
            .items
            .contains(&Item::User("say after reset".into()))
            && s.read(cx).items.contains(&Item::User(CONTINUE.into()))
            && chat.read(cx).state(cx) == ChatState::Done
    });

    let now = cx.read(crate::clock::now);
    quota::record(
        &f.core,
        f.provider.id,
        account.as_ref(),
        &[window(now, now + 600_000)],
    )
    .unwrap();
    send(&chat, "fail rate limit exceeded", cx);
    wait_until(cx, |cx| s.read(cx).resume_at.is_some());
    chat.update(cx, |c, cx| c.stop(cx));
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    assert!(s.read_with(cx, |s, _| s.resume_at.is_none()));
    assert!(!cx.read(crate::keep_awake::requested));
}

#[gpui::test]
fn a_worker_keeps_its_report_and_tells_the_conductor_while_storage_is_unavailable(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    let brief = "fake: wait finish; say Worker done.";
    let act = work(&checkout, brief);
    let result: Value = serde_json::from_str(&turn(&conductor, &act_prompt(&act), cx)).unwrap();
    let id = result["worker"].as_str().unwrap();
    let store = detached_core::inbox::Store::open(&f.core).unwrap();
    let dispatch = &store.load().unwrap().dispatches[id];
    assert_eq!(dispatch.checkout, checkout);
    assert_eq!(dispatch.brief, brief);
    assert_eq!(
        Some(&dispatch.conductor),
        conductor.read_with(cx, |s, _| s.id.clone()).as_ref()
    );
    let file = f.core.data_dir.join("messages.json");
    let backup = file.with_extension("bak");
    std::fs::rename(&file, &backup).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(f.dir.path().join("claude-config/finish"), "").unwrap();
    wait_until(cx, |cx| {
        conductor
            .read(cx)
            .items
            .iter()
            .any(|i| matches!(i, Item::Note(t) if t.contains(id) && t.contains("Could not save")))
    });
    assert!(cx.read(|cx| {
        all(cx).any(|s| s.read(cx).id.as_deref() == Some(id) && s.read(cx).state == State::Idle)
    }));
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(backup, file).unwrap();
    cx.executor().advance_clock(Duration::from_secs(60));
    wait_until(cx, |cx| {
        report(&conductor, cx).is_some_and(|text| text.contains("\nWorker done.\n"))
    });
    assert!(store.load().unwrap().dispatches.is_empty());
}

#[gpui::test]
fn startup_wakes_a_conductor_without_a_tab(cx: &mut TestAppContext) {
    startup_wake(false, false, cx);
}

#[gpui::test]
fn startup_wakes_an_agent_whose_watch_the_restart_ended(cx: &mut TestAppContext) {
    startup_wake(true, true, cx);
}

#[gpui::test]
fn startup_wakes_the_saved_conversation_in_its_main_tab(cx: &mut TestAppContext) {
    startup_wake(true, false, cx);
}

fn startup_wake(saved_home: bool, watched: bool, cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (s, _) = conductor(&f, cx);
    turn(
        &s,
        "fake: say ready\nfake-wake: query { inbox { text } }",
        cx,
    );
    let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
    s.update(cx, |s, cx| s.end(cx));
    drop(s);
    let ws = cx.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    if saved_home {
        let home = detached_core::chat_index::Home {
            workspace: ws.clone(),
            session: sessions::MAIN.into(),
            provider: Some(f.provider.id.into()),
            tab: Some(7),
            mode: Some(Mode::Auto.as_str().into()),
            ..Default::default()
        };
        detached_core::chat_index::place(&f.core, &id, &f.repo, home).unwrap();
    }
    let on = cx.update(|cx| inbox::action(cx, &id, inbox::MessageAction::Wake(true)));
    cx.foreground_executor().block_test(on).unwrap();
    if watched {
        let store = detached_core::inbox::Store::open(&f.core).unwrap();
        let mut saved = store.load().unwrap();
        let watch = detached_core::inbox::Watched {
            watcher: id.clone(),
            workspace: ws.clone(),
            repo: f.repo.clone(),
            name: "repo".into(),
            process: Some("dev".into()),
            pipeline: None,
            since: 1,
            from: None,
            active: vec![],
        };
        saved.watches.insert(1, watch);
        store.save(&saved).unwrap();
    } else {
        let saved = cx.update(|cx| inbox::report(cx, "worker", &id, "ready for review".into()));
        cx.foreground_executor().block_test(saved).unwrap();
    }
    assert!(cx.read(|cx| chat::locals(cx).next().is_none()));
    cx.update(inbox::init);
    wait_until(cx, |cx| {
        inbox::Messages::get(cx).inbox(&id).iter().any(|m| m.read)
    });
    cx.read(|cx| {
        let chat = chat::locals(cx)
            .find(|c| c.read(cx).shows(&id, cx))
            .unwrap()
            .read(cx);
        let session = chat.current().unwrap().read(cx);
        assert!(!chat.visible() && session.items.contains(&Item::Woken));
        if saved_home {
            assert!(chat.owned_by(&ws, sessions::MAIN));
            assert_eq!(chat.number, 7);
            assert_eq!(session.spec.mode, Mode::Auto.as_str());
        } else {
            assert_eq!(session.spec.mode, Mode::Ask.as_str());
        }
    });
}

#[gpui::test]
fn reports_reopen_failed_and_crashed_chats_and_leave_lost_trust_ended(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "say ready", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let id = current(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    let on = cx.update(|cx| inbox::action(cx, &id, inbox::MessageAction::Wake(true)));
    cx.foreground_executor().block_test(on).unwrap();
    for (i, end) in [
        End::Failed("start".into()),
        End::Crashed("exit".into()),
        End::Trust,
    ]
    .into_iter()
    .enumerate()
    {
        let s = current(&chat, cx);
        if end == End::Trust {
            let dir = Path::new(&f.repo).join(".claude");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("settings.json"),
                r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"./x.sh"}]}]}}"#,
            )
            .unwrap();
        }
        s.update(cx, |s, cx| s.close(end.clone(), cx));
        let saved =
            cx.update(|cx| inbox::report(cx, &format!("worker{i}"), &id, "finished".into()));
        cx.foreground_executor().block_test(saved).unwrap();
        if end == End::Trust {
            wait_until(cx, |cx| {
                s.read(cx).items.iter().any(
                    |i| matches!(i, Item::Note(n) if n.contains("Your next message reopens it")),
                )
            });
            assert_eq!(current(&chat, cx), s);
            assert!(!s.read_with(cx, |s, _| s.wake_requested()));
        } else {
            wait_until(cx, |cx| {
                let c = chat.read(cx);
                c.current().is_some_and(|run| {
                    run != &s
                        && run.read(cx).items.contains(&Item::Woken)
                        && run.read(cx).state == State::Idle
                })
            });
        }
    }
}

#[gpui::test]
fn a_trust_ended_conductor_wakes_for_a_report_once_trust_passes_again(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "fake: say ready\nfake-wake: say woke", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let id = current(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());
    let on = cx.update(|cx| inbox::action(cx, &id, inbox::MessageAction::Wake(true)));
    cx.foreground_executor().block_test(on).unwrap();

    let settings = Path::new(&f.repo).join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(
        &settings,
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"./x.sh"}]}]}}"#,
    )
    .unwrap();
    let ended = current(&chat, cx);
    ended.update(cx, |s, cx| s.close(End::Trust, cx));

    let blocked = cx.update(|cx| inbox::report(cx, "worker-blocked", &id, "waiting".into()));
    cx.foreground_executor().block_test(blocked).unwrap();
    wait_until(cx, |cx| {
        ended
            .read(cx)
            .items
            .iter()
            .any(|i| matches!(i, Item::Note(n) if n.contains("Your next message reopens it")))
    });
    assert_eq!(current(&chat, cx), ended);
    assert!(!ended.read_with(cx, |s, _| s.wake_requested()));

    let project = trust::project(&f.core.env(), Path::new(&f.repo)).unwrap();
    trust::trust(&f.core.config_dir, &f.repo, &project).unwrap();
    let saved = cx.update(|cx| inbox::report(cx, "worker-trusted", &id, "finished".into()));
    cx.foreground_executor().block_test(saved).unwrap();
    wait_until(cx, |cx| {
        let c = chat.read(cx);
        c.current().is_some_and(|run| {
            run != &ended
                && run.read(cx).items.contains(&Item::Woken)
                && run.read(cx).state == State::Idle
        })
    });

    let reverted = current(&chat, cx);
    std::fs::write(
        &settings,
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"./y.sh"}]}]}}"#,
    )
    .unwrap();
    reverted.update(cx, |s, cx| s.close(End::Trust, cx));
    std::fs::remove_file(&settings).unwrap();
    let saved = cx.update(|cx| inbox::report(cx, "worker-reverted", &id, "clean".into()));
    cx.foreground_executor().block_test(saved).unwrap();
    wait_until(cx, |cx| {
        let c = chat.read(cx);
        c.current().is_some_and(|run| {
            run != &reverted
                && run.read(cx).items.contains(&Item::Woken)
                && run.read(cx).state == State::Idle
        })
    });
}

#[gpui::test]
fn auto_and_full_send_the_queue_after_token_or_request_limits(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    for (mode, verb, stop, keep) in [
        (Mode::Auto, "max-tokens", StopReason::MaxTokens, true),
        (Mode::Full, "max-turns", StopReason::MaxTurnRequests, true),
        (Mode::Ask, "max-tokens", StopReason::MaxTokens, false),
        (Mode::Auto, "refusal", StopReason::Refusal, false),
    ] {
        let mut spec = f.spec(Kind::Chat);
        spec.mode = mode.as_str().into();
        let s = open_spec(spec, None, cx);
        s.update(cx, |s, cx| {
            s.prompt(verb.into(), cx);
            s.prompt("say next".into(), cx);
        });
        wait_until(cx, |cx| s.read(cx).state == State::Idle);
        s.read_with(cx, |s, _| {
            assert!(
                s.items
                    .iter()
                    .any(|i| matches!(i, Item::End{stop: Some(why), ..} if *why == stop))
            );
            assert_eq!(s.items.contains(&Item::User("say next".into())), keep);
            assert_eq!(returned(s).first().copied(), (!keep).then_some("say next"));
        });
    }
}

#[gpui::test]
fn what_is_said_right_after_a_refusal_goes_out(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let s = open_spec(f.spec(Kind::Chat), None, cx);
    // The turn's end shows before its changes are counted.
    let mut said = false;
    cx.update(|cx| {
        cx.observe(&s, move |s, cx| {
            let ended = |i: &Item| matches!(i, Item::End { .. });
            if !said && s.read(cx).items.iter().any(ended) {
                said = true;
                assert_eq!(s.read(cx).state, State::Running);
                s.update(cx, |s, cx| s.prompt("say after".into(), cx));
            }
        })
        .detach();
    });
    s.update(cx, |s, cx| {
        s.prompt("refusal".into(), cx);
        s.prompt("say before".into(), cx);
    });
    let after = Item::User("say after".into());
    wait_until(cx, |cx| {
        s.read(cx).items.contains(&after) && s.read(cx).state == State::Idle
    });
    s.read_with(cx, |s, _| assert_eq!(returned(s), ["say before"]));
}

#[gpui::test]
fn a_restart_preserves_a_quota_wait_and_group_stop_cancels_a_worker_backoff(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Auto, cx);
    let at = (council_record::now() / 1000 + 600) as u64;
    send(&chat, &format!("limited-until {at}"), cx);
    let s = current(&chat, cx);
    wait_until(cx, |cx| s.read(cx).resume_at.is_some());
    send(&chat, "say queued", cx);
    s.update(cx, |s, cx| {
        s.on(
            Event::Exited(Exit {
                code: Some(3),
                stderr: String::new(),
            }),
            cx,
        )
    });
    let s = restarted(&chat, 5, cx);
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    assert_eq!(s.read_with(cx, |s, _| s.resume_at), Some(at * 1000));
    assert_eq!(
        chat.read_with(cx, |c, cx| c.queued(cx).join("")),
        "say queued"
    );
    chat.update(cx, |c, cx| c.stop(cx));

    let (conductor, checkout) = conductor(&f, cx);
    let brief = "fake: first crashed die\nfake-resume: say Should not restart.";
    let act = work(&checkout, brief);
    let result: Value = serde_json::from_str(&turn(&conductor, &act_prompt(&act), cx)).unwrap();
    let id = result["worker"].as_str().unwrap();
    let in_backoff = |s: &Entity<Session>, cx: &App| {
        let session = s.read(cx);
        session.id.as_deref() == Some(id) && session.restart_at.is_some()
    };
    wait_until(cx, |cx| all(cx).any(|s| in_backoff(&s, cx)));
    let worker = cx.read(|cx| all(cx).find(|s| in_backoff(s, cx))).unwrap();
    cx.update(|cx| inbox::stop(cx, &conductor));
    cx.executor().advance_clock(Duration::from_secs(20));
    wait_until(cx, |cx| report(&conductor, cx).is_some());
    cx.read(|cx| {
        let owner = conductor.read(cx).id.as_ref().unwrap();
        let message = inbox::Messages::get(cx)
            .inbox(owner)
            .iter()
            .find(|m| m.report && m.from == id)
            .expect("worker cancellation report");
        assert_eq!(
            message.worker.as_ref().map(|worker| worker.outcome),
            Some(detached_core::inbox::WorkerOutcome::Cancelled)
        );
        assert!(message.text.contains(&format!("Brief: {brief}")));
        assert!(
            message
                .text
                .contains("The worker stopped before it completed."),
            "{}",
            message.text
        );
        let worker = worker.read(cx);
        assert!(worker.restart_at.is_none());
        assert!(!worker.items.iter().any(|item| {
            matches!(item, Item::Text(text) if text.contains("Should not restart"))
        }));
    });
}

fn retries(s: &Entity<Session>, cx: &impl AppContext) -> usize {
    let said = s.read_with(cx, |s, _| lines(&s.items));
    said.iter().filter(|l| l.contains("tried again at")).count()
}

fn continued(s: &Entity<Session>, cx: &impl AppContext) -> usize {
    let items = s.read_with(cx, |s, _| s.items.clone());
    items
        .iter()
        .filter(|i| **i == Item::User(CONTINUE.into()))
        .count()
}

#[gpui::test]
fn a_turn_failed_by_an_overloaded_api_goes_on_by_itself_after_the_delay(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(
        &chat,
        "fake: first once api-error 529 API Error: Overloaded",
        cx,
    );
    let s = current(&chat, cx);
    wait_until(cx, |cx| s.read(cx).retry_at.is_some());
    assert_eq!(chat_state(&chat, cx), ChatState::Working);
    assert_eq!(continued(&s, cx), 0);
    crate::clock::pass(cx, Duration::from_secs(20));
    cx.run_until_parked();
    assert_eq!(continued(&s, cx), 0);
    crate::clock::pass(cx, Duration::from_secs(10));
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    assert_eq!((continued(&s, cx), retries(&s, cx)), (1, 1));
    send(&chat, "api-error 529 API Error: Overloaded", cx);
    wait_until(cx, |cx| retries(&s, cx) == 2);
    crate::clock::pass(cx, Duration::from_secs(30));
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    assert_eq!(
        s.read_with(cx, |s, _| s.retries),
        0,
        "a good turn resets the count"
    );
}

#[gpui::test]
fn a_fourth_failure_in_a_row_stops_the_retries_and_says_so(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    std::fs::write(
        f.dir.path().join("claude-config/fake.json"),
        r#"{"prompt_script":"fail API Error: Connection error."}"#,
    )
    .unwrap();
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "go", cx);
    let s = current(&chat, cx);
    for (n, secs) in [(1, 30), (2, 120), (3, 600)] {
        wait_until(cx, |cx| retries(&s, cx) == n);
        crate::clock::pass(cx, Duration::from_secs(secs));
    }
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    let said = s.read_with(cx, |s, _| lines(&s.items));
    assert!(
        said.iter().any(|l| l.contains("4 times in a row")),
        "{said:?}"
    );
    assert_eq!(
        (
            continued(&s, cx),
            s.read_with(cx, |s, _| s.retry_at.is_none())
        ),
        (3, true)
    );
    assert!(!s.read_with(cx, |s, _| s.busy()));
}

#[gpui::test]
fn stop_cancels_the_wait_and_a_typed_prompt_replaces_the_retry(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Auto, cx);
    send(&chat, "api-error 503 upstream", cx);
    let s = current(&chat, cx);
    wait_until(cx, |cx| s.read(cx).retry_at.is_some());
    chat.update(cx, |c, cx| c.stop(cx));
    wait_until(cx, |cx| chat.read(cx).state(cx) != ChatState::Working);
    assert!(s.read_with(cx, |s, _| s.retry_at.is_none() && !s.busy()));
    crate::clock::pass(cx, Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(continued(&s, cx), 0);

    send(&chat, "api-error 503 upstream", cx);
    wait_until(cx, |cx| s.read(cx).retry_at.is_some());
    send(&chat, "say mine", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    crate::clock::pass(cx, Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(continued(&s, cx), 0);
    assert!(s.read_with(cx, |s, _| s.retry_at.is_none()));
}

#[gpui::test]
fn an_authentication_or_invalid_request_failure_is_not_retried(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Full, cx);
    for step in ["api-error 401 Invalid API key", "fail Prompt is too long"] {
        send(&chat, step, cx);
        wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
        let s = current(&chat, cx);
        crate::clock::pass(cx, Duration::from_secs(60));
        cx.run_until_parked();
        assert!(s.read_with(cx, |s, _| s.retry_at.is_none() && s.retries == 0));
        assert_eq!(continued(&s, cx), 0);
    }
}

/// A worker of `conductor` on `brief` that waits for permission, and its ask's id.
fn asking_worker(
    conductor: &Entity<Session>,
    checkout: &str,
    brief: &str,
    cx: &mut TestAppContext,
) -> (Entity<Session>, String) {
    let act = work(checkout, brief);
    let result = turn_json(conductor, &act_prompt(&act), cx);
    let id = result["worker"].as_str().unwrap().to_owned();
    let find = |cx: &App| {
        all(cx).find(|s| {
            let s = s.read(cx);
            s.id.as_deref() == Some(&*id) && !s.replies.is_empty()
        })
    };
    wait_until(cx, |cx| find(cx).is_some());
    let worker = cx.read(find).unwrap();
    let ask = worker.read_with(cx, |s, _| s.replies.keys().next().unwrap().clone());
    (worker, ask)
}

fn asked(conductor: &Entity<Session>, cx: &App) -> bool {
    report(conductor, cx).is_some_and(|text| text.contains("Your worker waits for permission"))
}

fn answer_act(ask: &str, allow: bool, reason: Option<&str>) -> String {
    act_prompt(&json!({"action": "answer", "args": {"ask": ask, "allow": allow, "reason": reason}}))
}

#[gpui::test]
fn a_conductor_in_auto_answers_its_worker_and_the_owner_is_not_asked(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    for (brief, allow, reason, picked) in [
        ("fake: ask", true, None, "picked allow"),
        (
            "fake: ask Bash {}",
            false,
            Some("Use the tests folder"),
            "picked deny",
        ),
    ] {
        let (_, ask) = asking_worker(&conductor, &checkout, brief, cx);
        wait_until(cx, |cx| {
            asked(&conductor, cx) && conductor.read(cx).state == State::Idle
        });
        assert!(cx.read(|cx| Waiting::get(cx).ask(&ask).is_none()));
        let said = turn(&conductor, &answer_act(&ask, allow, reason), cx);
        assert!(said.contains("answered"), "{said}");
        wait_until(cx, |cx| {
            report(&conductor, cx).is_some_and(|text| text.contains(picked))
        });
        let again = turn(&conductor, &answer_act(&ask, allow, reason), cx);
        assert!(again.contains("waits for that answer"), "{again}");
    }
}

#[gpui::test]
fn a_worker_s_ask_goes_to_the_owner_when_the_conductor_is_silent_or_not_in_auto(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    let (worker, ask) = asking_worker(&conductor, &checkout, "fake: ask", cx);
    wait_until(cx, |cx| {
        asked(&conductor, cx) && conductor.read(cx).state == State::Idle
    });
    assert!(cx.read(|cx| Waiting::get(cx).ask(&ask).is_none()));
    cx.executor().advance_clock(Duration::from_secs(121));
    wait_until(cx, |cx| Waiting::get(cx).ask(&ask).is_some());
    let heard = turn(&conductor, "status", cx);
    assert!(heard.contains("Waits for the owner's answer"), "{heard}");

    conductor
        .update(cx, |s, _| s.set(Setting::Mode(Mode::Ask.as_str().into())))
        .unwrap();
    wait_until(cx, |cx| conductor.read(cx).option("mode") == Some("ask"));
    let refused = turn(&conductor, &answer_act(&ask, true, None), cx);
    assert!(refused.contains("Only a chat in Auto"), "{refused}");
    worker
        .update(cx, |s, cx| s.answer(&ask, Answer::Once, cx))
        .unwrap();
    wait_until(cx, |cx| {
        report(&conductor, cx).is_some_and(|text| text.contains("picked allow"))
    });
}

#[gpui::test]
fn a_worker_s_words_reach_other_machines_and_leave_the_lists_alone(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;

    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    let (worker, _) = asking_worker(&conductor, &checkout, "fake: ask", cx);
    cx.run_until_parked();
    let (lists, host) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (list, machine) = (lists.clone(), host.clone());
    let _subs = cx.update(|cx| {
        let messages = inbox::Messages::global(cx);
        (
            cx.observe(&messages, move |_, _| list.set(list.get() + 1)),
            crate::chat::observe_host(cx, move || machine.set(machine.get() + 1)),
        )
    });
    let (mut sent, mut known) = (Transcripts::default(), inbox::View::default());
    let mut mirrored = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let here = Workspace::get(cx).local_id().clone();
            let there = crate::calls::ScopeId {
                machine: crate::calls::Machine::Host("host".into()),
                ..here.clone()
            };
            let view = inbox::capture(&here, &mut sent, cx);
            inbox::apply(&there, view.patch(&known), cx).unwrap();
            known = view;
            let id = worker.entity_id();
            inbox::workers(&there, cx).any(|s| s.entity_id() != id)
        })
    };
    assert!(mirrored(cx));
    let mut say = |text: &str| {
        lists.set(0);
        host.set(0);
        worker.update(cx, |s, cx| {
            match s.items.last_mut() {
                Some(Item::Text(was)) => was.push_str(text),
                _ => s.push_item(Item::Text(text.into())),
            }
            cx.notify();
        });
        let here = lists.replace(0);
        assert!(mirrored(cx));
        (here, lists.get(), host.get() > 0)
    };
    assert_eq!(say("It"), (1, 1, true), "it started to write");
    for word in [" reads", " the", " files"] {
        assert_eq!(say(word), (0, 0, true));
    }
}

#[gpui::test]
fn workers_run_at_once_without_a_limit(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    let acts: Vec<Value> = (1..=7)
        .map(|i| work(&checkout, &format!("fake: wait release; say done {i}")))
        .collect();
    for act in &acts {
        let out = turn(&conductor, &act_prompt(act), cx);
        let result: Value = serde_json::from_str(&out).unwrap();
        assert!(result["worker"].is_string(), "{out}");
    }
    let live = |cx: &App| {
        all(cx)
            .filter(|s| {
                let s = s.read(cx);
                s.worker.is_some() && (!matches!(s.state, State::Ended(_)) || s.busy())
            })
            .count()
    };
    assert_eq!(cx.read(live), 7);

    std::fs::write(f.dir.path().join("claude-config/release"), "").unwrap();
    wait_until(cx, |cx| {
        live(cx) == 0 && conductor.read(cx).state == State::Idle
    });
}

#[gpui::test]
fn a_worker_retries_a_transient_api_error_and_reports(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    let brief = "fake: first once api-error 529 API Error: Overloaded\n\
                 fake-resume: say Worker recovered.";
    let act = work(&checkout, brief);
    let result: Value = serde_json::from_str(&turn(&conductor, &act_prompt(&act), cx)).unwrap();
    let id = result["worker"].as_str().unwrap().to_owned();
    wait_until(cx, |cx| {
        all(cx).any(|s| {
            let s = s.read(cx);
            s.id.as_deref() == Some(&*id) && s.retry_at.is_some()
        })
    });
    assert!(cx.read(|cx| report(&conductor, cx)).is_none());
    crate::clock::pass(cx, Duration::from_secs(30));
    wait_until(cx, |cx| report(&conductor, cx).is_some());
    cx.read(|cx| {
        let owner = conductor.read(cx).id.as_ref().unwrap();
        let message = inbox::Messages::get(cx)
            .inbox(owner)
            .iter()
            .find(|m| m.report && m.from == id)
            .expect("worker recovery report");
        assert_eq!(
            message.worker.as_ref().map(|w| w.outcome),
            Some(detached_core::inbox::WorkerOutcome::Completed)
        );
        assert!(
            message.text.contains("\nWorker recovered.\n"),
            "{}",
            message.text
        );
    });
}

#[gpui::test]
fn a_worker_that_crashes_during_transient_retry_reports_on_stop(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    let brief = "fake: first once api-error 529 API Error: Overloaded\n\
                 fake-resume: say Should not restart.";
    let act = work(&checkout, brief);
    let result: Value = serde_json::from_str(&turn(&conductor, &act_prompt(&act), cx)).unwrap();
    let id = result["worker"].as_str().unwrap().to_owned();
    let find_worker = |cx: &App| {
        all(cx).find(|s| {
            let s = s.read(cx);
            s.id.as_deref() == Some(id.as_str()) && s.retry_at.is_some()
        })
    };
    wait_until(cx, |cx| find_worker(cx).is_some());
    let worker = cx.read(find_worker).unwrap();

    worker.update(cx, |s, cx| {
        s.on(
            Event::Exited(Exit {
                code: Some(3),
                stderr: String::new(),
            }),
            cx,
        )
    });
    assert!(worker.read_with(cx, |s, _| s.restart_at.is_some() && s.retry_at.is_none()));
    cx.update(|cx| inbox::stop(cx, &conductor));
    assert!(!worker.read_with(cx, |s, _| s.busy()));
    wait_until(cx, |cx| report(&conductor, cx).is_some());
    cx.read(|cx| {
        let owner = conductor.read(cx).id.as_ref().unwrap();
        let message = inbox::Messages::get(cx)
            .inbox(owner)
            .iter()
            .find(|m| m.report && m.from == id)
            .expect("worker stop report");
        assert_eq!(
            message.worker.as_ref().map(|w| w.outcome),
            Some(detached_core::inbox::WorkerOutcome::Cancelled)
        );
    });
}

#[gpui::test]
fn a_worker_that_crashes_during_transient_retry_restarts_and_wakes_the_conductor(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    let brief = "fake: first once api-error 529 API Error: Overloaded\n\
                 fake-resume: say Worker recovered after crash.";
    let act = work(&checkout, brief);
    let prompt = format!(
        "fake: {}\nfake-wake: query {{ inbox {{ text }} }}",
        act_prompt(&act)
    );
    let result: Value = serde_json::from_str(&turn(&conductor, &prompt, cx)).unwrap();
    let id = result["worker"].as_str().unwrap().to_owned();
    let find_worker = |cx: &App| {
        all(cx).find(|s| {
            let s = s.read(cx);
            s.id.as_deref() == Some(id.as_str()) && s.retry_at.is_some()
        })
    };
    wait_until(cx, |cx| find_worker(cx).is_some());
    let worker = cx.read(find_worker).unwrap();

    worker.update(cx, |s, cx| {
        s.on(
            Event::Exited(Exit {
                code: Some(3),
                stderr: String::new(),
            }),
            cx,
        )
    });
    cx.executor().advance_clock(Duration::from_secs(5));
    wait_until(cx, |cx| {
        let owner = conductor.read(cx).id.as_ref().unwrap();
        inbox::Messages::get(cx)
            .inbox(owner)
            .iter()
            .any(|m| m.report && m.from == id && m.read)
    });
    cx.read(|cx| {
        let owner = conductor.read(cx).id.as_ref().unwrap();
        let message = inbox::Messages::get(cx)
            .inbox(owner)
            .iter()
            .find(|m| m.report && m.from == id)
            .unwrap();
        assert_eq!(
            message.worker.as_ref().map(|w| w.outcome),
            Some(detached_core::inbox::WorkerOutcome::Completed)
        );
        assert!(
            message.text.contains("\nWorker recovered after crash.\n"),
            "{}",
            message.text
        );
        assert!(conductor.read(cx).items.contains(&Item::Woken));
    });
}

#[gpui::test]
fn a_worker_transient_api_error_retries_instead_of_waiting_for_a_full_quota_window(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let future = (council_record::now().max(0) as u64) + 4 * 3_600_000;
    detached_core::limits::record(
        &f.core,
        f.provider.id,
        None,
        &[detached_core::backend::Limit {
            name: "Session".into(),
            used: 100.,
            read_at: council_record::now().max(0) as u64,
            resets: Some(future),
            of: vec![],
            disabled: false,
        }],
    )
    .unwrap();
    let (conductor, checkout) = conductor(&f, cx);
    let brief = "fake: first once api-error 529 API Error: Overloaded\n\
                 fake-resume: say Retried quickly.";
    let act = work(&checkout, brief);
    let prompt = format!(
        "fake: {}\nfake-wake: query {{ inbox {{ text }} }}",
        act_prompt(&act)
    );
    let result: Value = serde_json::from_str(&turn(&conductor, &prompt, cx)).unwrap();
    let id = result["worker"].as_str().unwrap().to_owned();
    wait_until(cx, |cx| {
        all(cx).any(|s| {
            let s = s.read(cx);
            s.id.as_deref() == Some(&*id) && s.retry_at.is_some()
        })
    });
    cx.read(|cx| {
        let worker = all(cx)
            .find(|s| s.read(cx).id.as_deref() == Some(&*id))
            .unwrap();
        assert!(worker.read(cx).resume_at.is_none());
    });
    crate::clock::pass(cx, Duration::from_secs(30));
    wait_until(cx, |cx| {
        let owner = conductor.read(cx).id.as_ref().unwrap();
        inbox::Messages::get(cx)
            .inbox(owner)
            .iter()
            .any(|m| m.report && m.from == id && m.read)
    });
}

#[gpui::test]
fn a_reopened_chat_appears_once_in_the_session_list(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    send(&chat, "say first", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let id = current(&chat, cx).read_with(cx, |s, _| s.id.clone().unwrap());

    send(&chat, "die", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    chat.update(cx, |c, cx| c.restart(cx));
    wait_until(cx, |cx| {
        let c = chat.read(cx);
        c.sessions.len() == 2 && c.current().is_some_and(|s| s.read(cx).state == State::Idle)
    });

    let query = |cx: &mut TestAppContext| {
        let task =
            cx.update(|cx| crate::host::query(cx, &Identity::owner(), "{ sessions { id state } }"));
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(task).unwrap()
    };
    let rows = query(cx);
    let matching: Vec<&Value> = rows["data"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["id"].as_str() == Some(id.as_str()))
        .collect();
    assert_eq!(matching.len(), 1, "{rows}");
    assert_eq!(matching[0]["state"], "IDLE");

    // Direct resume without take_over also drops the ended duplicate once opened.
    let first = open(&f, Kind::Chat, cx);
    let direct_id = first.read_with(cx, |s, _| s.id.clone().unwrap());
    first.update(cx, |s, cx| s.end(cx));
    let second = open_spec(f.spec(Kind::Chat), Some(direct_id.clone()), cx);
    wait_until(cx, |cx| second.read(cx).state == State::Idle);
    let rows = query(cx);
    let matching: Vec<&Value> = rows["data"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["id"].as_str() == Some(direct_id.as_str()))
        .collect();
    assert_eq!(matching.len(), 1, "{rows}");
    assert_eq!(matching[0]["state"], "IDLE");
    drop(first);
    drop(second);
}

#[cfg(unix)]
#[gpui::test]
fn a_long_command_and_its_watch_outlive_the_agent(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let mut spec = f.spec(Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let s = open_spec(spec.clone(), None, cx);
    for act in [
        json!({"action": "define", "args": {"repo": f.repo, "name": "build",
            "command": "while [ ! -f go ]\ndo sleep 0.05\ndone"}}),
        json!({"action": "proc", "args": {"op": "start", "repo": f.repo, "name": "build"}}),
        json!({"action": "watch", "args": {"repo": f.repo, "process": "build"}}),
    ] {
        let said = turn(&s, &act_prompt(&act), cx);
        assert!(!said.contains("error:"), "{said}");
    }
    let pid = |cx: &App| {
        let mut runs = crate::proc::running_local(cx).into_iter();
        runs.find(|r| r.name == "build").map(|r| r.pid)
    };
    wait_until(cx, |cx| pid(cx).is_some());
    let before = cx.read(pid);

    let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
    s.update(cx, |s, cx| s.prompt("die".into(), cx));
    wait_until(cx, |cx| {
        matches!(s.read(cx).state, State::Ended(End::Crashed(_)))
    });
    let _again = open_spec(spec, Some(id.clone()), cx);
    assert_eq!(cx.read(pid), before);
    std::fs::write(Path::new(&f.repo).join("go"), "").unwrap();
    wait_until(cx, |cx| {
        let messages = inbox::Messages::get(cx);
        let mut got = messages.inbox(&id).iter();
        got.any(|m| m.text.contains("build") && m.text.ends_with("exited with code 0."))
    });
}

#[gpui::test]
fn always_allow_rules_survive_crash_restart_and_hibernation(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = chat_in(&f, Mode::Ask, cx);
    chat.update(cx, |c, cx| c.set_visible(true, cx));

    send(&chat, "ask", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Waiting);
    let first = current(&chat, cx);
    let ask_id = first.read_with(cx, |s, _| s.replies.keys().next().unwrap().clone());
    first
        .update(cx, |s, cx| s.answer(&ask_id, Answer::Always, cx))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);

    // Crash and manual restart keep per-session Always rules.
    send(&chat, "die", cx);
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    let crashed = current(&chat, cx);
    chat.update(cx, |c, cx| c.restart(cx));
    wait_until(cx, |cx| {
        chat.read(cx)
            .current()
            .is_some_and(|s| s != &crashed && s.read(cx).state == State::Idle)
    });
    let after_crash = current(&chat, cx);
    let from = after_crash.read_with(cx, |s, _| s.items.len());
    send(&chat, "ask", cx);
    wait_until(cx, |cx| {
        matches!(
            chat.read(cx).state(cx),
            ChatState::Done | ChatState::Waiting
        )
    });
    assert_eq!(chat_state(&chat, cx), ChatState::Done);
    assert!(after_crash.read_with(cx, |s, _| {
        s.items[from..].iter().any(|i| {
            matches!(
                i,
                Item::Ask {
                    answer: Answer::Always,
                    ..
                }
            )
        })
    }));

    // 30-minute hibernation and wake also keep per-session Always rules.
    let before_sleep = current(&chat, cx);
    chat.update(cx, |c, cx| c.set_visible(false, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1801));
    wait_until(cx, |cx| {
        before_sleep.read(cx).state == State::Ended(End::Hibernated)
    });
    chat.update(cx, |c, cx| c.set_visible(true, cx));
    wait_until(cx, |cx| {
        chat.read(cx)
            .current()
            .is_some_and(|s| s != &before_sleep && s.read(cx).state == State::Idle)
    });
    let after_sleep = current(&chat, cx);
    let from = after_sleep.read_with(cx, |s, _| s.items.len());
    send(&chat, "ask", cx);
    wait_until(cx, |cx| {
        matches!(
            chat.read(cx).state(cx),
            ChatState::Done | ChatState::Waiting
        )
    });
    assert_eq!(chat_state(&chat, cx), ChatState::Done);
    assert!(after_sleep.read_with(cx, |s, _| {
        s.items[from..].iter().any(|i| {
            matches!(
                i,
                Item::Ask {
                    answer: Answer::Always,
                    ..
                }
            )
        })
    }));
}

#[gpui::test]
fn a_worker_ask_can_be_answered_from_its_own_chat_during_the_lead_handoff(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    let (worker, ask) = asking_worker(&conductor, &checkout, "fake: ask", cx);
    wait_until(cx, |cx| {
        asked(&conductor, cx) && conductor.read(cx).state == State::Idle
    });
    assert!(cx.read(|cx| Waiting::get(cx).ask(&ask).is_none()));

    let (ws, entry) = worker.read_with(cx, |s, _| {
        (s.workspace().workspace.clone(), s.entry_id().to_owned())
    });
    let answered = cx.read(|cx| {
        Scope::local(ws).answer_ask(
            cx,
            entry,
            ask.clone(),
            crate::calls::AskAnswer::Permission(Answer::Once),
        )
    });
    cx.foreground_executor().block_test(answered).unwrap();
    wait_until(cx, |cx| {
        report(&conductor, cx).is_some_and(|text| text.contains("picked allow"))
    });
    let late = turn(&conductor, &answer_act(&ask, false, Some("no")), cx);
    assert!(late.contains("waits for that answer"), "{late}");
    cx.executor().advance_clock(Duration::from_secs(125));
    cx.run_until_parked();
    assert!(cx.read(|cx| Waiting::get(cx).ask(&ask).is_none()));
    worker.read_with(cx, |s, _| {
        let got = s.items.iter().find_map(|item| match item {
            Item::Ask {
                id,
                answer,
                by_lead,
                reason,
                ..
            } if *id == ask => Some((*answer, *by_lead, reason.clone())),
            _ => None,
        });
        assert_eq!(got, Some((Answer::Once, false, None)));
    });
}

#[gpui::test]
fn a_lead_answer_records_by_lead_and_reason_without_an_extra_note(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (conductor, checkout) = conductor(&f, cx);
    for (brief, allow, reason, want_answer, picked) in [
        ("fake: ask", true, None, Answer::Once, "picked allow"),
        (
            "fake: ask Bash {}",
            false,
            Some("Use the tests folder"),
            Answer::Rejected,
            "picked deny",
        ),
    ] {
        let (worker, ask) = asking_worker(&conductor, &checkout, brief, cx);
        wait_until(cx, |cx| {
            asked(&conductor, cx) && conductor.read(cx).state == State::Idle
        });
        let said = turn(&conductor, &answer_act(&ask, allow, reason), cx);
        assert!(said.contains("answered"), "{said}");
        wait_until(cx, |cx| {
            report(&conductor, cx).is_some_and(|text| text.contains(picked))
                && conductor.read(cx).state == State::Idle
        });
        worker.read_with(cx, |s, _| {
            let got = s.items.iter().find_map(|item| match item {
                Item::Ask {
                    id,
                    answer,
                    by_lead,
                    reason,
                    ..
                } if *id == ask => Some((*answer, *by_lead, reason.clone())),
                _ => None,
            });
            assert_eq!(got, Some((want_answer, true, reason.map(String::from))));
            assert!(
                !s.items
                    .iter()
                    .any(|i| matches!(i, Item::Note(n) if n.contains("main chat"))),
                "{:?}",
                s.items
            );
        });
    }
}
