use std::path::Path;
use std::time::Duration;

use crate::archive::{bulk, history};
use crate::common::*;
use crate::sessions::{label, session_menu};
use detached_app::{actions, chat, dock};
use detached_core::chat_settings::Preset;
use detached_core::sessions;
use gpui_kit::base::dock::{DockAreaState, PanelInfo, PanelState};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, Axis, Entity, SharedString, TestAppContext, VisualTestContext, px};
use kernel::doc::{Doc, Location};
use kernel::session::{Item, Session, State};
use kernel::ui_state;
use serde_json::{Value, json};

fn switcher(cx: &mut VisualTestContext) {
    cx.update(|w, cx| actions::dispatch(w, cx, "session.switch"));
    settle(cx);
}

/// The chat in `repo` once it answered `prompt`.
fn answered(cx: &mut VisualTestContext, repo: &str, prompt: &str) -> Entity<kernel::chat::Chat> {
    cx.update(|_, cx| chat::ask(repo.into(), prompt.into(), cx));
    let chat = cx.update(|_, cx| chat::find(repo, 0, cx).unwrap());
    wait_until(cx, |cx| {
        cx.update(|_, cx| chat.read(cx).state(cx) == chat::State::Done)
    });
    chat
}

fn archived(index: &Path, id: &str) -> bool {
    let index = std::fs::read_to_string(index).unwrap_or_default();
    let index: serde_json::Value = serde_json::from_str(&index).unwrap_or_default();
    index[id]["archived"] == true
}

/// Opens the menu of the first chat the switcher finds by `query`.
fn chat_menu(cx: &mut VisualTestContext, query: &str) {
    switcher(cx);
    cx.input(query);
    wait_until(cx, |cx| cx.find(("palette.row", 0usize)).is_some());
    cx.update(|w, cx| w.right_click(("palette.row", 0usize), cx));
    settle(cx);
}

fn adopted(sb: &Sandbox) -> sessions::Workset {
    layout(sb);
    claude(sb, &detached_core::testutil::claude::fake());
    let path = sb.root().join("adopted").display().to_string();
    sb.git(&sb.solo(), &["worktree", "add", "-b", "topic", &path]);
    let workspace = &sb.state.get_settings().workspaces[0].id;
    sessions::adopt(&sb.state, workspace, "Topic", &[path]).unwrap()
}

#[gpui_kit::test]
fn the_menu_of_all_repositories_starts_a_chat_and_a_mission(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| _ = adopted(sb));
    let pick = |app: &mut VisualTestContext, act: &'static str| {
        open_all(app);
        app.click("mission.more");
        app.update(|w, cx| w.within(("menu", 0usize)).click(act, cx));
        settle(app);
    };
    pick(app, "chat");
    let Some(doc @ Doc::Chat { .. }) = app.workspace(|w, cx| w.view(cx).shown().cloned()) else {
        panic!("New chat opens without asking for a repository");
    };
    assert!(app.workspace(|w, cx| w.view(cx).session_id() == sessions::MAIN));
    app.click("page.today");
    pick(app, "chat");
    assert!(app.workspace(|w, cx| w.view(cx).shown() == Some(&doc)));
    assert_eq!(app.update(|_, cx| chat::open(cx).len()), 1, "the blank one");
    pick(app, "repo");
    assert!(app.find("today.start").is_some());
}

#[gpui_kit::test]
fn search_reopens_a_closed_chat_in_its_owner(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    enter_room(app, &session);
    let repo = app.workspace(|w, cx| w.view(cx).session_current().unwrap().to_owned());
    app.update(|_, cx| chat::ask(repo.clone(), "say needle in closed chat".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&repo, 0, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
        })
    });
    app.update(|w, cx| dock::close_docs(|d| matches!(d, Doc::Chat { .. }), w, cx));
    open_all(app);
    switcher(app);
    app.input("needle in closed");
    wait_until(app, |app| {
        app.find(("palette.row", 0usize))
            .is_some_and(|r| r.description() == Some("Topic · Chat"))
    });
    app.press("enter");
    wait_until(app, |app| {
        app.workspace(|w, cx| {
            w.view(cx).session_id() == session
                && matches!(w.view(cx).shown(), Some(Doc::Chat { repo: shown, .. }) if *shown == repo)
        })
    });
}

#[gpui_kit::test]
fn a_chat_is_ended_from_the_switcher_and_enter_on_the_question_deletes_nothing(
    cx: &mut TestAppContext,
) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    enter_room(app, &session);
    let repo = app.workspace(|w, cx| w.view(cx).session_current().unwrap().to_owned());
    let chat = answered(app, &repo, "history target");
    let pick = |app: &mut VisualTestContext, act: &'static str| {
        chat_menu(app, "history target");
        let can = app.find(act).unwrap().disabled() != Some(true);
        app.click(act);
        can
    };
    let id = app.update(|_, cx| chat.read(cx).conversation(cx).unwrap().to_owned());
    assert!(pick(app, "chat.delete"));
    let cancel = app.find("chat.delete.confirm.cancel").unwrap();
    assert_eq!(cancel.focused(), Some(true), "Enter deletes nothing");
    app.press("enter");
    settle(app);
    assert!(detached_core::chat_index::index(&app.sb.state).contains_key(&id));
    assert!(pick(app, "chat.end"));
    wait_until(app, |app| {
        app.update(|_, cx| chat::find(&repo, 0, cx).is_none())
    });
    let index = app.sb.state.data_dir.join("sessions.json");
    wait_until(app, |_| archived(&index, &id));
}

#[gpui_kit::test]
fn an_ended_chat_stands_in_history_and_undo_opens_it_again(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| _ = adopted(sb));
    open_all(app);
    let repo = app.sb.solo().display().to_string();
    let chat = answered(app, &repo, "say hello there zebra");
    let id = app.update(|_, cx| chat.read(cx).conversation(cx).unwrap().to_owned());
    drop(chat);
    app.click("chat.input");
    app.input("half an answer");
    chat_menu(app, "zebra");
    app.click("chat.end");
    let index = app.sb.state.data_dir.join("sessions.json");
    wait_until(app, |_| archived(&index, &id));
    wait_until(app, |app| notice(app, " is in History").is_some());

    history(app);
    bulk(app, None, "history.chats");
    let listed = |app: &mut VisualTestContext| {
        let rows =
            (0usize..).map_while(|n| app.find(("archive.pastChat", n))?.label().map(String::from));
        rows.collect::<Vec<_>>()
    };
    wait_until(app, |app| {
        listed(app).iter().any(|row| row.contains("zebra"))
    });

    let undo = notice(app, " is in History").unwrap();
    app.update(|w, cx| w.within(undo).click("notice.act", cx));
    wait_until(app, |_| !archived(&index, &id));
    wait_until(app, |app| {
        app.update(|_, cx| {
            let chats = chat::open(cx);
            chats
                .iter()
                .any(|(.., chat)| chat.read(cx).conversation(cx) == Some(&id))
        })
    });
    assert!(app.workspace(|w, cx| matches!(w.view(cx).shown(), Some(Doc::Chat { .. }))));
    wait_until(app, |app| {
        find_in(app, "chat.input", "input-state")
            .is_some_and(|input| input.value() == Some("half an answer"))
    });
}

#[gpui_kit::test]
fn history_and_usage_count_a_turn_as_it_ends(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    enter_room(app, &session);
    let repo = app.workspace(|w, cx| w.view(cx).session_current().unwrap().to_owned());
    let chat = answered(app, &repo, "pong");
    history(app);
    let total = |app: &mut VisualTestContext| label(app, "history.total").unwrap_or_default();
    wait_until(app, |app| total(app).contains(" 110 tokens"));
    app.update(|_, cx| chat.update(cx, |c, cx| c.send("pong", cx)));
    wait_until_or(app, |app| total(app).contains(" 220 tokens"), total);

    app.click("page.usage");
    let turns = |app: &mut VisualTestContext| label(app, "usage.total.turns").unwrap_or_default();
    wait_until(app, |app| turns(app) == "Turns: 2");
    app.update(|_, cx| chat.update(cx, |c, cx| c.send("pong", cx)));
    wait_until_or(app, |app| turns(app) == "Turns: 3", turns);
}

/// Gives the mission's agent a turn no interrupt ends.
fn hang(app: &mut VisualTestContext) {
    wait_until(app, |app| app.find("chat.composer").is_some());
    app.click("chat.composer");
    app.input("hang");
    app.press("enter");
    // "Thinking" already stands while the turn is prepared.
    let begun = |s: Entity<Session>, cx: &App| s.read(cx).turn_at().is_some();
    wait_until(app, |app| {
        app.update(|_, cx| kernel::session::all(cx).any(|s| begun(s, cx)))
    });
    wait_until(app, |app| {
        label(app, "chat.working").as_deref() == Some("Thinking")
    });
}

/// Archived before the message went out to the agent: no new agent takes it up.
#[gpui_kit::test]
fn a_mission_archived_as_its_turn_begins_stays_archived(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    let workspace = app.sb.state.get_settings().workspaces[0].id.clone();
    enter_room(app, &session);
    wait_until(app, |app| app.find("chat.composer").is_some());
    app.click("chat.composer");
    app.input("hang");
    app.press("enter");
    session_menu(app, "archive");
    app.executor().advance_clock(Duration::from_secs(6));
    wait_until(app, |app| app.find("notice.act").is_some());
    let set = sessions::get(&app.sb.state, &workspace, &session).unwrap();
    assert!(set.archived.is_some());
    let ended = |s: Entity<Session>, cx: &App| matches!(s.read(cx).state, State::Ended(_));
    assert!(app.update(|_, cx| kernel::session::all(cx).all(|s| ended(s, cx))));
}

#[gpui_kit::test]
fn archive_and_delete_stop_a_mission_s_agent_even_a_deaf_one(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    let workspace = app.sb.state.get_settings().workspaces[0].id.clone();
    let archived = |app: &TestApp| {
        let set = sessions::get(&app.sb.state, &workspace, &session);
        set.ok().map(|set| set.archived.is_some())
    };
    enter_room(app, &session);
    hang(app);
    app.input("half a thought");
    session_menu(app, "archive");
    assert!(app.find("sessions.provision").is_none(), "it asks nothing");
    assert_eq!(label(app, "chat.working").as_deref(), Some("Stopping…"));
    assert_eq!(archived(app), Some(false));
    app.executor().advance_clock(Duration::from_secs(6));
    wait_until_or(app, |app| app.find("notice.act").is_some(), |app| {
        let notices: Vec<_> = app.activity(|a, _| a.notices.iter().map(|n| (n.title.clone(), n.body.clone())).collect());
        format!("DBG notices={notices:?} working={:?}", label(app, "chat.working"))
    });
    assert_eq!(archived(app), Some(true));

    app.click("notice.act");
    wait_until(app, |app| {
        app.workspace(|w, cx| w.view(cx).session_id() == session)
    });
    assert_eq!(archived(app), Some(false));
    wait_until(app, |app| {
        let composer = super::chat::try_composer(app);
        composer.is_some_and(|c| c.value() == Some("half a thought"))
    });
    assert!(app.find("chat.cut").is_none());
    app.click("chat.composer");
    app.press("secondary-a");
    hang(app);
    session_menu(app, "delete");
    let line = ("sessions.delete.line", 0usize);
    wait_until(app, |app| app.find(line).is_some());
    let lines: Vec<_> = (0usize..)
        .map_while(|n| label(app, ("sessions.delete.line", n)))
        .collect();
    assert!(
        lines.iter().any(|l| l.contains("is stopped first")),
        "{lines:?}"
    );
    app.click("sessions.delete.confirm");
    app.executor().advance_clock(Duration::from_secs(6));
    wait_until(app, |app| app.find("sessions.delete").is_none());
    assert_eq!(archived(app), None);
}

#[gpui_kit::test]
fn archive_and_delete_stop_the_agent_of_a_conversation_even_a_deaf_one(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    enter_room(app, &session);
    let repo = app.workspace(|w, cx| w.view(cx).session_current().unwrap().to_owned());
    let index = app.sb.state.data_dir.join("sessions.json");
    let deaf = |app: &mut VisualTestContext, name: &str| {
        let chat = answered(app, &repo, name);
        app.update(|_, cx| chat.update(cx, |c, cx| c.send("hang", cx)));
        wait_until(app, |app| app.update(|_, cx| chat.read(cx).busy(cx)));
        chat_menu(app, name);
        app.update(|_, cx| chat.read(cx).conversation(cx).unwrap().to_owned())
    };
    let ended = |app: &mut VisualTestContext| {
        app.executor().advance_clock(Duration::from_secs(6));
        wait_until(app, |app| {
            app.update(|_, cx| chat::find(&repo, 0, cx).is_none())
        });
    };
    let id = deaf(app, "keep me aside");
    app.click("chat.archive");
    ended(app);
    assert!(archived(&index, &id));

    let id = deaf(app, "forget me");
    app.click("chat.delete");
    let says = label(app, "chat.delete.confirm.says").unwrap();
    assert!(says.contains("is stopped first"), "{says}");
    app.click("chat.delete.confirm.go");
    ended(app);
    let core = app.update(|_, cx| kernel::core(cx).clone());
    wait_until(app, |_| {
        detached_core::chat_index::index(&core)[&id].deleted_by == ["claude"]
    });
}

#[gpui_kit::test]
fn finish_waits_for_a_deaf_agent_to_be_ended(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    let workspace = app.sb.state.get_settings().workspaces[0].id.clone();
    enter_room(app, &session);
    hang(app);
    session_menu(app, "finish");
    wait_until(app, |app| ready(app, "work.finish.start"));
    app.click("work.finish.start");
    wait_until(app, |app| {
        app.executor().advance_clock(Duration::from_millis(250));
        assert_eq!(label(app, "work.finish.error"), None);
        app.find("work.finish.sheet").is_none()
    });
    let set = sessions::get(&app.sb.state, &workspace, &session).unwrap();
    assert!(set.archived.is_some());
}

#[gpui_kit::test]
fn a_chat_is_archived_and_another_deleted_from_the_switcher(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    enter_room(app, &session);
    let repo = app.workspace(|w, cx| w.view(cx).session_current().unwrap().to_owned());
    let index = app.sb.state.data_dir.join("sessions.json");
    let ended = |app: &mut VisualTestContext| {
        wait_until(app, |app| {
            app.update(|_, cx| chat::find(&repo, 0, cx).is_none())
        });
    };

    let chat = answered(app, &repo, "keep me aside");
    let id = app.update(|_, cx| chat.read(cx).conversation(cx).unwrap().to_owned());
    assert!(!archived(&index, &id));
    chat_menu(app, "keep me aside");
    app.click("chat.archive");
    wait_until(app, |_| archived(&index, &id));
    ended(app);

    let chat = answered(app, &repo, "forget me");
    let id = app.update(|_, cx| chat.read(cx).conversation(cx).unwrap().to_owned());
    let folder = repo.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let transcript = app.sb.path("claude/projects").join(folder);
    let transcript = transcript.join(format!("{id}.jsonl"));
    assert!(transcript.exists());
    // By the keyboard: the query field has a menu of its own.
    switcher(app);
    app.input("forget me");
    wait_until(app, |app| app.find(("palette.row", 0usize)).is_some());
    let row = app.find(("palette.row", 0usize)).unwrap().bounds();
    app.press("shift-f10");
    settle(app);
    let menu = app.find(("menu", 0usize)).unwrap().bounds();
    let under = menu.top() - row.bottom();
    assert!(under >= px(0.) && under <= row.size.height, "{under:?}");
    app.click("chat.delete");
    assert!(transcript.exists());
    app.click("chat.delete.confirm.go");
    wait_until(app, |_| !transcript.exists());
    ended(app);
    switcher(app);
    app.input("forget me");
    wait_until(app, |app| {
        app.find(("palette.row", 0usize))
            .is_some_and(|r| r.label() == Some("New mission “forget me”"))
    });
}

#[gpui_kit::test]
fn the_owner_and_the_agent_retitle_a_chat(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    enter_room(app, &session);
    wait_until(app, |app| app.find("chat.composer").is_some());
    app.click("chat.composer");
    app.input("first message");
    app.press("enter");
    let chat = app.update(|_, cx| chat::open(cx)[0].2.clone());
    wait_until(app, |app| {
        app.update(|_, cx| chat.read(cx).state(cx) == chat::State::Done)
    });
    let shows = |app: &mut VisualTestContext, title: &str| {
        app.update(|_, cx| chat.read(cx).title(cx) == Some(title))
    };
    let act = |app: &mut VisualTestContext, title: &str| {
        app.click("chat.composer");
        let args = json!({"action": "title", "args": {"title": title}});
        app.input(&format!("act {args}"));
        app.press("enter");
        wait_until(app, |app| shows(app, title));
    };
    act(app, "Agent title");

    chat_menu(app, "Agent title");
    app.click("chat.rename");
    let field = text_in(app, "chat.rename.title").unwrap();
    assert_eq!(field.value(), Some("Agent title"));
    app.input("Owner title");
    app.press("enter");
    wait_until(app, |app| shows(app, "Owner title"));
    assert!(app.find("chat.rename.title").is_none());
    let id = app.update(|_, cx| chat.read(cx).conversation(cx).unwrap().to_owned());
    let stored = |app: &TestApp| {
        detached_core::chat_index::index(&app.sb.state)[&id]
            .title
            .clone()
    };
    assert_eq!(stored(app).as_deref(), Some("Owner title"));

    act(app, "Agent again");
    assert_eq!(stored(app).as_deref(), Some("Agent again"));
}

#[gpui_kit::test]
fn a_long_first_message_is_found_by_its_last_word(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        session = adopted(sb).id;
        std::fs::write(
            sb.path("claude/fake.json"),
            r#"{"init_wait":"long-preview"}"#,
        )
        .unwrap();
    });
    enter_room(cx, &session);
    let repo = cx.workspace(|w, cx| w.view(cx).session_current().unwrap().to_string());
    let title = format!("{} last-token", "界".repeat(4096));
    let prompt = format!("{title}\nfake: hi");
    cx.update(|_, cx| chat::ask(repo, prompt, cx));
    switcher(cx);
    cx.input("last-token");
    wait_until(cx, |cx| cx.find(("palette.row", 0usize)).is_some());
    assert_eq!(
        cx.find(("palette.row", 0usize)).unwrap().label(),
        Some(title.as_str())
    );
    std::fs::write(cx.sb.path("claude/long-preview"), "").unwrap();
}

#[gpui_kit::test]
fn resumed_chats_skip_replay_and_are_found_by_the_queued_prompt(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        session = adopted(sb).id;
        std::fs::write(sb.path("claude/fake.json"), r#"{"init_wait":"hold"}"#).unwrap();
    });
    enter_room(cx, &session);
    let repo = cx.workspace(|w, cx| w.view(cx).session_current().unwrap().to_string());
    cx.update(|_, cx| {
        chat::new_chat(repo.clone(), cx);
        let chat = chat::find(&repo, 0, cx).unwrap();
        let older = chat.update(cx, |chat, cx| {
            chat.send("first prompt", cx);
            chat.current().unwrap().clone()
        });
        let first = older.update(cx, |run, cx| {
            let first = Item::User(run.queue.pop_front().unwrap().prompt.text);
            run.items.push(first.clone());
            run.end(cx);
            first
        });
        chat.update(cx, |chat, cx| chat.send("queued-search", cx));
        let note = Item::Note("resume note".into());
        let reply = Item::Text("new reply".into());
        let run = chat.read(cx).current().unwrap().clone();
        run.update(cx, |run, _| {
            *run.items = vec![
                Item::User("replay-only".into()),
                note.clone(),
                reply.clone(),
                Item::Text(" \n".into()),
            ];
            run.history = 2;
        });
        older.update(cx, |_, cx| {
            let mut feed = chat.read(cx).feed(cx).rev();
            assert_eq!(feed.next(), Some(((1, 2), &reply)));
            assert_eq!(feed.next(), Some(((1, 1), &note)));
        });
        assert_eq!(chat.read(cx).feed(cx).rev().nth(2), Some(((0, 0), &first)));
    });
    switcher(cx);
    cx.input("queued-search");
    wait_until(cx, |cx| cx.find(("palette.row", 0usize)).is_some());
    assert_eq!(
        cx.find(("palette.row", 0usize)).unwrap().label(),
        Some("first prompt")
    );
    cx.press("secondary-a");
    cx.input("replay-only");
    wait_until(cx, |cx| {
        cx.find(("palette.row", 0usize))
            .is_none_or(|row| row.label() != Some("first prompt"))
    });
    std::fs::write(cx.sb.path("claude/hold"), "").unwrap();
}

#[gpui_kit::test]
fn a_mission_says_what_its_chats_need_first(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        session = adopted(sb).id;
        Preset::save(&sb.state, |p| p.choices("claude").mode = Some("ask".into())).unwrap();
    });
    enter_room(cx, &session);
    let repo = cx.workspace(|w, cx| w.view(cx).session_current().unwrap().to_string());
    let about = SharedString::from(format!("sessions.about.{session}"));
    let says = |cx: &mut VisualTestContext, words: &str| {
        wait_until(cx, |cx| {
            let label = cx
                .find(about.clone())
                .and_then(|e| e.label().map(String::from));
            label.is_some_and(|label| label.contains(words))
        });
    };
    cx.update(|_, cx| chat::ask(repo.clone(), "wait allow; ask".into(), cx));
    says(cx, "1 agent");
    cx.click("page.today");
    let working = SharedString::from(format!("today.working.{session}"));
    wait_until(cx, |cx| cx.find(working.clone()).is_some());
    std::fs::write(cx.sb.path("claude/allow"), "").unwrap();
    says(cx, "1 ask");
    let count = cx.update(|w, cx| {
        w.render_frame(cx);
        let mut texts = texts(w).into_iter();
        texts.any(|t| t.text() == "1" && t.path().contains(&"page.today".into()))
    });
    assert!(count, "Home counts what waits");
    let row = SharedString::from(format!("sessions.row.{session}"));
    cx.click(row.clone());
    assert_eq!(cx.find(row.clone()).unwrap().selected(), Some(true));
    act(cx, "mission.new");
    assert_eq!(cx.find(row).unwrap().selected(), Some(false));
    says(cx, "1 ask");
}

#[gpui_kit::test]
fn restored_chats_start_nothing_until_their_mission_is_opened(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut checkout = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        let set = adopted(sb);
        session = set.id;
        checkout = set.members[0].path.clone();
        let workspace = sb.state.get_settings().workspaces[0].id.clone();
        let saved = |session: &str, repo: String, count| {
            let panel = |doc| PanelState {
                info: PanelInfo::panel(
                    json!({"doc": doc, "keep": true, "workspace": workspace, "session": session}),
                ),
                ..PanelState::new("doc")
            };
            let dock = DockAreaState {
                version: Some(2),
                center: PanelState {
                    info: PanelInfo::tabs(0),
                    children: std::iter::once(panel(Doc::SessionOverview))
                        .chain((0..count).map(|n| {
                            panel(Doc::Chat {
                                repo: repo.clone(),
                                n,
                            })
                        }))
                        .collect(),
                    ..PanelState::new("TabPanel")
                },
                ..DockAreaState::default()
            };
            json!({"dock": dock, "focus": 0})
        };
        write(&sb.state.config_dir, [("ui.json", json!({
            format!("session.{workspace}.main.layout"): saved("main", sb.solo().display().to_string(), 1),
            format!("session.{workspace}.{session}.layout"): saved(&session, checkout.clone(), 2),
        }).to_string())]);
    });
    let main = cx.sb.solo().display().to_string();
    assert!(cx.update(|_, cx| chat::open(cx).is_empty()));
    open_all(cx);
    assert!(cx.update(|_, cx| chat::find(&checkout, 0, cx).is_none()));

    cx.update(|_, cx| chat::new_chat(main.clone(), cx));
    assert!(cx.update(|_, cx| chat::find(&main, 0, cx).is_some()));
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).shown().cloned()),
        Some(Doc::Chat { repo: main, n: 0 }),
        "the blank one is taken"
    );

    cx.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(cx, |cx| {
        cx.find("chat.composer").is_some_and(|e| e.visible())
            && cx.update(|_, cx| chat::find(&checkout, 0, cx).is_some())
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).session_id().to_string()),
        session
    );
}

#[gpui_kit::test]
fn a_mission_laid_out_in_0_10_keeps_its_chat_files_and_tools(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut repo = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let set = adopted(sb);
        (session, repo) = (set.id, set.members[0].path.clone());
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let half = |front: usize, docs: Vec<Value>| PanelState {
            info: PanelInfo::tabs(front),
            children: docs
                .into_iter()
                .map(|doc| PanelState {
                    info: PanelInfo::panel(
                        json!({"doc": doc, "keep": true, "workspace": ws, "session": session}),
                    ),
                    ..PanelState::new("doc")
                })
                .collect(),
            ..PanelState::new("TabPanel")
        };
        let of = |repo: &str| repo.to_owned();
        let chat = Doc::Chat {
            repo: of(&repo),
            n: 0,
        };
        let file = |line| {
            json!(Doc::File(Location {
                repo: of(&repo),
                rev: None,
                path: "README.md".into(),
                line,
                doc: None,
            }))
        };
        let dock = DockAreaState {
            version: Some(2),
            center: PanelState {
                info: PanelInfo::stack(vec![px(600.), px(400.)], Axis::Horizontal),
                children: vec![
                    half(
                        2,
                        vec![
                            json!(chat),
                            json!(Doc::SessionOverview),
                            json!(Doc::Log { repo: of(&repo) }),
                            json!("SessionArchive"),
                            file(None),
                        ],
                    ),
                    half(
                        0,
                        vec![file(Some(1)), json!(Doc::Process { repo: of(&repo) })],
                    ),
                ],
                ..PanelState::new("StackPanel")
            },
            ..DockAreaState::default()
        };
        let ui = json!({format!("session.{ws}.{session}.layout"): {"dock": dock, "focus": 1}});
        write(&sb.state.config_dir, [("ui.json", ui.to_string())]);
    });
    enter_room(app, &session);
    assert!(app.update(|_, cx| chat::find(&repo, 0, cx).is_some()));
    let tools = app.update(|_, cx| {
        let area = dock::current_area(cx).unwrap();
        let docs = dock::docs(area.read(cx));
        let docs = docs.into_iter().map(|(_, tab)| tab.read(cx).doc.clone());
        docs.collect::<Vec<_>>()
    });
    let of = || repo.clone();
    for doc in [Doc::Log { repo: of() }, Doc::Process { repo: of() }] {
        assert_eq!(tools.iter().filter(|d| **d == doc).count(), 1, "{tools:?}");
    }
    assert!(!tools.contains(&Doc::NewTab), "the archive is History now");
    assert_eq!(app.find("doc.log").unwrap().selected(), Some(true));
    act(app, "panel.project");
    wait_until(app, |app| app.find("doc.file.README.md").is_some());
    let key = app.workspace(|w, cx| {
        w.view(cx)
            .scope()
            .id()
            .ui_key("session", &[&session, "layout"])
    });
    let saved = app.update(|_, cx| ui_state::get::<Value>(&key, cx).unwrap());
    assert_eq!(saved["files"]["tabs"].as_array().unwrap().len(), 1);
}

#[gpui_kit::test]
fn a_restored_chat_tab_goes_on_with_its_conversation_and_settings(cx: &mut TestAppContext) {
    let mut main = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        claude(sb, &detached_core::testutil::claude::fake());
        main = sb.solo().display().to_string();
        let workspace = sb.state.get_settings().workspaces[0].id.clone();
        let cwd = std::fs::canonicalize(sb.solo())
            .unwrap()
            .display()
            .to_string();
        let project: String = (cwd.chars())
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let lines = [
            json!({"type": "user", "uuid": "u1", "parentUuid": null, "sessionId": "c1",
                "message": {"role": "user", "content": "fix it"}}),
            json!({"type": "assistant", "uuid": "u2", "parentUuid": "u1", "sessionId": "c1",
                "message": {"role": "assistant", "content": [{"type": "text", "text": "fixed"}]}}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        write(
            &sb.path("claude/projects").join(project),
            [("c1.jsonl", text)],
        );
        let home = json!({"workspace": workspace, "session": "main", "provider": "claude",
            "tab": 0, "title": "fix it", "mode": "plan", "model": "opus", "effort": "high"});
        let index = json!({"c1": {"owner": "claude", "cwd": main, "home": home}});
        write(&sb.state.data_dir, [("sessions.json", index.to_string())]);
        let panel = |doc| PanelState {
            info: PanelInfo::panel(
                json!({"doc": doc, "keep": true, "workspace": workspace, "session": "main"}),
            ),
            ..PanelState::new("doc")
        };
        let dock = DockAreaState {
            version: Some(2),
            center: PanelState {
                info: PanelInfo::tabs(0),
                children: vec![
                    panel(Doc::SessionOverview),
                    panel(Doc::Chat {
                        repo: main.clone(),
                        n: 0,
                    }),
                ],
                ..PanelState::new("TabPanel")
            },
            ..DockAreaState::default()
        };
        let layout =
            json!({format!("session.{workspace}.main.layout"): {"dock": dock, "focus": 0}});
        write(&sb.state.config_dir, [("ui.json", layout.to_string())]);
    });
    open_all(cx);
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            chat::find(&main, 0, cx).is_some_and(|c| {
                let c = c.read(cx);
                c.shows("c1", cx) && c.topic(cx) == Some("fix it")
            })
        })
    });
    cx.update(|_, cx| {
        let c = chat::find(&main, 0, cx).unwrap();
        let c = c.read(cx);
        assert_eq!(
            (c.mode(), c.model.as_deref(), c.effort.as_deref()),
            ("plan", Some("opus"), Some("high"))
        );
    });
}

#[gpui_kit::test]
fn switcher_reopens_host_history_in_the_host_workset(cx: &mut TestAppContext) {
    use detached_app::remote;
    use kernel::remote::{LinkState, Remote};

    let mut server = cx.new_app();
    let mut mission = String::new();
    let mut checkout = String::new();
    let mut home = open_app_with(&mut server, |sb| {
        let set = adopted(sb);
        mission = set.id;
        checkout = set.members[0].path.clone();
        let workspace = sb.state.get_settings().workspaces[0].id.clone();
        let project: String = checkout
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let line = json!({"type":"user","uuid":"u1","sessionId":"host-past","parentUuid":null,
            "message":{"role":"user","content":"host history needle"}});
        let title = json!({"type":"custom-title","customTitle":"host history needle","sessionId":"host-past"});
        write(
            &sb.path("claude/projects").join(project),
            [("host-past.jsonl", format!("{line}\n{title}\n"))],
        );
        let index = json!({"host-past":{"owner":"claude","cwd":checkout,"home":{"workspace":workspace,
            "session":mission,"provider":"claude","title":"host history needle"}}});
        write(&sb.state.data_dir, [("sessions.json", index.to_string())]);
    });
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app(cx);
    let host = server.read(|server| {
        client.update(|_, cx| {
            let r = Remote::loopback("home".into(), workspace, server, cx);
            remote::register_host("Home".into(), r.clone(), cx);
            r
        })
    });
    wait_until(&mut client, |app| {
        app.update(|_, cx| host.read(cx).state() == &LinkState::Online)
    });
    client.update(|_, cx| remote::switch_to_host(host.clone(), cx));
    wait_until(&mut client, |app| {
        app.find(SharedString::from(format!("sessions.row.{mission}")))
            .is_some()
    });
    switcher(&mut client);
    client.input("history needle");
    wait_until(&mut client, |app| {
        app.find(("palette.row", 0usize))
            .is_some_and(|r| r.label() == Some("host history needle"))
    });
    client.press("enter");
    wait_until(&mut client, |app| {
        app.update(|_, cx| {
        let w = kernel::workspace::Workspace::get(cx);
        w.scope().id() == host.read(cx).scope().id() && w.session_id() == mission &&
            matches!(w.shown(), Some(Doc::Chat { repo, n }) if repo == &checkout && chat::find(repo,*n,cx).is_some_and(|c| c.read(cx).shows("host-past",cx)))
    })
    });
}

#[gpui_kit::test]
fn a_new_chat_in_main_checkouts_knows_every_repository(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let root = app.sb.path("repos").display().to_string();
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();

    open_all(app);
    act(app, "agent.chat");
    assert!(app.find("palette").is_none());
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).shown().cloned()),
        Some(Doc::Chat {
            repo: root.clone(),
            n: 0,
        })
    );

    // Prompt context and host tools both list the session's repos.
    wait_until(app, |cx| cx.find("chat.composer").is_some());
    app.click("chat.composer");
    app.input("argv");
    app.press("enter");
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&root, 0, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
        })
    });
    app.update(|_, cx| {
        let chat = chat::find(&root, 0, cx).unwrap();
        let run = chat.read(cx).current().unwrap().read(cx);
        let seen: Vec<_> = run
            .who
            .repos_in(run.workspace(), cx)
            .iter()
            .map(|r| r.path.as_str())
            .collect();
        assert!(seen.contains(&api.as_str()), "{seen:?}");
        assert!(seen.contains(&web.as_str()), "{seen:?}");
        let text: String = run
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        let args: Vec<String> = serde_json::from_str(&text).expect("argv json");
        assert!(
            args.iter().any(|a| a == "--append-system-prompt"),
            "{args:?}"
        );
        assert!(args.iter().any(|a| a.contains(&api)), "{args:?}");
        assert!(args.iter().any(|a| a.contains(&web)), "{args:?}");
    });
}

#[gpui_kit::test]
fn multi_folder_main_new_chat_scopes_sibling_repos_in_ui_and_prompt(cx: &mut TestAppContext) {
    let mut api = std::path::PathBuf::new();
    let mut web = std::path::PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let dir_a = sb.root().join("folder-a");
        let dir_b = sb.root().join("folder-b");
        api = dir_a.join("api");
        web = dir_b.join("web");
        for dir in [&api, &web] {
            std::fs::create_dir_all(dir).unwrap();
            sb.git(dir, &["init", "-q"]);
            sb.git(dir, &["config", "user.email", "test@example.com"]);
            sb.git(dir, &["config", "user.name", "Test"]);
            std::fs::write(dir.join("README.md"), "base\n").unwrap();
            sb.git(dir, &["add", "-A"]);
            sb.git(dir, &["commit", "-qm", "init"]);
        }
        std::fs::write(web.join("web-only.txt"), "hello\n").unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let old = sb.path("repos").display().to_string();
        sb.state.remove_folder(ws.clone(), old).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), dir_a.display().to_string())
            .unwrap();
        sb.state
            .add_folder(Some(ws), dir_b.display().to_string())
            .unwrap();
    });
    let api_str = detached_core::os::canonical(&api)
        .unwrap_or(api)
        .display()
        .to_string();
    let web_str = detached_core::os::canonical(&web)
        .unwrap_or(web)
        .display()
        .to_string();
    wait_until(app, |cx| {
        cx.workspace(|w, cx| {
            w.view(cx).session_repos().iter().any(|r| r.path == api_str)
                && w.view(cx).session_repos().iter().any(|r| r.path == web_str)
        })
    });

    open_all(app);
    act(app, "agent.chat");
    assert!(app.find("palette").is_none());
    let Some(Doc::Chat { repo: cwd, n }) = app.workspace(|w, cx| w.view(cx).shown().cloned())
    else {
        panic!("expected a chat tab");
    };
    let sibling = if cwd == api_str { &web_str } else { &api_str };
    assert!(app.update(|_, cx| chat::find(&cwd, n, cx).unwrap().read(cx).all_repos));

    // `@` mentions cover sibling repos before the first turn even when cwd is one repo.
    wait_until(app, |cx| cx.find("chat.input").is_some());
    app.click("chat.input");
    app.input("@web-only");
    wait_until(app, |cx| {
        cx.find(("chat.suggest", 0usize))
            .is_some_and(|n| n.label().is_some_and(|l| l.contains("web-only.txt")))
    });
    for _ in 0..10 {
        app.press("backspace");
    }
    app.input("argv");
    app.press("enter");
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&cwd, n, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
        })
    });
    app.update(|_, cx| {
        let chat = chat::find(&cwd, n, cx).unwrap();
        let run = chat.read(cx).current().unwrap().read(cx);
        assert_eq!(run.spec.extra_dirs, vec![sibling.clone()]);
        let text: String = run
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        let args: Vec<String> = serde_json::from_str(&text).expect("argv json");
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--add-dir" && w[1] == *sibling),
            "{args:?}"
        );
    });
}

#[gpui_kit::test]
fn resuming_a_past_repo_chat_reuses_a_blank_main_chat_and_clears_all_repos(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::CLAUDE;

    let app = &mut open_app_with(cx, |sb| {
        layout(sb);
        claude(sb, &detached_core::testutil::claude::fake());
        let cwd = std::fs::canonicalize(sb.solo())
            .unwrap()
            .display()
            .to_string();
        let dir_name: String = cwd
            .trim_start_matches(r"\\?\")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let dir = sb.path("claude/projects").join(dir_name);
        std::fs::create_dir_all(&dir).unwrap();
        let lines = [
            json!({"type": "user", "uuid": "old1-1", "parentUuid": null, "sessionId": "old1",
                "message": {"role": "user", "content": "fix it"}}),
            json!({"type": "assistant", "uuid": "old1-2", "parentUuid": "old1-1", "sessionId": "old1",
                "message": {"role": "assistant", "content": [{"type": "text", "text": "fixed"}]}}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(dir.join("old1.jsonl"), text).unwrap();
    });
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| w.set_current(Some(solo.clone()), cx));
    app.update(|w, cx| actions::dispatch(w, cx, "agent.chat"));
    settle(app);
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).shown().cloned()),
        Some(Doc::Chat {
            repo: solo.clone(),
            n: 0,
        })
    );
    assert!(app.update(|_, cx| chat::find(&solo, 0, cx).unwrap().read(cx).all_repos));

    app.update(|_, cx| chat::resume(solo.clone(), &CLAUDE, "old1".into(), cx));
    wait_until(app, |cx| {
        cx.update(|_, cx| chat::find(&solo, 0, cx).is_some_and(|c| c.read(cx).shows("old1", cx)))
    });
    app.update(|_, cx| {
        let c = chat::find(&solo, 0, cx).unwrap();
        assert!(!c.read(cx).all_repos);
        assert!(chat::find(&solo, 1, cx).is_none());
    });
}
