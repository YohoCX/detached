use std::time::Duration;

use crate::common::*;
use detached_app::{actions, chat, dock};
use detached_core::sessions;
use gpui_kit::base::dock::{DockAreaState, PanelInfo, PanelState};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{Keystroke, SharedString, TestAppContext, VisualTestContext};
use kernel::doc::Doc;
use kernel::session::Item;
use kernel::ui_state;
use serde_json::json;
use ui::menu;

fn switcher(cx: &mut VisualTestContext) {
    cx.update(|w, cx| actions::dispatch(w, cx, "session.switch"));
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
fn session_row_actions_create_a_chat_in_their_own_session(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    let row = SharedString::from(format!("sessions.row.{session}"));
    let new_chat = SharedString::from(format!("sessions.newChat.{session}"));
    app.click("sessions.row.main");
    app.click("sessions.fold");
    let top = app.find(row.clone()).unwrap().bounds().top();
    app.click("sessions.expand.main");
    assert_eq!(
        app.find(row.clone()).unwrap().bounds().top(),
        top,
        "empty group takes no extra row"
    );
    app.click(SharedString::from(format!("sessions.expand.{session}")));
    app.click("rail.overview");
    app.update(|w, cx| {
        w.hover("sessions.new", cx);
        let button = w.within(row.clone()).find(new_chat.clone());
        assert_eq!(button.label(), Some("New chat in Topic"));
        assert!(!button.visible());
        assert_eq!(w.find("sessions.new").label(), Some("New session"));
    });

    let mut visited = Vec::new();
    while !app.find(new_chat.clone()).unwrap().visible() {
        let focus = app.update(|w, cx| w.focused(cx));
        assert!(!visited.contains(&focus), "Tab must reveal the chat button");
        visited.push(focus);
        app.press("tab");
    }
    app.press("space");
    assert!(app.find("mission.peek").is_none());
    let Some(doc @ Doc::Chat { .. }) = app.workspace(|w, _| w.shown().cloned()) else {
        panic!("Space should open the named session's chat");
    };
    assert!(app.workspace(|w, _| w.session_id() == session));
    app.update(|_, cx| {
        let chats = chat::open(cx);
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].2.read(cx).owner().unwrap().1, session);
    });

    app.update(|w, cx| {
        w.hover("sessions.row.main", cx);
        let button = w.within("sessions.row.main").find("sessions.newChat.main");
        assert!(button.visible());
        assert_eq!(button.label(), Some("New chat in Main checkouts"));
        w.click("sessions.newChat.main", cx);
    });
    settle(app);
    assert!(app.find("palette").is_none());
    let Some(main_doc @ Doc::Chat { .. }) = app.workspace(|w, _| w.shown().cloned()) else {
        panic!("New chat in Main checkouts should open a chat without the picker");
    };
    assert!(app.workspace(|w, _| w.session_id() == sessions::MAIN));
    assert_eq!(app.update(|_, cx| chat::open(cx).len()), 2);

    app.update(|w, cx| w.right_click(row, cx));
    app.update(|w, cx| assert!(menu::pick("New chat", w, cx)));
    settle(app);
    assert!(app.workspace(|w, _| w.session_id() == session && w.shown() == Some(&doc)));
    assert_eq!(
        app.update(|_, cx| chat::open(cx).len()),
        2,
        "reuse the blank chat"
    );

    app.update(|w, cx| w.right_click("sessions.row.main", cx));
    app.update(|w, cx| assert!(menu::pick("New chat", w, cx)));
    settle(app);
    assert!(app.workspace(|w, _| w.session_id() == sessions::MAIN && w.shown() == Some(&main_doc)));
    assert!(app.find("palette").is_none());

    app.update(|w, cx| w.right_click("sessions.row.main", cx));
    app.update(|w, cx| assert!(menu::pick("New chat in a repo…", w, cx)));
    settle(app);
    assert!(app.workspace(|w, _| w.session_id() == sessions::MAIN));
    assert_eq!(
        app.find("palette").unwrap().label(),
        Some("Choose checkout for new chat")
    );
    app.input("solo");
    app.press("enter");
    let repo = app.sb.solo().display().to_string();
    assert_eq!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat {
            repo: repo.clone(),
            n: 1,
        })
    );
    assert!(!app.update(|_, cx| chat::find(&repo, 1, cx).unwrap().read(cx).all_repos));
}

#[gpui_kit::test]
fn explorer_modes_keep_their_labels_and_show_their_shortcuts_on_hover(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.click("sessions.row.main");
    let (files, changes) = if cfg!(target_os = "macos") {
        ("Files  ⌘1", "Changes")
    } else {
        ("Files  Ctrl+1", "Changes")
    };
    for (id, label, tooltip) in [
        ("tree.files", "Files", files),
        ("tree.changes", "Changes", changes),
    ] {
        let button = app.find(id).unwrap();
        assert_eq!(button.label(), Some(label));
        assert_eq!(button.checked(), Some(id == "tree.files"));
        app.update(|w, cx| w.within("tree.modes").hover(id, cx));
        settle(app);
        app.executor().advance_clock(Duration::from_millis(500));
        settle(app);
        app.update(|w, cx| {
            w.render_frame(cx);
            assert!(
                texts(w).iter().any(|t| t.visible() && t.text() == tooltip),
                "{tooltip}"
            );
        });
    }
}

#[gpui_kit::test]
fn multiple_sessions_stay_expanded_and_persist_in_sidebar_open(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    let expanded = |app: &mut VisualTestContext, id: &str| {
        app.find(SharedString::from(format!("sessions.expand.{id}")))
            .and_then(|e| e.expanded())
    };
    let key = app.workspace(|w, _| w.scope().id().ui_key("sidebar.open", &[]));
    app.update(|w, cx| {
        ui_state::set(&key, session.clone(), cx);
        w.refresh();
    });
    assert_eq!(expanded(app, &session), Some(true));
    assert_eq!(expanded(app, "main"), Some(false));

    app.click("sessions.row.main");
    app.click("sessions.fold");
    assert_eq!(expanded(app, "main"), Some(true));
    assert_eq!(expanded(app, &session), Some(true));
    let saved = app.update(|_, cx| ui_state::get::<Vec<String>>(&key, cx));
    assert_eq!(saved, Some(vec![session.clone(), "main".into()]));

    app.click("sessions.expand.main");
    assert_eq!(expanded(app, "main"), Some(false));
    assert_eq!(expanded(app, &session), Some(true));
}

#[gpui_kit::test]
fn the_tree_keeps_its_expansion_and_search_reopens_a_closed_chat_in_its_owner(
    cx: &mut TestAppContext,
) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    let parent = SharedString::from(format!("sessions.row.{session}"));
    let toggle = SharedString::from(format!("sessions.expand.{session}"));
    app.click(parent.clone());
    app.click("sessions.fold");
    let (scope, repo) = app.workspace(|w, _| {
        (
            w.scope().id().clone(),
            w.session_current().unwrap().to_owned(),
        )
    });
    let row = SharedString::from(format!("sessions.chat.{session}.{repo}.0"));
    app.update(|_, cx| chat::ask(repo.clone(), "say needle in closed chat".into(), cx));
    wait_until(app, |app| {
        app.find(row.clone())
            .is_some_and(|r| r.description() == Some("Done · solo"))
    });
    app.update(|w, cx| dock::close_docs(|d| matches!(d, Doc::Chat { .. }), w, cx));
    assert!(app.find(row.clone()).is_some());
    app.click(toggle.clone());
    assert!(app.find(row.clone()).is_none());
    app.update(|_, cx| ui_state::flush(cx));
    let (saved, problem) = ui_state::load(&app.sb.state.config_dir);
    assert!(problem.is_none());
    app.update(|_, cx| ui_state::install(saved, cx));
    assert!(app.find(row.clone()).is_none());
    app.click("sessions.row.main");
    switcher(app);
    app.input("needle in closed");
    wait_until(app, |app| {
        app.find(("palette.row", 0usize))
            .is_some_and(|r| r.description() == Some("Topic · Chat"))
    });
    app.press("enter");
    wait_until(app, |app| {
        app.find(row.clone())
            .is_some_and(|r| r.selected() == Some(true))
    });
    assert!(app.workspace(|w, _| w.scope().id() == &scope && w.session_id() == session));
    assert!(app.find("rail.chats").is_none());
    assert!(app.find("tree.chats").is_none());
}

#[gpui_kit::test]
fn legacy_explorer_mode_keeps_files_and_changes_reachable(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        write(
            &sb.state.config_dir,
            [("ui.json", r#"{"tree.mode":"Chats"}"#)],
        );
    });
    app.click("sessions.row.main");
    assert_eq!(app.find("tree.files").unwrap().checked(), Some(true));
    app.click("tree.changes");
    assert_eq!(app.find("tree.changes").unwrap().checked(), Some(true));
    app.press("secondary-1");
    assert_eq!(app.find("tree.files").unwrap().checked(), Some(true));
}

#[gpui_kit::test]
fn overview_shows_the_latest_chat_message_and_opens_the_chat(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        session = adopted(sb).id;
        std::fs::write(
            sb.path("claude/fake.json"),
            r#"{"init_wait":"overview-start"}"#,
        )
        .unwrap();
    });
    cx.click(SharedString::from(format!("sessions.row.{session}")));
    cx.click("sessions.fold");
    let repo = cx.workspace(|w, _| w.session_current().unwrap().to_string());
    cx.update(|_, cx| chat::new_chat(repo.clone(), cx));
    wait_until(cx, |cx| cx.find("chat.composer").is_some());
    let prompt = "wait overview-reply; hi; wait overview-done";
    cx.input(prompt);
    cx.press("enter");
    cx.click("doc.session-overview");
    cx.click("room.details.toggle");
    let row = ("overview.chats.row", 0usize);
    let preview = ("overview.chats.preview", 0usize);
    let chat = cx.update(|_, cx| chat::find(&repo, 0, cx).unwrap());
    let key = Keystroke::parse("f24").unwrap();
    cx.update(|w, cx| {
        let run = chat.read(cx).current().unwrap().read(cx);
        assert_eq!(
            run.queue.front().map(|p| p.prompt.text.as_str()),
            Some(prompt)
        );
        w.dispatch_keystroke(key.clone(), cx);
        assert!(w.find(row).visible());
        assert_eq!(w.find(preview).label(), Some(prompt));
        assert_eq!(w.find(row).description(), Some("Working · solo"));
    });
    std::fs::write(cx.sb.path("claude/overview-start"), "").unwrap();
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            chat.read(cx)
                .current()
                .is_some_and(|s| s.read(cx).queue.is_empty())
        })
    });
    cx.update(|w, cx| {
        w.dispatch_keystroke(key.clone(), cx);
        assert_eq!(w.find(row).description(), Some("Working · solo"));
    });
    std::fs::write(cx.sb.path("claude/overview-reply"), "").unwrap();
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            chat.read(cx)
                .feed(cx)
                .rev()
                .any(|(_, item)| matches!(item, Item::Text(t) if t == "said hi"))
        })
    });
    cx.update(|w, cx| {
        w.dispatch_keystroke(key.clone(), cx);
        assert_eq!(w.find(preview).label(), Some("said hi"));
        assert_eq!(w.find(row).description(), Some("Working · solo"));
    });
    std::fs::write(cx.sb.path("claude/overview-done"), "").unwrap();
    wait_until(cx, |cx| {
        cx.update(|_, cx| chat.read(cx).state(cx) == chat::State::Done)
    });
    cx.update(|w, cx| {
        w.dispatch_keystroke(key, cx);
        assert_eq!(w.find(row).description(), Some("Done · solo"));
    });
    cx.click(row);
    assert_eq!(
        cx.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat { repo, n: 0 })
    );
}

#[gpui_kit::test]
fn overview_shows_empty_chats_and_all_chats_opens_twice(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    let repo = cx.workspace(|w, _| w.session_current().unwrap().to_string());
    cx.update(|_, cx| chat::new_chat(repo, cx));
    cx.click("sessions.fold");
    cx.click(SharedString::from(format!("sessions.row.{session}")));
    cx.click("room.details.toggle");
    let empty = cx.find("overview.chats.empty").unwrap();
    assert!(empty.visible());
    assert_eq!(empty.label(), Some("No chats in this session."));
    let repo = cx.workspace(|w, _| w.session_current().unwrap().to_string());
    cx.update(|_, cx| chat::ask(repo.clone(), "saved chat".into(), cx));
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            chat::find(&repo, 0, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
        })
    });
    cx.update(|w, cx| {
        dock::close_docs(
            |doc| matches!(doc, Doc::Chat { repo: path, .. } if *path == repo),
            w,
            cx,
        )
    });
    let (row, other) = (
        ("overview.chats.row", 0usize),
        ("overview.chats.row", 1usize),
    );
    assert!(cx.find("overview.chats").unwrap().visible());
    assert_eq!(cx.find(row).unwrap().label(), Some("saved chat"));
    assert_eq!(cx.find(row).unwrap().description(), Some("Done · solo"));
    let saved = cx.update(|_, cx| chat::find(&repo, 0, cx).unwrap());
    let id = cx.update(|_, cx| saved.read(cx).conversation(cx).unwrap().to_string());
    cx.update(|_, cx| kernel::chat::close(&saved, cx));
    wait_until(cx, |cx| {
        cx.find(row)
            .is_some_and(|r| r.description() == Some("Idle · solo"))
    });
    assert_eq!(cx.find(row).unwrap().label(), Some("saved chat"));
    let ws = cx.workspace(|w, _| w.id().unwrap().to_string());
    let untabbed =
        cx.update(|_, cx| kernel::chat::local(ws, session.clone(), repo.clone(), 7, vec![], cx));
    wait_until(cx, |cx| cx.find(other).is_some());
    assert_eq!(cx.find(row).unwrap().label(), Some("New chat"));
    cx.update(|_, cx| kernel::chat::close(&untabbed, cx));
    wait_until(cx, |cx| cx.find(other).is_none());
    assert!(cx.find("tab.chats").is_none());
    cx.click(SharedString::from(format!("sessions.earlier.{session}")));
    wait_until(cx, |cx| {
        cx.find(("palette.row", 0usize))
            .is_some_and(|row| row.label() == Some("saved chat"))
    });
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let Some(Doc::Chat { repo: path, n }) = kernel::workspace::Workspace::get(cx).shown()
            else {
                return false;
            };
            path == &repo && chat::find(path, *n, cx).is_some_and(|c| c.read(cx).shows(&id, cx))
        })
    });
    cx.click("doc.session-overview");
    cx.click("overview.allChats");
    assert!(cx.find(("palette.row", 0usize)).unwrap().visible());
}

#[gpui_kit::test]
fn history_cancel_returns_to_the_filtered_chat_in_its_own_session(cx: &mut TestAppContext) {
    use detached_core::chat_index::{self, Home};

    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let set = adopted(sb);
        let workspace = sb.state.get_settings().workspaces[0].id.clone();
        session = set.id;
        for (id, title, owner, cwd) in [
            (
                "mine",
                "Release plan for Desktop · review",
                &session[..],
                set.members[0].path.clone(),
            ),
            (
                "external",
                "Release plan for Desktop · follow-up",
                &session,
                set.members[0].path.clone(),
            ),
            (
                "elsewhere",
                "Release plan for Desktop · main",
                sessions::MAIN,
                sb.solo().display().to_string(),
            ),
        ] {
            if id != "external" {
                chat_index::created_in(&sb.state, id, "codex", Some(&cwd)).unwrap();
            }
            chat_index::place(
                &sb.state,
                id,
                &cwd,
                Home {
                    workspace: workspace.clone(),
                    session: owner.into(),
                    provider: Some("codex".into()),
                    title: Some(title.into()),
                    ..Home::default()
                },
            )
            .unwrap();
        }
    });
    app.click(SharedString::from(format!("sessions.expand.{session}")));
    app.click(SharedString::from(format!("sessions.earlier.{session}")));
    app.input("Release plan");
    let row = |i: usize| ("palette.row", i);
    let action = |i: usize| ("palette.history.action", i);
    let owned = "Release plan for Desktop · review";
    let foreign = "Release plan for Desktop · follow-up";
    let i = (0..2)
        .find(|&i| app.find(row(i)).unwrap().label() == Some(owned))
        .unwrap();
    assert_eq!(app.find(row(1 - i)).unwrap().label(), Some(foreign));
    assert!(app.find(row(2)).is_none());

    app.click(("palette.chat.actions", i));
    assert_eq!(
        app.find(action(2)).unwrap().label(),
        Some("Delete conversation…")
    );
    app.click(action(2));
    assert_eq!(
        app.find("palette.history.title").unwrap().label(),
        Some(owned)
    );
    assert_eq!(
        app.find("palette.history.note").unwrap().label(),
        Some("Codex keeps its copy.")
    );
    app.click(action(0));
    let query = app.find("palette.query").unwrap();
    assert_eq!(query.value(), Some("Release plan"));
    assert_eq!(query.focused(), Some(true));
    assert_eq!(app.find(row(i)).unwrap().selected(), Some(true));
    assert!(app.workspace(|w, _| w.session_id() == sessions::MAIN));

    app.update(|w, cx| w.right_click(row(1 - i), cx));
    assert_eq!(
        app.find("palette.history.title").unwrap().label(),
        Some(foreign)
    );
    assert_eq!(
        app.find(action(0)).unwrap().label(),
        Some("Open conversation")
    );
    assert_eq!(
        app.find(action(1)).unwrap().label(),
        Some("Back to chat history")
    );
    assert!(app.find(action(2)).is_none());
    app.press("escape");
    assert_eq!(app.find(row(1 - i)).unwrap().selected(), Some(true));
}

#[gpui_kit::test]
fn history_rechecks_an_open_chat_before_confirming_delete(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    app.click(SharedString::from(format!("sessions.row.{session}")));
    app.click("sessions.fold");
    let repo = app.workspace(|w, _| w.session_current().unwrap().to_owned());
    app.update(|_, cx| chat::ask(repo.clone(), "history target".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&repo, 0, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
        })
    });
    app.click("doc.session-overview");
    app.click("room.details.toggle");
    app.click("overview.allChats");
    app.input("history target");
    app.press("shift-f10");
    let action = |i: usize| ("palette.history.action", i);
    assert_eq!(
        app.find(action(2)).unwrap().label(),
        Some("Delete conversation…")
    );
    assert_eq!(app.find(action(3)).unwrap().label(), Some("End chat"));
    app.click(action(2));
    let chat = app.update(|_, cx| chat::find(&repo, 0, cx).unwrap());
    app.update(|_, cx| chat.update(cx, |c, cx| c.send("wait history-test", cx)));
    wait_until(app, |app| app.update(|_, cx| chat.read(cx).busy(cx)));
    assert_eq!(app.find(action(0)).unwrap().label(), Some("Cancel"));
    assert!(app.find(action(1)).is_none());
    app.press("escape");
    app.press("shift-f10");
    assert_eq!(app.find(action(1)).unwrap().label(), Some("End chat"));
    assert_eq!(
        app.find(action(3)).unwrap().label(),
        Some("Back to chat history")
    );
    std::fs::write(app.sb.path("claude/history-test"), "").unwrap();
    wait_until(app, |app| {
        app.find(action(1))
            .is_some_and(|a| a.label() == Some("Archive conversation"))
    });
    wait_until(app, |app| {
        app.update(|_, cx| chat.read(cx).can_continue_in_terminal(cx))
    });
    let (run, id, _ready) =
        app.update(|_, cx| chat.update(cx, |c, cx| c.reserve_terminal(cx)).unwrap());
    assert_eq!(app.find(action(1)).unwrap().label(), Some("End chat"));
    assert!(app.find(action(4)).is_none());
    app.update(|_, cx| {
        kernel::session::release_terminal(&id, cx);
        chat.update(cx, |c, cx| c.finish_terminal(&run, Ok(vec![]), cx));
    });
}

#[gpui_kit::test]
fn the_owner_and_the_agent_retitle_a_chat(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    app.click(SharedString::from(format!("sessions.row.{session}")));
    app.click("sessions.fold");
    let repo = app.workspace(|w, _| w.session_current().unwrap().to_owned());
    app.update(|_, cx| chat::ask(repo.clone(), "first message".into(), cx));
    let chat = app.update(|_, cx| chat::find(&repo, 0, cx).unwrap());
    wait_until(app, |app| {
        app.update(|_, cx| chat.read(cx).state(cx) == chat::State::Done)
    });
    let row = SharedString::from(format!("sessions.chat.{session}.{repo}.0"));
    let shows = |app: &mut VisualTestContext, title: &str| {
        let tab = app
            .find("doc.chat")
            .and_then(|e| e.label().map(String::from));
        let listed = app
            .find(row.clone())
            .and_then(|e| e.label().map(String::from));
        tab.as_deref() == Some(title) && listed.is_some_and(|l| l.ends_with(title))
    };
    let act = |app: &mut VisualTestContext, title: &str| {
        app.click("chat.composer");
        let args = json!({"action": "title", "args": {"title": title}});
        app.input(&format!("act {args}"));
        app.press("enter");
        wait_until(app, |app| shows(app, title));
    };
    act(app, "Agent title");

    app.update(|w, cx| w.right_click(row.clone(), cx));
    app.update(|w, cx| assert!(menu::pick("Rename conversation…", w, cx)));
    settle(app);
    let field = app.find("chat.rename.title").unwrap();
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
fn overview_and_chats_limit_long_multibyte_snippets(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        session = adopted(sb).id;
        std::fs::write(
            sb.path("claude/fake.json"),
            r#"{"init_wait":"long-preview"}"#,
        )
        .unwrap();
    });
    cx.click(SharedString::from(format!("sessions.row.{session}")));
    cx.click("sessions.fold");
    let repo = cx.workspace(|w, _| w.session_current().unwrap().to_string());
    let head = format!("{}界", "a".repeat(255));
    let title = format!("{head}{} last-token", "界".repeat(4096));
    let prompt = format!("{title}\nfake: hi");
    cx.update(|_, cx| chat::ask(repo, prompt, cx));
    cx.click("doc.session-overview");
    cx.click("room.details.toggle");
    let want = format!("{head}…");
    assert_eq!(
        cx.find(("overview.chats.preview", 0usize)).unwrap().label(),
        Some(want.as_str())
    );
    cx.click("overview.allChats");
    assert_eq!(
        cx.find(("palette.row", 0usize)).unwrap().label(),
        Some(title.as_str())
    );
    cx.input("last-token");
    assert!(cx.find(("palette.row", 0usize)).unwrap().visible());
    std::fs::write(cx.sb.path("claude/long-preview"), "").unwrap();
}

#[gpui_kit::test]
fn resumed_chats_skip_replay_and_show_the_queued_prompt(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        session = adopted(sb).id;
        std::fs::write(sb.path("claude/fake.json"), r#"{"init_wait":"hold"}"#).unwrap();
    });
    cx.click(SharedString::from(format!("sessions.row.{session}")));
    cx.click("sessions.fold");
    let repo = cx.workspace(|w, _| w.session_current().unwrap().to_string());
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
            run.items = vec![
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
    cx.click("doc.session-overview");
    cx.click("room.details.toggle");
    assert_eq!(
        cx.find(("overview.chats.preview", 0usize)).unwrap().label(),
        Some("queued-search")
    );
    cx.click("overview.allChats");
    cx.input("queued-search");
    assert_eq!(
        cx.find(("palette.row", 0usize)).unwrap().label(),
        Some("first prompt")
    );
    cx.press("secondary-a");
    cx.input("replay-only");
    assert!(cx.find(("palette.row", 0usize)).is_none());
    std::fs::write(cx.sb.path("claude/hold"), "").unwrap();
}

#[gpui_kit::test]
fn session_rows_show_open_chats_and_their_highest_priority_state(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        session = adopted(sb).id;
    });
    cx.click(SharedString::from(format!("sessions.row.{session}")));
    cx.click("sessions.fold");
    let repo = cx.workspace(|w, _| w.session_current().unwrap().to_string());
    let scope = cx.workspace(|w, _| w.scope().id().clone());
    let row = |n| SharedString::from(format!("sessions.chat.{session}.{repo}.{n}"));
    let badge = SharedString::from(format!("sessions.row.{session}.state"));
    let find = |n, cx: &gpui_kit::App| kernel::chat::find(&scope, &session, &repo, n, cx);
    let new_chat = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| chat::new_chat(repo.clone(), cx));
    };
    new_chat(cx);
    wait_until(cx, |cx| cx.update(|_, cx| find(0, cx).is_some()));
    assert!(cx.find(badge.clone()).is_none());

    let key = Keystroke::parse("f24").unwrap();
    let send = |cx: &mut VisualTestContext, n, prompt: &str| {
        cx.update(|w, cx| {
            w.dispatch_keystroke(key.clone(), cx);
            find(n, cx)
                .unwrap()
                .update(cx, |chat, cx| chat.send(prompt, cx));
        });
    };
    let wait_state = |cx: &mut VisualTestContext, n, state| {
        wait_until(cx, |cx| {
            cx.update(|_, cx| find(n, cx).is_some_and(|c| c.read(cx).state(cx) == state))
        });
    };
    let status = |cx: &mut VisualTestContext, want| {
        cx.update(|w, cx| {
            w.dispatch_keystroke(key.clone(), cx);
            assert_eq!(w.find(badge.clone()).label(), Some(want));
        });
    };
    send(cx, 0, "hi");
    wait_state(cx, 0, chat::State::Done);
    status(cx, "Done");
    let row_id = SharedString::from(format!("sessions.row.{session}"));
    let title = SharedString::from(format!("sessions.row.{session}.title"));
    let rename = SharedString::from(format!("sessions.rename.{session}"));
    cx.update(|w, cx| {
        let row_bounds = w.find(row_id.clone()).bounds();
        let name = w.find(title.clone()).bounds();
        let badge_b = w.find(badge.clone()).bounds();
        assert!(
            row_bounds.size.height <= ui::theme::rail::row() + gpui_kit::px(2.),
            "idle session row stays one line: {row_bounds:?}"
        );
        assert!(
            (badge_b.center().y - name.center().y).abs() <= gpui_kit::px(2.),
            "badge sits on the same line as the title: {badge_b:?} vs {name:?}"
        );
        w.hover("sessions.new", cx);
        assert!(!w.find(rename.clone()).visible());
        w.hover(row_id.clone(), cx);
        assert!(w.find(rename.clone()).visible());
        assert_eq!(w.find(row_id).bounds().size.height, row_bounds.size.height);
    });
    cx.update(|w, cx| w.hover("sessions.new", cx));
    let mut visited = Vec::new();
    while !cx.find(rename.clone()).unwrap().visible() {
        let focus = cx.update(|w, cx| w.focused(cx));
        assert!(
            !visited.contains(&focus),
            "Tab must reveal the rename button"
        );
        visited.push(focus);
        cx.press("tab");
    }
    cx.press("escape");
    let chat = cx.workspace(|w, _| w.shown().cloned()).unwrap();
    cx.workspace(|w, cx| w.show(Doc::SessionOverview, cx));
    cx.workspace(|w, cx| w.show(chat, cx));
    settle(cx);
    assert_eq!(cx.find(row(0)).unwrap().description(), Some("Done · solo"));
    new_chat(cx);
    wait_until(cx, |cx| cx.update(|_, cx| find(1, cx).is_some()));
    assert!(cx.find(row(1)).is_none());
    send(cx, 1, "wait allow; ask");
    wait_until(cx, |cx| cx.find(row(1)).is_some());
    wait_state(cx, 1, chat::State::Working);
    status(cx, "Working");
    assert_eq!(cx.find(row(0)).unwrap().description(), Some("Done · solo"));
    cx.click("sessions.row.main");
    assert!(cx.find(row(0)).is_some());
    cx.click(SharedString::from(format!("sessions.expand.{session}")));
    assert!(cx.find(row(0)).is_none());
    cx.click(SharedString::from(format!("sessions.expand.{session}")));
    cx.workspace(|w, cx| w.show(Doc::NewTab, cx));
    settle(cx);
    status(cx, "Working");
    assert!(cx.find(row(0)).is_some());
    std::fs::write(cx.sb.path("claude/allow"), "").unwrap();
    wait_state(cx, 1, chat::State::Waiting);
    status(cx, "Waiting");
    assert_eq!(
        cx.find("title.needs").unwrap().label(),
        Some("Needs you · 1")
    );
    send(cx, 0, "wait never");
    wait_state(cx, 0, chat::State::Working);
    cx.update(|w, cx| {
        w.dispatch_keystroke(key.clone(), cx);
        assert_eq!(w.find(row(0)).description(), Some("Working · solo"));
    });
    status(cx, "Waiting");
    assert!(cx.find("sessions.row.main.state").is_none());
    assert_eq!(
        cx.find(row(1)).unwrap().description(),
        Some("Waiting · solo")
    );
    cx.click(row(1));
    assert_eq!(cx.find(row(1)).unwrap().selected(), Some(true));
    assert_eq!(
        cx.find("sessions.row.main").unwrap().selected(),
        Some(false)
    );
    new_session_form(cx);
    assert!(cx.find("sessions.provisional").unwrap().visible());
    assert_eq!(cx.find(row(1)).unwrap().selected(), Some(false));
    cx.click(row(0));
    assert!(cx.find("sessions.provisional").is_none());
    assert!(cx.find("chat.composer").unwrap().visible());
    assert_eq!(cx.find(row(0)).unwrap().selected(), Some(true));

    cx.click("sessions.row.main");
    assert!(cx.find("chats").is_none());
    cx.click("sessions.fold");
    assert!(cx.find(row(0)).is_none());
    assert_eq!(
        cx.find("title.needs").unwrap().label(),
        Some("Needs you · 1")
    );
    cx.click("sessions.fold");
    status(cx, "Waiting");
}

#[gpui_kit::test]
fn chat_only_returns_to_the_session_room_from_a_selected_chat_tab(cx: &mut TestAppContext) {
    let mut set = None;
    let cx = &mut open_app_with(cx, |sb| set = Some(adopted(sb)));
    let set = set.unwrap();
    let row = SharedString::from(format!("sessions.row.{}", set.id));
    cx.click(row);
    let repo = set.members[0].path.clone();
    let doc = Doc::Chat {
        repo: repo.clone(),
        n: 0,
    };
    cx.update(|_, cx| chat::new_chat(repo, cx));
    wait_until(cx, |cx| cx.workspace(|w, _| w.shown() == Some(&doc)));

    cx.click("title.chatOnly");
    assert!(cx.find("chat.only").unwrap().visible());
    cx.click("title.sessionRoom");
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.session_id() == set.id && w.shown() == Some(&Doc::SessionOverview))
            && cx
                .find("session.overview")
                .is_some_and(|view| view.visible())
    });
    assert!(cx.find("chat.only").is_none());
    cx.click("doc.chat");
    assert!(cx.workspace(|w, _| w.shown() == Some(&doc)));
}

#[gpui_kit::test]
fn chats_dismiss_the_finished_new_session_page(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let repo = cx.workspace(|w, _| w.session_current().unwrap().to_string());
    let row = SharedString::from(format!("sessions.chat.main.{repo}.0"));
    cx.update(|_, cx| chat::ask(repo, "hi".into(), cx));
    cx.click("sessions.fold");
    cx.click("sessions.expand.main");
    wait_until(cx, |cx| cx.find(row.clone()).is_some());
    for name in ["From Chats action", "From sidebar"] {
        new_session_form(cx);
        cx.input(name);
        cx.click(("sessions.repository", 0usize));
        wait_until(cx, |cx| {
            cx.find("sessions.create.submit")
                .is_some_and(|submit| submit.disabled().is_none())
        });
        cx.click("sessions.create.submit");
        wait_until(cx, |cx| {
            cx.find("sessions.openCreated")
                .is_some_and(|open| open.disabled().is_none())
        });
        if name == "From Chats action" {
            switcher(cx);
            cx.input("api");
            cx.press("enter");
            wait_until(cx, |cx| cx.find("chat.composer").is_some());
        } else {
            cx.click(row.clone());
            assert!(cx.find("chat.composer").unwrap().visible());
            assert_eq!(cx.find(row.clone()).unwrap().selected(), Some(true));
        }
        assert!(cx.find("sessions.provisional").is_none());
    }
}

#[gpui_kit::test]
fn restored_background_chat_tabs_appear_before_their_views_are_built(cx: &mut TestAppContext) {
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
    let main_row = SharedString::from(format!("sessions.chat.main.{main}.0"));
    let topic_row = SharedString::from(format!("sessions.chat.{session}.{checkout}.0"));
    cx.click("sessions.row.main");
    cx.click("sessions.fold");
    assert!(cx.find("session.overview").unwrap().visible());
    assert_eq!(cx.find("doc.chat").unwrap().checked(), Some(false));
    assert!(cx.find(topic_row.clone()).is_none());
    for row in [&main_row, &topic_row] {
        if row == &topic_row {
            cx.click(SharedString::from(format!("sessions.expand.{session}")));
        }
        let row = cx.find(row.clone()).unwrap();
        assert_eq!(row.label(), Some("New chat"));
        assert_eq!(row.description(), Some("Idle · solo"));
    }
    assert!(cx.update(|_, cx| chat::open(cx).is_empty()));

    cx.update(|_, cx| chat::new_chat(main.clone(), cx));
    assert!(cx.find("doc.chat.1").is_none());
    assert!(cx.find(main_row).is_none());
    assert!(cx.update(|_, cx| chat::find(&main, 0, cx).is_some()));
    assert_eq!(
        cx.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat { repo: main, n: 0 })
    );

    assert!(cx.update(|_, cx| chat::find(&checkout, 0, cx).is_none()));
    cx.click(topic_row.clone());
    wait_until(cx, |cx| {
        cx.find("chat.composer").is_some_and(|e| e.visible())
    });
    assert!(cx.find(topic_row).is_none());
    assert_eq!(cx.workspace(|w, _| w.session_id().to_string()), session);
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
    cx.click("sessions.row.main");
    cx.click("sessions.fold");
    let row = SharedString::from(format!("sessions.chat.main.{main}.0"));
    wait_until(cx, |cx| {
        cx.find(row.clone())
            .is_some_and(|r| r.label() == Some("fix it"))
    });
    assert!(cx.find("sessions.earlier.main").is_none());
    cx.click(row);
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
    assert_eq!(cx.find("doc.chat").unwrap().label(), Some("fix it"));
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
    let workspace = home.workspace(|w, _| w.local_id().workspace.clone());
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
fn chat_list_keeps_controls_confirm_state_and_menu_stable_in_188px_rail_at_130_percent(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{px, size};
    use ui::theme;

    let long_branch = "feature/very-long-branch-name-for-new-chat-menu-hint-truncation-0123456789";
    let app = &mut open_app_with(cx, |sb| {
        layout(sb);
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state.change_text_size(|_| 130).unwrap();
        let solo = sb.solo();
        sb.git(&solo, &["checkout", "-b", long_branch]);
        let checkout = solo.display().to_string();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let project: String = checkout
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let line = json!({
            "type": "user", "uuid": "u1", "sessionId": "past-narrow", "parentUuid": null,
            "message": {"role": "user", "content": "Past chat with a very long title for narrow rail"}
        });
        write(
            &sb.path("claude/projects").join(project),
            [("past-narrow.jsonl", format!("{line}\n"))],
        );
        let index = json!({"past-narrow": {
            "owner": "claude", "cwd": checkout,
            "home": {"workspace": ws, "session": "main", "provider": "claude",
                     "title": "Past chat with a very long title for narrow rail"}
        }});
        write(&sb.state.data_dir, [("sessions.json", index.to_string())]);
        let doc = Doc::Tool {
            name: "chats".into(),
            tab: "tab.chats".into(),
        };
        let panel = PanelState {
            info: PanelInfo::panel(
                json!({"doc": doc, "keep": true, "workspace": ws, "session": "main"}),
            ),
            ..PanelState::new("doc")
        };
        let dock = DockAreaState {
            version: Some(2),
            center: PanelState {
                info: PanelInfo::tabs(0),
                children: vec![panel],
                ..PanelState::new("TabPanel")
            },
            ..Default::default()
        };
        let mut ui = json!({});
        ui[format!("session.{ws}.main.layout")] = json!({"dock": dock, "focus": 0});
        write(&sb.state.config_dir, [("ui.json", ui.to_string())]);
    });
    app.click("sessions.row.main");
    app.click("tab.chats");
    wait_until(app, |app| app.find(("chats.past", 0usize)).is_some());

    // Size the window so the chats panel is 188px wide (LEFT_MIN).
    for _ in 0..2 {
        let win_w = app.update(|w, _| w.viewport_size().width);
        let cur_w = app.find("chats").unwrap().bounds().size.width;
        let target_w = (win_w - cur_w + px(theme::rail::LEFT_MIN)).max(px(240.));
        app.simulate_resize(size(target_w, px(760.)));
    }
    let chats = app.find("chats").unwrap().bounds();
    assert!(
        chats.size.width <= px(theme::rail::LEFT_MIN + 2.),
        "chats panel sized to 188px rail: {chats:?}"
    );

    let expected_h = theme::control::height();
    assert!(
        app.find("chats.refresh").is_none(),
        "refresh moved out of narrow search row"
    );
    assert!(
        app.find("chats.filter").is_none(),
        "filter hides when only past chats exist"
    );
    for id in [
        gpui_kit::ElementId::from("chats.search"),
        gpui_kit::ElementId::from("chats.new"),
        gpui_kit::ElementId::from(("chats.group", 0usize)),
        gpui_kit::ElementId::from(("chats.past", 0usize)),
    ] {
        let b = app.find(id.clone()).unwrap().bounds();
        assert!(
            (b.size.height - expected_h).abs() <= px(1.),
            "{id:?} height scales to control::height() ({expected_h:?}): {b:?}"
        );
        assert!(
            b.right() <= chats.right() + px(1.),
            "{id:?} fits inside 188px rail: {b:?} vs {chats:?}"
        );
    }

    app.click("chats.new");
    wait_until(app, |app| app.find("menu").is_some());
    let menu = app.find("menu").unwrap().bounds();
    let hint = app.find(("menu.hint", 1usize)).unwrap().bounds();
    assert!(
        hint.size.width <= theme::control::menu_hint_max() + px(1.),
        "branch hint capped at menu_hint_max: {hint:?}"
    );
    assert!(
        hint.right() <= menu.right() + px(1.),
        "branch hint stays inside menu: {hint:?} vs {menu:?}"
    );
    assert!(
        (0usize..16).any(|i| {
            app.find(("menu.item", i))
                .and_then(|e| e.label().map(str::to_owned))
                .as_deref()
                == Some("Refresh")
        }),
        "Refresh moved into the + menu"
    );
    app.press("escape");

    let repo = app.sb.solo().display().to_string();
    app.update(|_, cx| chat::new_chat(repo.clone(), cx));
    app.update(|w, cx| dock::open("chats", w, cx));
    wait_until(app, |app| app.find(("chats.open", 0usize)).is_some());
    let filter = app.find("chats.filter").unwrap().bounds();
    assert!(
        filter.right() <= chats.right() + px(1.),
        "chats.filter fits inside 188px rail: {filter:?} vs {chats:?}"
    );
    let segs: Vec<_> = app.update(|w, cx| {
        w.render_frame(cx);
        (0usize..3)
            .map(|i| w.within("chats.filter").find(i).bounds())
            .collect()
    });
    for seg in &segs {
        assert_eq!(seg.top(), segs[0].top(), "filter segments stay on one row");
        assert!(
            seg.right() <= filter.right() + px(1.),
            "segment stays inside filter: {seg:?} vs {filter:?}"
        );
    }
    assert!(app.find(("chats.open.place", 0usize)).is_none());
    let title_idle = app.find(("chats.open.title", 0usize)).unwrap().bounds();
    let open_idle = app.find(("chats.open", 0usize)).unwrap().bounds();
    assert!(
        (open_idle.size.height - expected_h).abs() <= px(1.),
        "open row is single-line control::height(): {open_idle:?}"
    );
    let handle = app.update(|_, cx| chat::find(&repo, 0, cx).unwrap());
    app.update(|_, cx| {
        handle.update(cx, |c, cx| assert!(c.send("gate hang", cx)));
    });
    wait_until(app, |app| {
        app.find(("chats.open", 0usize))
            .and_then(|e| e.description().map(str::to_owned))
            .is_some_and(|d| d.starts_with("Working"))
    });
    let title_working = app.find(("chats.open.title", 0usize)).unwrap().bounds();
    let open_working = app.find(("chats.open", 0usize)).unwrap().bounds();
    assert_eq!(
        title_working.left(),
        title_idle.left(),
        "title x stays steady from Idle to Working: {title_idle:?} vs {title_working:?}"
    );
    assert_eq!(
        open_working.size.height, open_idle.size.height,
        "open row height stays steady"
    );
    app.update(|_, cx| handle.update(cx, |c, cx| c.stop(cx)));

    app.click("chats.list");
    for _ in 0..3 {
        app.press("down");
    }
    app.press("backspace");
    wait_until(app, |app| app.find(("chats.confirm", 0usize)).is_some());
    let confirm = app.find(("chats.confirm", 0usize)).unwrap().bounds();
    let title = app.find(("chats.confirm.title", 0usize)).unwrap().bounds();
    let ask = app.find(("chats.confirm.ask", 0usize)).unwrap().bounds();
    let cancel = app.find(("chats.delete.cancel", 0usize)).unwrap().bounds();
    let delete = app.find(("chats.delete.confirm", 0usize)).unwrap().bounds();
    assert!(
        ask.top() >= title.bottom() - px(1.),
        "warning sits below title: {title:?} vs {ask:?}"
    );
    assert!(
        cancel.top() >= ask.bottom() - px(1.),
        "buttons sit below wrapped warning: {ask:?} vs {cancel:?}"
    );
    assert!(
        delete.bottom() <= confirm.bottom() + px(1.),
        "delete button not clipped vertically: {delete:?} vs {confirm:?}"
    );
    assert!(
        delete.right() <= chats.right() + px(1.) && cancel.left() >= confirm.left() - px(1.),
        "confirm buttons fit 188px rail: {cancel:?}, {delete:?} vs {chats:?}"
    );
    assert!(
        ask.size.width >= confirm.size.width - px(24.),
        "warning uses full row width instead of being crushed: {ask:?} vs {confirm:?}"
    );
}

#[gpui_kit::test]
fn chats_plus_menu_lists_all_session_repos_and_routes_worktree_through_chooser(
    cx: &mut TestAppContext,
) {
    let mut session_id = String::new();
    let mut api_wt = String::new();
    let mut web_wt = String::new();
    let app = &mut open_app_with(cx, |sb| {
        use detached_core::plugins::{self, Scope};

        claude(sb, &detached_core::testutil::claude::fake());
        let plugin = sb.path("wt-plugin");
        std::fs::create_dir(&plugin).unwrap();
        std::fs::write(
            plugin.join("plugin.toml"),
            "detached = 1\nid = \"wt-plugin\"\nname = \"WT\"\n\n[worktree]\nprofile = \"dev\"\ninstall = [\"true\"]\nteardown = [\"true\"]\n",
        )
        .unwrap();
        let p = plugins::install(&sb.state, &plugin, &Scope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
        let api = repo(sb, "api");
        let web = repo(sb, "web");
        let a_tree = sb.root().join("api-wt");
        let w_tree = sb.root().join("web-wt");
        sb.git(
            &api,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &a_tree.display().to_string(),
            ],
        );
        sb.git(
            &web,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &w_tree.display().to_string(),
            ],
        );
        api_wt = detached_core::os::canonical(&a_tree)
            .unwrap()
            .display()
            .to_string();
        web_wt = detached_core::os::canonical(&w_tree)
            .unwrap()
            .display()
            .to_string();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session_id = sessions::adopt(&sb.state, ws, "Pair", &[api_wt.clone(), web_wt.clone()])
            .unwrap()
            .id;
    });
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    app.update(|w, cx| dock::open("chats", w, cx));
    wait_until(app, |app| app.find("chats.new").is_some());

    let menu_items = |app: &mut VisualTestContext| -> Vec<(usize, String)> {
        (0usize..12)
            .filter_map(|i| {
                app.find(("menu.item", i))
                    .and_then(|e| e.label().map(|l| (i, l.to_owned())))
            })
            .collect()
    };

    // MAIN: `+` lists every repo and picking `web` opens a chat on `web` without changing current.
    app.click("chats.new");
    wait_until(app, |app| app.find("menu").is_some());
    let items = menu_items(app);
    assert!(items.iter().any(|(_, l)| l == "api"), "{items:?}");
    assert!(items.iter().any(|(_, l)| l == "web"), "{items:?}");
    assert!(
        items.iter().any(|(_, l)| l == "In a new worktree…"),
        "{items:?}"
    );
    let web_idx = items.iter().find(|(_, l)| l == "web").unwrap().0;
    app.click(("menu.item", web_idx));
    wait_until(app, |app| {
        app.workspace(|w, _| {
            w.shown()
                == Some(&Doc::Chat {
                    repo: web.clone(),
                    n: 0,
                })
        })
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // `"In a new worktree…"` opens the checkout chooser when 2+ repos exist.
    app.update(|w, cx| dock::open("chats", w, cx));
    app.click("chats.new");
    wait_until(app, |app| app.find("menu").is_some());
    let items = menu_items(app);
    let wt_idx = items
        .iter()
        .find(|(_, l)| l == "In a new worktree…")
        .unwrap()
        .0;
    app.click(("menu.item", wt_idx));
    wait_until(app, |app| app.find("palette").is_some_and(|e| e.visible()));
    app.press("escape");

    // Named session: `+` lists all session repos even when current is `api_wt`.
    app.click(SharedString::from(format!("rail.session.{session_id}")));
    app.workspace(|w, cx| w.set_current(Some(api_wt.clone()), cx));
    app.update(|w, cx| dock::open("chats", w, cx));
    app.click("chats.new");
    wait_until(app, |app| app.find("menu").is_some());
    let items = menu_items(app);
    assert!(items.iter().any(|(_, l)| l == "This session"), "{items:?}");
    assert!(items.iter().any(|(_, l)| l == "api"), "{items:?}");
    assert!(items.iter().any(|(_, l)| l == "web"), "{items:?}");
    let web_idx = items.iter().find(|(_, l)| l == "web").unwrap().0;
    app.click(("menu.item", web_idx));
    wait_until(app, |app| {
        app.workspace(|w, _| {
            w.shown()
                == Some(&Doc::Chat {
                    repo: web_wt.clone(),
                    n: 0,
                })
        })
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api_wt)
    );
}

#[gpui_kit::test]
fn main_checkouts_new_chat_opens_without_picker_and_context_lists_repos(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let root = app.sb.path("repos").display().to_string();
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();

    app.click("sessions.row.main");
    app.press("secondary-shift-n");
    settle(app);
    assert!(app.find("palette").is_none());
    assert_eq!(
        app.workspace(|w, _| w.shown().cloned()),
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

    // Explicit repo action still asks via the checkout picker and stays scoped to that checkout.
    app.update(|w, cx| actions::dispatch(w, cx, "agent.chatInRepo"));
    settle(app);
    assert_eq!(
        app.find("palette").unwrap().label(),
        Some("Choose checkout for new chat")
    );
    app.input("web");
    app.press("enter");
    assert_eq!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat {
            repo: web.clone(),
            n: 0,
        })
    );
    wait_until(app, |cx| cx.find("chat.composer").is_some());
    app.click("chat.composer");
    app.input("argv");
    app.press("enter");
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&web, 0, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
        })
    });
    app.update(|_, cx| {
        let chat = chat::find(&web, 0, cx).unwrap();
        assert!(!chat.read(cx).all_repos);
        let run = chat.read(cx).current().unwrap().read(cx);
        assert!(run.spec.session_repos.is_empty());
        let text: String = run
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(!text.contains("Session repositories"), "{text}");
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
        cx.workspace(|w, _| {
            w.session_repos().iter().any(|r| r.path == api_str)
                && w.session_repos().iter().any(|r| r.path == web_str)
        })
    });

    app.click("sessions.row.main");
    app.press("secondary-shift-n");
    settle(app);
    assert!(app.find("palette").is_none());
    let Some(Doc::Chat { repo: cwd, n }) = app.workspace(|w, _| w.shown().cloned()) else {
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
        app.workspace(|w, _| w.shown().cloned()),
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
