use std::path::PathBuf;
use std::time::Duration;

use crate::common::*;
use detached_app::chat;
use detached_core::host::{SendAct, WatchAct};
use detached_core::processes::{self, Definition};
use detached_core::sessions;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext, point, px, size};
use kernel::doc::Doc;
use kernel::host::Identity;
use kernel::inbox;
use kernel::proc;
use kernel::session::{self, Item, State};
use ui::theme::rail;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn worktree(sb: &Sandbox, name: &str, branch: &str) -> PathBuf {
    let main = repo(sb, name);
    let base_sha = sb.git(&main, &["rev-parse", "HEAD"]);
    sb.git(
        &main,
        &["update-ref", "refs/remotes/origin/main", &base_sha],
    );
    sb.git(
        &main,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    let tree = sb.path(&format!("{name}-{branch}"));
    sb.git(
        &main,
        &["worktree", "add", "-b", branch, &tree.display().to_string()],
    );
    detached_core::os::canonical(&tree).unwrap()
}

fn sleep_command() -> String {
    if cfg!(windows) {
        "ping -n 60 127.0.0.1 >NUL".into()
    } else {
        "sleep 60".into()
    }
}

#[gpui_kit::test]
fn the_room_shares_a_checkout_label_and_opens_chats_by_their_full_names(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut paths = Vec::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = &sb.state.get_settings().workspaces[0].id;
        paths = ["api", "web"]
            .map(|r| worktree(sb, r, "topic").display().to_string())
            .to_vec();
        session = sessions::adopt(&sb.state, ws, "Review", &paths).unwrap().id;
    });
    app.simulate_resize(size(px(1440.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    let add = |app: &mut VisualTestContext, repo: &str, n, title: &str| {
        app.update(|_, cx| {
            let w = kernel::workspace::Workspace::get(cx);
            let chat = kernel::chat::local(
                w.id().unwrap().into(),
                session.clone(),
                repo.into(),
                n,
                w.session_repos().to_vec(),
                cx,
            );
            chat.update(cx, |c, cx| {
                c.topic = Some(title.into());
                cx.notify();
            });
        });
    };
    let prefix = "Обсуждение изменений в истории чата ".repeat(8);
    let names = ["первая", "вторая"].map(|end| format!("{prefix}{end}"));
    for (i, name) in names.iter().enumerate() {
        add(app, &paths[0], i as u32, name);
    }
    wait_until(app, |cx| {
        label(cx, "overview.chats.place").as_deref() == Some("api")
    });
    for (i, name) in names.iter().enumerate() {
        assert_eq!(label(app, ("overview.chats.row", i)).as_ref(), Some(name));
        assert!(app.find(("overview.chats.place", i)).is_none());
    }
    add(app, &paths[1], 0, &names[0]);
    wait_until(app, |cx| cx.find("overview.chats.place").is_none());
    for (i, place) in ["api", "api", "web"].into_iter().enumerate() {
        assert_eq!(
            label(app, ("overview.chats.place", i)).as_deref(),
            Some(place)
        );
    }
    app.click(("overview.chats.row", 1usize));
    assert_eq!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat {
            repo: paths[0].clone(),
            n: 1
        })
    );
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.switch"));
    wait_until(app, |cx| {
        cx.find(("palette.row", 0usize)).is_some_and(|row| {
            row.label() == Some(names[1].as_str()) && row.description() == Some("Review")
        })
    });
}

#[gpui_kit::test]
fn the_room_sends_its_first_prompt_in_a_session_chat(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        claude(sb, &detached_core::testutil::claude::fake());
        session_id = sessions::adopt(&sb.state, &ws, "Dispatch", &[api.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.click("room.prompt.input");
    app.input("say dispatched");
    app.click("room.prompt.send");
    let Some(Doc::Chat { repo, n }) = app.workspace(|w, _| w.shown().cloned()) else {
        panic!("Expected a session chat");
    };
    assert_eq!(
        sessions::chat_owner(&app.sb.state, &repo).unwrap().1,
        session_id
    );
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&repo, n, cx)
                .and_then(|chat| chat.read(cx).current().cloned())
                .is_some_and(|s| {
                    s.read(cx)
                        .items
                        .iter()
                        .any(|item| matches!(item, Item::Text(text) if text == "dispatched"))
                })
        })
    });
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[gpui_kit::test]
fn agent_resources_show_in_the_room_and_working_now(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        claude(sb, &detached_core::testutil::claude::fake());
        session_id = sessions::adopt(&sb.state, &ws, "Dispatch", &[api.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let room = SharedString::from(format!("sessions.row.{session_id}"));
    app.click(room.clone());
    app.click("room.prompt.input");
    app.input("wait never");
    app.click("room.prompt.send");
    app.click("doc.session-overview");

    wait_until(app, |cx| {
        label(cx, "room.agent.resources").is_some_and(|s| s.contains("Memory "))
    });
    app.executor().advance_clock(Duration::from_secs(3));
    wait_until(app, |cx| {
        label(cx, "room.agent.resources")
            .is_some_and(|s| s.contains("CPU ") && s.contains("Memory "))
    });

    app.click("rail.overview");
    wait_until(app, |cx| {
        label(cx, ("right.turn.resources", 0usize))
            .is_some_and(|s| s.contains("CPU ") && s.contains("Memory "))
    });
    app.click(("right.stop", 0usize));
    wait_until(app, |cx| cx.find(("right.turn", 0usize)).is_none());
    app.click(room);
    assert!(app.find("room.agent.resources").is_none());
}

#[gpui_kit::test]
fn diff_notes_batch_across_checkouts_and_resend_only_unresolved_notes(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut base = String::new();
    let mut paths = Vec::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        base = sb.git(&api, &["rev-parse", "HEAD"]);
        sb.commit(&api, "README.md", "api changed\n", "Change greeting");
        write(&web, [("web.txt", "web added\n")]);
        paths = [api, web]
            .map(|p| p.to_string_lossy().into_owned())
            .to_vec();
        claude(sb, &detached_core::testutil::claude::fake());
        session_id = sessions::adopt(&sb.state, &ws, "Review", &paths)
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    let api_file = SharedString::from(format!("overview.file.{}/README.md", paths[0]));
    let web_file = SharedString::from(format!("overview.file.{}/web.txt", paths[1]));
    wait_until(app, |cx| {
        label(cx, "room.changes.repo").as_deref() == Some("api")
            && label(cx, "room.changes.meta").as_deref() == Some("1 file")
            && cx.find(api_file.clone()).is_some()
    });
    app.click(api_file);
    let has_line = |app: &mut VisualTestContext, source: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source")
                .into_iter()
                .any(|e| e.label() == Some(source))
        })
    };
    wait_until(app, |cx| has_line(cx, "hello"));
    app.update(|w, cx| w.within(("old", 0usize)).click(("line", 0usize), cx));
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Keep the old greeting.");
    app.click("room.notes.save");
    assert_eq!(
        label(app, "room.note.body").as_deref(),
        Some("Keep the old greeting.")
    );
    let card = app.find("room.note.card").unwrap().bounds();
    let resolve = app.find("room.note.resolve").unwrap().bounds();
    assert!(resolve.right() <= card.right());
    assert!(label(app, "room.notes.place").is_some_and(|place| place.contains("/README.md")));

    app.update(|w, cx| w.within("diff.mode").click(1usize, cx));
    app.click("room.changes.repo");
    let web_item = (0usize..6)
        .find(|&i| label(app, ("menu.item", i)).as_deref() == Some("web"))
        .expect("web repo menu item");
    app.click(("menu.item", web_item));
    wait_until(app, |cx| cx.find(web_file.clone()).is_some());
    app.click(web_file);
    wait_until(app, |cx| has_line(cx, "web added"));
    app.update(|w, cx| w.within(("new", 0usize)).hover("source", cx));
    wait_until(app, |cx| cx.find("diff.add").is_some());
    app.click("diff.add");
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Explain the web change.");
    app.click("room.notes.save");
    assert_eq!(
        label(app, "room.notes.toggle").as_deref(),
        Some("2 Diff Notes queued")
    );
    assert_eq!(
        label(app, "room.notes.send").as_deref(),
        Some("Send 2 notes to conductor →")
    );
    write(&PathBuf::from(&paths[1]), [("web.txt", "web revised\n")]);
    app.update(|_, cx| kernel::invalidate::status(cx, &paths[1]).detach());
    wait_until(app, |cx| has_line(cx, "web revised"));
    assert!(app.find("room.note.body").is_none());

    app.click("room.notes.choose");
    wait_until(app, |cx| cx.find(("menu.item", 0usize)).is_some());
    app.click(("menu.item", 0usize));
    assert_eq!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(Doc::SessionOverview)
    );
    assert_eq!(
        label(app, "room.notes.send").as_deref(),
        Some("Create chat and send 2 notes")
    );
    app.click("room.notes.send");
    let Some(Doc::Chat { repo, n }) = app.workspace(|w, _| w.shown().cloned()) else {
        panic!("Expected a new session chat");
    };
    assert_eq!(
        sessions::chat_owner(&app.sb.state, &repo).unwrap().1,
        session_id
    );
    let prompts = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            chat::find(&repo, n, cx)
                .unwrap()
                .read(cx)
                .feed(cx)
                .filter_map(|(_, item)| match item {
                    Item::User(text) => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    wait_until(app, |cx| prompts(cx).len() == 1);
    let first = &prompts(app)[0];
    assert!(
        first.contains(&paths[0]) && first.contains(&paths[1]),
        "{first}"
    );
    assert!(
        first.contains(&format!("\"README.md\":1 ({base})")),
        "{first}"
    );
    assert!(first.contains("Reviewed line: \"hello\""), "{first}");
    assert!(first.contains("\"web.txt\":1 (working tree)"), "{first}");
    assert!(first.contains("Reviewed line: \"web added\""), "{first}");
    assert!(first.contains("Keep the old greeting.") && first.contains("Explain the web change."));

    app.click("doc.session-overview");
    app.click("room.notes.toggle");
    wait_until(app, |cx| cx.find(("room.notes.row", 0usize)).is_some());
    app.update(|w, cx| {
        w.within(("room.notes.row", 0usize))
            .click("room.note.resolve", cx);
    });
    assert_eq!(
        label(app, "room.notes.toggle").as_deref(),
        Some("1 Diff Note queued")
    );
    app.click("room.notes.choose");
    wait_until(app, |cx| cx.find(("menu.item", 1usize)).is_some());
    app.click(("menu.item", 1usize));
    assert_eq!(prompts(app).len(), 1);
    app.click("room.notes.send");
    wait_until(app, |cx| prompts(cx).len() == 2);
    let second = &prompts(app)[1];
    assert!(second.contains("Explain the web change."));
    assert!(!second.contains("Keep the old greeting."));
}

#[gpui_kit::test]
fn session_room_shows_slim_rail_turns_snapshots_restore_group_and_commits(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut api_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        sb.commit(&api, "feature.txt", "feature\n", "Add feature");
        claude(sb, &detached_core::testutil::claude::fake());
        std::fs::write(
            sb.path("claude/fake.json"),
            r#"{"actual_model": "claude-opus-routed"}"#,
        )
        .unwrap();
        processes::save(
            &sb.state,
            &api,
            &Definition {
                name: "serve".into(),
                command: sleep_command(),
                ready: Some("listening".into()),
                ..Default::default()
            },
        )
        .unwrap();
        api_path = api.display().to_string();
        session_id = sessions::adopt(
            &sb.state,
            &ws,
            "Renewal",
            &[api_path.clone(), web.display().to_string()],
        )
        .unwrap()
        .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    assert!(app.find("session.room").is_some_and(|e| e.visible()));
    assert!(app.find("sessions").is_some());
    app.press("secondary-2");
    assert!(app.find("sessions").is_none());
    assert_eq!(
        app.find("shell.rail").unwrap().bounds().size.width,
        rail::WIDTH
    );
    assert!(app.find("session.explorer").is_some_and(|e| e.visible()));
    assert!(
        app.find("doc.session-overview")
            .is_some_and(|e| e.visible())
    );

    let left = app.find("room.leftCol").unwrap().bounds();
    let right = app.find("room.rightCol").unwrap().bounds();
    assert!(left.right() <= right.left());

    app.press("secondary-1");
    assert!(app.find("session.explorer").is_none());
    app.press("secondary-1");
    assert!(app.find("session.explorer").is_some_and(|e| e.visible()));

    wait_until(app, |cx| {
        label(cx, ("room.commit", 0usize)).is_some_and(|s| s.contains("Add feature"))
    });
    app.click(("room.commit", 0usize));
    wait_until(app, |cx| cx.find("doc.log").is_some());
    app.click("doc.session-overview");

    app.update(|_, cx| chat::ask(api_path.clone(), "write README.md agent-edit".into(), cx));
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&api_path, 0, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
        })
    });
    app.click("doc.session-overview");
    wait_until(app, |cx| cx.find(("room.chat.turns", 0usize)).is_some());
    app.click(("room.chat.turns", 0usize));
    wait_until(app, |cx| {
        cx.find(("room.turn", 0usize)).is_some()
            && cx.find(("room.turn.snapshot", 0usize)).is_some()
    });

    assert!(
        label(app, ("room.turn.metrics", 0usize)).is_some_and(|s| s.contains("claude-opus-routed"))
    );

    app.click(("room.turn.restore", 0usize));
    wait_until(app, |cx| cx.find(("room.turn.plan", 0usize)).is_some());
    app.click(("room.turn.confirm", 0usize));
    let readme = PathBuf::from(&api_path).join("README.md");
    wait_until(app, |_| {
        std::fs::read_to_string(&readme).ok().as_deref() == Some("hello\n")
    });

    app.click(("room.turn.diff", 0usize));
    wait_until(app, |cx| cx.find("doc.diff.README.md").is_some());
    app.click("doc.session-overview");

    let conv_id = app.update(|_, cx| {
        chat::find(&api_path, 0, cx)
            .unwrap()
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_string()
    });
    app.update(|_, cx| proc::start(cx, &api_path, "serve", false).detach());
    wait_until(app, |cx| {
        cx.update(|_, cx| proc::get(cx, &api_path, "serve").is_some_and(|p| p.read(cx).running()))
    });
    app.update(|_, cx| {
        inbox::join(cx, &conv_id, Some("Squad".into()));
        inbox::join(cx, "peer-1", Some("Squad".into()));
        inbox::send(
            cx,
            "peer-1",
            &SendAct {
                to: conv_id.clone(),
                text: "Ready for review".into(),
                reply_to: None,
            },
        )
        .detach();
        inbox::watch(
            cx,
            &conv_id,
            &Identity::owner(),
            &WatchAct {
                repo: Some(api_path.clone()),
                process: Some("serve".into()),
                pipeline: None,
            },
        )
        .unwrap();
    });
    wait_until(app, |cx| {
        cx.find(("room.group.msg", 0usize)).is_some()
            && label(cx, ("room.watch", 0usize)).as_deref() == Some("watch: process: serve")
    });

    let saved = detached_core::inbox::Store::open(&app.sb.state)
        .unwrap()
        .load()
        .unwrap();
    assert_eq!(saved.inboxes[&conv_id].messages[0].text, "Ready for review");

    app.update(|_, cx| proc::stop(cx, &api_path, "serve", false).detach());
    wait_until(app, |cx| {
        cx.update(|_, cx| proc::get(cx, &api_path, "serve").is_some_and(|p| !p.read(cx).running()))
    });

    app.click("room.lens.preview");
    app.click("rail.overview");
    let card = ["overview.ready.0", "overview.working.0"]
        .into_iter()
        .find(|id| app.find(*id).is_some())
        .unwrap();
    app.click(card);
    wait_until(app, |cx| {
        label(cx, ("mission.peek.turn", 0usize))
            .is_some_and(|s| s.contains("claude-opus-routed") && s.contains("110 tokens"))
    });
    app.click("mission.peek.rework");
    wait_until(app, |cx| {
        cx.find("room.lens.changes").and_then(|e| e.checked()) == Some(true)
    });
}

#[gpui_kit::test]
fn the_room_nests_turns_in_chats_and_shortens_group_ids(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut api_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        api_path = worktree(sb, "api", "topic").display().to_string();
        claude(sb, &detached_core::testutil::claude::fake());
        session_id = sessions::adopt(&sb.state, &ws, "Pair", &[api_path.clone()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    for n in 0..2 {
        app.update(|_, cx| chat::ask(api_path.clone(), "pong".into(), cx));
        wait_until(app, |cx| {
            cx.update(|_, cx| {
                chat::find(&api_path, n, cx)
                    .is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
            })
        });
    }
    app.click("doc.session-overview");
    wait_until(app, |cx| cx.find(("room.chat.turns", 1usize)).is_some());
    assert_eq!(
        label(app, ("room.chat.turns", 0usize)).as_deref(),
        Some("1 turn")
    );
    let turns = |cx: &mut VisualTestContext| {
        (0..2usize)
            .filter(|&i| cx.find(("room.turn", i)).is_some())
            .count()
    };
    assert_eq!(turns(app), 0);
    app.click(("room.chat.turns", 1usize));
    wait_until(app, |cx| turns(cx) == 1);
    app.click(("room.chat.turns", 0usize));
    wait_until(app, |cx| turns(cx) == 2);

    let worker = "f5f6c665-9dfe-485a-a3fd-3d6265fbb1b7";
    app.update(|_, cx| {
        let conv = chat::find(&api_path, 0, cx)
            .unwrap()
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_string();
        inbox::join(cx, &conv, Some("Pair".into()));
        inbox::join(cx, worker, Some("Pair".into()));
        let text =
            "Plan 4264f9d9f5c2995814ca12 passed at 76e9dc40099064e00e3eca077cd9f360d3be9a27.";
        let act = SendAct {
            to: conv,
            text: text.into(),
            reply_to: None,
        };
        inbox::send(cx, worker, &act).detach();
    });
    wait_until(app, |cx| cx.find(("room.group.msg", 0usize)).is_some());
    let msg = label(app, ("room.group.msg", 0usize)).unwrap();
    assert!(msg.starts_with("f5f6c665 → "), "{msg}");
    assert!(
        msg.ends_with(": Plan 4264f9d9 passed at 76e9dc40."),
        "{msg}"
    );
}

#[gpui_kit::test]
fn session_room_switches_all_four_lenses_in_the_right_column(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        write(&api, [("notes.md", "# Plan\n\nDetails.\n")]);
        write(&web, [("web.txt", "changed\n")]);
        processes::save(
            &sb.state,
            &api,
            &Definition {
                name: "serve".into(),
                command: sleep_command(),
                ..Default::default()
            },
        )
        .unwrap();
        session_id = sessions::adopt(
            &sb.state,
            &ws,
            "Checkout",
            &[api.display().to_string(), web.display().to_string()],
        )
        .unwrap()
        .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    assert_eq!(app.find("room.lens.changes").unwrap().checked(), Some(true));
    assert!(app.find("room.pane.changes").is_some_and(|e| e.visible()));
    wait_until(app, |cx| {
        label(cx, "room.changes.repo").as_deref() == Some("api")
            && label(cx, "room.changes.meta").as_deref() == Some("1 file")
    });
    assert!(app.find("room.changes.diff").is_some_and(|e| e.visible()));
    app.click("room.changes.repo");
    let web_item = (0usize..6)
        .find(|&i| label(app, ("menu.item", i)).as_deref() == Some("web"))
        .expect("web repo menu item");
    app.click(("menu.item", web_item));
    wait_until(app, |cx| {
        label(cx, "room.changes.repo").as_deref() == Some("web")
            && label(cx, "room.changes.meta").as_deref() == Some("1 file")
    });

    app.click("room.lens.preview");
    assert_eq!(app.find("room.lens.preview").unwrap().checked(), Some(true));
    wait_until(app, |cx| {
        cx.find("room.pane.preview").is_some() && cx.find("room.preview.openSource").is_some()
    });
    app.click("room.preview.openSource");
    wait_until(app, |cx| cx.find("doc.file.notes.md").is_some());
    app.click("doc.session-overview");

    app.click("room.lens.council");
    assert_eq!(app.find("room.lens.council").unwrap().checked(), Some(true));
    assert!(app.find("room.pane.council").is_some_and(|e| e.visible()));
    assert!(app.find("room.council.run").is_some_and(|e| e.visible()));
    assert!(
        app.find("overview.repositories")
            .is_some_and(|e| e.visible())
    );

    app.click("room.lens.processes");
    assert_eq!(
        app.find("room.lens.processes").unwrap().checked(),
        Some(true)
    );
    wait_until(app, |cx| {
        cx.find("room.pane.processes").is_some()
            && cx.find(("room.proc", 0usize)).is_some()
            && cx.find(("room.file", 0usize)).is_some()
    });
    app.click("room.processes.embed");
    assert!(app.find("room.processes.view").is_some_and(|e| e.visible()));
}

#[gpui_kit::test]
fn chat_only_centers_conversation_hides_rails_keeps_file_tree_toggle_and_returns(
    cx: &mut TestAppContext,
) {
    let mut session_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        claude(sb, &detached_core::testutil::claude::fake());
        session_id = sessions::adopt(&sb.state, &ws, "Solo", &[api.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    assert!(app.find("title.chatOnly").is_some_and(|e| e.visible()));
    assert!(app.find("room.chatOnly").is_some_and(|e| e.visible()));

    app.click("room.chatOnly");
    assert!(app.find("chat.only").is_some_and(|e| e.visible()));
    assert!(app.find("chat.composer").is_some_and(|e| e.visible()));
    assert!(app.find("shell.rail").is_none());
    assert!(app.find("sessions").is_none());
    assert!(app.find("shell.right").is_none());
    assert!(app.find("session.explorer").is_none());
    assert!(app.find("title.sessionRoom").is_some_and(|e| e.visible()));
    assert!(app.find("title.files").is_some_and(|e| e.visible()));

    app.input("say visible in chat only");
    app.press("enter");
    let idle = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            session::all(cx).any(|s| {
                let s = s.read(cx);
                s.state == State::Idle
                    && s.items.iter().any(
                        |item| matches!(item, Item::Text(text) if text == "visible in chat only"),
                    )
            })
        })
    };
    wait_until(app, idle);
    app.executor().advance_clock(Duration::from_secs(30 * 60));
    assert!(idle(app));

    app.press("secondary-1");
    assert!(app.find("session.explorer").is_some_and(|e| e.visible()));
    assert!(app.find("chat.only").is_some_and(|e| e.visible()));
    app.press("secondary-1");
    assert!(app.find("session.explorer").is_none());
    assert!(app.find("chat.only").is_some_and(|e| e.visible()));

    app.click("title.sessionRoom");
    assert!(app.find("session.overview").is_some_and(|e| e.visible()));
    assert!(app.find("sessions").is_some_and(|e| e.visible()));
    assert!(app.find("chat.only").is_none());

    app.press("secondary-shift-m");
    assert!(app.find("chat.only").is_some_and(|e| e.visible()));
    assert!(app.find("shell.rail").is_none());
    app.press("secondary-shift-m");
    assert!(app.find("session.overview").is_some_and(|e| e.visible()));
    assert!(app.find("sessions").is_some_and(|e| e.visible()));
    assert!(app.find("chat.only").is_none());
}

#[gpui_kit::test]
fn changes_lens_follows_worktree_edits_without_a_fetch(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut api = PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        api = worktree(sb, "api", "topic");
        session_id = sessions::adopt(&sb.state, &ws, "Edits", &[api.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.update(|_, cx| kernel::invalidate::watch(cx));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_watched(app, |cx| {
        cx.update(|_, cx| kernel::invalidate::watching(cx))
    });
    wait_until(app, |cx| {
        label(cx, "overview.changeNote").as_deref() == Some("No changes")
    });
    let has_line = |app: &mut VisualTestContext, source: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source")
                .into_iter()
                .any(|e| e.label() == Some(source))
        })
    };
    let file = SharedString::from(format!("overview.file.{}/edit.txt", api.display()));
    std::fs::write(api.join("edit.txt"), "first edit\n").unwrap();
    wait_watched(app, |cx| {
        cx.find(file.clone()).is_some() && has_line(cx, "first edit")
    });
    std::fs::write(api.join("edit.txt"), "second edit\n").unwrap();
    wait_watched(app, |cx| has_line(cx, "second edit"));
}

#[gpui_kit::test]
fn changes_lens_lists_committed_files_and_keeps_a_diff_note_inline(cx: &mut TestAppContext) {
    use detached_core::types::{DiffSide, Side};
    use kernel::diff_notes::{Anchor, Review};
    use kernel::doc::DiffDoc;

    let mut tree = PathBuf::new();
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| {
        tree = worktree(sb, "api", "topic");
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        session = sessions::adopt(&sb.state, &ws, "Review", &[tree.display().to_string()])
            .unwrap()
            .id;
        sb.commit(&tree, "committed.txt", "committed line\n", "topic work");
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let repo = tree.display().to_string();
    let committed = SharedString::from(format!("overview.file.{repo}/committed.txt"));
    app.update(|_, cx| {
        let workspace = kernel::workspace::Workspace::get(cx).id().unwrap();
        Review::new(workspace, &session).save(
            Anchor {
                doc: DiffDoc {
                    repo: repo.clone(),
                    path: "committed.txt".into(),
                    orig_path: None,
                    left: Side::Head,
                    right: Side::Worktree,
                },
                side: DiffSide::New,
                line: 1,
                source: "committed line".into(),
            },
            "A note saved before commit",
            cx,
        );
    });
    app.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(app, |app| {
        app.find(committed.clone()).is_some()
            && label(app, "room.note.body").as_deref() == Some("A note saved before commit")
    });
    assert!(app.find("overview.changeNote").is_none());
    let lines = SharedString::from(format!("overview.lines.{repo}/committed.txt"));
    wait_until(app, |app| {
        label(app, lines.clone()).as_deref() == Some("1 addition, 0 deletions")
    });

    write(&tree, [("untracked.txt", "local line\n")]);
    app.update(|_, cx| kernel::invalidate::status(cx, &repo).detach());
    let untracked = SharedString::from(format!("overview.file.{repo}/untracked.txt"));
    wait_until(app, |app| app.find(untracked.clone()).is_some());
    assert!(app.find(committed).is_some());
}

#[gpui_kit::test]
fn the_room_keeps_a_task_list_and_the_row_shows_its_progress(cx: &mut TestAppContext) {
    use detached_core::sessions::tasks::{self, Edit, Item};

    let mut owner = (String::new(), String::new());
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let id = sessions::adopt(&sb.state, &ws, "Tasks", &[api.display().to_string()])
            .unwrap()
            .id;
        owner = (ws, id);
    });
    let (ws, id) = owner;
    app.simulate_resize(size(px(1400.), px(900.)));
    let row = SharedString::from(format!("sessions.row.{id}"));
    let progress = SharedString::from(format!("sessions.row.{id}.tasks"));
    let has_progress = |app: &mut VisualTestContext, summary: &str| {
        app.find(row.clone())
            .and_then(|row| row.description().map(String::from))
            .is_some_and(|description| description.lines().any(|line| line == summary))
    };
    app.click(row.clone());
    assert!(app.find("tasks.progress").is_none());
    app.click("tasks.add");
    app.input("Write the parser");
    app.press("enter");
    wait_until(app, |app| {
        label(app, "tasks.row.1").as_deref() == Some("Write the parser")
    });
    assert_eq!(label(app, "tasks.progress").as_deref(), Some("0/1"));
    wait_until(app, |app| has_progress(app, "Tasks: 0 of 1 complete"));
    app.click("tasks.check.1");
    wait_until(app, |app| {
        label(app, "tasks.progress").as_deref() == Some("1/1")
    });
    app.click("rail.overview");
    wait_until(app, |app| has_progress(app, "Tasks: 1 of 1 complete"));
    assert!(app.find(progress.clone()).is_none());
    let summary = SharedString::from(format!("sessions.row.{id}.summary"));
    assert!(app.find(summary.clone()).is_none());
    let mut visited = Vec::new();
    while app.find(summary.clone()).is_none() {
        let focus = app.update(|w, cx| w.focused(cx));
        assert!(
            !visited.contains(&focus),
            "Tab must reach the compact session row"
        );
        visited.push(focus);
        app.press("tab");
    }
    assert_eq!(app.find(row.clone()).unwrap().focused(), Some(true));
    let details = app.find(summary).expect("keyboard-focused status");
    assert!(details.visible());
    assert_eq!(
        details.label().unwrap().lines().next(),
        Some("Tasks: 1 of 1 complete")
    );
    let grip = app.find("grip.session.list").unwrap().bounds().center();
    app.update(|w, cx| w.drag(grip, grip + point(px(60.), px(0.)), cx));
    assert_eq!(
        label(app, progress.clone()).as_deref(),
        Some("Tasks: 1 of 1 complete")
    );
    app.click(row);

    let added = Edit {
        items: vec![Item {
            title: Some("Test it".into()),
            by: Some("loop:p1".into()),
            ..Item::default()
        }],
        remove: vec![],
    };
    tasks::edit(&app.sb.state, &ws, &id, &added).unwrap();
    app.update(|_, cx| kernel::invalidate::activated(cx));
    wait_until(app, |app| {
        label(app, "tasks.progress").as_deref() == Some("1/2")
    });
    wait_until(app, |app| {
        label(app, progress.clone()).as_deref() == Some("Tasks: 1 of 2 complete")
    });
    let by = app.find("tasks.by.2").unwrap();
    assert_eq!(
        (by.label(), by.description()),
        (Some("loop p1"), Some("loop:p1"))
    );
    app.update(|w, cx| w.hover("tasks.row.2", cx));
    app.click("tasks.remove.2");
    wait_until(app, |app| app.find("tasks.row.2").is_none());
    assert_eq!(tasks::list(&app.sb.state, &ws, &id).unwrap().len(), 1);
}

#[gpui_kit::test]
fn the_workers_panel_and_paused_plan_open_their_own_conversations(cx: &mut TestAppContext) {
    use detached_app::chat::board::{self, CardKind, Lane};
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::chat_settings::Preset;
    use detached_core::inbox::WorkerOutcome;
    use kernel::resource::Interest;
    use kernel::session::plan_loop::{self, StepState};
    use kernel::workset::{self, AssignmentKind, MissionStage};

    let mut session = String::new();
    let mut checkout = String::new();
    let mut web = String::new();
    let app = &mut open_app_with(cx, |sb| {
        checkout = worktree(sb, "api", "topic").display().to_string();
        web = worktree(sb, "web", "topic").display().to_string();
        let repo = detached_core::os::canonical(&sb.path("repos/api")).unwrap();
        let web_repo = detached_core::os::canonical(&sb.path("repos/web")).unwrap();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(
            &sb.state,
            ws,
            "Plan mission",
            &[checkout.clone(), web.clone()],
        )
        .unwrap()
        .id;
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .change_block(adapters::BLOCK, |cfg: &mut adapters::Config| {
                cfg.council = CouncilStart::Free
            })
            .unwrap();
        Preset::save(&sb.state, |p| p.choices("claude").mode = Some("ask".into())).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, web_repo.to_str().unwrap()).unwrap();
        processes::save(
            &sb.state,
            &repo,
            &Definition {
                name: processes::gate::NAME.into(),
                command: "echo checked".into(),
                agents: processes::Agents::Start,
                ..Default::default()
            },
        )
        .unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let room = SharedString::from(format!("sessions.row.{session}"));
    app.click(room.clone());
    let plan = serde_json::json!({"action":"loop","args":{"repo":checkout,"branch":"topic","budget":50,
        "steps":[{"item":"fake: wait tree-worker; fail fixture","check":"check result"}]}});
    let planned_work =
        serde_json::json!({"action":"work","args":{"repo":web,"brief":"Build planned feature"}});
    let reported_work = serde_json::json!({"action":"work","args":{"repo":web,
        "brief":"fake: say Worker finished."}});
    let failed_work = serde_json::json!({"action":"work","args":{"repo":web,
        "brief":"fake: fail worker broke"}});
    let waiting_work = serde_json::json!({"action":"work","args":{"repo":web,
        "brief":"fake: question"}});
    approve_mission_fixture(
        app,
        &[
            plan.clone(),
            planned_work,
            reported_work.clone(),
            failed_work.clone(),
            waiting_work.clone(),
        ],
    );
    let scope_handle = app.workspace(|w, _| w.scope().clone());
    let scope = scope_handle.id().clone();
    let _mission =
        app.update(|_, cx| Interest::new(workset::mission(cx, scope_handle.clone(), &session), cx));
    wait_until(app, |app| {
        app.update(|_, cx| {
            workset::mission_view(cx, &scope, &session)
                .is_some_and(|m| matches!(m.stage, MissionStage::Approved(_)))
        })
    });

    app.click("room.prompt.input");
    app.input(&format!("act {}", plan.to_string().replace(';', r"\u003b")));
    app.click("room.prompt.send");
    let conductor = app.workspace(|w, _| w.shown().cloned());
    let approve = |app: &mut VisualTestContext| {
        (0..12usize).find(|i| app.find(("chat.loop.start", *i)).is_some())
    };
    wait_until(app, |app| approve(app).is_some());
    let i = approve(app).unwrap();
    app.click(("chat.loop.start", i));
    let step = |app: &mut VisualTestContext| {
        app.update(|_, cx| plan_loop::plans(&scope, cx).next().cloned())
    };
    wait_until(app, |app| {
        step(app).is_some_and(|p| p.step.worker.is_some())
    });
    let p = step(app).unwrap();
    let worker = p.step.worker.unwrap();
    wait_until(app, |app| {
        app.update(|_, cx| {
            !board::cards(&scope, &session, cx)
                .iter()
                .any(|c| matches!(c.kind, CardKind::Planned(AssignmentKind::Loop { .. })))
        })
    });
    app.update(|_, cx| {
        let cards = board::cards(&scope, &session, cx);
        let running = cards.iter().find(|c| c.key == worker).unwrap();
        assert_eq!(running.lane, Lane::Working);
        assert_eq!(running.kind, CardKind::Loop { step: 1, total: 1 });
        assert!(running.has_conversation());
        assert!(running.conductor.is_some());
        assert!(cards.iter().any(|c| c.lane == Lane::Planned
            && c.kind == CardKind::Planned(AssignmentKind::Worker)
            && c.title == "Build planned feature"));
        assert!(
            !cards
                .iter()
                .any(|c| matches!(c.kind, CardKind::Planned(AssignmentKind::Loop { .. })))
        );
    });
    app.click(SharedString::from(format!("sessions.expand.{session}")));
    assert!(
        app.find(SharedString::from(format!(
            "sessions.chat.{session}.{worker}"
        )))
        .is_none()
    );
    app.click("chat.workers.open");
    let conversation = SharedString::from(format!("chat.workers.conversation.{worker}"));
    wait_until(app, |app| app.find(conversation.clone()).is_some());
    app.click(conversation);
    wait_until(app, |app| {
        app.workspace(|w, _| w.shown().cloned()) != conductor
    });
    app.click(room.clone());
    let row = scope.ui_key("room.plan", &[&p.step.plan]);
    std::fs::write(app.sb.path("claude/tree-worker"), "").unwrap();
    wait_until(app, |app| {
        step(app).is_some_and(|p| matches!(p.state, StepState::Paused(_)))
    });
    assert!(
        label(app, SharedString::from(row.clone()))
            .unwrap()
            .contains("budget")
    );
    app.update(|_, cx| {
        let cards = board::cards(&scope, &session, cx);
        let paused = cards.iter().find(|c| c.key == worker).unwrap();
        assert_eq!(paused.lane, Lane::NeedsYou);
        assert_eq!(paused.kind, CardKind::Loop { step: 1, total: 1 });
        assert!(paused.outcome.is_none());
        assert!(paused.status.contains("budget"), "{}", paused.status);
    });
    app.click("rail.overview");
    assert!(app.find("overview.needs").is_some());
    app.press("secondary-j");
    assert!(app.find("ask.sheet").is_some());
    app.update(|w, cx| {
        w.within("ask.sheet")
            .click(SharedString::from(format!("{row}.open")), cx)
    });
    wait_until(app, |app| {
        app.workspace(|w, _| w.shown().cloned()) == conductor
    });
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "chat.stop"));
    settle(app);
    assert!(app.has_pending_prompt());
    app.simulate_prompt_answer("Stop group");
    wait_until(app, |app| step(app).is_none());
    app.update(|_, cx| {
        let cards = board::cards(&scope, &session, cx);
        assert!(
            !cards
                .iter()
                .any(|c| matches!(c.kind, CardKind::Planned(AssignmentKind::Loop { .. }))),
            "stopped plan loop must not reappear in Planned"
        );
    });
    let conductor_chat = app.update(|_, cx| match conductor.as_ref() {
        Some(Doc::Chat { repo, n }) => chat::find(repo, *n, cx).unwrap(),
        other => panic!("expected conductor chat, got {other:?}"),
    });
    let conductor_idle =
        |app: &mut VisualTestContext| app.update(|_, cx| !conductor_chat.read(cx).busy(cx));
    let dispatch = |app: &mut VisualTestContext, act: &serde_json::Value| {
        wait_until(app, conductor_idle);
        let text = format!("act {act}");
        let sent = app.update(|_, cx| conductor_chat.update(cx, |c, cx| c.send(text, cx)));
        assert!(sent);
    };
    dispatch(app, &reported_work);
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx).iter().any(|c| {
                c.title == "fake: say Worker finished."
                    && c.lane == Lane::Done
                    && c.outcome == Some(WorkerOutcome::Completed)
                    && c.report
                        .as_deref()
                        .is_some_and(|r| r.contains("Worker finished."))
            })
        })
    });
    dispatch(app, &failed_work);
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx).iter().any(|c| {
                c.title == "fake: fail worker broke"
                    && c.lane == Lane::Done
                    && c.outcome == Some(WorkerOutcome::Failed)
                    && c.status == "Failed"
                    && c.report.is_some()
            })
        })
    });
    dispatch(app, &waiting_work);
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx).iter().any(|c| {
                c.title == "fake: question"
                    && c.lane == Lane::NeedsYou
                    && c.ask.as_deref() == Some("Which one?")
                    && c.started.is_some()
                    && c.conductor.is_some()
            })
        })
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            let cards = board::cards(&scope, &session, cx);
            let planned: Vec<_> = cards
                .iter()
                .filter(|c| c.lane == Lane::Planned)
                .map(|c| c.title.as_str())
                .collect();
            planned == vec!["Build planned feature"]
        })
    });
    app.update(|_, cx| {
        for s in kernel::session::all(cx).collect::<Vec<_>>() {
            s.update(cx, |s, cx| s.cancel(cx));
        }
    });
}

#[gpui_kit::test]
fn the_room_splitters_resize_clamp_persist_per_session_and_reset(cx: &mut TestAppContext) {
    use gpui_kit::point;
    use ui::theme::room;
    let (mut ws, mut a, mut b) = (String::new(), String::new(), String::new());
    let app = &mut open_app_with(cx, |sb| {
        ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        write(&api, [("a.txt", "changed\n")]);
        a = sessions::adopt(&sb.state, &ws, "A", &[api.display().to_string()])
            .unwrap()
            .id;
        b = sessions::adopt(&sb.state, &ws, "B", &[web.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let open = |app: &mut VisualTestContext, session: &str| {
        app.click(SharedString::from(format!("sessions.row.{session}")));
        wait_until(app, |cx| cx.find("room.leftCol").is_some());
    };
    let width = |app: &mut VisualTestContext| app.find("room.leftCol").unwrap().bounds().size.width;
    let files =
        |app: &mut VisualTestContext| app.find("room.changes.focus").unwrap().bounds().size.height;
    let drag = |app: &mut VisualTestContext, grip: &str, dx: f32, dy: f32| {
        let from = app
            .find(SharedString::from(grip.to_string()))
            .unwrap()
            .bounds()
            .center();
        app.update(|w, cx| w.drag(from, point(from.x + px(dx), from.y + px(dy)), cx));
        settle(app);
    };
    let (left, list) = (
        format!("grip.room.left.{ws}.{a}"),
        format!("grip.room.files.{ws}.{a}"),
    );

    open(app, &a);
    wait_until(app, |cx| cx.find("room.changes.diff").is_some());
    assert_eq!(width(app), room::LEFT);
    assert_eq!(files(app), room::DIFF_MIN / 2.);

    drag(app, &left, 100., 0.);
    assert_eq!(width(app), room::LEFT + px(100.));
    drag(app, &list, 0., 100.);
    assert_eq!(files(app), room::DIFF_MIN / 2. + px(100.));

    drag(app, &left, 2000., 0.);
    assert!(app.find("room.rightCol").unwrap().bounds().size.width >= room::DIFF_MIN);
    drag(app, &left, -2000., 0.);
    assert_eq!(width(app), room::DIFF_MIN);
    drag(app, &list, 0., 2000.);
    assert!(app.find("room.changes.diff").unwrap().bounds().size.height >= room::DIFF_MIN);
    drag(app, &list, 0., -2000.);
    assert_eq!(files(app), room::row());

    drag(app, &left, 50., 0.);
    drag(app, &list, 0., 60.);
    let (w, h) = (width(app), files(app));
    open(app, &b);
    assert_eq!(width(app), room::LEFT);
    open(app, &a);
    wait_until(app, |cx| cx.find("room.changes.diff").is_some());
    assert_eq!((width(app), files(app)), (w, h));

    app.update(|w, cx| w.double_click(SharedString::from(left.clone()), cx));
    app.update(|w, cx| w.double_click(SharedString::from(list.clone()), cx));
    settle(app);
    assert_eq!((width(app), files(app)), (room::LEFT, room::DIFF_MIN / 2.));
}

#[gpui_kit::test]
fn changes_lens_arrows_keep_the_selected_file_in_view(cx: &mut TestAppContext) {
    let mut tree = PathBuf::new();
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| {
        tree = worktree(sb, "api", "topic");
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        session = sessions::adopt(&sb.state, &ws, "Many", &[tree.display().to_string()])
            .unwrap()
            .id;
        write(&tree, (0..30).map(|i| (format!("f{i:02}.txt"), "line\n")));
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let file =
        |i: usize| SharedString::from(format!("overview.file.{}/f{i:02}.txt", tree.display()));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(app, |app| app.find(file(29)).is_some());
    let in_view = |app: &mut VisualTestContext, i: usize| {
        let list = app.find("room.changes.focus").unwrap().bounds();
        let row = app.find(file(i)).unwrap().bounds();
        row.top() >= list.top() && row.bottom() <= list.bottom()
    };
    assert!(!in_view(app, 29), "the list must be longer than its view");
    app.click(file(0));
    for _ in 0..29 {
        app.press("down");
    }
    wait_until(app, |app| {
        app.find(file(29))
            .is_some_and(|e| e.selected() == Some(true))
            && in_view(app, 29)
    });
    assert!(!in_view(app, 0));
    for _ in 0..29 {
        app.press("up");
    }
    wait_until(app, |app| {
        app.find(file(0))
            .is_some_and(|e| e.selected() == Some(true))
            && in_view(app, 0)
    });
}

#[gpui_kit::test]
fn session_room_change_rows_share_the_context_menu(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut tree = std::path::PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        tree = worktree(sb, "api", "ctx");
        sb.commit_files(&tree, "add item", [("src/item.rs", "fn a() {}\n")]);
        write(&tree, [("src/item.rs", "fn b() {}\n")]);
        session = sessions::adopt(&sb.state, &ws, "Ctx", &[tree.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let row = SharedString::from(format!("overview.file.{}/src/item.rs", tree.display()));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(app, |app| app.find(row.clone()).is_some());
    app.update(|w, cx| w.right_click(row.clone(), cx));
    assert!(app.update(|w, cx| ui::menu::pick("Copy Relative Path", w, cx)));
    assert_eq!(
        app.read_from_clipboard()
            .and_then(|c| c.text().map(|s| s.to_string()))
            .as_deref(),
        Some("src/item.rs")
    );
    app.update(|w, cx| w.right_click(row, cx));
    assert!(app.update(|w, cx| ui::menu::pick("Show Diff", w, cx)));
    wait_until(app, |app| app.find("doc.diff.src/item.rs").is_some());
}

#[gpui_kit::test]
fn session_room_bounds_long_text_and_keeps_controls_stable_when_narrow(cx: &mut TestAppContext) {
    use gpui_kit::point;
    use kernel::{inbox, proc};
    use ui::theme::room;

    let (mut ws, mut session_id) = (String::new(), String::new());
    let mut paths = Vec::new();
    let app = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        ws = sb.state.get_settings().workspaces[0].id.clone();
        let branch = "feature/very-long-session-branch-name-for-narrow-layout-stability-testing";
        let alpha = worktree(sb, "very-long-platform-backend-service-alpha-repo", branch);
        let base_sha = sb.git(&alpha, &["rev-parse", "origin/main"]);
        sb.git(
            &alpha,
            &[
                "update-ref",
                "refs/remotes/origin/release/very-long-base-branch-name-for-room-header",
                &base_sha,
            ],
        );
        sb.git(
            &alpha,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/release/very-long-base-branch-name-for-room-header",
            ],
        );
        let beta = worktree(sb, "very-long-web-frontend-dashboard-beta-repo", branch);
        sb.commit(
            &alpha,
            "feature.txt",
            "alpha\n",
            "Implement an extraordinarily long commit subject to verify truncation and peek button bounds",
        );
        write(
            &alpha,
            [(
                "docs/architecture/deeply/nested/plan-review-notes-for-layout-stability.md",
                "# Narrow Preview\n\nLong path chip test.\n",
            )],
        );
        write(&beta, [("beta.txt", "beta changed\n")]);
        claude(sb, &detached_core::testutil::claude::fake());
        std::fs::write(
            sb.path("claude/fake.json"),
            r#"{"actual_model": "claude-opus-4-6-very-long-routed-enterprise-model-identifier"}"#,
        )
        .unwrap();
        processes::save(
            &sb.state,
            &alpha,
            &Definition {
                name: "very-long-process-name-for-watch-chip-truncation".into(),
                command: sleep_command(),
                ..Default::default()
            },
        )
        .unwrap();
        paths = vec![alpha.display().to_string(), beta.display().to_string()];
        session_id = sessions::adopt(&sb.state, &ws, "Narrow Room", &paths)
            .unwrap()
            .id;
    });

    app.simulate_resize(size(px(1400.), px(820.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_until(app, |cx| {
        cx.find("room.changes.repo").is_some() && cx.find("overview.fullDiff").is_some()
    });

    let grip = SharedString::from(format!("grip.room.left.{ws}.{session_id}"));
    let from = app.find(grip.clone()).unwrap().bounds().center();
    app.update(|w, cx| w.drag(from, point(from.x - px(400.), from.y), cx));
    settle(app);
    app.simulate_resize(size(px(880.), px(820.)));
    settle(app);

    let left_col = app.find("room.leftCol").unwrap().bounds();
    let right_col = app.find("room.rightCol").unwrap().bounds();
    assert!(
        left_col.size.width <= px(340.),
        "leftCol narrowed for left-column checks: {left_col:?}"
    );

    let bar = app.find("room.changes.repos").unwrap().bounds();
    let full = app.find("overview.fullDiff").unwrap().bounds();
    let repo0 = app.find("room.changes.repo").unwrap().bounds();
    assert!(
        full.right() <= right_col.right() + px(1.) && repo0.right() <= right_col.right() + px(1.),
        "changes bar stays inside rightCol: full={full:?} repo0={repo0:?} right={right_col:?}"
    );
    assert!(
        full.top() <= bar.top() + px(12.),
        "Open full diff stays pinned to first line of bar: full={full:?} bar={bar:?}"
    );

    wait_until(app, |cx| cx.find(("room.commit.peek", 0usize)).is_some());
    let commit = app.find(("room.commit", 0usize)).unwrap().bounds();
    let subject = app.find(("room.commit.subject", 0usize)).unwrap().bounds();
    let peek = app.find(("room.commit.peek", 0usize)).unwrap().bounds();
    assert!(
        subject.size.width >= px(56.)
            && peek.right() <= left_col.right() + px(1.)
            && peek.bottom() <= commit.bottom() + px(1.),
        "commit subject stays readable and Peek inside leftCol: subject={subject:?} peek={peek:?} commit={commit:?} left={left_col:?}"
    );

    let long_prompt = "write README.md agent-edit for a very long conversation prompt title that must never widen diff note buttons";
    app.update(|_, cx| chat::ask(paths[0].clone(), long_prompt.into(), cx));
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&paths[0], 0, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
        })
    });
    app.click("doc.session-overview");
    wait_until(app, |cx| cx.find(("room.chat.turns", 0usize)).is_some());
    app.click(("room.chat.turns", 0usize));
    wait_until(app, |cx| cx.find(("room.turn.snapshot", 0usize)).is_some());
    let left_col = app.find("room.leftCol").unwrap().bounds();
    let turn_open = app.find(("room.turn.open", 0usize)).unwrap().bounds();
    let metrics = app.find(("room.turn.metrics", 0usize)).unwrap().bounds();
    assert!(
        turn_open.size.width >= px(36.)
            && metrics.right() <= left_col.right() + px(1.)
            && (turn_open.top() - metrics.top()).abs() <= px(8.),
        "turn header stays bounded on one row: open={turn_open:?} metrics={metrics:?} left={left_col:?}"
    );
    let diff_before = app.find(("room.turn.diff", 0usize)).unwrap().bounds();
    app.click(("room.turn.restore", 0usize));
    wait_until(app, |cx| cx.find(("room.turn.plan", 0usize)).is_some());
    let diff_planned = app.find(("room.turn.diff", 0usize)).unwrap().bounds();
    assert!(
        (diff_before.left() - diff_planned.left()).abs() <= px(1.),
        "Turn diff must not shift during Planned: before={diff_before:?} planned={diff_planned:?}"
    );
    app.click(("room.turn.confirm", 0usize));
    wait_until(app, |cx| cx.find(("room.turn.plan", 0usize)).is_none());
    let diff_done = app.find(("room.turn.diff", 0usize)).unwrap().bounds();
    assert!(
        (diff_before.left() - diff_done.left()).abs() <= px(1.),
        "Turn diff must not shift after Done: before={diff_before:?} done={diff_done:?}"
    );

    let beta_file = SharedString::from(format!("overview.file.{}/beta.txt", paths[1]));
    app.click("room.changes.repo");
    let beta_item = (0usize..6)
        .find(|&i| {
            label(app, ("menu.item", i))
                .as_deref()
                .is_some_and(|l| l.contains("beta-repo"))
        })
        .expect("beta repo menu item");
    app.click(("menu.item", beta_item));
    wait_until(app, |cx| cx.find(beta_file.clone()).is_some());
    app.click(beta_file);
    wait_until(app, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source")
                .into_iter()
                .any(|e| e.label() == Some("beta changed"))
        })
    });
    app.update(|w, cx| w.within(("new", 0usize)).hover("source", cx));
    wait_until(app, |cx| cx.find("diff.add").is_some());
    app.click("diff.add");
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Check narrow note controls.");
    app.click("room.notes.save");
    wait_until(app, |cx| cx.find("room.notes.choose").is_some());
    let send_before = app.find("room.notes.send").unwrap().bounds();
    app.click("room.notes.choose");
    wait_until(app, |cx| cx.find(("menu.item", 1usize)).is_some());
    app.click(("menu.item", 1usize));
    settle(app);
    let choose = app.find("room.notes.choose").unwrap().bounds();
    let send_after = app.find("room.notes.send").unwrap().bounds();
    assert!(
        choose.size.width <= room::notes_choose_max() + px(1.),
        "notes chooser capped: {choose:?}"
    );
    assert!(
        (send_after.size.width - send_before.size.width).abs() <= px(1.),
        "notes send button width unaffected by long chat title: before={send_before:?} after={send_after:?}"
    );

    let conv_id = app.update(|_, cx| {
        chat::find(&paths[0], 0, cx)
            .unwrap()
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_string()
    });
    let proc_name = "very-long-process-name-for-watch-chip-truncation";
    app.update(|_, cx| proc::start(cx, &paths[0], proc_name, false).detach());
    wait_until(app, |cx| {
        cx.update(|_, cx| proc::get(cx, &paths[0], proc_name).is_some_and(|p| p.read(cx).running()))
    });
    app.update(|_, cx| {
        inbox::join(cx, &conv_id, Some("Narrow".into()));
        inbox::watch(
            cx,
            &conv_id,
            &Identity::owner(),
            &WatchAct {
                repo: Some(paths[0].clone()),
                process: Some(proc_name.into()),
                pipeline: None,
            },
        )
        .unwrap();
    });
    wait_until(app, |cx| cx.find(("room.watch", 0usize)).is_some());
    let watch = app.find(("room.watch", 0usize)).unwrap().bounds();
    let left_col = app.find("room.leftCol").unwrap().bounds();
    assert!(
        watch.right() <= left_col.right() + px(1.) && watch.size.height <= room::chip() + px(1.),
        "watch chip bounded: watch={watch:?} left={left_col:?}"
    );
    app.update(|_, cx| proc::stop(cx, &paths[0], proc_name, false).detach());
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            proc::get(cx, &paths[0], proc_name).is_some_and(|p| !p.read(cx).running())
        })
    });

    app.click("room.lens.preview");
    wait_until(app, |cx| cx.find(("room.preview.pick", 0usize)).is_some());
    let pick = app.find(("room.preview.pick", 0usize)).unwrap().bounds();
    let right_col = app.find("room.rightCol").unwrap().bounds();
    assert!(
        pick.right() <= right_col.right() + px(1.) && pick.size.height <= room::chip() + px(1.),
        "preview chip bounded: pick={pick:?} right={right_col:?}"
    );

    app.click("room.lens.council");
    wait_until(app, |cx| cx.find(("overview.repo.base", 0usize)).is_some());
    let rname = app.find(("overview.repo.name", 0usize)).unwrap().bounds();
    let rbranch = app.find(("overview.repo.branch", 0usize)).unwrap().bounds();
    let rbase = app.find(("overview.repo.base", 0usize)).unwrap().bounds();
    let rupstream = app
        .find(("overview.repo.upstream", 0usize))
        .unwrap()
        .bounds();
    assert!(
        (rname.top() - rbranch.top()).abs() <= px(6.)
            && rbranch.right() <= right_col.right() + px(1.),
        "repo title stays single line: name={rname:?} branch={rbranch:?} right={right_col:?}"
    );
    assert!(
        (rbase.top() - rupstream.top()).abs() <= px(4.)
            && rupstream.right() <= right_col.right() + px(1.),
        "repo base/upstream stay in 2-col grid: base={rbase:?} up={rupstream:?} right={right_col:?}"
    );

    let from = app.find(grip).unwrap().bounds().center();
    app.update(|w, cx| w.drag(from, point(from.x + px(230.), from.y), cx));
    settle(app);
    let right_col = app.find("room.rightCol").unwrap().bounds();
    assert!(
        right_col.size.width <= px(340.),
        "rightCol narrowed for right-column checks: {right_col:?}"
    );

    app.click("room.lens.changes");
    wait_until(app, |cx| cx.find("room.base").is_some());
    let lenses = app.find("room.lenses").unwrap().bounds();
    let proc_tab = app.find("room.lens.processes").unwrap().bounds();
    let base = app.find("room.base").unwrap().bounds();
    assert!(
        lenses.right() <= right_col.right() + px(1.)
            && proc_tab.right() <= right_col.right() + px(1.)
            && proc_tab.size.width >= px(48.)
            && base.right() <= right_col.right() + px(1.),
        "lenses and base stay bounded inside narrow rightCol: lenses={lenses:?} proc={proc_tab:?} base={base:?} right={right_col:?}"
    );
    assert!(
        lenses.size.height <= room::band(),
        "lenses stay single line: {lenses:?}"
    );

    app.click("room.lens.processes");
    wait_until(app, |cx| cx.find("room.processes.manage").is_some());
    let head = app.find("room.processes.head").unwrap().bounds();
    let embed = app.find("room.processes.embed").unwrap().bounds();
    let manage = app.find("room.processes.manage").unwrap().bounds();
    assert!(
        head.right() <= right_col.right() + px(1.)
            && embed.right() <= right_col.right() + px(1.)
            && manage.right() <= right_col.right() + px(1.),
        "processes header controls fit inside narrow rightCol: head={head:?} embed={embed:?} manage={manage:?} right={right_col:?}"
    );
}

#[gpui_kit::test]
fn failed_chat_row_truncates_long_title_and_keeps_actions_inside_narrow_room(
    cx: &mut TestAppContext,
) {
    use gpui_kit::point;

    let (mut ws, mut session_id) = (String::new(), String::new());
    let app = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        claude(sb, &detached_core::testutil::claude::fake());
        detached_core::chat_settings::Preset::save(&sb.state, |p| {
            p.choices("claude").mode = Some("ask".into());
        })
        .unwrap();
        session_id = sessions::adopt(&sb.state, &ws, "Failed Row", &[api.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(820.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_until(app, |cx| cx.find("room.leftCol").is_some());

    let grip = SharedString::from(format!("grip.room.left.{ws}.{session_id}"));
    let from = app.find(grip).unwrap().bounds().center();
    app.update(|w, cx| w.drag(from, point(from.x - px(400.), from.y), cx));
    app.simulate_resize(size(px(880.), px(820.)));
    settle(app);

    app.click("room.prompt.input");
    app.input(
        "die with an extraordinarily long prompt title that would push action buttons off edge",
    );
    app.click("room.prompt.send");
    wait_until(app, |cx| cx.find("chat.restart").is_some());
    let failed_id = app.update(|_, cx| {
        let Some(Doc::Chat { repo, n }) = kernel::workspace::Workspace::get(cx).shown() else {
            panic!("Expected failed chat");
        };
        let c = chat::find(repo, *n, cx).unwrap();
        let c = c.read(cx);
        assert_eq!(c.state(cx), chat::State::Failed);
        c.scope().ui_key("needs.failed", &[c.id()])
    });
    app.click(SharedString::from(format!("rail.session.{session_id}")));
    wait_until(app, |cx| {
        cx.find(SharedString::from(format!("{failed_id}.restart")))
            .is_some()
    });
    let left_col = app.find("room.leftCol").unwrap().bounds();
    let row_b = app
        .find(SharedString::from(failed_id.clone()))
        .unwrap()
        .bounds();
    let open_b = app
        .find(SharedString::from(format!("{failed_id}.open")))
        .unwrap()
        .bounds();
    let restart_b = app
        .find(SharedString::from(format!("{failed_id}.restart")))
        .unwrap()
        .bounds();
    assert!(
        open_b.right() <= row_b.right() + px(1.)
            && restart_b.right() <= row_b.right() + px(1.)
            && row_b.right() <= left_col.right() + px(1.),
        "failed row keeps actions inside card: row={row_b:?} open={open_b:?} restart={restart_b:?} left={left_col:?}"
    );
}

#[gpui_kit::test]
fn session_room_ci_uses_shared_repo_picker_and_does_not_steal_pipeline_run(
    cx: &mut TestAppContext,
) {
    let mut session_id = String::new();
    let mut wts = Vec::new();
    let (mut app, _forge, _seed) = open_forge_setup(cx, |sb, _, _| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        for (dir, wt_name) in [("forge/gitlab", "api-wt"), ("forge/github", "web-wt")] {
            let repo = sb.path(dir);
            sb.git(&repo, &["switch", "-q", "--detach", "HEAD"]);
            let wt = sb.path(wt_name);
            sb.git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-q",
                    &wt.display().to_string(),
                    "feature",
                ],
            );
            wts.push(
                detached_core::os::canonical(&wt)
                    .unwrap()
                    .display()
                    .to_string(),
            );
        }
        session_id = sessions::adopt(&sb.state, &ws, "CI Room", &wts).unwrap().id;
    });
    let app = &mut app;
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_until(app, |cx| cx.find("room.lens.council").is_some());
    let (api, web_name) = app.workspace(|w, _| {
        let api = wts[0].clone();
        let web_name = w
            .session_repos()
            .iter()
            .find(|r| r.path == wts[1])
            .unwrap()
            .name
            .clone();
        (api, web_name)
    });
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    app.click("room.lens.council");
    wait_until(app, |cx| {
        cx.find("room.ci.pipelines").is_some() && cx.find("pipelines.repo").is_some()
    });
    assert!(
        app.find(("room.ci.repo", 0usize)).is_none(),
        "bespoke room.ci.repo strip is gone"
    );
    wait_until(app, |cx| cx.find(("pipeline", 100u64)).is_some());

    // Switch embedded CI picker to web without changing Workspace::current().
    app.click("pipelines.repo");
    let web_item = (0usize..10)
        .map(|n| ("menu.item", n))
        .find(|&id| label(app, id).as_deref() == Some(web_name.as_str()))
        .expect("web in shared repo picker");
    app.click(web_item);
    wait_until(app, |cx| {
        cx.find(("pipeline", 200u64)).is_some() && cx.find(("pipeline", 100u64)).is_none()
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // Switch embedded CI picker to "All repos": shows both pipelines.
    app.click("pipelines.repo");
    let all_item = (0usize..10)
        .map(|n| ("menu.item", n))
        .find(|&id| label(app, id).as_deref() == Some("All repos"))
        .expect("All repos in shared repo picker");
    app.click(all_item);
    wait_until(app, |cx| {
        cx.find(("pipeline", 100u64)).is_some() && cx.find(("pipeline", 200u64)).is_some()
    });

    // Dispatching `pipeline.run` while Session Room CI is mounted opens the dock Pipelines tab
    // with the run form (not stolen by the embedded Session Room instance).
    assert!(app.update(|w, cx| detached_app::actions::run(w, cx, "pipeline.run")));
    settle(app);
    assert!(on_screen(app, "bottom.Pipelines"));
    wait_until(app, |cx| {
        cx.find("run.branch")
            .and_then(|e| e.value().map(String::from))
            .as_deref()
            == Some("feature")
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn session_room_create_mr_targets_row_repo_without_changing_current(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut wts = Vec::new();
    let (mut app, forge, _seed) = open_forge_setup(cx, |sb, _, _| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        for (dir, wt_name, branch) in [
            ("forge/gitlab", "api-wt", "feature"),
            ("forge/github", "web-wt", "topic"),
        ] {
            let repo = sb.path(dir);
            if branch == "topic" {
                sb.git(&repo, &["switch", "-qc", "topic"]);
                sb.commit_files(&repo, "web topic", [("topic.txt", "web\n")]);
                sb.git(&repo, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
                sb.git(
                    &repo,
                    &["branch", "-q", "--set-upstream-to", "origin/topic"],
                );
            }
            sb.git(&repo, &["switch", "-q", "--detach", "HEAD"]);
            let wt = sb.path(wt_name);
            sb.git(
                &repo,
                &["worktree", "add", "-q", &wt.display().to_string(), branch],
            );
            wts.push(
                detached_core::os::canonical(&wt)
                    .unwrap()
                    .display()
                    .to_string(),
            );
        }
        session_id = sessions::adopt(&sb.state, &ws, "MR Room", &wts).unwrap().id;
    });
    let app = &mut app;
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_until(app, |cx| cx.find("room.lens.council").is_some());
    let api = wts[0].clone();
    let web = wts[1].clone();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);
    app.click("room.lens.council");

    let web_idx = app.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.path == web)
            .unwrap()
    });
    wait_until(app, |cx| {
        cx.find(("overview.repo.createMr", web_idx)).is_some()
    });

    // Clicking web's Create MR button opens the form for web without mutating Workspace::current().
    app.click(("overview.repo.createMr", web_idx));
    wait_until(app, |cx| {
        label(cx, "mr.from").as_deref() == Some("owner/app:topic into owner/app")
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    app.click("mr.submit");
    let web_mr = SharedString::from(format!("doc.mr.{web}.2"));
    wait_until(app, |cx| cx.find(web_mr.clone()).is_some());
    assert!(
        forge
            .writes()
            .iter()
            .any(|w| w.method == "POST" && w.path == "/ghe/api/v3/repos/owner/app/pulls"),
        "{:?}",
        forge.writes()
    );
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn session_room_changes_base_and_processes_lens_follow_repo_picker(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut api = String::new();
    let mut web = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api_wt = worktree(sb, "api", "topic");
        std::fs::write(api_wt.join("api.txt"), "api edit\n").unwrap();
        processes::save(
            &sb.state,
            &api_wt,
            &Definition {
                name: "api-proc".into(),
                command: "echo api".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let web_main = repo(sb, "web");
        sb.git(&web_main, &["switch", "-qc", "release"]);
        sb.commit(&web_main, "rel.txt", "release\n", "release base");
        let rel_sha = sb.git(&web_main, &["rev-parse", "HEAD"]);
        sb.git(
            &web_main,
            &["update-ref", "refs/remotes/origin/release", &rel_sha],
        );
        let store = detached_core::store::RepoStore::open(&sb.state, &web_main).unwrap();
        let files: detached_core::store::Files =
            [(PathBuf::new(), b"base = \"release\"\n".to_vec())].into();
        store
            .write(
                &sb.state,
                detached_core::store::Kind::Recipes,
                detached_core::git::worktree::RECIPE,
                &files,
            )
            .unwrap();
        let web_tree = sb.path("web-topic");
        sb.git(
            &web_main,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &web_tree.display().to_string(),
            ],
        );
        let web_wt = detached_core::os::canonical(&web_tree).unwrap();
        std::fs::write(web_wt.join("web.txt"), "web edit\n").unwrap();
        processes::save(
            &sb.state,
            &web_wt,
            &Definition {
                name: "web-proc".into(),
                command: "echo web".into(),
                ..Default::default()
            },
        )
        .unwrap();

        api = api_wt.display().to_string();
        web = web_wt.display().to_string();
        session_id = sessions::adopt(&sb.state, &ws, "Multi", &[api.clone(), web.clone()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    let pick_repo = |app: &mut VisualTestContext, trigger: &str, name: &str| {
        app.click(trigger.to_string());
        let item = (0usize..6)
            .find(|&i| label(app, ("menu.item", i)).as_deref() == Some(name))
            .expect("repo menu item");
        app.click(("menu.item", item));
    };

    wait_until(app, |cx| {
        cx.find("room.changes.repo").is_some()
            && label(cx, "room.base").as_deref() == Some("origin/HEAD → worktree")
    });
    pick_repo(app, "room.changes.repo", "web");
    let web_file = SharedString::from(format!("overview.file.{web}/web.txt"));
    wait_until(app, |cx| {
        cx.find(web_file.clone()).is_some()
            && label(cx, "room.base").is_some_and(|b| b.contains("release"))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    app.click("room.lens.processes");
    wait_until(app, |cx| cx.find("room.processes.repo").is_some());
    app.click("room.processes.embed");
    wait_until(app, |cx| cx.find("processes.row.api-proc").is_some());
    app.workspace(|w, cx| w.set_current(Some(web.clone()), cx));
    wait_until(app, |cx| {
        cx.find("processes.row.web-proc").is_some() && cx.find("processes.row.api-proc").is_none()
    });
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    wait_until(app, |cx| cx.find("processes.row.api-proc").is_some());
    pick_repo(app, "room.processes.repo", "web");
    wait_until(app, |cx| cx.find("processes.row.web-proc").is_some());
    assert!(app.find("processes.row.api-proc").is_none());
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    app.click("room.processes.manage");
    let web_tab = SharedString::from(format!("doc.process.{web}"));
    wait_until(app, |cx| cx.find(web_tab.clone()).is_some());
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}
