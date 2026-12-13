mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::*;
use detached_app::chat;
use detached_app::ui::theme::rail;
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
        label(cx, "room.changes.repo.0").as_deref() == Some("api · 1 file")
            && label(cx, "room.changes.repo.1").as_deref() == Some("web · 1 file")
    });
    app.click("room.changes.repo.0");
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
    app.click("room.changes.repo.1");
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
                repo: api_path.clone(),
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
        cx.find("room.changes.repo.1").is_some()
            && cx.find("room.changes.repo.0").unwrap().selected() == Some(true)
    });
    assert_eq!(
        label(app, "room.changes.repo.0").as_deref(),
        Some("api · 1 file")
    );
    assert!(app.find("room.changes.diff").is_some_and(|e| e.visible()));
    app.click("room.changes.repo.1");
    assert_eq!(
        app.find("room.changes.repo.1").unwrap().selected(),
        Some(true)
    );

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
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::chat_settings::Preset;
    use kernel::session::plan_loop::{self, StepState};

    let mut session = String::new();
    let mut checkout = String::new();
    let app = &mut open_app_with(cx, |sb| {
        checkout = worktree(sb, "api", "topic").display().to_string();
        let repo = detached_core::os::canonical(&sb.path("repos/api")).unwrap();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(
            &sb.state,
            ws,
            "Plan mission",
            std::slice::from_ref(&checkout),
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
    approve_mission_fixture(app, std::slice::from_ref(&plan));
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
    let scope = app.workspace(|w, _| w.scope().id().clone());
    let step = |app: &mut VisualTestContext| {
        app.update(|_, cx| plan_loop::plans(&scope, cx).next().cloned())
    };
    wait_until(app, |app| {
        step(app).is_some_and(|p| p.step.worker.is_some())
    });
    let p = step(app).unwrap();
    let worker = p.step.worker.unwrap();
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
    app.click(room);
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
    app.click("chat.stop");
}

#[gpui_kit::test]
fn the_room_splitters_resize_clamp_persist_per_session_and_reset(cx: &mut TestAppContext) {
    use detached_app::ui::theme::room;
    use gpui_kit::point;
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
    assert!(app.update(|w, cx| detached_app::ui::menu::pick("Copy Relative Path", w, cx)));
    assert_eq!(
        app.read_from_clipboard()
            .and_then(|c| c.text().map(|s| s.to_string()))
            .as_deref(),
        Some("src/item.rs")
    );
    app.update(|w, cx| w.right_click(row, cx));
    assert!(app.update(|w, cx| detached_app::ui::menu::pick("Show Diff", w, cx)));
    wait_until(app, |app| app.find("doc.diff.src/item.rs").is_some());
}
