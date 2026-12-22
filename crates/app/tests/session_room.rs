#[path = "session_room/board.rs"]
mod board;
#[path = "session_room/screens.rs"]
mod screens;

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

fn painted_contains(cx: &mut VisualTestContext, needle: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::texts(w)
            .into_iter()
            .any(|t| t.visible() && t.text().contains(needle))
    })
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
    enter_room(app, &session);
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
    enter_room(app, &session_id);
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

#[gpui_kit::test]
fn the_mission_stands_beside_its_chat_and_gives_way_to_its_room(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        claude(sb, &detached_core::testutil::claude::fake());
        session = sessions::adopt(&sb.state, &ws, "Dispatch", &[api.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1600.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(app, |app| app.find("mission.panel").is_some());
    assert!(app.find("chat.welcome").is_some());
    assert!(app.find("session.room").is_none());
    let chat = app.find("chat").unwrap().bounds();
    let mission = app.find("room.mission").unwrap().bounds();
    assert!(mission.left() > chat.right());

    app.update(|w, cx| w.within("right.tabs").click(1usize, cx));
    assert!(app.find("mission.panel").is_none());
    assert!(app.find("right.activity").is_some());
    app.update(|w, cx| w.within("right.tabs").click(0usize, cx));

    app.click("mission.board");
    wait_until(app, |app| app.find("session.room").is_some());
    assert!(app.find("mission.panel").is_none());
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
    enter_room(app, &session_id);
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

    enter_room(app, &session_id);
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
    enter_room(app, &session_id);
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
    assert_eq!(
        label(app, "room.group.head").as_deref(),
        Some("Reports & messages")
    );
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

    enter_room(app, &session_id);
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
        ..Edit::default()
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
    assert_eq!(tasks::list(&app.sb.state, &ws, &id).unwrap().tasks.len(), 1);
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
    enter_room(app, &session);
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
    app.click("title.rightRail");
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
    enter_room(app, &session);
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
    enter_room(app, &session_id);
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
    enter_room(app, &session_id);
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
