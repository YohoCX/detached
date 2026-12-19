use std::path::PathBuf;
use std::time::Duration;

use crate::common::*;
use detached_app::chat;
use detached_core::host::{SendAct, WatchAct};
use detached_core::processes::{self, Definition};
use detached_core::sessions;
use gpui_kit::base::test_support::texts;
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
    app.click("room.details.toggle");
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

    // Conductor stays in its header row, never mixed into the Workers section, and hides start buttons.
    wait_until(app, |cx| {
        label(cx, ("room.conductor", 0usize)).is_some_and(|s| s.contains("Working"))
    });
    assert!(app.find("overview.running").is_none());
    assert!(app.find("overview.start").is_none());
    assert!(app.find("room.agent.resources").is_none());

    let hover_conductor = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| w.hover("room.mission", cx));
        settle(cx);
        cx.update(|w, cx| w.hover(("room.conductor", 0usize), cx));
        settle(cx);
        cx.executor().advance_clock(Duration::from_millis(500));
        settle(cx);
        cx.update(|w, cx| w.render_frame(cx));
    };

    wait_until(app, |cx| {
        hover_conductor(cx);
        label(cx, "room.agent.resources").is_some_and(|s| s.contains("Memory "))
    });
    app.executor().advance_clock(Duration::from_secs(3));
    wait_until(app, |cx| {
        hover_conductor(cx);
        label(cx, "room.agent.resources")
            .is_some_and(|s| s.contains("CPU ") && s.contains("Memory "))
    });

    app.click("rail.overview");
    app.click("title.rightRail");
    wait_until(app, |cx| {
        cx.find(("right.turn", 0usize))
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|s| s.contains("CPU ") && s.contains("Memory "))
    });
    app.update(|w, cx| w.hover(("right.turn.open", 0usize), cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text().contains("CPU ")
                && t.text().contains("Memory ")
        }));
    });
    app.update(|w, cx| {
        w.hover(("right.turn", 0usize), cx);
        w.click(("right.stop", 0usize), cx);
    });
    settle(app);
    wait_until(app, |cx| cx.find(("right.turn", 0usize)).is_none());
    app.click(room);
    hover_conductor(app);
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
    app.press("secondary-3");
    let find_row = |app: &mut VisualTestContext, wanted: &str| {
        (0usize..6)
            .map(|i| ("room.changes.row", i))
            .find(|&id| label(app, id).as_deref() == Some(wanted))
    };
    wait_until(app, |cx| {
        find_row(cx, "README.md").is_some() && find_row(cx, "web.txt").is_some()
    });
    let api_row = find_row(app, "README.md").unwrap();
    app.click(api_row);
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
    let web_row = find_row(app, "web.txt").unwrap();
    app.click(web_row);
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
        first.contains(&format!("{:?}", paths[0])) && first.contains(&format!("{:?}", paths[1])),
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
    app.press("secondary-3");
    wait_until(app, |cx| cx.find("room.notes.toggle").is_some());
    app.click("room.notes.toggle");
    wait_until(app, |cx| cx.find(("room.notes.row", 0usize)).is_some());
    app.update(|w, cx| w.hover(("room.notes.row", 0usize), cx));
    settle(app);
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
    app.press("secondary-enter");
    wait_until(app, |cx| prompts(cx).len() == 2);
    assert!(app.find("room.changes").is_none());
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
    assert!(app.find("sessions").is_none());
    assert_eq!(
        app.find("shell.rail").unwrap().bounds().size.width,
        rail::WIDTH
    );
    app.press("secondary-2");
    assert!(app.find("sessions").is_some());
    app.press("secondary-2");
    assert!(app.find("sessions").is_none());
    assert!(app.find("session.explorer").is_some_and(|e| e.visible()));
    assert!(
        app.find("doc.session-overview")
            .is_some_and(|e| e.visible())
    );

    let room_b = app.find("session.room").unwrap().bounds();
    let left = app.find("room.leftCol").unwrap().bounds();
    let board_b = app.find("room.board").unwrap().bounds();
    assert!(left.size.width < room_b.size.width);
    assert!(board_b.left() >= left.right() - px(1.));
    assert!(app.find("room.lenses").is_none());
    assert!(app.find("room.rightCol").is_none());

    app.press("secondary-1");
    assert!(app.find("session.explorer").is_none());
    app.press("secondary-1");
    assert!(app.find("session.explorer").is_some_and(|e| e.visible()));

    app.click("room.details.toggle");
    wait_until(app, |cx| {
        label(cx, ("room.commit", 0usize)).is_some_and(|s| s.contains("Add feature"))
    });
    let commit_subject = app.find(("room.commit.subject", 0usize)).unwrap().bounds();
    let commit_peek = app.find(("room.commit.peek", 0usize)).unwrap();
    assert!(
        !commit_peek.visible(),
        "commit Peek stays hidden until row hover or focus"
    );
    assert!(
        commit_subject.right() > commit_peek.bounds().left(),
        "commit Peek overlays subject without reclaiming width: subject={commit_subject:?} peek={:?}",
        commit_peek.bounds()
    );
    app.update(|w, cx| w.hover(("room.commit", 0usize), cx));
    settle(app);
    assert!(app.find(("room.commit.peek", 0usize)).unwrap().visible());
    assert_eq!(
        app.find(("room.commit.subject", 0usize))
            .unwrap()
            .bounds()
            .size
            .width,
        commit_subject.size.width,
        "hovering commit row must not shrink subject width"
    );
    app.update(|w, cx| w.hover("room.commits.head", cx));
    settle(app);
    assert!(!app.find(("room.commit.peek", 0usize)).unwrap().visible());
    let mut visited = Vec::new();
    while !app.find(("room.commit.peek", 0usize)).unwrap().visible() {
        let focus = app.update(|w, cx| w.focused(cx));
        assert!(
            !visited.contains(&focus),
            "Tab must reveal room.commit.peek without hover"
        );
        visited.push(focus);
        app.press("tab");
    }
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
        cx.find("room.changes").is_some_and(|e| e.visible())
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
    app.click("room.details.toggle");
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
    assert!(!painted_contains(
        app,
        "\nPlan 4264f9d9 passed at 76e9dc40."
    ));
    app.update(|w, cx| w.hover(("room.group.msg", 0usize), cx));
    settle(app);
    app.executor().advance_clock(Duration::from_millis(500));
    settle(app);
    assert!(
        painted_contains(app, "\nPlan 4264f9d9 passed at 76e9dc40."),
        "group message tooltip carries the full message text"
    );
}

#[gpui_kit::test]
fn room_screens_open_by_chords_leader_and_count_chips_and_switch_without_back(
    cx: &mut TestAppContext,
) {
    let mut session_id = String::new();
    let mut api_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        write(&api, [("notes.md", "# Plan\n\nDetails.\n")]);
        write(&web, [("web.txt", "changed\n")]);
        claude(sb, &detached_core::testutil::claude::fake());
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
        api_path = api.display().to_string();
        session_id = sessions::adopt(
            &sb.state,
            &ws,
            "Checkout",
            &[api_path.clone(), web.display().to_string()],
        )
        .unwrap()
        .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    assert!(app.find("room.lenses").is_none());
    assert!(app.find("room.rightCol").is_none());
    assert!(
        app.find("overview.repositories")
            .is_some_and(|e| e.visible())
    );
    wait_until(app, |cx| {
        cx.find("room.chip.changes").is_some_and(|e| {
            e.label().is_some_and(|l| l.contains("2 changed"))
                && e.description().is_some_and(|d| d.contains('3'))
        })
    });
    assert!(
        app.find("room.chip.preview")
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.contains('4'))
    );
    assert!(
        app.find("room.chip.council")
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.contains('5'))
    );
    assert!(
        app.find("room.chip.ci")
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.contains('I'))
    );
    assert!(
        app.find("room.chip.processes")
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.contains('6'))
    );
    // Without inline chord badges, all 5 room chips fit on one row at a narrow width where inline
    // chords would wrap, while hover tooltips still carry the chord.
    app.simulate_resize(size(px(500.), px(900.)));
    let chip_y = app.find("room.chip.changes").unwrap().bounds().center().y;
    for chip in [
        "room.chip.preview",
        "room.chip.council",
        "room.chip.ci",
        "room.chip.processes",
    ] {
        assert_eq!(
            app.find(chip).unwrap().bounds().center().y,
            chip_y,
            "{chip}"
        );
    }
    app.simulate_resize(size(px(1400.), px(900.)));
    let changes_chord = app.update(|_, cx| detached_app::keymap::chord_for("panel.changes", cx));
    assert!(!changes_chord.is_empty());
    app.update(|w, cx| w.hover("room.chip.changes", cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    assert!(
        app.update(|w, cx| {
            w.render_frame(cx);
            gpui_kit::base::test_support::texts(w).into_iter().any(|t| {
                t.visible()
                    && t.path().contains(&"tooltip-popup".into())
                    && t.text().contains("2 changed")
                    && t.text().contains(&changes_chord)
            })
        }),
        "room.chip.changes tooltip carries the chord"
    );

    // Each count chip opens its corresponding screen.
    for (chip, screen_id) in [
        ("room.chip.changes", "room.changes"),
        ("room.chip.preview", "room.preview"),
        ("room.chip.council", "room.council"),
        ("room.chip.ci", "room.ci"),
        ("room.chip.processes", "room.processes"),
    ] {
        app.click(chip);
        assert!(
            app.find(screen_id).is_some_and(|e| e.visible()),
            "{chip} must open {screen_id}"
        );
        app.press("escape");
        assert!(app.find(screen_id).is_none());
    }

    // Mod+3 opens Changes; j moves to the second file; Enter opens the diff tab.
    app.press("secondary-3");
    wait_until(app, |cx| {
        cx.find("room.changes").is_some()
            && cx.find(("room.changes.row", 1usize)).is_some()
            && cx.find("room.changes.diff").is_some()
    });
    assert_eq!(
        app.find(("room.changes.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    let second_file = label(app, ("room.changes.row", 1usize)).unwrap();
    app.press("j");
    assert_eq!(
        app.find(("room.changes.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    app.press("enter");
    assert!(app.find("room.changes").is_none());
    let expected_tab = SharedString::from(format!("doc.diff.{second_file}"));
    wait_until(app, |cx| cx.find(expected_tab.clone()).is_some());

    // Inside Changes, Mod+5 replaces with Council and Mod+I replaces with CI, with no Back.
    app.click("doc.session-overview");
    app.press("secondary-3");
    wait_until(app, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source").into_iter().any(|e| {
                e.label()
                    .is_some_and(|l| l.contains("Plan") || l.contains("changed"))
            })
        })
    });
    app.press("secondary-5");
    assert!(app.find("room.changes").is_none());
    assert!(app.find("room.council").is_some_and(|e| e.visible()));
    assert!(
        app.find("overlay.back").is_none(),
        "switching room siblings must not push Back history"
    );

    app.press("secondary-i");
    assert!(app.find("room.council").is_none());
    assert!(app.find("room.ci").is_some_and(|e| e.visible()));
    assert!(app.find("overlay.back").is_none());

    // Mod+4 switches to Preview with no Back; Shift+Enter opens the source file.
    app.press("secondary-4");
    assert!(app.find("room.ci").is_none());
    assert!(app.find("overlay.back").is_none());
    wait_until(app, |cx| cx.find("room.preview.markdown").is_some());
    app.press("shift-enter");
    assert!(app.find("room.preview").is_none());
    wait_until(app, |cx| cx.find("doc.file.notes.md").is_some());

    // Mod+6 opens Processes & Files; s starts and stops the process; l opens its log.
    app.click("doc.session-overview");
    app.press("secondary-6");
    wait_until(app, |cx| {
        label(cx, ("room.processes.row", 0usize)).as_deref() == Some("serve")
    });
    app.press("s");
    wait_until(app, |cx| {
        cx.update(|_, cx| proc::get(cx, &api_path, "serve").is_some_and(|p| p.read(cx).running()))
    });
    assert!(label(app, "room.chip.processes").is_some_and(|l| l.contains("1 running")));
    app.press("s");
    wait_until(app, |cx| {
        cx.update(|_, cx| proc::get(cx, &api_path, "serve").is_some_and(|p| !p.read(cx).running()))
    });
    app.press("tab");
    wait_until(app, |cx| cx.find(("room.processes.row", 0usize)).is_some());
    assert!(app.find("room.processes.key.s").is_none());
    assert!(app.find("room.processes.key.l").is_none());
    app.press("l");
    assert!(app.find("room.processes").is_some());
    assert_eq!(
        app.update(|w, _| w.find("room.processes.filter").value().map(str::to_string)),
        Some("l".into())
    );
    app.press("backspace");
    app.press("s");
    assert_eq!(
        app.update(|w, _| w.find("room.processes.filter").value().map(str::to_string)),
        Some("s".into())
    );
    app.press("backspace");
    app.press("shift-tab");
    assert!(app.find("room.processes.key.s").is_some());
    assert!(app.find("room.processes.key.l").is_some());
    app.press("l");
    assert!(app.find("room.processes").is_none());
    let proc_tab = SharedString::from(format!("doc.process.{api_path}"));
    wait_until(app, |cx| cx.find(proc_tab.clone()).is_some());

    // Leader chords C, V, K, I, X open each room screen.
    app.click("doc.session-overview");
    for (letter, screen_id) in [
        ("c", "room.changes"),
        ("v", "room.preview"),
        ("k", "room.council"),
        ("i", "room.ci"),
        ("x", "room.processes"),
    ] {
        app.press("secondary-shift-space");
        app.press(letter);
        assert!(
            app.find(screen_id).is_some_and(|e| e.visible()),
            "Leader {letter} must open {screen_id}"
        );
    }
    app.press("escape");
    assert!(app.find("room.processes").is_none());
}

#[gpui_kit::test]
fn changes_screen_draft_keeps_editor_keys_restores_focus_and_clears_empty_detail(
    cx: &mut TestAppContext,
) {
    let mut session_id = String::new();
    let mut api_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        write(&api, [("a.txt", "alpha\n"), ("b.txt", "beta\n")]);
        claude(sb, &detached_core::testutil::claude::fake());
        api_path = api.display().to_string();
        session_id = sessions::adopt(
            &sb.state,
            &ws,
            "DraftKeys",
            &[api_path.clone(), web.display().to_string()],
        )
        .unwrap()
        .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.press("secondary-3");
    let has_alpha = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source")
                .into_iter()
                .any(|e| e.label() == Some("alpha"))
        })
    };
    wait_until(app, |cx| {
        cx.find(("room.changes.row", 1usize)).is_some()
            && cx.find("room.changes.diff").is_some()
            && has_alpha(cx)
    });

    // Empty section clears the stale diff; returning to All restores it.
    app.click(("room.changes.section", 2usize));
    wait_until(app, |cx| cx.find("room.changes.diff").is_none());
    assert!(app.find("overview.changeNote").is_some());
    app.click(("room.changes.section", 0usize));
    wait_until(app, |cx| cx.find("room.changes.diff").is_some());

    // Open a diff note draft and verify shift-enter stays out of screen OpenTab.
    app.update(|w, cx| w.within(("new", 0usize)).click(("line", 0usize), cx));
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Check alpha");
    app.press("shift-enter");
    assert!(app.find("room.changes").is_some());
    assert!(app.find("room.notes.input").is_some());
    assert!(app.find("doc.changes").is_none());
    assert_eq!(
        app.find(("room.changes.row", 0usize)).unwrap().selected(),
        Some(true)
    );

    // Mod+Enter saves the note and restores focus so a second Mod+Enter sends immediately.
    app.press("secondary-enter");
    wait_until(app, |cx| cx.find("room.notes.input").is_none());
    assert_eq!(
        label(app, "room.notes.toggle").as_deref(),
        Some("1 Diff Note queued")
    );
    app.press("secondary-enter");
    wait_until(app, |cx| cx.find("room.changes").is_none());
    let Some(Doc::Chat { repo, n }) = app.workspace(|w, _| w.shown().cloned()) else {
        panic!("Expected session chat after second Mod+Enter");
    };
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&repo, n, cx).is_some_and(|c| {
                c.read(cx)
                    .feed(cx)
                    .any(|(_, item)| matches!(item, Item::User(t) if t.contains("Check alpha")))
            })
        })
    });

    // Tab in the note draft does not switch sections; Cancel restores focus so Escape closes.
    app.click("doc.session-overview");
    app.press("secondary-3");
    wait_until(app, has_alpha);
    app.update(|w, cx| w.within(("new", 0usize)).click(("line", 0usize), cx));
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Second note");
    app.press("tab");
    assert_eq!(
        app.find(("room.changes.section", 0usize))
            .unwrap()
            .selected(),
        Some(true)
    );
    app.click("room.notes.cancel");
    wait_until(app, |cx| cx.find("room.notes.input").is_none());
    app.press("escape");
    assert!(app.find("room.changes").is_none());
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
    assert!(app.find("room.chatOnly").is_none());

    app.click("title.chatOnly");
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
    assert!(app.find("shell.rail").is_some_and(|e| e.visible()));
    assert!(app.find("chat.only").is_none());

    app.press("secondary-shift-m");
    assert!(app.find("chat.only").is_some_and(|e| e.visible()));
    assert!(app.find("shell.rail").is_none());
    app.press("secondary-shift-m");
    assert!(app.find("session.overview").is_some_and(|e| e.visible()));
    assert!(app.find("shell.rail").is_some_and(|e| e.visible()));
    assert!(app.find("chat.only").is_none());
}

// Fails on Windows CI: see TECHDEBT.
#[cfg(unix)]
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
    app.press("secondary-3");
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
    std::fs::write(api.join("edit.txt"), "first edit\n").unwrap();
    wait_watched(app, |cx| {
        label(cx, ("room.changes.row", 0usize)).as_deref() == Some("edit.txt")
    });
    wait_watched(app, |cx| has_line(cx, "first edit"));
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
    app.press("secondary-3");
    let find_row = |app: &mut VisualTestContext, wanted: &str| {
        (0usize..6)
            .map(|i| ("room.changes.row", i))
            .find(|&id| label(app, id).as_deref() == Some(wanted))
    };
    wait_until(app, |app| {
        find_row(app, "committed.txt").is_some()
            && label(app, "room.note.body").as_deref() == Some("A note saved before commit")
    });
    assert!(app.find("overview.changeNote").is_none());
    let lines = SharedString::from(format!("overview.lines.{repo}/committed.txt"));
    wait_until(app, |app| {
        label(app, lines.clone()).as_deref() == Some("1 addition, 0 deletions")
    });

    write(&tree, [("untracked.txt", "local line\n")]);
    app.update(|_, cx| kernel::invalidate::status(cx, &repo).detach());
    wait_until(app, |app| find_row(app, "untracked.txt").is_some());
    assert!(find_row(app, "committed.txt").is_some());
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
    app.click("sessions.fold");
    assert!(app.find("tasks.progress").is_none());
    assert!(app.find("tasks.add").is_none());
    app.update(|w, cx| w.hover("tasks.header", cx));
    app.click("tasks.addToggle");
    wait_until(app, |app| app.find("tasks.add").is_some());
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
    if app.find("sessions").is_none() {
        app.click("sessions.fold");
    }
    app.click(SharedString::from(format!("sessions.expand.{session}")));
    assert!(
        app.find(SharedString::from(format!(
            "sessions.chat.{session}.{worker}"
        )))
        .is_none()
    );
    assert_eq!(
        label(app, "chat.workers.open").as_deref(),
        Some("Workers 5")
    );
    app.click("chat.workers.open");
    let worker_card = SharedString::from(format!("room.board.card.{worker}"));
    wait_until(app, |app| {
        app.find("room.board").is_some()
            && app.find(worker_card.clone()).is_some()
            && app.find("room.board.card.planned:0").is_some()
    });
    assert!(app.find("chat.workers").is_none(), "Workers drawer is gone");
    assert_eq!(
        app.find(worker_card.clone()).and_then(|e| e.selected()),
        Some(true),
        "Workers button focuses the worker card on the board"
    );
    app.press("enter");
    wait_until(app, |app| {
        app.workspace(|w, _| w.shown().cloned()) != conductor
            && app.workspace(|w, _| w.shown().cloned()) != Some(Doc::SessionOverview)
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
fn room_screens_work_on_main_checkouts_for_the_focused_repo(cx: &mut TestAppContext) {
    let mut api = String::new();
    let mut web = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let a = repo(sb, "api");
        let w = repo(sb, "web");
        write(&a, [("api.txt", "api dirty\n"), ("api.md", "# API\n")]);
        write(&w, [("web.txt", "web dirty\n"), ("web.md", "# Web\n")]);
        processes::save(
            &sb.state,
            &a,
            &Definition {
                name: "api-dev".into(),
                command: sleep_command(),
                ..Default::default()
            },
        )
        .unwrap();
        processes::save(
            &sb.state,
            &w,
            &Definition {
                name: "web-dev".into(),
                command: sleep_command(),
                ..Default::default()
            },
        )
        .unwrap();
        api = detached_core::os::canonical(&a)
            .unwrap()
            .display()
            .to_string();
        web = detached_core::os::canonical(&w)
            .unwrap()
            .display()
            .to_string();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("sessions.row.main");
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    app.press("secondary-3");
    wait_until(app, |cx| {
        (0usize..4).any(|i| label(cx, ("room.changes.row", i)).as_deref() == Some("api.txt"))
    });
    assert!(
        (0usize..4).all(|i| label(app, ("room.changes.row", i)).as_deref() != Some("web.txt")),
        "Main checkouts Changes screen must scope to the focused repo"
    );

    app.press("secondary-4");
    wait_until(app, |cx| {
        label(cx, ("room.preview.row", 0usize)).as_deref() == Some("api.md")
    });

    app.press("secondary-6");
    wait_until(app, |cx| {
        label(cx, ("room.processes.row", 0usize)).as_deref() == Some("api-dev")
    });
    app.press("escape");

    // Switching the focused repo updates what Main checkouts room screens show.
    app.workspace(|w, cx| w.set_current(Some(web), cx));
    settle(app);
    app.press("secondary-3");
    wait_until(app, |cx| {
        (0usize..4).any(|i| label(cx, ("room.changes.row", i)).as_deref() == Some("web.txt"))
    });
    assert!((0usize..4).all(|i| label(app, ("room.changes.row", i)).as_deref() != Some("api.txt")));
    app.press("secondary-6");
    wait_until(app, |cx| {
        label(cx, ("room.processes.row", 0usize)).as_deref() == Some("web-dev")
    });
    app.press("escape");
}

#[gpui_kit::test]
fn changes_screen_arrows_keep_the_selected_file_in_view(cx: &mut TestAppContext) {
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
    app.click(SharedString::from(format!("sessions.row.{session}")));
    app.press("secondary-3");
    wait_until(app, |app| app.find(("room.changes.row", 0usize)).is_some());
    for _ in 0..29 {
        app.press("down");
    }
    wait_until(app, |app| {
        app.find(("room.changes.row", 29usize))
            .is_some_and(|e| e.selected() == Some(true) && e.visible())
    });
    for _ in 0..29 {
        app.press("up");
    }
    wait_until(app, |app| {
        app.find(("room.changes.row", 0usize))
            .is_some_and(|e| e.selected() == Some(true) && e.visible())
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
    app.click(SharedString::from(format!("sessions.row.{session}")));
    app.press("secondary-3");
    wait_until(app, |app| app.find(("room.changes.row", 0usize)).is_some());
    app.update(|w, cx| w.right_click(("room.changes.row", 0usize), cx));
    assert!(app.update(|w, cx| ui::menu::pick("Copy Relative Path", w, cx)));
    assert_eq!(
        app.read_from_clipboard()
            .and_then(|c| c.text().map(|s| s.to_string()))
            .as_deref(),
        Some("src/item.rs")
    );
    app.press("shift-f10");
    assert!(app.update(|w, cx| ui::menu::pick("Show Diff", w, cx)));
    wait_until(app, |app| app.find("doc.diff.src/item.rs").is_some());
}

#[gpui_kit::test]
fn session_room_bounds_long_text_and_keeps_controls_stable_when_narrow(cx: &mut TestAppContext) {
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
    wait_until_or(
        app,
        |cx| cx.find("room.leftCol").is_some(),
        |cx| {
            format!(
                "session={}, leftCol={}",
                cx.workspace(|w, _| w.session_id().to_string()),
                cx.find("room.leftCol").is_some()
            )
        },
    );
    app.simulate_resize(size(px(880.), px(820.)));
    settle(app);

    let room_bounds = app.find("session.room").unwrap().bounds();
    for chip in [
        "room.chip.changes",
        "room.chip.preview",
        "room.chip.council",
        "room.chip.ci",
        "room.chip.processes",
    ] {
        let b = app.find(chip).unwrap().bounds();
        assert!(
            b.right() <= room_bounds.right() + px(1.),
            "{chip} stays inside room: chip={b:?} room={room_bounds:?}"
        );
    }

    app.click("room.details.toggle");
    let left_col = app.find("room.leftCol").unwrap().bounds();
    wait_until_or(
        app,
        |cx| cx.find(("room.commit.peek", 0usize)).is_some(),
        |cx| format!("commit0={:?}", label(cx, ("room.commit.subject", 0usize))),
    );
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
    wait_until_or(
        app,
        |cx| {
            cx.update(|_, cx| {
                chat::find(&paths[0], 0, cx)
                    .is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
            })
        },
        |cx| {
            format!(
                "chat_state={:?}",
                cx.update(|_, cx| chat::find(&paths[0], 0, cx).map(|c| c.read(cx).state(cx)))
            )
        },
    );
    let reveal_in_left = |cx: &mut VisualTestContext, id: ElementId| {
        wait_until_or(
            cx,
            |cx| cx.find(id.clone()).is_some(),
            |_| format!("missing {id:?} in room.left"),
        );
        let bounds = cx.find(id.clone()).unwrap().bounds();
        let body = cx.find("room.left").unwrap().bounds();
        if !body.contains(&bounds.center()) {
            let scroll = body.center().y - bounds.center().y;
            cx.update(|w, cx| {
                w.scroll(
                    "room.left",
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), scroll)),
                    cx,
                );
            });
        }
        wait_until_or(
            cx,
            |cx| {
                cx.find(id.clone())
                    .is_some_and(|e| e.visible() && body.contains(&e.bounds().center()))
            },
            |cx| {
                format!(
                    "id={id:?}, bounds={:?}, body={body:?}",
                    cx.find(id.clone()).map(|e| (e.visible(), e.bounds()))
                )
            },
        );
    };

    app.click("doc.session-overview");
    reveal_in_left(app, ("room.chat.turns", 0usize).into());
    app.click(("room.chat.turns", 0usize));
    wait_until_or(
        app,
        |cx| cx.find(("room.turn.snapshot", 0usize)).is_some(),
        |cx| {
            format!(
                "snapshot0={}",
                cx.find(("room.turn.snapshot", 0usize)).is_some()
            )
        },
    );
    reveal_in_left(app, ("room.turn.restore", 0usize).into());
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
    wait_until_or(
        app,
        |cx| cx.find(("room.turn.plan", 0usize)).is_some(),
        |cx| format!("plan0={}", cx.find(("room.turn.plan", 0usize)).is_some()),
    );
    let diff_planned = app.find(("room.turn.diff", 0usize)).unwrap().bounds();
    assert!(
        (diff_before.left() - diff_planned.left()).abs() <= px(1.),
        "Turn diff must not shift during Planned: before={diff_before:?} planned={diff_planned:?}"
    );
    app.click(("room.turn.confirm", 0usize));
    wait_until_or(
        app,
        |cx| cx.find(("room.turn.plan", 0usize)).is_none(),
        |cx| format!("plan0={}", cx.find(("room.turn.plan", 0usize)).is_some()),
    );
    let diff_done = app.find(("room.turn.diff", 0usize)).unwrap().bounds();
    assert!(
        (diff_before.left() - diff_done.left()).abs() <= px(1.),
        "Turn diff must not shift after Done: before={diff_before:?} done={diff_done:?}"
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
    wait_until_or(
        app,
        |cx| {
            cx.update(|_, cx| {
                proc::get(cx, &paths[0], proc_name).is_some_and(|p| p.read(cx).running())
            })
        },
        |cx| {
            format!(
                "proc_running={:?}",
                cx.update(|_, cx| proc::get(cx, &paths[0], proc_name).map(|p| p.read(cx).running()))
            )
        },
    );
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
    wait_until_or(
        app,
        |cx| cx.find(("room.watch", 0usize)).is_some(),
        |cx| format!("watch0={:?}", label(cx, ("room.watch", 0usize))),
    );
    let watch = app.find(("room.watch", 0usize)).unwrap().bounds();
    let left_col = app.find("room.leftCol").unwrap().bounds();
    assert!(
        watch.right() <= left_col.right() + px(1.) && watch.size.height <= room::chip() + px(1.),
        "watch chip bounded: watch={watch:?} left={left_col:?}"
    );
    app.update(|_, cx| proc::stop(cx, &paths[0], proc_name, false).detach());
    wait_until_or(
        app,
        |cx| {
            cx.update(|_, cx| {
                proc::get(cx, &paths[0], proc_name).is_some_and(|p| !p.read(cx).running())
            })
        },
        |cx| {
            format!(
                "proc_running={:?}",
                cx.update(|_, cx| proc::get(cx, &paths[0], proc_name).map(|p| p.read(cx).running()))
            )
        },
    );

    wait_until_or(
        app,
        |cx| cx.find("overview.repositories").is_some(),
        |cx| format!("repositories={:?}", label(cx, "overview.repositories")),
    );
    let repo_line = app.find("overview.repositories").unwrap().bounds();
    assert!(
        repo_line.right() <= left_col.right() + px(1.)
            && repo_line.size.height <= room::row() + px(2.),
        "compact repo line stays single line: repo={repo_line:?} left={left_col:?}"
    );
    assert!(app.find(("overview.repo", 0usize)).is_none());

    // Notes chooser inside the Changes screen stays capped and keeps Send button width stable.
    app.press("secondary-3");
    let changes_state = |cx: &mut VisualTestContext| {
        let rows: Vec<_> = (0usize..8)
            .filter_map(|i| {
                cx.find(("room.changes.row", i))
                    .map(|e| (i, e.label().map(str::to_owned), e.selected()))
            })
            .collect();
        let sources: Vec<_> = cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source")
                .into_iter()
                .filter_map(|e| e.label().map(str::to_owned))
                .collect()
        });
        format!(
            "screen={}, rows={rows:?}, path={:?}, pending={:?}, note={:?}, unavail={:?}, sources={sources:?}, add={}, notes_input={}, choose={}",
            cx.find("room.changes").is_some(),
            label(cx, "room.changes.path"),
            label(cx, "overview.changePending"),
            label(cx, "overview.changeNote"),
            label(cx, "overview.changeUnavailable"),
            cx.find("diff.add").is_some(),
            cx.find("room.notes.input").is_some(),
            cx.find("room.notes.choose").is_some(),
        )
    };
    let row_named = |cx: &mut VisualTestContext, name: &str| {
        (0usize..8)
            .map(|i| ("room.changes.row", i))
            .find(|&id| label(cx, id).as_deref() == Some(name))
    };
    // Wait until both repos' rows have landed so beta's row index is stable before selecting it.
    wait_until_or(
        app,
        |cx| {
            cx.find("room.changes").is_some()
                && row_named(cx, "feature.txt").is_some()
                && row_named(cx, "beta.txt").is_some()
        },
        changes_state,
    );
    wait_until_or(
        app,
        |cx| {
            if let Some(row) = row_named(cx, "beta.txt")
                && cx.find(row).and_then(|e| e.selected()) != Some(true)
            {
                cx.click(row);
            }
            cx.update(|w, cx| {
                w.render_frame(cx);
                w.find_all("source")
                    .into_iter()
                    .any(|e| e.label() == Some("beta changed"))
            })
        },
        changes_state,
    );
    // Hover again each poll: the diff can lay out anew after a hover and drop it.
    wait_until_or(
        app,
        |cx| {
            cx.update(|w, cx| {
                w.render_frame(cx);
                let new: ElementId = ("new", 0usize).into();
                let shown = w
                    .find_all("source")
                    .into_iter()
                    .any(|e| e.path().contains(&new));
                if shown {
                    w.within(("new", 0usize)).hover("source", cx);
                }
            });
            cx.find("diff.add").is_some()
        },
        changes_state,
    );
    // A click that lands while the diff lays out anew is lost; click again until the note opens.
    wait_until_or(
        app,
        |cx| {
            if cx.find("room.notes.input").is_some() {
                return true;
            }
            if cx.find("diff.add").is_some() {
                cx.click("diff.add");
            }
            false
        },
        changes_state,
    );
    app.input("Check narrow note controls.");
    app.click("room.notes.save");
    wait_until_or(
        app,
        |cx| cx.find("room.notes.choose").is_some(),
        changes_state,
    );
    let send_before = app.find("room.notes.send").unwrap().bounds();
    app.click("room.notes.choose");
    wait_until_or(
        app,
        |cx| cx.find(("menu.item", 1usize)).is_some(),
        |cx| {
            let items: Vec<_> = (0usize..4)
                .filter_map(|i| label(cx, ("menu.item", i)))
                .collect();
            format!("menu_items={items:?}")
        },
    );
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
}

#[gpui_kit::test]
fn failed_chat_row_truncates_long_title_and_keeps_actions_inside_narrow_room(
    cx: &mut TestAppContext,
) {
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
    app.simulate_resize(size(px(640.), px(820.)));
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
    wait_until(app, |cx| {
        cx.find("room.chip.council").is_some() && cx.find("room.chip.ci").is_some()
    });
    let api = wts[0].clone();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    // Mod+I opens CI; both session repos appear grouped with their pipelines; Enter opens a job log.
    app.press("secondary-i");
    assert!(app.find("room.ci").is_some_and(|e| e.visible()));
    wait_until(app, |cx| {
        (0usize..8).any(|i| label(cx, ("room.ci.row", i)).is_some_and(|l| l.contains("#100")))
            && (0usize..8)
                .any(|i| label(cx, ("room.ci.row", i)).is_some_and(|l| l.contains("#200")))
    });
    wait_until(app, |cx| {
        cx.find(("room.ci.job", 101u64)).is_some() || cx.find(("room.ci.job", 201u64)).is_some()
    });
    app.press("enter");
    assert!(app.find("room.ci").is_none());
    wait_until(app, |cx| {
        cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Job { .. })))
    });

    // Mod+5 opens Council; r opens Council tab even with zero open findings.
    app.press("secondary-5");
    assert!(app.find("room.council").is_some_and(|e| e.visible()));
    app.press("r");
    assert!(app.find("room.council").is_none());
    wait_until(app, |cx| on_screen(cx, "tab.council"));

    // Dispatching `pipeline.run` opens the dock Pipelines tab with the run form.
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
    wait_until(app, |cx| cx.find("overview.repositories").is_some());
    let api = wts[0].clone();
    let web = wts[1].clone();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    let web_idx = app.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.path == web)
            .unwrap()
    });
    assert!(app.find(("overview.repo.createMr", web_idx)).is_none());

    // Creating an MR for web does not mutate Workspace::current().
    let web_target = web.clone();
    app.update(|w, cx| detached_app::forge::create_mr_for(web_target, w, cx));
    wait_until(app, |cx| {
        label(cx, "mr.from").as_deref() == Some("owner/app:topic into owner/app")
            && ready(cx, "mr.submit")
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

    app.press("secondary-3");
    let pick_section = |app: &mut VisualTestContext, name: &str| {
        let sec = (0usize..6)
            .map(|i| ("room.changes.section", i))
            .find(|&id| label(app, id).as_deref() == Some(name))
            .expect("repo section tab");
        app.click(sec);
    };

    wait_until(app, |cx| {
        label(cx, "room.base").as_deref() == Some("origin/HEAD → worktree")
    });
    pick_section(app, "web");
    wait_until(app, |cx| {
        label(cx, ("room.changes.row", 0usize)).as_deref() == Some("web.txt")
            && label(cx, "room.base").is_some_and(|b| b.contains("release"))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // Mod+6 replaces Changes with Processes & Files (no Back) and lists both repos' processes.
    app.press("secondary-6");
    assert!(app.find("overlay.back").is_none());
    wait_until(app, |cx| {
        (0usize..4).any(|i| label(cx, ("room.processes.row", i)).as_deref() == Some("api-proc"))
            && (0usize..4)
                .any(|i| label(cx, ("room.processes.row", i)).as_deref() == Some("web-proc"))
    });
    let web_row = (0usize..4)
        .map(|i| ("room.processes.row", i))
        .find(|&id| label(app, id).as_deref() == Some("web-proc"))
        .unwrap();
    app.click(web_row);
    app.press("shift-enter");
    let web_tab = SharedString::from(format!("doc.process.{web}"));
    wait_until(app, |cx| cx.find(web_tab.clone()).is_some());
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn conductor_board_keys_mod7_planned_done_cap_and_narrow_stacking(cx: &mut TestAppContext) {
    use detached_app::chat::board::{self, Lane};
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::chat_settings::Preset;
    use kernel::workset::{self, MissionStage};

    let mut session = String::new();
    let mut api = String::new();
    let mut web = String::new();
    let app = &mut open_app_with(cx, |sb| {
        api = worktree(sb, "api", "topic").display().to_string();
        web = worktree(sb, "web", "topic").display().to_string();
        let api_repo = detached_core::os::canonical(&sb.path("repos/api")).unwrap();
        let web_repo = detached_core::os::canonical(&sb.path("repos/web")).unwrap();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, ws, "Board mission", &[api.clone(), web.clone()])
            .unwrap()
            .id;
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .change_block(adapters::BLOCK, |cfg: &mut adapters::Config| {
                cfg.council = CouncilStart::Free
            })
            .unwrap();
        Preset::save(&sb.state, |p| p.choices("claude").mode = Some("ask".into())).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, api_repo.to_str().unwrap()).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, web_repo.to_str().unwrap()).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    let scope = app.workspace(|w, _| w.scope().id().clone());

    let planned =
        serde_json::json!({"action":"work","args":{"repo":web,"brief":"Planned migration"}});
    let working = serde_json::json!({"action":"work","args":{"repo":api,"brief":"fake: wait board-work; say Done"}});
    let waiting = serde_json::json!({"action":"work","args":{"repo":web,"brief":"fake: question"}});
    approve_mission_fixture(app, &[planned, working.clone(), waiting.clone()]);
    app.update(|_, cx| {
        let scope_handle = kernel::workspace::Workspace::get(cx).scope().clone();
        workset::mission(cx, scope_handle, &session).update(cx, |r, cx| r.refresh(cx));
    });

    wait_until(app, |app| {
        app.update(|_, cx| {
            workset::mission_view(cx, &scope, &session)
                .is_some_and(|m| matches!(m.stage, MissionStage::Approved(_)))
        })
    });
    wait_until(app, |app| app.find("room.board.card.planned:0").is_some());
    assert_eq!(label(app, "room.mission.stage").as_deref(), Some("r1 ✓"));
    assert_eq!(
        app.find("room.details.toggle").and_then(|e| e.expanded()),
        Some(false)
    );

    // Dispatch a working worker and a waiting worker from the conductor chat.
    app.click("room.prompt.input");
    app.input(&format!(
        "act {}",
        working.to_string().replace(';', r"\u003b")
    ));
    app.click("room.prompt.send");
    let conductor_doc = app.workspace(|w, _| w.shown().cloned());
    let conductor_chat = app.update(|_, cx| match conductor_doc.as_ref() {
        Some(Doc::Chat { repo, n }) => chat::find(repo, *n, cx).unwrap(),
        other => panic!("expected conductor chat, got {other:?}"),
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .any(|c| c.lane == Lane::Working)
                && !conductor_chat.read(cx).busy(cx)
        })
    });
    let working_key = app.update(|_, cx| {
        board::cards(&scope, &session, cx)
            .into_iter()
            .find(|c| c.lane == Lane::Working)
            .unwrap()
            .key
    });
    let sent =
        app.update(|_, cx| conductor_chat.update(cx, |c, cx| c.send(format!("act {waiting}"), cx)));
    assert!(sent);
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .any(|c| c.lane == Lane::NeedsYou && c.ask.as_deref() == Some("Which one?"))
        })
    });
    let waiting_key = app.update(|_, cx| {
        board::cards(&scope, &session, cx)
            .into_iter()
            .find(|c| c.lane == Lane::NeedsYou)
            .unwrap()
            .key
    });

    // Seed 9 Done reports (one with a very long id) to verify the 6-card cap, `o`, and >8 inbox count.
    let conv_id = app.update(|_, cx| {
        conductor_chat
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_string()
    });
    let long_worker = "z-done-worker-with-an-extremely-long-identifier-that-clamps-to-two-lines-inside-the-board-0123456789";
    for idx in 0..8 {
        let id = format!("a-done-{idx}");
        let body = format!("Report body {idx}");
        let task = app.update(|_, cx| kernel::inbox::report(cx, &id, &conv_id, body));
        app.foreground_executor().block_test(task).unwrap();
    }
    let long_task = app.update(|_, cx| {
        kernel::inbox::report(cx, long_worker, &conv_id, "Long worker report body".into())
    });
    app.foreground_executor().block_test(long_task).unwrap();

    // Mod+7 from the conductor chat opens the room and focuses the board.
    app.press("secondary-7");
    let working_id = SharedString::from(format!("room.board.card.{working_key}"));
    let waiting_id = SharedString::from(format!("room.board.card.{waiting_key}"));
    let long_id = SharedString::from(format!("room.board.card.{long_worker}"));
    wait_until(app, |app| {
        app.find("room.board").is_some()
            && app.find("room.board.card.planned:0").is_some()
            && app.find(working_id.clone()).is_some()
            && app.find(waiting_id.clone()).is_some()
            && app.find("room.board.done.more").is_some()
            && app.find("room.conductor.lastReport").is_some()
    });
    assert!(
        label(app, "room.conductor.counts").is_some_and(|l| l.contains("Inbox 9")),
        "inbox count reflects total messages before display cap: {:?}",
        label(app, "room.conductor.counts")
    );
    assert!(
        app.find(long_id.clone()).is_none(),
        "7th Done card is hidden until expanded"
    );

    // `o` expands Done to show all 7 cards.
    app.press("o");
    wait_until(app, |app| app.find(long_id.clone()).is_some());

    // Selected starts on the conductor's first card in Needs you; `a` opens Ask sheet for it.
    assert_eq!(
        app.find(waiting_id.clone()).and_then(|e| e.selected()),
        Some(true)
    );
    app.press("a");
    wait_until(app, |app| app.find("ask.sheet").is_some());
    app.press("escape");
    wait_until(app, |app| app.find("ask.sheet").is_none());

    // `l` moves right to Done; `j`/`k`/`g`/`G` move between Done cards; `Space` opens Quick Look.
    app.press("l");
    assert_eq!(
        app.find("room.board.card.a-done-0")
            .and_then(|e| e.selected()),
        Some(true)
    );
    app.press("j");
    assert_eq!(
        app.find("room.board.card.a-done-1")
            .and_then(|e| e.selected()),
        Some(true)
    );
    app.press("k");
    assert_eq!(
        app.find("room.board.card.a-done-0")
            .and_then(|e| e.selected()),
        Some(true)
    );
    app.press("shift-g");
    assert_eq!(
        app.find(long_id.clone()).and_then(|e| e.selected()),
        Some(true)
    );
    app.press("space");
    wait_until(app, |app| app.find("ql.peek").is_some());
    app.press("escape");
    wait_until(app, |app| app.find("ql.peek").is_none());
    app.press("g");
    assert_eq!(
        app.find("room.board.card.a-done-0")
            .and_then(|e| e.selected()),
        Some(true)
    );

    // `h` twice moves Done -> Needs you -> Working; `Enter` opens the worker's conversation.
    app.press("h");
    assert_eq!(
        app.find(waiting_id.clone()).and_then(|e| e.selected()),
        Some(true)
    );
    app.press("h");
    assert_eq!(
        app.find(working_id.clone()).and_then(|e| e.selected()),
        Some(true)
    );
    app.press("enter");
    wait_until(app, |app| {
        app.workspace(|w, _| w.shown().cloned()) != Some(Doc::SessionOverview)
            && app.workspace(|w, _| w.shown().cloned()) != conductor_doc
    });

    // Leader W returns to the room and focuses the board again.
    app.press("secondary-shift-space");
    app.press("w");
    wait_until(app, |app| app.find("room.board").is_some());

    // Navigate to Working and stop it with `s` + confirm.
    app.press("h");
    assert_eq!(
        app.find(working_id.clone()).and_then(|e| e.selected()),
        Some(true)
    );
    app.press("s");
    settle(app);
    assert!(app.has_pending_prompt());
    app.simulate_prompt_answer("Stop group");
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .find(|c| c.key == working_key)
                .is_some_and(|c| c.lane == Lane::Done)
        })
    });

    // `i` focuses the prompt without inserting `i`, and `Escape` returns focus to the board.
    app.press("i");
    app.input("hello");
    assert_eq!(
        app.find("room.prompt.input")
            .and_then(|e| e.value().map(str::to_owned))
            .as_deref(),
        Some("hello")
    );
    app.press("escape");

    // Narrow width stacks the lanes in one list and clamps long worker titles, even when left_col
    // exceeds the room height.
    app.simulate_resize(size(px(680.), px(820.)));
    wait_until(app, |app| app.find("room.board.stacked").is_some());
    let board_bounds = app.find("room.board").unwrap().bounds();
    let long_title_id = SharedString::from(format!("room.board.card.title.{long_worker}"));
    let long_title = app.find(long_title_id.clone()).unwrap().bounds();
    assert!(
        long_title.right() <= board_bounds.right() + px(1.),
        "long worker title stays inside stacked board: {long_title:?} vs {board_bounds:?}"
    );
    assert!(
        long_title.size.height <= ui::theme::text::small() * 4.,
        "long worker title clamps to 2 lines: {long_title:?}"
    );
    app.simulate_resize(size(px(680.), px(420.)));
    wait_until(app, |app| {
        app.find("room.board.stacked").is_some()
            && app
                .find("session.room")
                .is_some_and(|e| e.bounds().size.height <= px(420.))
    });
    let room_bounds = app.find("session.room").unwrap().bounds();
    let left_bounds = app.find("room.leftCol").unwrap().bounds();
    let tall_left_board = app.find("room.board").unwrap().bounds();
    assert!(
        left_bounds.size.height >= room_bounds.size.height,
        "left_col should exceed room height to exercise narrow overflow: {left_bounds:?} vs {room_bounds:?}"
    );
    assert!(
        tall_left_board.size.height > px(100.),
        "stacked board keeps non-zero height when left_col exceeds room height: {tall_left_board:?}"
    );

    app.update(|_, cx| {
        for s in kernel::session::all(cx).collect::<Vec<_>>() {
            s.update(cx, |s, cx| s.cancel(cx));
        }
    });
}

#[gpui_kit::test]
fn conductor_board_multiple_conductors_chips_and_filtering(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut api = String::new();
    let app = &mut open_app_with(cx, |sb| {
        api = worktree(sb, "api", "topic").display().to_string();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, ws, "Multi conductor", &[api.clone()])
            .unwrap()
            .id;
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));

    // Create two chats in the session and attach one worker report to each so both are conductors.
    for n in 0..2u32 {
        app.update(|_, cx| chat::ask(api.clone(), format!("pong {n}"), cx));
        wait_until(app, |app| {
            app.update(|_, cx| {
                chat::find(&api, n, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
            })
        });
    }
    let [c0, c1] = [0u32, 1].map(|n| {
        app.update(|_, cx| {
            chat::find(&api, n, cx)
                .unwrap()
                .read(cx)
                .conversation(cx)
                .unwrap()
                .to_string()
        })
    });
    let r0 =
        app.update(|_, cx| kernel::inbox::report(cx, "worker-alpha", &c0, "Alpha done".into()));
    let r1 = app.update(|_, cx| kernel::inbox::report(cx, "worker-beta", &c1, "Beta done".into()));
    app.foreground_executor().block_test(r0).unwrap();
    app.foreground_executor().block_test(r1).unwrap();

    app.click("doc.session-overview");
    wait_until(app, |app| app.find("room.board.done.more").is_some());
    assert!(
        app.find("room.board.card.worker-alpha").is_none(),
        "Done lane starts folded by default"
    );
    app.click("room.board.done.more");
    wait_until(app, |app| {
        app.find("room.board.card.worker-alpha").is_some()
            && app.find("room.board.card.worker-beta").is_some()
            && app.find("room.board.card.conductor.worker-alpha").is_some()
            && app.find("room.board.card.conductor.worker-beta").is_some()
    });
    let alpha_title = app
        .find("room.board.card.title.worker-alpha")
        .unwrap()
        .bounds();
    let alpha_status = app
        .find("room.board.card.status.worker-alpha")
        .unwrap()
        .bounds();
    assert!(
        (alpha_title.top() - alpha_status.top()).abs() <= px(4.),
        "Done items render on one line: title={alpha_title:?} status={alpha_status:?}"
    );

    // Clicking a conductor chip filters the lanes and last report to that conductor; Escape clears.
    app.click("room.board.card.conductor.worker-alpha");
    wait_until(app, |app| {
        app.find("room.board.filter").is_some()
            && app.find("room.board.card.worker-alpha").is_some()
            && app.find("room.board.card.worker-beta").is_none()
    });
    assert!(
        label(app, "room.conductor.lastReport").is_some_and(|l| l.contains("worker-a")),
        "filtered conductor summary shows alpha's report: {:?}",
        label(app, "room.conductor.lastReport")
    );
    app.press("escape");
    wait_until(app, |app| {
        app.find("room.board.filter").is_none() && app.find("room.board.card.worker-beta").is_some()
    });
    app.click("room.board.card.conductor.worker-beta");
    wait_until(app, |app| {
        app.find("room.board.filter").is_some()
            && app.find("room.board.card.worker-beta").is_some()
            && app.find("room.board.card.worker-alpha").is_none()
    });
    assert!(
        label(app, "room.conductor.lastReport").is_some_and(|l| l.contains("worker-b")),
        "filtered conductor summary shows beta's report: {:?}",
        label(app, "room.conductor.lastReport")
    );
    app.press("escape");
    wait_until(app, |app| {
        app.find("room.board.filter").is_none()
            && app.find("room.board.card.worker-alpha").is_some()
    });
}

#[gpui_kit::test]
fn ci_screen_groups_by_repo_collapses_and_hides_non_main_refs_until_show_all(
    cx: &mut TestAppContext,
) {
    use detached_forge_fake::{Job, Pipeline, Status};

    let mut session_id = String::new();
    let (mut app, _forge, _seed) = open_forge_setup(cx, |sb, _, seed| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let make_pipe = |id: u64, r#ref: &str, sha: &str| Pipeline {
            id,
            r#ref: r#ref.into(),
            sha: sha.into(),
            status: Status::Success,
            jobs: vec![Job {
                id: id * 10 + 1,
                name: "build".into(),
                stage: "build".into(),
                status: Status::Success,
                log: "ok\n".into(),
            }],
            source: None,
        };
        let gl_sha = seed.projects[0].pipelines[0].sha.clone();
        seed.projects[0].pipelines = vec![
            make_pipe(105, "other-branch", "deadbeef"),
            make_pipe(104, "refs/merge-requests/99/head", "deadbeef"),
            make_pipe(103, "refs/merge-requests/1/head", &gl_sha),
            make_pipe(102, "dev", "cafebabe"),
            make_pipe(101, "main", "11111111"),
            make_pipe(100, "feature", &gl_sha),
            make_pipe(91, "main", "00000000"),
        ];
        seed.projects[1].default_branch = "trunk".into();
        seed.projects[1].pipelines = vec![
            make_pipe(202, "random-topic", "deadbeef"),
            make_pipe(201, "trunk", "22222222"),
        ];

        let mut wts = Vec::new();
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
        session_id = sessions::adopt(&sb.state, &ws, "CI Filter", &wts)
            .unwrap()
            .id;
    });
    let app = &mut app;
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_until(app, |cx| cx.find("room.chip.ci").is_some());

    app.press("secondary-i");
    assert!(app.find("room.ci").is_some_and(|e| e.visible()));

    let row_labels = |cx: &mut VisualTestContext| -> Vec<String> {
        (0usize..20)
            .filter_map(|i| label(cx, ("room.ci.row", i)))
            .collect()
    };
    wait_until(app, |cx| {
        let labels = row_labels(cx);
        labels.iter().any(|l| l.contains("#103"))
            && labels.iter().any(|l| l.contains("#102"))
            && labels.iter().any(|l| l.contains("#101"))
            && labels.iter().any(|l| l.contains("#100"))
            && labels.iter().any(|l| l.contains("#201"))
    });
    let filtered = row_labels(app);
    assert!(filtered.iter().any(|l| l == "gitlab"), "{filtered:?}");
    assert!(filtered.iter().any(|l| l == "github"), "{filtered:?}");
    assert!(
        !filtered.iter().any(|l| l.contains("#104")
            || l.contains("#105")
            || l.contains("#91")
            || l.contains("#202")),
        "unrelated MRs/branches and older main runs stay hidden: {filtered:?}"
    );

    // Clicking the gitlab header collapses its pipelines; clicking again expands them.
    let gl_row = (0usize..20)
        .find(|&i| label(app, ("room.ci.row", i)).as_deref() == Some("gitlab"))
        .unwrap();
    app.click(("room.ci.row", gl_row));
    wait_until(app, |cx| !row_labels(cx).iter().any(|l| l.contains("#103")));
    assert!(row_labels(app).iter().any(|l| l.contains("#201")));
    app.click(("room.ci.row", gl_row));
    wait_until(app, |cx| row_labels(cx).iter().any(|l| l.contains("#103")));

    // Toggling Show all pipelines reveals hidden MRs, branches, and older runs.
    app.click("room.ci.showAll");
    wait_until(app, |cx| {
        let labels = row_labels(cx);
        labels.iter().any(|l| l.contains("#104"))
            && labels.iter().any(|l| l.contains("#105"))
            && labels.iter().any(|l| l.contains("#91"))
            && labels.iter().any(|l| l.contains("#202"))
    });
    app.click("room.ci.showAll");
    wait_until(app, |cx| !row_labels(cx).iter().any(|l| l.contains("#104")));
}

#[gpui_kit::test]
fn archived_session_council_findings_do_not_leak_into_live_session_or_right_rail(
    cx: &mut TestAppContext,
) {
    use std::collections::BTreeMap;

    use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};

    let seed_finding = |sb: &Sandbox,
                        repo: &std::path::Path,
                        task: &str,
                        round: &str,
                        branch: &str,
                        title: &str,
                        session: Option<String>| {
        let head = sb.git(repo, &["rev-parse", "HEAD"]);
        let dir = run::dir(&sb.state, repo, task, round).unwrap();
        let rec = Record::create(&dir).unwrap();
        let now = detached_core::council::record::now();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: repo.display().to_string(),
                    branch: branch.into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: head.clone(),
                    head_sha: head,
                    of: Default::default(),
                },
                mode: "review".into(),
                trusted: true,
                seats: vec![],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session,
            })),
        )
        .unwrap();
        rec.append(
            now + 1,
            &Event::Finding {
                participant: "bugs".into(),
                id: "f1-1".into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: title.into(),
                    body: "Details".into(),
                    fix: None,
                    file: "src/lib.rs".into(),
                    line: 10,
                    end_line: None,
                    quote: "code()".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 2,
            &Event::Verdict {
                participant: "verify".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: "f1-1".into(),
                    verdict: Judged::Confirmed,
                    quote: "code()".into(),
                    body: None,
                    same_as: None,
                },
                earlier: vec![],
            },
        )
        .unwrap();
        rec.append(
            now + 3,
            &Event::RunEnded(End::Done {
                gate: Some(Gate::Block),
            }),
        )
        .unwrap();
    };

    let mut live_id = String::new();
    let mut live_wt = PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let old_wt = worktree(sb, "api", "archived-branch");
        let main = sb.path("repos/api");
        let cur_wt = sb.path("api-live-branch");
        sb.git(
            &main,
            &[
                "worktree",
                "add",
                "-b",
                "live-branch",
                &cur_wt.display().to_string(),
            ],
        );
        let cur_wt = detached_core::os::canonical(&cur_wt).unwrap();
        let old = sessions::adopt(&sb.state, &ws, "Old", &[old_wt.display().to_string()]).unwrap();
        let cur = sessions::adopt(&sb.state, &ws, "Live", &[cur_wt.display().to_string()]).unwrap();
        seed_finding(
            sb,
            &old_wt,
            "archived-task",
            "01-review",
            "archived-branch",
            "Archived session leak",
            Some(old.id.clone()),
        );
        seed_finding(
            sb,
            &old_wt,
            "legacy-archived",
            "01-review",
            "archived-branch",
            "Legacy archived leak",
            None,
        );
        sessions::archive(&sb.state, &ws, &old.id).unwrap();
        live_id = cur.id;
        live_wt = cur_wt;
    });

    app.click(SharedString::from(format!("sessions.row.{live_id}")));
    wait_until(app, |cx| cx.find("room.chip.council").is_some());
    let live_path = live_wt.display().to_string();
    app.update(|_, cx| kernel::council::refresh(cx, &live_path));
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            kernel::council::loaded_rounds(cx, &live_path).is_some_and(|r| r.records.len() >= 2)
        })
    });

    assert_eq!(label(app, "room.chip.council").as_deref(), Some("Council"));
    app.press("secondary-5");
    assert!(app.find("room.council").is_some_and(|e| e.visible()));
    assert!(app.find(("room.council.row", 0usize)).is_none());
    app.press("escape");

    // Right rail also excludes the archived session's findings.
    app.click("title.rightRail");
    settle(app);
    assert!(
        !(0usize..12).any(
            |i| label(app, ("right.event", i)).is_some_and(|l| l.contains("Council review of"))
        ),
        "archived findings must not appear in right rail"
    );

    // Adding a finding to the live session appears in its Council screen, header count, and right rail.
    seed_finding(
        &app.sb,
        &live_wt,
        "live-task",
        "01-review",
        "live-branch",
        "Live session finding",
        Some(live_id.clone()),
    );
    app.update(|_, cx| kernel::council::refresh(cx, &live_path));
    wait_until(app, |cx| {
        label(cx, "room.chip.council").as_deref() == Some("1 finding")
    });
    app.press("secondary-5");
    wait_until(app, |cx| {
        label(cx, ("room.council.row", 0usize)).as_deref() == Some("Live session finding")
    });
    assert!(app.find(("room.council.row", 1usize)).is_none());
    app.press("escape");
    wait_until(app, |cx| {
        (0usize..12).any(|i| {
            label(cx, ("right.event", i))
                .is_some_and(|l| l.contains("Council review of") && l.contains("live-branch"))
        })
    });
    assert!(
        !(0usize..12).any(|i| label(app, ("right.event", i)).is_some_and(|l| {
            l.contains("archived-branch") || l.contains("Archived") || l.contains("Legacy")
        })),
        "only live session findings appear in right rail"
    );
}

#[gpui_kit::test]
fn board_card_shows_checkout_relative_file_for_worker_in_worktree(cx: &mut TestAppContext) {
    use detached_app::chat::board::{self, Lane};
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::backend::Tool;
    use detached_core::chat_settings::Preset;
    use kernel::workset::{self, MissionStage};

    let mut session = String::new();
    let mut api = String::new();
    let app = &mut open_app_with(cx, |sb| {
        api = worktree(sb, "api", "feat-sick-leave").display().to_string();
        let api_repo = detached_core::os::canonical(&sb.path("repos/api")).unwrap();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, ws, "Short paths", &[api.clone()])
            .unwrap()
            .id;
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .change_block(adapters::BLOCK, |cfg: &mut adapters::Config| {
                cfg.council = CouncilStart::Free
            })
            .unwrap();
        Preset::save(&sb.state, |p| p.choices("claude").mode = Some("ask".into())).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, api_repo.to_str().unwrap()).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    let scope = app.workspace(|w, _| w.scope().id().clone());

    let working = serde_json::json!({
        "action": "work",
        "args": {"repo": api, "brief": "fake: wait path-work; say Done"}
    });
    approve_mission_fixture(app, std::slice::from_ref(&working));
    app.update(|_, cx| {
        let scope_handle = kernel::workspace::Workspace::get(cx).scope().clone();
        workset::mission(cx, scope_handle, &session).update(cx, |r, cx| r.refresh(cx));
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            workset::mission_view(cx, &scope, &session)
                .is_some_and(|m| matches!(m.stage, MissionStage::Approved(_)))
        })
    });

    app.click("room.prompt.input");
    app.input(&format!(
        "act {}",
        working.to_string().replace(';', r"\u003b")
    ));
    app.click("room.prompt.send");
    let conductor_doc = app.workspace(|w, _| w.shown().cloned());
    let conductor_chat = app.update(|_, cx| match conductor_doc.as_ref() {
        Some(Doc::Chat { repo, n }) => chat::find(repo, *n, cx).unwrap(),
        other => panic!("expected conductor chat, got {other:?}"),
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .any(|c| c.lane == Lane::Working)
                && !conductor_chat.read(cx).busy(cx)
        })
    });
    let worker_key = app.update(|_, cx| {
        board::cards(&scope, &session, cx)
            .into_iter()
            .find(|c| c.lane == Lane::Working)
            .unwrap()
            .key
    });

    let tail = std::path::Path::new(&api)
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    let climbed = format!("File ../../../../../../../{tail}/docs/reviews/2026-12-16.md");
    let find_worker = |cx: &gpui_kit::App| {
        kernel::inbox::workers(&scope, cx)
            .find(|s| {
                let s = s.read(cx);
                s.id.as_deref() == Some(worker_key.as_str()) || s.entry_id() == worker_key
            })
            .unwrap()
    };
    app.update(|_, cx| {
        let worker = find_worker(cx);
        worker.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "read-review".into(),
                kind: Some("read".into()),
                title: Some(climbed.clone()),
                status: Some("in_progress".into()),
                ..Tool::default()
            }));
            cx.notify();
        });
    });

    app.press("secondary-7");
    let card_id = SharedString::from(format!("room.board.card.{worker_key}"));
    wait_until(app, |app| {
        app.find(card_id.clone())
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.starts_with("File docs/reviews/2026-12-16.md") && !d.contains(".."))
    });

    let long_climbed = format!(
        "File ../../../../../../../{tail}/packages/console/web/src/features/sick-leave/components/SickLeaveFormModal.tsx"
    );
    app.update(|_, cx| {
        let worker = find_worker(cx);
        worker.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "read-long".into(),
                kind: Some("read".into()),
                title: Some(long_climbed.clone()),
                status: Some("in_progress".into()),
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    wait_until(app, |app| {
        app.find(card_id.clone())
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| {
                d.starts_with("File ")
                    && d.contains("SickLeaveFormModal.tsx")
                    && d.contains('…')
                    && !d.contains("..")
            })
    });

    app.update(|_, cx| {
        let worker = find_worker(cx);
        worker.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "run-gradle".into(),
                kind: Some("Bash".into()),
                title: Some("./gradlew test".into()),
                status: Some("in_progress".into()),
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    wait_until(app, |app| {
        app.find(card_id.clone())
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.starts_with("./gradlew test"))
    });
    settle(app);
    let after = app
        .find(card_id.clone())
        .and_then(|e| e.description().map(String::from));
    assert!(
        after
            .as_deref()
            .is_some_and(|d| d.starts_with("./gradlew test")),
        "after settle: {after:?}"
    );

    app.update(|_, cx| {
        for s in kernel::session::all(cx).collect::<Vec<_>>() {
            s.update(cx, |s, cx| s.cancel(cx));
        }
    });
}

#[gpui_kit::test]
fn session_rail_separates_workers_from_conductor_shows_task_name_tooltip_and_folds_done(
    cx: &mut TestAppContext,
) {
    use detached_app::chat::board::{self, Lane};
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::chat_settings::Preset;
    use detached_core::sessions::tasks::{self, Edit, Item as TaskItem};
    use gpui_kit::base::test_support::texts;
    use kernel::workset::{self, MissionStage};

    let mut owner = (String::new(), String::new());
    let mut api = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        api = worktree(sb, "api", "topic").display().to_string();
        let api_repo = detached_core::os::canonical(&sb.path("repos/api")).unwrap();
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .change_block(adapters::BLOCK, |cfg: &mut adapters::Config| {
                cfg.council = CouncilStart::Free
            })
            .unwrap();
        Preset::save(&sb.state, |p| p.choices("claude").mode = Some("ask".into())).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, api_repo.to_str().unwrap()).unwrap();
        let id = sessions::adopt(&sb.state, &ws, "Rail Mission", &[api.clone()])
            .unwrap()
            .id;
        owner = (ws, id);
    });
    let (ws, session) = owner;
    let scope = app.workspace(|w, _| w.scope().id().clone());
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(app, |app| app.find("room.leftCol").is_some());

    // Watches/Inbox line is hidden when both counts are 0, and Add a task input is hidden at rest.
    assert!(app.find("room.conductor.counts").is_none());
    assert!(app.find("tasks.add").is_none());
    assert!(app.find("overview.running").is_none());
    app.update(|w, cx| w.hover("tasks.header", cx));
    app.click("tasks.addToggle");
    wait_until(app, |app| app.find("tasks.add").is_some());
    app.press("escape");
    wait_until(app, |app| app.find("tasks.add").is_none());

    // Dispatch a worker whose brief is its task name.
    let worker_act = serde_json::json!({
        "action": "work",
        "args": {
            "repo": api,
            "brief": "fake: wait rail-worker-go; say Done"
        }
    });
    approve_mission_fixture(app, std::slice::from_ref(&worker_act));
    app.update(|_, cx| {
        let scope_handle = kernel::workspace::Workspace::get(cx).scope().clone();
        workset::mission(cx, scope_handle, &session).update(cx, |r, cx| r.refresh(cx));
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            workset::mission_view(cx, &scope, &session)
                .is_some_and(|m| matches!(m.stage, MissionStage::Approved(_)))
        })
    });

    app.click("room.prompt.input");
    app.input(&format!(
        "act {}",
        worker_act.to_string().replace(';', r"\u003b")
    ));
    app.click("room.prompt.send");
    let conductor_doc = app.workspace(|w, _| w.shown().cloned());
    let conductor_chat = app.update(|_, cx| match conductor_doc.as_ref() {
        Some(Doc::Chat { repo, n }) => chat::find(repo, *n, cx).unwrap(),
        other => panic!("expected conductor chat, got {other:?}"),
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .any(|c| c.lane == Lane::Working)
                && !conductor_chat.read(cx).busy(cx)
        })
    });
    let worker_key = app.update(|_, cx| {
        board::cards(&scope, &session, cx)
            .into_iter()
            .find(|c| c.lane == Lane::Working)
            .unwrap()
            .key
    });

    app.click("doc.session-overview");
    let worker_id = SharedString::from(format!("room.worker.{worker_key}"));
    wait_until(app, |app| app.find(worker_id.clone()).is_some());

    // Keyboard Tab reaches `tasks.addToggle` without hovering, and Enter opens the task input instead of a board card.
    app.update(|w, cx| w.hover("room.mission", cx));
    settle(app);
    let mut visited = Vec::new();
    while app.find("tasks.addToggle").and_then(|e| e.focused()) != Some(true) {
        let focus = app.update(|w, cx| w.focused(cx));
        assert!(
            !visited.contains(&focus),
            "Tab must reach tasks.addToggle without hovering"
        );
        visited.push(focus);
        app.press("tab");
    }
    app.press("enter");
    wait_until(app, |app| app.find("tasks.add").is_some());
    assert_eq!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(Doc::SessionOverview)
    );
    app.press("escape");
    wait_until(app, |app| app.find("tasks.add").is_none());

    // Conductor is in its header row, Watches/Inbox stays hidden at 0, worker is named by its brief.
    assert!(app.find(("room.conductor", 0usize)).is_some());
    assert!(app.find("room.conductor.counts").is_none());
    let worker_label = label(app, worker_id.clone()).unwrap();
    assert!(
        worker_label.contains("fake: wait rail-worker-go"),
        "expected brief task name, got {worker_label:?}"
    );
    assert!(
        !worker_label.contains("Claude Agent worker"),
        "must not show generic provider worker name: {worker_label:?}"
    );

    // Hovering the worker row shows tooltip card with provider, repo & branch, and started time.
    let hover_tip = |app: &mut VisualTestContext, id: ElementId| -> Vec<String> {
        app.update(|w, cx| w.hover("room.mission", cx));
        settle(app);
        app.update(|w, cx| w.hover(id, cx));
        settle(app);
        app.executor().advance_clock(Duration::from_millis(500));
        settle(app);
        app.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .filter(|t| t.visible())
                .map(|t| t.text().to_owned())
                .collect()
        })
    };
    let tip = hover_tip(app, worker_id.clone().into());
    assert!(
        tip.iter().any(|t| t.contains("Claude Agent")),
        "missing provider in tooltip: {tip:?}"
    );
    assert!(
        tip.iter().any(|t| t.contains("api") && t.contains("topic")),
        "missing repo/branch in tooltip: {tip:?}"
    );
    assert!(
        tip.iter().any(|t| t.starts_with("Started ")),
        "missing started time in tooltip: {tip:?}"
    );

    // Clicking the worker row opens the worker conversation.
    app.click(worker_id.clone());
    wait_until(app, |app| {
        app.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { .. })))
    });
    app.click("doc.session-overview");
    wait_until(app, |app| app.find(worker_id.clone()).is_some());

    // Linking a checklist task `by` the worker moves its state inline onto the task row without duplication.
    let edit = Edit {
        items: vec![TaskItem {
            title: Some("Ship prefix cleanup".into()),
            by: Some(worker_key.clone()),
            ..TaskItem::default()
        }],
        remove: vec![],
    };
    tasks::edit(&app.sb.state, &ws, &session, &edit).unwrap();
    app.update(|_, cx| kernel::invalidate::activated(cx));
    wait_until(app, |app| {
        label(app, "tasks.row.1").as_deref() == Some("Ship prefix cleanup")
            && app.find("tasks.by.1").is_some()
            && app.find(worker_id.clone()).is_none()
    });
    assert!(app.find("overview.running").is_none());
    let inline_tip = hover_tip(app, "tasks.by.1".into());
    assert!(
        inline_tip.iter().any(|t| t.contains("Ship prefix cleanup"))
            && inline_tip.iter().any(|t| t.contains("Claude Agent")),
        "inline task worker tooltip missing details: {inline_tip:?}"
    );
    app.click("tasks.by.1");
    wait_until(app, |app| {
        app.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { .. })))
    });
    app.click("doc.session-overview");
    wait_until(app, |app| app.find("tasks.by.1").is_some());

    // Completing the first task moves the live worker badge to a later open task with the same `by`.
    let edit = Edit {
        items: vec![
            TaskItem {
                id: Some(1),
                done: Some(true),
                ..TaskItem::default()
            },
            TaskItem {
                title: Some("Follow-up cleanup".into()),
                by: Some(worker_key.clone()),
                ..TaskItem::default()
            },
        ],
        remove: vec![],
    };
    tasks::edit(&app.sb.state, &ws, &session, &edit).unwrap();
    app.update(|_, cx| kernel::invalidate::activated(cx));
    wait_until(app, |app| {
        app.find("tasks.by.2")
            .is_some_and(|e| e.role() == Some(gpui_kit::Role::Button))
            && app
                .find("tasks.by.1")
                .is_some_and(|e| e.role() != Some(gpui_kit::Role::Button))
    });
    let active_tip = hover_tip(app, "tasks.by.2".into());
    assert!(
        active_tip.iter().any(|t| t.contains("Follow-up cleanup"))
            && active_tip.iter().any(|t| t.contains("Claude Agent")),
        "active task worker tooltip missing details: {active_tip:?}"
    );

    // Done workers (not linked to tasks) fold into an expandable "N done" line.
    let conv_id = app.update(|_, cx| {
        conductor_chat
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_string()
    });
    for (id, body) in [("done-w1", "First report"), ("done-w2", "Second report")] {
        let task = app.update(|_, cx| kernel::inbox::report(cx, id, &conv_id, body.into()));
        app.foreground_executor().block_test(task).unwrap();
    }
    wait_until(app, |app| {
        label(app, "room.workers.done").as_deref() == Some("2 done")
    });
    assert_eq!(
        app.find("room.workers.done").and_then(|e| e.expanded()),
        Some(false)
    );
    assert!(app.find("room.worker.done-w1").is_none());
    assert!(app.find("room.conductor.counts").is_some());

    app.click("room.workers.done");
    wait_until(app, |app| {
        app.find("room.worker.done-w1").is_some() && app.find("room.worker.done-w2").is_some()
    });
    assert_eq!(
        app.find("room.workers.done").and_then(|e| e.expanded()),
        Some(true)
    );

    // Clean up live worker.
    app.update(|_, cx| {
        for s in kernel::session::all(cx).collect::<Vec<_>>() {
            s.update(cx, |s, cx| s.cancel(cx));
        }
    });
}

#[gpui_kit::test]
fn session_rail_replaces_repo_cards_with_compact_line_and_conflict_warning(
    cx: &mut TestAppContext,
) {
    use detached_core::sessions::tasks::{self, Edit, Item as TaskItem};
    use detached_core::types::FileChange;
    use gpui_kit::base::test_support::texts;

    let mut owner = (String::new(), String::new());
    let mut paths = Vec::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        paths = [api, web].map(|p| p.display().to_string()).to_vec();
        let id = sessions::adopt(&sb.state, &ws, "Repos Rail", &paths)
            .unwrap()
            .id;
        owner = (ws, id);
    });
    let (ws, session) = owner;
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(app, |app| {
        label(app, "overview.repositories").as_deref() == Some("2 repos · topic")
    });

    // Repository cards are gone and healthy repos emit no warning rows.
    assert!(app.find(("overview.repo", 0usize)).is_none());
    assert!(app.find(("overview.repo.name", 0usize)).is_none());
    assert!(app.find(("overview.repo.warning", 0usize)).is_none());
    assert!(app.find(("overview.repo.warning", 1usize)).is_none());

    // Hovering lists both repos and their state; clicking opens the Changes screen.
    app.update(|w, cx| w.hover("overview.repositories", cx));
    settle(app);
    app.executor().advance_clock(Duration::from_millis(500));
    settle(app);
    let drawn: Vec<String> = app.update(|w, cx| {
        w.render_frame(cx);
        texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_owned())
            .collect()
    });
    assert!(drawn.iter().any(|t| t == "api · topic"), "{drawn:?}");
    assert!(drawn.iter().any(|t| t == "web · topic"), "{drawn:?}");

    app.click("overview.repositories");
    wait_until(app, |app| app.find("room.changes").is_some());
    app.press("escape");
    wait_until(app, |app| app.find("room.changes").is_none());

    // A conflicted repo shows a compact warning row; clean sibling repo does not.
    let api_ix = app.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.path == paths[0])
            .unwrap()
    });
    let web_ix = 1 - api_ix;
    // The conflict lives only in memory, so a status reload drops it; add it again after one.
    let conflict = |app: &mut VisualTestContext| {
        app.repo(&paths[0], |r, cx| {
            if let Some(Ok(status)) = r.status.as_mut()
                && !status.changes.iter().any(|c| c.conflicted)
            {
                status.changes.push(FileChange {
                    path: "conflict.rs".into(),
                    orig_path: None,
                    index: 'U',
                    worktree: 'U',
                    conflicted: true,
                });
            }
            cx.notify();
        })
    };
    conflict(app);
    wait_until(app, |app| {
        label(app, ("overview.repo.warning", api_ix)).as_deref() == Some("api · 1 conflict")
    });
    assert!(app.find(("overview.repo.warning", web_ix)).is_none());

    // Adding an MR task warns on repos lacking an upstream.
    let edit = Edit {
        items: vec![TaskItem {
            title: Some("MR to dev per repo".into()),
            ..TaskItem::default()
        }],
        remove: vec![],
    };
    tasks::edit(&app.sb.state, &ws, &session, &edit).unwrap();
    app.update(|_, cx| kernel::invalidate::activated(cx));
    wait_until(app, |app| {
        conflict(app);
        label(app, ("overview.repo.warning", web_ix)).as_deref() == Some("web · no upstream")
            && label(app, ("overview.repo.warning", api_ix))
                .as_deref()
                .is_some_and(|l| l.contains("1 conflict") && l.contains("no upstream"))
    });
}

fn painted_contains(cx: &mut VisualTestContext, needle: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::texts(w)
            .into_iter()
            .any(|t| t.visible() && t.text().contains(needle))
    })
}

fn painted_exact(cx: &mut VisualTestContext, text: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::texts(w)
            .into_iter()
            .any(|t| t.visible() && t.text() == text)
    })
}

#[gpui_kit::test]
fn board_empty_lanes_collapse_cards_are_two_lines_and_tooltip_carries_repo(
    cx: &mut TestAppContext,
) {
    use detached_app::chat::board::{self, Lane};
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::chat_settings::Preset;
    use kernel::workset::{self, MissionStage};

    let mut session = String::new();
    let mut api = String::new();
    let app = &mut open_app_with(cx, |sb| {
        api = worktree(sb, "api", "topic").display().to_string();
        let api_repo = detached_core::os::canonical(&sb.path("repos/api")).unwrap();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, ws, "Compact Board", &[api.clone()])
            .unwrap()
            .id;
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .change_block(adapters::BLOCK, |cfg: &mut adapters::Config| {
                cfg.council = CouncilStart::Free
            })
            .unwrap();
        Preset::save(&sb.state, |p| p.choices("claude").mode = Some("ask".into())).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, api_repo.to_str().unwrap()).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    let scope = app.workspace(|w, _| w.scope().id().clone());

    let working = serde_json::json!({"action":"work","args":{"repo":api,"brief":"fake: wait compact-work; say Done"}});
    approve_mission_fixture(app, std::slice::from_ref(&working));
    app.update(|_, cx| {
        let scope_handle = kernel::workspace::Workspace::get(cx).scope().clone();
        workset::mission(cx, scope_handle, &session).update(cx, |r, cx| r.refresh(cx));
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            workset::mission_view(cx, &scope, &session)
                .is_some_and(|m| matches!(m.stage, MissionStage::Approved(_)))
        })
    });
    app.click("room.prompt.input");
    app.input(&format!(
        "act {}",
        working.to_string().replace(';', r"\u003b")
    ));
    app.click("room.prompt.send");
    let conductor_doc = app.workspace(|w, _| w.shown().cloned());
    let conductor_chat = app.update(|_, cx| match conductor_doc.as_ref() {
        Some(Doc::Chat { repo, n }) => chat::find(repo, *n, cx).unwrap(),
        other => panic!("expected conductor chat, got {other:?}"),
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .any(|c| c.lane == Lane::Working)
                && !conductor_chat.read(cx).busy(cx)
        })
    });
    let working_key = app.update(|_, cx| {
        board::cards(&scope, &session, cx)
            .into_iter()
            .find(|c| c.lane == Lane::Working)
            .unwrap()
            .key
    });
    let conv_id = app.update(|_, cx| {
        conductor_chat
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_string()
    });
    let rep =
        app.update(|_, cx| kernel::inbox::report(cx, "done-one", &conv_id, "Finished task".into()));
    app.foreground_executor().block_test(rep).unwrap();

    app.press("secondary-7");
    let card_id = SharedString::from(format!("room.board.card.{working_key}"));
    let title_id = SharedString::from(format!("room.board.card.title.{working_key}"));
    let status_id = SharedString::from(format!("room.board.card.status.{working_key}"));
    wait_until(app, |app| {
        app.find(card_id.clone()).is_some() && app.find("room.board.done.more").is_some()
    });

    let board_b = app.find("room.board").unwrap().bounds();
    let working_lane = app.find("room.board.lane.working").unwrap().bounds();
    let planned_pill = app.find("room.board.lane.planned").unwrap().bounds();
    let needs_pill = app.find("room.board.lane.needsYou").unwrap().bounds();
    assert!(
        planned_pill.size.height <= px(36.) && needs_pill.size.height <= px(36.),
        "empty lanes collapse to pills: planned={planned_pill:?} needs={needs_pill:?}"
    );
    assert!(
        working_lane.size.width > board_b.size.width * 0.75,
        "sole active lane claims board width: working={working_lane:?} board={board_b:?}"
    );
    assert!(
        app.find("room.board.card.done-one").is_none(),
        "Done stays folded by default"
    );

    let card_b = app.find(card_id.clone()).unwrap().bounds();
    let title_b = app.find(title_id).unwrap().bounds();
    let status_b = app.find(status_id).unwrap().bounds();
    assert!(
        title_b.bottom() <= status_b.top() + px(2.)
            && card_b.size.height <= ui::theme::text::small() * 4.5,
        "worker card stays 2 compact lines: card={card_b:?} title={title_b:?} status={status_b:?}"
    );

    app.update(|w, cx| w.hover(card_id.clone(), cx));
    settle(app);
    app.executor().advance_clock(Duration::from_millis(500));
    settle(app);
    assert!(
        painted_contains(app, "api · topic"),
        "card hover tooltip carries moved repo and branch metadata"
    );

    app.update(|_, cx| {
        for s in kernel::session::all(cx).collect::<Vec<_>>() {
            s.update(cx, |s, cx| s.cancel(cx));
        }
    });
}

#[gpui_kit::test]
fn room_screens_ci_council_and_processes_use_dense_details(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};
    use detached_forge_fake::{Job, Pipeline, Status};

    let mut session_id = String::new();
    let (mut app, _forge, _seed) = open_forge_setup(cx, |sb, _, seed| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let gl_sha = seed.projects[0].pipelines[0].sha.clone();
        seed.projects[0].pipelines = vec![Pipeline {
            id: 500,
            r#ref: "main".into(),
            sha: gl_sha,
            status: Status::Success,
            jobs: vec![
                Job {
                    id: 5001,
                    name: "build".into(),
                    stage: "build".into(),
                    status: Status::Success,
                    log: "ok\n".into(),
                },
                Job {
                    id: 5004,
                    name: "clippy".into(),
                    stage: "verify".into(),
                    status: Status::Success,
                    log: "clean\n".into(),
                },
                Job {
                    id: 5002,
                    name: "deploy_pg".into(),
                    stage: "gitops".into(),
                    status: Status::Manual,
                    log: String::new(),
                },
                Job {
                    id: 5003,
                    name: "deploy_prod".into(),
                    stage: "gitops".into(),
                    status: Status::Failed,
                    log: "err\n".into(),
                },
            ],
            source: None,
        }];
        let gl_repo = sb.path("forge/gitlab");
        let wt = sb.path("dense-wt");
        sb.git(&gl_repo, &["switch", "-q", "--detach", "HEAD"]);
        sb.git(
            &gl_repo,
            &[
                "worktree",
                "add",
                "-q",
                &wt.display().to_string(),
                "feature",
            ],
        );
        processes::save(
            &sb.state,
            &wt,
            &Definition {
                name: "api".into(),
                command: sleep_command(),
                ..Default::default()
            },
        )
        .unwrap();
        write(&wt, [("src/deeply/nested/touched.rs", "fn touched() {}\n")]);
        let wt_str = detached_core::os::canonical(&wt)
            .unwrap()
            .display()
            .to_string();
        session_id = sessions::adopt(&sb.state, &ws, "Dense Screens", &[wt_str])
            .unwrap()
            .id;

        let head = sb.git(&wt, &["rev-parse", "HEAD"]);
        let dir = run::dir(&sb.state, &wt, "review", "r1").unwrap();
        let rec = Record::create(&dir).unwrap();
        let now = detached_core::council::record::now();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: wt.display().to_string(),
                    branch: "feature".into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: head.clone(),
                    head_sha: head,
                    of: Default::default(),
                },
                mode: "review".into(),
                trusted: true,
                seats: vec![],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session: Some(session_id.clone()),
            })),
        )
        .unwrap();
        rec.append(
            now + 1,
            &Event::Finding {
                participant: "bugs".into(),
                id: "f1".into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: "Dense finding".into(),
                    body: "Body text".into(),
                    fix: Some("Fix it".into()),
                    file: "src/lib.rs".into(),
                    line: 10,
                    end_line: None,
                    quote: "fn broken() {}".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 2,
            &Event::Verdict {
                participant: "verify".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: "f1".into(),
                    verdict: Judged::Confirmed,
                    quote: "fn broken() {}".into(),
                    body: None,
                    same_as: None,
                },
                earlier: vec![],
            },
        )
        .unwrap();
        rec.append(
            now + 3,
            &Event::RunEnded(End::Done {
                gate: Some(Gate::Block),
            }),
        )
        .unwrap();
    });
    let app = &mut app;
    app.simulate_resize(size(px(1200.), px(820.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_until(app, |cx| cx.find("room.chip.ci").is_some());

    // CI screen: no duplicate detailShowAll, inline single-job row omits "success" text, tooltip has full status.
    app.press("secondary-i");
    wait_until(app, |cx| {
        (0usize..10).any(|i| label(cx, ("room.ci.row", i)).is_some_and(|l| l.contains("#500")))
    });
    assert!(
        app.find("room.ci.detailShowAll").is_none(),
        "repo detail omits duplicated Show all button"
    );
    app.press("down");
    wait_until(app, |cx| {
        cx.find(("room.ci.job", 5001u64)).is_some()
            && cx.find(("room.ci.job", 5004u64)).is_some()
            && cx.find(("room.ci.job", 5002u64)).is_some()
            && cx.find(("room.ci.job", 5003u64)).is_some()
    });
    let build_job = app.find(("room.ci.job", 5001u64)).unwrap();
    assert!(
        build_job.label().is_some_and(|l| l.contains("success")),
        "aria label keeps full status: {:?}",
        build_job.label()
    );
    assert!(
        !painted_exact(app, "success"),
        "success text is omitted beside green dot"
    );
    assert!(painted_exact(app, "manual"));
    assert!(painted_exact(app, "failed"));
    assert!(
        painted_exact(app, "verify /")
            && !painted_exact(app, "VERIFY")
            && !painted_exact(app, "BUILD")
            && !painted_exact(app, "build /")
            && painted_exact(app, "GITOPS"),
        "single-job stages inline `stage / job` without standalone headings; multi-job stages keep headings"
    );
    app.update(|w, cx| w.hover(("room.ci.job", 5001u64), cx));
    settle(app);
    app.executor().advance_clock(Duration::from_millis(500));
    settle(app);
    assert!(
        painted_contains(app, "build / build · success"),
        "job tooltip carries full stage and status"
    );

    // Council screen: Inspect finding sits inline in the header, not as a full-width bottom pill.
    app.press("secondary-5");
    wait_until(app, |cx| cx.find("room.council.openFinding").is_some());
    let council_b = app.find("room.council").unwrap().bounds();
    let inspect_b = app.find("room.council.openFinding").unwrap().bounds();
    assert!(
        inspect_b.size.width < council_b.size.width * 0.25,
        "Inspect finding is a compact inline header button: {inspect_b:?} vs {council_b:?}"
    );

    // Processes screen: Open Processes button dropped; Start and Log sit inline on the title row.
    app.press("secondary-6");
    wait_until(app, |cx| cx.find("room.proc.start").is_some());
    assert!(app.find("room.processes.manage").is_none());
    let title_b = app.find("room.proc.title").unwrap().bounds();
    let start_b = app.find("room.proc.start").unwrap().bounds();
    let log_b = app.find("room.proc.log").unwrap().bounds();
    assert!(
        (title_b.center().y - start_b.center().y).abs() <= px(4.)
            && (start_b.top() - log_b.top()).abs() <= px(4.)
            && title_b.right() <= start_b.left() + px(1.),
        "process title and header actions share the top row: title={title_b:?} start={start_b:?} log={log_b:?}"
    );
    app.press("tab");
    wait_until(app, |cx| cx.find("room.file.title").is_some());
    app.update(|w, cx| w.hover("room.file.title", cx));
    settle(app);
    app.executor().advance_clock(Duration::from_millis(500));
    settle(app);
    assert!(
        painted_contains(app, "src/deeply/nested/touched.rs"),
        "truncated touched-file header tooltip carries the full path"
    );
}

fn assert_hover_tip(app: &mut VisualTestContext, id: impl Into<ElementId>, needle: &str) {
    app.update(|w, cx| w.hover(id, cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|t| {
                t.visible()
                    && t.path().contains(&"tooltip-popup".into())
                    && t.text().contains(needle)
            }),
            "missing tooltip containing {needle:?}"
        );
    });
}

#[gpui_kit::test]
fn changes_screen_uses_one_embedded_diff_bar_with_chord_and_path_tooltips(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut api_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        std::fs::create_dir_all(api.join("src/nested")).unwrap();
        sb.commit(
            &api,
            "src/nested/feature.txt",
            "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n",
            "Add nested file",
        );
        sb.git(&api, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        write(
            &api,
            [(
                "src/nested/feature.txt",
                "one edited\ntwo\nthree\nfour\nfive\nsix\nseven\neight edited\n",
            )],
        );
        api_path = api.display().to_string();
        session_id = sessions::adopt(&sb.state, &ws, "Bar", &[api_path.clone()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.press("secondary-3");
    let stats_id = SharedString::from(format!("overview.lines.{api_path}/src/nested/feature.txt"));
    wait_until(app, |cx| {
        cx.find("room.changes.bar").is_some()
            && label(cx, "diff.count").as_deref() == Some("1 of 2")
            && cx.find(stats_id.clone()).is_some()
    });

    assert!(app.find("viewer.header").is_none());
    assert!(app.find("viewer.name").is_none());
    assert!(app.find("viewer.repo").is_none());
    assert!(app.find("diff.pill").is_none());

    let bar = app.find("room.changes.bar").unwrap().bounds();
    assert!(
        bar.size.height <= ui::theme::control::height() + ui::space::XS + px(1.),
        "embedded bar must stay one 32px row: {bar:?}"
    );
    let ids: [ElementId; 8] = [
        "room.changes.repo".into(),
        "room.changes.path".into(),
        "room.base".into(),
        stats_id.into(),
        "diff.count".into(),
        "diff.prev".into(),
        "diff.next".into(),
        "overview.fullDiff".into(),
    ];
    for id in ids {
        let b = app.find(id.clone()).unwrap().bounds();
        assert!(
            b.top() >= bar.top() - px(1.) && b.bottom() <= bar.bottom() + px(1.),
            "{id:?} must stay on one bar row: item={b:?} bar={bar:?}"
        );
    }
    let mode = app
        .update(|w, _| w.within("diff.mode").find(1usize))
        .bounds();
    assert!(
        mode.top() >= bar.top() - px(1.) && mode.bottom() <= bar.bottom() + px(1.),
        "diff.mode must stay on one bar row: mode={mode:?} bar={bar:?}"
    );

    app.click("diff.next");
    wait_until(app, |cx| {
        label(cx, "diff.count").as_deref() == Some("2 of 2")
    });
    app.press("shift-f7");
    wait_until(app, |cx| {
        label(cx, "diff.count").as_deref() == Some("1 of 2")
    });

    let next_chord = app.update(|_, cx| detached_app::keymap::chord_for("diff.next", cx));
    let prev_chord = app.update(|_, cx| detached_app::keymap::chord_for("diff.prev", cx));
    assert!(!next_chord.is_empty() && !prev_chord.is_empty());
    assert_hover_tip(app, "diff.next", &next_chord);
    assert_hover_tip(app, "diff.prev", &prev_chord);
    assert_hover_tip(app, "room.changes.path", "api/src/nested/feature.txt");
    assert_hover_tip(app, "room.base", "origin/HEAD → worktree");
}

#[gpui_kit::test]
fn inline_diff_note_card_is_two_lines_and_footer_stays_one_row_with_tooltips(
    cx: &mut TestAppContext,
) {
    let mut session_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        write(&api, [("README.md", "edited\n")]);
        write(&web, [("web.txt", "web added\n")]);
        session_id = sessions::adopt(
            &sb.state,
            &ws,
            "Notes",
            &[api.display().to_string(), web.display().to_string()],
        )
        .unwrap()
        .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.press("secondary-3");
    let find_row = |app: &mut VisualTestContext, wanted: &str| {
        (0usize..6)
            .map(|i| ("room.changes.row", i))
            .find(|&id| label(app, id).as_deref() == Some(wanted))
    };
    let has_line = |app: &mut VisualTestContext, source: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source")
                .into_iter()
                .any(|e| e.label() == Some(source))
        })
    };
    wait_until(app, |cx| {
        find_row(cx, "README.md").is_some() && find_row(cx, "web.txt").is_some()
    });
    let api_row = find_row(app, "README.md").unwrap();
    app.click(api_row);
    wait_until(app, |cx| has_line(cx, "edited"));
    app.update(|w, cx| w.within(("new", 0usize)).click(("line", 0usize), cx));
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Short inline note.");
    app.click("room.notes.save");
    wait_until(app, |cx| cx.find("room.note.card").is_some());

    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            !texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains("queued for batch")),
            "inline note card must drop 'queued for batch'"
        );
    });
    let card = app.find("room.note.card").unwrap().bounds();
    assert!(!app.find("room.note.edit").unwrap().visible());
    assert!(!app.find("room.note.resolve").unwrap().visible());
    app.update(|w, cx| w.hover("room.note.card", cx));
    settle(app);
    assert!(app.find("room.note.edit").unwrap().visible());
    assert!(app.find("room.note.resolve").unwrap().visible());
    let resolve = app.find("room.note.resolve").unwrap().bounds();
    let body = app.find("room.note.body").unwrap().bounds();
    assert!(
        resolve.right() <= card.right() + px(1.)
            && body.top() >= resolve.bottom()
            && (body.top() - resolve.bottom()) <= ui::space::MD,
        "note card must stack 2 tight lines: card={card:?} resolve={resolve:?} body={body:?}"
    );

    let send = app.find("room.notes.send").unwrap().bounds();
    for id in [
        "room.notes.toggle",
        "room.notes.place",
        "room.notes.clear",
        "room.notes.choose",
    ] {
        let b = app.find(id).unwrap().bounds();
        assert!(
            (b.center().y - send.center().y).abs() <= px(4.),
            "{id} must sit on the same footer row as send: item={b:?} send={send:?}"
        );
    }
    assert_hover_tip(app, "room.notes.toggle", "api/README.md (L1)");
    assert_hover_tip(app, "room.notes.clear", "Clear 1 note");

    let web_row = find_row(app, "web.txt").unwrap();
    app.click(web_row);
    wait_until(app, |cx| has_line(cx, "web added"));
    app.update(|w, cx| w.within(("new", 0usize)).click(("line", 0usize), cx));
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Second file note.");
    app.click("room.notes.save");
    wait_until(app, |cx| {
        label(cx, "room.notes.place").as_deref() == Some("2 files")
    });
    assert_hover_tip(app, "room.notes.toggle", "api/README.md, web/web.txt");
}
