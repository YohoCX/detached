mod common;

use std::path::PathBuf;

use common::*;
use detached_app::ui::theme::rail;
use detached_app::{actions, chat};
use detached_core::adapters::{BLOCK, CLAUDE, CODEX, Config};
use detached_core::backend::Limit;
use detached_core::limits;
use detached_core::processes::{self, Definition};
use detached_core::sessions;
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext, px, size};
use kernel::activity::Level;
use kernel::doc::Doc;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

#[gpui_kit::test]
fn the_rail_loads_saved_limits_without_a_chat_and_hides_an_unsupported_backend(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        let now = detached_core::os::now() as u64 * 1000;
        let window = Limit {
            name: "Week".into(),
            used: 90.,
            resets: Some(now + 3_600_000),
            read_at: now - 2_100_000,
        };
        for provider in [CLAUDE.id, CODEX.id] {
            limits::record(&sb.state, provider, None, std::slice::from_ref(&window)).unwrap();
        }
        let config = Config {
            codex: true,
            codex_acp: true,
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| label(app, "rail.limit.claude.Week").is_some());
    assert_eq!(
        label(app, "rail.limit.claude.Week").as_deref(),
        Some("Claude Agent · Week 10% left")
    );
    assert!(
        app.find("rail.limit.claude.Week")
            .unwrap()
            .description()
            .unwrap()
            .contains("Read 35 min ago")
    );
    assert!(app.find("rail.limit.codex.Week").is_none());
    app.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
}

fn worktree(sb: &Sandbox, name: &str, branch: &str) -> PathBuf {
    let main = repo(sb, name);
    sb.git(&main, &["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
    let tree = sb.path(&format!("{name}-{branch}"));
    sb.git(
        &main,
        &["worktree", "add", "-b", branch, &tree.display().to_string()],
    );
    tree
}

#[gpui_kit::test]
fn overview_lists_working_and_done_chats_from_another_workspace(cx: &mut TestAppContext) {
    let mut other = String::new();
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        other = sb.state.save_workspace("Other".into(), None).unwrap();
    });
    let (original, repo) =
        app.workspace(|w, _| (w.id().unwrap().to_owned(), w.repos()[0].path.clone()));
    app.update(|_, cx| {
        chat::ask(
            repo.clone(),
            "wait overview-gate; say Job complete".into(),
            cx,
        )
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&repo, 0, cx)
                .is_some_and(|chat| chat.read(cx).state(cx) == chat::State::Working)
        })
    });
    app.workspace(|w, cx| w.switch(other.clone(), cx));
    wait_until(app, |app| {
        app.workspace(|w, _| w.id() == Some(other.as_str()))
    });
    app.click("rail.overview");
    assert!(app.find(("overview.workingChats", 0usize)).is_some());

    std::fs::write(app.sb.path("claude/overview-gate"), "").unwrap();
    wait_until(app, |app| {
        app.find(("overview.doneChats", 0usize)).is_some()
    });
    assert!(app.find(("overview.workingChats", 0usize)).is_none());
    assert_eq!(
        label(app, "overview.chatMessage").as_deref(),
        Some("Job complete")
    );
    app.click(("overview.doneChats", 0usize));
    wait_until(app, |app| {
        app.workspace(|w, _| {
            w.id() == Some(original.as_str())
                && matches!(w.shown(), Some(Doc::Chat { repo: shown, n: 0 }) if shown == &repo)
        })
    });
}

#[gpui_kit::test]
fn overview_renders_the_three_zone_frame_title_bar_and_left_and_right_rails(
    cx: &mut TestAppContext,
) {
    let mut ready_id = String::new();
    let mut working_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let clean = worktree(sb, "api", "renewal");
        let dirty = worktree(sb, "web", "checkout");
        sb.commit(&clean, "work.txt", "done\n", "session work");
        write(&dirty, [("draft.txt", "pending\n")]);
        ready_id = sessions::adopt(&sb.state, &ws, "Renewal", &[clean.display().to_string()])
            .unwrap()
            .id;
        working_id = sessions::adopt(&sb.state, &ws, "Checkout", &[dirty.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| app.find("overview.ready.0").is_some());

    for id in [
        "workspaces",
        "title.needs",
        "title.newMission",
        "sync.fetch",
        "sync.pull",
        "sessions",
        "rail.overview",
        "rail.review",
        "rail.chats",
        "sessions.row.main",
        "rail.plugins",
        "rail.plugins.manage",
        "rail.quota",
        "sessions.archive",
        "rail.settings",
        "overview.page",
        "overview.summary",
        "overview.ready",
        "overview.ready.0",
        "overview.working.0",
        "overview.dispatch",
        "shell.right",
        "right.working",
        "right.events",
        "right.processes",
    ] {
        assert!(app.find(id).is_some_and(|e| e.visible()), "missing {id}");
    }
    assert!(app.find("shell.rail").is_none());
    assert!(app.find("session.explorer").is_none());
    assert_eq!(app.find("rail.overview").unwrap().selected(), Some(true));
    assert_eq!(label(app, "rail.review.count").as_deref(), Some("1"));
    assert_eq!(label(app, "overview.ready.0").as_deref(), Some("Renewal"));
    assert_eq!(
        label(app, "overview.working.0").as_deref(),
        Some("Checkout")
    );
    assert!(
        app.find(SharedString::from(format!("sessions.row.{ready_id}")))
            .is_some()
    );
    assert!(
        app.find(SharedString::from(format!("sessions.row.{working_id}")))
            .is_some()
    );

    let left = app.find("sessions").unwrap().bounds();
    let center = app.find("shell.center").unwrap().bounds();
    let right = app.find("shell.right").unwrap().bounds();
    assert!(left.right() < center.left());
    assert!(center.right() < right.left());
    assert_eq!(left.size.width, px(rail::LEFT));
    assert_eq!(right.size.width, px(rail::RIGHT));

    app.click("overview.dispatch");
    assert_eq!(
        label(app, "palette").as_deref(),
        Some("Switch Session or Tab")
    );
    app.press("escape");
    assert!(app.find("palette").is_none());

    app.click("rail.plugins.manage");
    assert!(app.find("settings").is_some_and(|e| e.visible()));
    app.press("escape");
    assert!(app.find("settings").is_none());
}

#[gpui_kit::test]
fn an_empty_mission_is_reachable_as_its_chat_tab(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("title.newMission");
    wait_until(app, |app| app.find("chat.composer").is_some());
    let (id, doc) = app.workspace(|w, _| {
        assert!(w.session_tab_only());
        assert!(w.session_repos().is_empty());
        assert!(matches!(w.shown(), Some(Doc::Chat { n: 0, .. })));
        (w.session_id().to_owned(), w.shown().cloned())
    });
    assert_eq!(label(app, "doc.chat").as_deref(), Some("New mission"));
    assert_eq!(
        label(app, "title.session").as_deref(),
        Some("New mission No repos attached")
    );
    assert!(app.find("doc.session-overview").is_none());
    assert!(app.find("sessions.provision").is_none());
    assert!(app.find("sessions").is_some_and(|e| e.visible()));
    assert!(app.find("session.explorer").is_none());
    assert_eq!(app.find("rail.chats").unwrap().selected(), Some(true));
    app.click("title.chatOnly");
    assert!(app.find("chat.only").is_some());
    app.click("title.chatTab");
    assert!(app.find("chat.only").is_none());
    assert!(app.find("doc.session-overview").is_none());

    app.click("rail.overview");
    let row = SharedString::from(format!("sessions.row.{id}"));
    assert!(app.find(row).is_none());
    assert!(app.find("overview.ready").is_none());
    assert!(app.find("overview.working").is_none());
    app.click("sessions.row.main");
    assert!(app.workspace(|w, _| w.session_id() == sessions::MAIN));
    app.press(if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-shift-k"
    });
    wait_until(app, |app| {
        app.find(("palette.row", 0usize))
            .is_some_and(|r| r.label() == Some("New mission") && r.description() == Some("Chat"))
    });
    assert_eq!(
        (0usize..)
            .map_while(|i| app.find(("palette.row", i)))
            .filter(|r| {
                r.label() == Some("New mission") && matches!(r.description(), Some("Chat" | "Tab"))
            })
            .count(),
        1
    );
    app.input("New mission");
    let chat_row = |app: &mut VisualTestContext| {
        (0usize..4).find(|&i| {
            app.find(("palette.row", i))
                .is_some_and(|r| r.label() == Some("New mission") && r.description() == Some("Tab"))
        })
    };
    wait_until(app, |app| chat_row(app).is_some());
    let index = chat_row(app).unwrap();
    app.click(("palette.row", index));
    wait_until(app, |app| app.find("chat.composer").is_some());
    assert!(app.workspace(|w, _| w.session_id() == id && w.shown() == doc.as_ref()));

    app.click("rail.overview");
    app.click("overview.newMission");
    wait_until(app, |app| {
        app.workspace(|w, _| w.session_tab_only() && w.session_id() != id)
            && app.find("chat.composer").is_some()
    });
    app.press("secondary-w");
    wait_until(app, |app| {
        app.workspace(|w, _| w.session_id() == sessions::MAIN)
    });
}

#[gpui_kit::test]
fn the_new_session_page_has_one_rail_selection_and_its_own_breadcrumb(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("title.newMission");
    wait_until(app, |app| app.find("chat.send").is_some());
    app.input("pong");
    app.press("enter");
    wait_until(app, |app| label(app, "doc.chat").as_deref() == Some("pong"));
    assert_eq!(
        label(app, "title.session").as_deref(),
        Some("pong No repos attached")
    );

    app.click("sessions.new");
    assert_eq!(label(app, "title.session").as_deref(), Some("New session"));
    let selected = |app: &mut VisualTestContext, id| app.find(id).unwrap().selected();
    assert_eq!(selected(app, "rail.chats"), Some(false));
    assert_eq!(selected(app, "sessions.row.main"), Some(false));
    assert_eq!(selected(app, "sessions.provisional"), Some(true));

    app.input("Provisioned");
    app.click(("sessions.repository", 0usize));
    wait_until(app, |app| {
        app.find("sessions.create.submit")
            .is_some_and(|button| button.disabled().is_none())
    });
    app.click("sessions.create.submit");
    wait_until(app, |app| {
        app.find("sessions.openCreated")
            .is_some_and(|button| button.disabled().is_none())
    });
    let id = app.workspace(|w, _| {
        w.sessions()
            .iter()
            .find(|set| set.name == "Provisioned")
            .unwrap()
            .id
            .clone()
    });
    let row = SharedString::from(format!("sessions.row.{id}"));
    assert_eq!(app.find(row).unwrap().selected(), Some(true));
    assert!(app.find("sessions.provisional").is_none());
    assert_eq!(selected(app, "rail.chats"), Some(false));
    assert_eq!(selected(app, "sessions.row.main"), Some(false));
    assert_eq!(label(app, "title.session").as_deref(), Some("Provisioned"));
}

#[gpui_kit::test]
fn rails_collapse_when_entering_a_session_and_at_narrow_width(cx: &mut TestAppContext) {
    let mut id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let clean = worktree(sb, "api", "renewal");
        sb.commit(&clean, "work.txt", "done\n", "session work");
        id = sessions::adopt(&sb.state, &ws, "Renewal", &[clean.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    assert!(app.find("sessions").is_some());
    assert!(app.find("shell.right").is_some());

    wait_until(app, |app| app.find("overview.ready.0").is_some());
    app.click("overview.ready.0");
    assert!(app.find("mission.peek").is_some_and(|e| e.visible()));
    app.press("enter");
    assert!(app.find("overview.page").is_none());
    assert!(app.find("session.overview").is_some_and(|e| e.visible()));
    assert!(app.find("sessions").is_none());
    assert_eq!(
        app.find("shell.rail").unwrap().bounds().size.width,
        rail::WIDTH
    );
    assert!(app.find("session.explorer").is_some_and(|e| e.visible()));
    assert!(app.find("shell.right").is_none());
    assert!(label(app, "title.session").is_some_and(|l| l.starts_with("Renewal 1 repo · base ")));
    let slim = app.find(SharedString::from(format!("rail.session.{id}")));
    assert_eq!(slim.and_then(|e| e.selected()), Some(true));

    app.press("secondary-2");
    assert!(app.find("sessions").is_some());
    assert!(app.find("shell.rail").is_none());
    app.press("secondary-2");
    assert!(app.find("sessions").is_none());
    assert!(app.find("shell.rail").is_some());

    app.press("secondary-1");
    assert!(app.find("session.explorer").is_none());
    app.press("secondary-1");
    assert!(app.find("session.explorer").is_some());

    app.click("rail.overview");
    assert!(app.find("overview.page").is_some_and(|e| e.visible()));
    assert!(app.find("sessions").is_some());
    assert!(app.find("shell.right").is_some());
    assert!(app.find("session.explorer").is_none());

    app.simulate_resize(size(px(1000.), px(900.)));
    assert!(app.find("sessions").is_none());
    assert!(app.find("shell.rail").is_some());
    assert!(app.find("shell.right").is_none());

    app.update(|w, cx| actions::dispatch(w, cx, "panel.rightRail"));
    settle(app);
    assert!(app.find("shell.right").is_some());
    app.update(|w, cx| actions::dispatch(w, cx, "panel.rightRail"));
    settle(app);
    assert!(app.find("shell.right").is_none());
}

#[gpui_kit::test]
fn needs_you_shows_live_asks_and_stale_docs_with_inline_actions_and_cmd_j(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        write(
            &r,
            [
                (
                    "docs/INDEX.md",
                    "- docs/src.md — src — read when changing core.\n",
                ),
                (
                    "docs/src.md",
                    "---\ncovers:\n  - src\n---\n# src\n\n## Purpose\nCore.\n",
                ),
                ("src/w.rs", "1\n"),
            ],
        );
        sb.git(&r, &["add", "."]);
        sb.git(&r, &["commit", "-qm", "docs"]);
        sb.commit(&r, "src/w.rs", "1\n2\n", "touch src");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    wait_until(app, |cx| cx.find(("needs.ignoreDoc", 0usize)).is_some());
    assert_eq!(label(app, "title.needs").as_deref(), Some("Needs you · 1"));
    assert_eq!(label(app, "rail.overview.count").as_deref(), Some("1"));
    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());
    assert!(
        app.find(SharedString::from(format!("waiting.more.{repo_path}")))
            .is_none()
    );

    app.update(|_, cx| chat::ask(repo_path.clone(), "wait ask-gate; ask".into(), cx));
    wait_until(app, |cx| cx.find("doc.chat").is_some());
    std::fs::write(app.sb.path("claude/ask-gate"), "").unwrap();
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&repo_path, 0, cx)
                .is_some_and(|c| c.read(cx).state(cx) == chat::State::Waiting)
        })
    });

    assert!(app.find("overview.page").is_none());
    assert_eq!(label(app, "title.needs").as_deref(), Some("Needs you · 2"));
    app.click("rail.overview");
    assert_eq!(
        label(app, ("needs.preview", 0usize)).as_deref(),
        Some("Write notes.txt")
    );
    assert_eq!(
        label(app, ("right.turn.detail", 0usize)).as_deref(),
        Some("Write notes.txt")
    );
    assert_eq!(
        app.find(("right.turn.open", 0usize)).unwrap().description(),
        Some("Waiting for you")
    );
    assert!(
        label(app, "overview.summary")
            .unwrap()
            .ends_with("1 turn running")
    );

    // Cmd+J opens the centered Ask sheet over any screen and toggles closed on a second Cmd+J.
    app.press("secondary-j");
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
    assert_eq!(label(app, "ask.sheet.allow").as_deref(), Some("Allow once"));
    assert_eq!(
        label(app, "ask.sheet.always").as_deref(),
        Some("Always allow")
    );
    assert_eq!(label(app, "ask.sheet.deny").as_deref(), Some("Deny"));
    app.press("secondary-j");
    assert!(app.find("ask.sheet").is_none());

    app.click("rail.overview");
    assert!(app.find("overview.page").is_some_and(|e| e.visible()));
    assert_eq!(
        label(app, ("needs.allow", 0usize)).as_deref(),
        Some("Allow once")
    );
    assert_eq!(
        label(app, ("needs.always", 0usize)).as_deref(),
        Some("Always allow")
    );
    assert_eq!(label(app, ("needs.deny", 0usize)).as_deref(), Some("Deny"));

    app.click(("needs.deny", 0usize));
    wait_until(app, |cx| cx.find(("needs.deny", 0usize)).is_none());
    assert_eq!(label(app, "title.needs").as_deref(), Some("Needs you · 1"));

    app.click(("needs.ignoreDoc", 0usize));
    wait_until(app, |cx| cx.find("overview.needs").is_none());
    assert_eq!(label(app, "title.needs").as_deref(), Some("Needs you"));
}

#[gpui_kit::test]
fn needs_you_groups_stale_docs_below_asks_and_expands_them_in_place(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        let mut index = String::new();
        for name in ["a", "b", "c"] {
            index.push_str(&format!(
                "- docs/{name}.md — src/{name}.rs — read when changing {name}.\n"
            ));
            write(
                &r,
                [
                    (format!("docs/{name}.md"), format!("# {name}\n")),
                    (format!("src/{name}.rs"), "1\n".into()),
                ],
            );
        }
        write(&r, [("docs/INDEX.md", index)]);
        sb.git(&r, &["add", "."]);
        sb.git(&r, &["commit", "-qm", "docs"]);
        for name in ["a", "b", "c"] {
            sb.commit(&r, &format!("src/{name}.rs"), "2\n", "touch source");
        }
        sb.commit(&r, "src/b.rs", "3\n", "touch b again");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let repo = app.workspace(|w, _| w.repos()[0].path.clone());
    let doc = |name| SharedString::from(format!("waiting.doc.{repo}.docs/{name}.md"));
    let more = SharedString::from(format!("waiting.more.{repo}"));
    app.update(|_, cx| chat::ask(repo.clone(), "ask".into(), cx));
    wait_until(app, |app| {
        label(app, "title.needs").as_deref() == Some("Needs you · 4")
    });
    app.click("rail.overview");

    let ask = app.find(("needs.allow", 0usize)).unwrap().bounds();
    let lead = app.find(doc("b")).unwrap().bounds();
    let more_bounds = app.find(more.clone()).unwrap().bounds();
    assert!(ask.bottom() < lead.top());
    assert!(lead.bottom() <= more_bounds.top());
    assert_eq!(lead.size.width, more_bounds.size.width);
    assert_eq!(label(app, more.clone()).as_deref(), Some("+2 stale docs"));
    assert!(app.find(doc("a")).is_none());
    assert!(app.find(doc("c")).is_none());
    app.click(more.clone());
    assert!(app.find(doc("a")).is_some());
    assert!(app.find(doc("c")).is_some());
    assert_eq!(label(app, more.clone()).as_deref(), Some("Show fewer"));
    app.click(doc("a"));
    assert_eq!(
        app.find(("ask.sheet.card", 2usize)).unwrap().selected(),
        Some(true)
    );
    app.press("escape");
    app.click(more.clone());
    assert!(app.find(doc("a")).is_none());
    assert!(app.find(doc("c")).is_none());

    app.press("secondary-j");
    assert!(app.find("ask.sheet.command").is_some());
    app.press("right");
    let lead = label(app, ("ask.sheet.card", 0usize)).unwrap();
    assert!(lead.ends_with("docs/b.md"));
    assert_eq!(
        label(app, "ask.sheet.moreDocs").as_deref(),
        Some("+2 stale docs")
    );
    assert!(app.find(("ask.sheet.card", 2usize)).is_none());
    assert_eq!(
        label(app, "ask.sheet.kicker").as_deref(),
        Some("Needs you · 2 of 4")
    );
    app.press("right");
    assert_eq!(
        app.find("ask.sheet.moreDocs").unwrap().selected(),
        Some(true)
    );
    app.press("right");
    assert!(app.find("ask.sheet.command").is_some());
    app.press("left");
    app.press("enter");
    assert_eq!(
        label(app, "ask.sheet.moreDocs").as_deref(),
        Some("Show fewer")
    );
    assert_eq!(label(app, ("ask.sheet.card", 0usize)), Some(lead));
    assert!(
        label(app, ("ask.sheet.card", 2usize))
            .unwrap()
            .ends_with("docs/a.md")
    );
    assert!(
        label(app, ("ask.sheet.card", 3usize))
            .unwrap()
            .ends_with("docs/c.md")
    );
    app.press("right");
    assert_eq!(
        app.find(("ask.sheet.card", 2usize)).unwrap().selected(),
        Some(true)
    );
    app.press("left");
    app.press("enter");
    assert!(app.find(("ask.sheet.card", 2usize)).is_none());
    assert!(app.find(("ask.sheet.card", 3usize)).is_none());
}

#[gpui_kit::test]
fn right_rail_lists_live_turns_with_stop_events_and_processes(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        processes::save(
            &sb.state,
            &r,
            &Definition {
                name: "serve".into(),
                command: if cfg!(windows) {
                    "ping -n 60 127.0.0.1 >NUL".into()
                } else {
                    "sleep 60".into()
                },
                ..Default::default()
            },
        )
        .unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());
    app.activity(|a, cx| a.record(Level::Warn, "Build cache warmed", cx));
    app.update(|_, cx| kernel::proc::start(cx, &repo_path, "serve", false).detach());
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            kernel::proc::get(cx, &repo_path, "serve").is_some_and(|p| p.read(cx).running())
        })
    });

    app.update(|_, cx| chat::ask(repo_path.clone(), "wait never".into(), cx));
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&repo_path, 0, cx)
                .is_some_and(|c| c.read(cx).state(cx) == chat::State::Working)
        })
    });

    app.click("rail.overview");
    wait_until(app, |cx| cx.find(("right.turn", 0usize)).is_some());
    assert!(app.find(("right.stop", 0usize)).is_some());
    assert_eq!(
        label(app, ("right.event", 0usize)).as_deref(),
        Some("Build cache warmed")
    );
    assert!(app.find(("right.proc", 0usize)).is_some());
    assert!(app.find(("right.proc.log", 0usize)).is_some());

    app.click(("right.stop", 0usize));
    wait_until(app, |cx| cx.find(("right.turn", 0usize)).is_none());

    app.click(("right.proc.log", 0usize));
    wait_until(app, |cx| {
        label(cx, "processes.state").is_some_and(|s| s.starts_with("Running"))
    });

    app.update(|_, cx| kernel::proc::stop(cx, &repo_path, "serve", false).detach());
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            kernel::proc::get(cx, &repo_path, "serve").is_some_and(|p| !p.read(cx).running())
        })
    });
}

#[gpui_kit::test]
fn the_full_rail_opens_the_file_tree(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |_| {});
    app.simulate_resize(size(px(1400.), px(900.)));
    assert!(app.find("sessions").is_some());
    assert!(app.find("session.explorer").is_none());
    app.click("rail.files");
    assert!(app.find("session.explorer").is_some_and(|e| e.visible()));
}

#[gpui_kit::test]
fn the_conductor_names_its_mission_once(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("title.newMission");
    wait_until(app, |app| app.find("chat.composer").is_some());
    app.click("chat.composer");
    app.input(r#"act {"action": "name", "args": {"name": "Faster search"}}"#);
    app.press("enter");
    wait_until(app, |app| {
        label(app, "doc.chat").as_deref() == Some("Faster search")
            && label(app, "title.session").is_some_and(|l| l.starts_with("Faster search"))
    });
    let (ws, id) = app.workspace(|w, _| (w.id().unwrap().to_owned(), w.session_id().to_owned()));
    let again = sessions::name_mission(&app.sb.state, &ws, &id, "Other").unwrap_err();
    assert_eq!(
        again.to_string(),
        "The owner named this session; keep its name."
    );
}
