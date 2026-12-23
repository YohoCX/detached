use crate::common::*;
use detached_app::{actions, chat, dock};
use detached_core::chat_settings::Preset;
use detached_core::sessions;
use gpui_kit::base::dock::{DockAreaState, PanelInfo, PanelState};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{Axis, Entity, SharedString, TestAppContext, VisualTestContext, px};
use kernel::doc::{Doc, Location};
use kernel::session::Item;
use serde_json::json;
use ui::menu;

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
fn the_menu_of_main_checkouts_starts_a_chat_and_a_mission(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| _ = adopted(sb));
    let pick = |app: &mut VisualTestContext, act: &'static str| {
        app.update(|w, cx| w.right_click("sessions.row.main", cx));
        wait_until(app, |app| app.find(act).is_some());
        app.click(act);
    };
    pick(app, "chat");
    let Some(doc @ Doc::Chat { .. }) = app.workspace(|w, _| w.shown().cloned()) else {
        panic!("New chat opens without asking for a repository");
    };
    assert!(app.workspace(|w, _| w.session_id() == sessions::MAIN));
    app.click("page.today");
    pick(app, "chat");
    assert!(app.workspace(|w, _| w.shown() == Some(&doc)));
    assert_eq!(app.update(|_, cx| chat::open(cx).len()), 1, "the blank one");
    pick(app, "repo");
    assert!(app.find("today.start").is_some());
}

#[gpui_kit::test]
fn search_reopens_a_closed_chat_in_its_owner(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    enter_room(app, &session);
    let repo = app.workspace(|w, _| w.session_current().unwrap().to_owned());
    app.update(|_, cx| chat::ask(repo.clone(), "say needle in closed chat".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&repo, 0, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
        })
    });
    app.update(|w, cx| dock::close_docs(|d| matches!(d, Doc::Chat { .. }), w, cx));
    app.click("sessions.row.main");
    switcher(app);
    app.input("needle in closed");
    wait_until(app, |app| {
        app.find(("palette.row", 0usize))
            .is_some_and(|r| r.description() == Some("Topic · Chat"))
    });
    app.press("enter");
    wait_until(app, |app| {
        app.workspace(|w, _| {
            w.session_id() == session
                && matches!(w.shown(), Some(Doc::Chat { repo: shown, .. }) if *shown == repo)
        })
    });
}

#[gpui_kit::test]
fn a_working_chat_is_ended_from_the_switcher_but_neither_archived_nor_deleted(
    cx: &mut TestAppContext,
) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| session = adopted(sb).id);
    enter_room(app, &session);
    let repo = app.workspace(|w, _| w.session_current().unwrap().to_owned());
    let chat = answered(app, &repo, "history target");
    let pick = |app: &mut VisualTestContext, act: &str| {
        chat_menu(app, "history target");
        let picked = app.update(|w, cx| menu::pick(act, w, cx));
        settle(app);
        picked
    };
    app.update(|_, cx| chat.update(cx, |c, cx| c.send("wait history-test", cx)));
    wait_until(app, |app| app.update(|_, cx| chat.read(cx).busy(cx)));
    assert!(!pick(app, "Archive conversation"));
    app.press("escape");
    assert!(!pick(app, "Delete conversation…"));
    app.press("escape");
    std::fs::write(app.sb.path("claude/history-test"), "").unwrap();
    wait_until(app, |app| app.update(|_, cx| !chat.read(cx).busy(cx)));
    let id = app.update(|_, cx| chat.read(cx).conversation(cx).unwrap().to_owned());
    assert!(pick(app, "Delete conversation…"));
    app.simulate_prompt_answer("Cancel");
    settle(app);
    assert!(detached_core::chat_index::index(&app.sb.state).contains_key(&id));
    assert!(pick(app, "End chat"));
    wait_until(app, |app| {
        app.update(|_, cx| chat::find(&repo, 0, cx).is_none())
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
    let row = ("chats.open", 0usize);
    let shows = |app: &mut VisualTestContext, title: &str| {
        app.find(row).is_some_and(|row| row.label() == Some(title))
    };
    let act = |app: &mut VisualTestContext, title: &str| {
        app.click("chat.composer");
        let args = json!({"action": "title", "args": {"title": title}});
        app.input(&format!("act {args}"));
        app.press("enter");
        wait_until(app, |app| shows(app, title));
    };
    open_tab(app, "tab.chats");
    act(app, "Agent title");

    app.update(|w, cx| w.right_click(row, cx));
    app.update(|w, cx| assert!(menu::pick("Rename…", w, cx)));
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
    let repo = cx.workspace(|w, _| w.session_current().unwrap().to_string());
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
    let repo = cx.workspace(|w, _| w.session_current().unwrap().to_string());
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
    says(cx, "Working");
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
    assert!(count, "Today counts what waits");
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
    cx.click("sessions.row.main");
    assert!(cx.update(|_, cx| chat::find(&checkout, 0, cx).is_none()));

    cx.update(|_, cx| chat::new_chat(main.clone(), cx));
    assert!(cx.update(|_, cx| chat::find(&main, 0, cx).is_some()));
    assert_eq!(
        cx.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat { repo: main, n: 0 }),
        "the blank one is taken"
    );

    cx.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(cx, |cx| {
        cx.find("chat.composer").is_some_and(|e| e.visible())
            && cx.update(|_, cx| chat::find(&checkout, 0, cx).is_some())
    });
    assert_eq!(cx.workspace(|w, _| w.session_id().to_string()), session);
}

#[gpui_kit::test]
fn a_mission_laid_out_in_0_10_keeps_its_chat_files_and_tools(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut repo = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let set = adopted(sb);
        (session, repo) = (set.id, set.members[0].path.clone());
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let half = |docs: Vec<Doc>| PanelState {
            info: PanelInfo::tabs(docs.len() - 1),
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
        let file = Doc::File(Location {
            repo: of(&repo),
            rev: None,
            path: "README.md".into(),
            line: None,
            doc: None,
        });
        let dock = DockAreaState {
            version: Some(2),
            center: PanelState {
                info: PanelInfo::stack(vec![px(600.), px(400.)], Axis::Horizontal),
                children: vec![
                    half(vec![Doc::SessionOverview, chat]),
                    half(vec![
                        file,
                        Doc::Process { repo: of(&repo) },
                        Doc::Log { repo: of(&repo) },
                    ]),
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
    act(app, "panel.log");
    assert_eq!(app.find("doc.log").unwrap().selected(), Some(true));
    act(app, "panel.project");
    wait_until(app, |app| app.find("doc.file.README.md").is_some());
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
fn the_list_of_chats_stays_whole_in_a_narrow_panel_at_130_percent(cx: &mut TestAppContext) {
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

    app.simulate_resize(size(px(800.), px(760.)));
    let chats = app.find("chats").unwrap().bounds();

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
            "{id:?} fits inside the panel: {b:?} vs {chats:?}"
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
    let chats = app.find("chats").unwrap().bounds();
    let filter = app.find("chats.filter").unwrap().bounds();
    assert!(
        filter.right() <= chats.right() + px(1.),
        "chats.filter fits inside the panel: {filter:?} vs {chats:?}"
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
        "confirm buttons fit the panel: {cancel:?}, {delete:?} vs {chats:?}"
    );
    assert!(
        ask.size.width >= confirm.size.width - px(24.),
        "warning uses full row width instead of being crushed: {ask:?} vs {confirm:?}"
    );
}

#[gpui_kit::test]
fn the_plus_of_chats_lists_every_repository_of_the_mission(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut api_wt = String::new();
    let mut web_wt = String::new();
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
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

    // Named session: `+` lists all session repos even when current is `api_wt`.
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.workspace(|w, cx| w.set_current(Some(api_wt.clone()), cx));
    app.update(|w, cx| dock::open("chats", w, cx));
    app.click("chats.new");
    wait_until(app, |app| app.find("menu").is_some());
    let items = menu_items(app);
    assert!(items.iter().any(|(_, l)| l == "This mission"), "{items:?}");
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
fn a_new_chat_in_main_checkouts_knows_every_repository(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let root = app.sb.path("repos").display().to_string();
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();

    app.click("sessions.row.main");
    act(app, "agent.chat");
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
    act(app, "agent.chat");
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
