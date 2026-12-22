use std::path::PathBuf;
use std::time::Duration;

use crate::common::*;
use detached_app::{actions, chat};
use detached_core::adapters::{BLOCK, CLAUDE, CODEX, Config};
use detached_core::backend::Limit;
use detached_core::limits;
use detached_core::processes::{self, Definition};
use detached_core::sessions;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    ElementId, ScrollDelta, SharedString, TestAppContext, VisualTestContext, point, px, size,
};
use kernel::activity::Level;
use kernel::doc::Doc;
use ui::theme::rail;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

#[gpui_kit::test]
fn the_menu_shows_a_saved_limit_near_its_end_and_hides_an_unsupported_backend(
    cx: &mut TestAppContext,
) {
    let now = detached_core::os::now() as u64 * 1000;
    let window = Limit {
        name: "Week".into(),
        used: 90.,
        resets: Some(now + 3_600_000),
        read_at: now - 2_100_000,
    };
    let app = &mut open_app_with(cx, |sb| {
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
    let saved = limits::Snapshot::load(&app.sb.state).unwrap();
    for provider in [CLAUDE.id, CODEX.id] {
        assert_eq!(saved.current(provider), std::slice::from_ref(&window));
    }
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| label(app, "rail.limit.claude").is_some());
    assert_eq!(
        label(app, "rail.limit.claude").as_deref(),
        Some("Claude 10% left")
    );
    assert!(
        app.find("rail.limit.claude")
            .unwrap()
            .description()
            .unwrap()
            .contains("Data from 35 min ago")
    );
    assert!(app.find("rail.limit.codex").is_none());
    assert!(app.find("rail.limit.claude.age").is_none());
    assert!(
        app.find("rail.meter.fill.claude")
            .is_some_and(|e| e.visible())
    );
    for mode in [ui::theme::Mode::Light, ui::theme::Mode::Dark] {
        app.update(|w, cx| ui::theme::set_mode(mode, w, cx));
        let limit = app.find("rail.limit.claude").unwrap();
        assert!(limit.visible());
        assert!(
            limit.bounds().size.height <= rail::meta_row() + px(1.),
            "quota summary stays one line: {:?}",
            limit.bounds()
        );
        let tip = limit.description().unwrap();
        assert!(tip.contains("Data from 35 min ago"), "{tip}");
        assert!(tip.contains("Resets in"), "{tip}");
    }
    app.click("rail.limit.claude");
    assert!(app.find("usage").is_some_and(|e| e.visible()));
    app.press("escape");
    app.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
}

#[gpui_kit::test]
fn the_menu_shows_antigravity_s_limit_after_the_agents_scan(cx: &mut TestAppContext) {
    use detached_core::adapters::ANTIGRAVITY;
    let fake = detached_core::testutil::bin("detached-fakes", "fake_acp");
    let app = &mut open_app_with(cx, |sb| {
        let home = sb.path("agy-home");
        std::fs::create_dir_all(&home).unwrap();
        let mut env = sb.state.env.write().unwrap();
        env.vars.retain(|(k, _)| k != "HOME" && k != "USERPROFILE");
        env.vars.push(("HOME".into(), home.display().to_string()));
        env.vars
            .push(("USERPROFILE".into(), home.display().to_string()));
        drop(env);
        let config = Config {
            cli: [(ANTIGRAVITY.id.into(), fake.display().to_string())].into(),
            claude: false,
            codex: true,
            codex_acp: true,
            antigravity: true,
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.update(|_, cx| detached_app::settings::open(cx, "agents"));
    wait_until(app, |app| label(app, "rail.limit.antigravity").is_some());
    assert_eq!(
        label(app, "rail.limit.antigravity").as_deref(),
        Some("Antigravity 69% left")
    );
    let summary = app.find("rail.limit.antigravity").unwrap();
    assert!(
        summary.bounds().size.height <= rail::meta_row() + px(1.),
        "quota summary stays one line: {:?}",
        summary.bounds()
    );
    let tip = summary.description().unwrap();
    assert!(tip.contains("Antigravity · 5-hour, 69% left"), "{tip}");
    assert!(tip.contains("Antigravity · Week, 53% left"), "{tip}");
    assert!(
        tip.contains("Antigravity · Claude and GPT models, 75% left"),
        "{tip}"
    );
    assert!(app.find("rail.limit.codex").is_none());
}

#[gpui_kit::test]
fn the_menu_shows_a_row_a_provider_whose_limit_is_near_with_all_of_them_on_hover(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::ANTIGRAVITY;
    let now = detached_core::os::now() as u64 * 1000;
    let fresh = |name: &str, used, reset_h: u64| Limit {
        name: name.into(),
        used,
        resets: Some(now + reset_h * 3_600_000),
        read_at: now,
    };
    let app = &mut open_app_with(cx, |sb| {
        limits::record(
            &sb.state,
            CLAUDE.id,
            None,
            &[
                fresh("5h", 41., 2),
                fresh("Week", 83., 72),
                fresh("Fable", 34., 72),
            ],
        )
        .unwrap();
        limits::record(
            &sb.state,
            ANTIGRAVITY.id,
            None,
            &[
                fresh("Week", 0., 72),
                fresh("5h", 0., 4),
                fresh("Claude and GPT models", 40.84, 72),
                fresh("Claude and GPT models 5h", 81.69, 3),
            ],
        )
        .unwrap();
        limits::record(
            &sb.state,
            CODEX.id,
            None,
            &[Limit {
                name: "Week".into(),
                used: 88.,
                resets: Some(now - 7 * 86_400_000),
                read_at: now - 14 * 86_400_000,
            }],
        )
        .unwrap();
        let config = Config {
            claude: true,
            codex: true,
            codex_acp: false,
            antigravity: true,
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| {
        label(app, "rail.limit.claude").is_some() && label(app, "rail.limit.antigravity").is_some()
    });

    assert_eq!(
        label(app, "rail.limit.claude").as_deref(),
        Some("Claude 17% left")
    );
    assert_eq!(
        label(app, "rail.limit.antigravity").as_deref(),
        Some("Antigravity 18% left")
    );
    assert!(
        app.find("rail.limit.codex").is_none(),
        "its reset has passed"
    );

    let claude_el = app.find("rail.limit.claude").unwrap();
    let agy_el = app.find("rail.limit.antigravity").unwrap();
    assert!(claude_el.bounds().top() < agy_el.bounds().top());
    assert!(
        app.find("rail.meter.fill.claude")
            .is_some_and(|e| e.visible())
    );
    assert!(
        app.find("rail.meter.fill.antigravity")
            .is_some_and(|e| e.visible())
    );

    let hover_tip = |app: &mut VisualTestContext, id: &'static str| -> String {
        app.update(|w, cx| w.hover("rail.settings", cx));
        settle(app);
        app.update(|w, cx| w.hover(id, cx));
        settle(app);
        app.executor().advance_clock(Duration::from_secs(1));
        settle(app);
        app.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .filter(|t| t.visible())
                .map(|t| t.text().to_owned())
                .collect::<Vec<_>>()
                .join("\n")
        })
    };

    let claude_tip = hover_tip(app, "rail.limit.claude");
    assert!(
        claude_tip.contains("Claude · 5-hour, 59% left"),
        "{claude_tip}"
    );
    assert!(
        claude_tip.contains("Claude · Week, 17% left"),
        "{claude_tip}"
    );
    assert!(
        claude_tip.contains("Claude · Fable, 66% left"),
        "{claude_tip}"
    );
    assert!(!claude_tip.contains("Antigravity · "), "{claude_tip}");

    let agy_tip = hover_tip(app, "rail.limit.antigravity");
    assert!(
        agy_tip.contains("Antigravity · Week, 100% left"),
        "{agy_tip}"
    );
    assert!(
        agy_tip.contains("Antigravity · 5-hour, 100% left"),
        "{agy_tip}"
    );
    assert!(
        agy_tip.contains("Antigravity · Claude and GPT models, 59% left"),
        "{agy_tip}"
    );
    assert!(
        agy_tip.contains("Antigravity · Claude and GPT models 5h, 18% left"),
        "{agy_tip}"
    );

    app.click("rail.limit.antigravity");
    assert!(app.find("usage").is_some_and(|e| e.visible()));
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
fn overview_and_working_now_follow_the_active_workspace(cx: &mut TestAppContext) {
    let mut other = String::new();
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        other = sb.state.save_workspace("Other".into(), None).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let (original, repo) =
        app.workspace(|w, _| (w.id().unwrap().to_owned(), w.repos()[0].path.clone()));
    app.update(|_, cx| {
        chat::ask(
            repo.clone(),
            "wait overview-gate; say Job complete".into(),
            cx,
        )
    });
    act(app, "panel.events");
    wait_until(app, |app| app.find(("right.turn", 0usize)).is_some());
    let working = app.update(|_, cx| chat::find(&repo, 0, cx).unwrap());
    app.workspace(|w, cx| w.switch(other.clone(), cx));
    wait_until(app, |app| {
        label(app, "overview.heading").as_deref() == Some("Overview · Other")
    });
    assert!(app.find("overview.page").is_some());
    assert!(app.find(("overview.workingChats", 0usize)).is_none());
    assert!(app.find(("right.turn", 0usize)).is_none());

    std::fs::write(app.sb.path("claude/overview-gate"), "").unwrap();
    wait_until(app, |app| {
        app.update(|_, cx| working.read(cx).state(cx) == chat::State::Done)
    });
    assert!(app.find(("overview.completed.open", 0usize)).is_none());
    app.workspace(|w, cx| w.switch(original.clone(), cx));
    wait_until(app, |app| {
        app.workspace(|w, _| w.id() == Some(original.as_str()))
            && app.find(("overview.completed.open", 0usize)).is_some()
    });
    assert!(app.find(("overview.workingChats", 0usize)).is_none());
    assert_eq!(
        label(app, ("overview.completed.open", 0usize)).as_deref(),
        Some("Main checkouts")
    );
    app.click(("overview.completed.open", 0usize));
    wait_until(app, |app| {
        app.workspace(|w, _| {
            w.id() == Some(original.as_str())
                && matches!(w.shown(), Some(Doc::Chat { repo: shown, n: 0 }) if shown == &repo)
        })
    });
}

#[gpui_kit::test]
fn a_done_row_opens_its_chat_when_main_has_the_same_tab_number(cx: &mut TestAppContext) {
    let mut mission = String::new();
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        let ws = &sb.state.get_settings().workspaces[0].id;
        mission = sessions::new_mission(&sb.state, Some(ws)).unwrap().1.id;
    });
    let (ws, repo) = app.workspace(|w, _| (w.id().unwrap().to_owned(), w.repos()[0].path.clone()));
    app.update(|_, cx| {
        chat::session(&repo, 0, cx);
        let chat = kernel::chat::local(ws, mission.clone(), repo.clone(), 0, vec![], cx);
        assert!(chat.update(cx, |c, cx| c.send("say mission complete", cx)));
    });
    wait_until(app, |app| {
        label(app, ("overview.completed.open", 0usize)).is_some_and(|s| s == "say mission complete")
    });
    app.click(("overview.completed.open", 0usize));
    wait_until(app, |app| {
        app.workspace(|w, _| {
            w.session_id() == mission
                && matches!(w.shown(), Some(Doc::Chat { repo: shown, n: 0 }) if shown == &repo)
        })
    });
    app.click("page.today");
    assert!(app.find("overview.completed").is_none());
}

#[gpui_kit::test]
fn a_failed_chat_can_restart_from_its_missions_attention_card(cx: &mut TestAppContext) {
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let checkout = worktree(sb, "api", "repair");
        std::fs::write(checkout.join("draft.txt"), "Local work\n").unwrap();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, ws, "Repair", &[checkout.display().to_string()])
            .unwrap()
            .id;
        claude(sb, &detached_core::testutil::claude::fake());
        detached_core::chat_settings::Preset::save(&sb.state, |p| {
            p.choices("claude").mode = Some("ask".into());
        })
        .unwrap();
    });
    let session_row = SharedString::from(format!("sessions.row.{session}"));
    let status = |app: &mut VisualTestContext| {
        app.find(session_row.clone())
            .and_then(|row| row.description().map(String::from))
            .unwrap_or_default()
    };
    enter_room(app, &session);
    wait_until(app, |app| {
        status(app)
            .lines()
            .any(|line| line.starts_with("Repository: ") && line.ends_with("●1"))
    });
    let repository = status(app)
        .lines()
        .find(|line| line.starts_with("Repository: "))
        .unwrap()
        .to_owned();
    app.click("room.prompt.input");
    app.input("die");
    app.click("room.prompt.send");
    wait_until(app, |app| app.find("chat.restart").is_some());
    let (row, chat) = app.update(|_, cx| {
        let Some(Doc::Chat { repo, n }) = kernel::workspace::Workspace::get(cx).shown() else {
            panic!("Expected the failed conversation")
        };
        let chat = chat::find(repo, *n, cx).unwrap();
        let c = chat.read(cx);
        assert_eq!(c.state(cx), chat::State::Failed);
        assert_eq!(c.owner().unwrap().1, session);
        (c.scope().ui_key("needs.failed", &[c.id()]), chat)
    });
    app.click(session_row.clone());
    wait_until(app, |app| {
        app.find(SharedString::from(row.clone())).is_some()
    });
    let failed = status(app);
    assert!(
        failed.lines().any(|line| line == "Chat: Failed"),
        "{failed}"
    );
    assert!(failed.lines().any(|line| line == repository), "{failed}");
    app.click("page.today");
    app.click(SharedString::from(format!("{row}.restart")));
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat.read(cx)
                .current()
                .is_some_and(|s| s.read(cx).state == kernel::session::State::Idle)
        })
    });
    assert!(
        app.find(SharedString::from(format!("{row}.restart")))
            .is_none()
    );
}

#[gpui_kit::test]
fn today_shows_what_is_ready_and_what_works(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let clean = worktree(sb, "api", "renewal");
        let dirty = worktree(sb, "web", "checkout");
        sb.commit(&clean, "work.txt", "done\n", "session work");
        write(&dirty, [("draft.txt", "pending\n")]);
        for (name, tree) in [("Renewal", clean), ("Checkout", dirty)] {
            sessions::adopt(&sb.state, &ws, name, &[tree.display().to_string()]).unwrap();
        }
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| app.find("overview.ready.0").is_some());

    for id in [
        "overview.page",
        "overview.summary",
        "overview.ready",
        "overview.ready.0",
        "overview.working.0",
        "overview.dispatch",
    ] {
        assert!(app.find(id).is_some_and(|e| e.visible()), "missing {id}");
    }
    assert_eq!(app.find("page.today").unwrap().selected(), Some(true));
    assert_eq!(
        label(app, "overview.ready").as_deref(),
        Some("Ready for review · 1")
    );
    assert!(
        label(app, "overview.summary")
            .unwrap()
            .contains("1 ready for review")
    );
    assert_eq!(label(app, "overview.ready.0").as_deref(), Some("Renewal"));
    assert_eq!(
        label(app, "overview.working.0").as_deref(),
        Some("Checkout")
    );
    app.click("overview.dispatch");
    assert_eq!(
        label(app, "palette").as_deref(),
        Some("Switch Session or Tab")
    );
    app.press("escape");
    assert!(app.find("palette").is_none());
}

#[gpui_kit::test]
fn an_empty_mission_opens_its_first_chat_and_restores_the_active_chat(cx: &mut TestAppContext) {
    let mut id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        id = sessions::new_mission(&sb.state, None).unwrap().1.id;
    });
    let row = SharedString::from(format!("sessions.row.{id}"));
    app.click(row.clone());
    wait_until(app, |app| app.find("chat.composer").is_some());
    let first = app.workspace(|w, _| w.shown().cloned().unwrap());
    app.click("chat.composer");
    app.input("Keep the first chat as a draft");
    let button = SharedString::from(format!("sessions.newChat.{id}"));
    app.update(|w, cx| {
        use gpui_kit::test::TestWindowExt;
        w.hover(row.clone(), cx);
        w.click(button, cx);
    });
    wait_until(app, |app| {
        app.workspace(|w, _| matches!(w.shown(), Some(doc @ Doc::Chat { .. }) if doc != &first))
    });
    let second = app.workspace(|w, cx| {
        let active = w.shown().cloned().unwrap();
        // The dock still has its selected chat if the separate workspace selection is absent.
        w.set_shown(None, cx);
        active
    });
    app.click("sessions.row.main");
    app.click(row);
    wait_until(app, |app| {
        app.workspace(|w, _| w.session_id() == id && w.shown() == Some(&second))
    });
}

#[gpui_kit::test]
fn an_empty_mission_is_reachable_as_its_chat_tab(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("menu.new");
    wait_until(app, |app| app.find("chat.composer").is_some());
    let (id, doc) = app.workspace(|w, _| {
        assert!(w.session_tab_only());
        assert!(w.session_repos().is_empty());
        assert!(matches!(w.shown(), Some(Doc::Chat { n: 0, .. })));
        (w.session_id().to_owned(), w.shown().cloned())
    });
    assert_eq!(label(app, "title.session").as_deref(), Some("New mission"));
    assert!(app.find("mission.chat").is_some());
    assert!(app.find("mission.panel.sheet").is_none());
    assert!(app.find("sessions.provision").is_none());
    let row = SharedString::from(format!("sessions.row.{id}"));
    assert_eq!(app.find(row.clone()).unwrap().selected(), Some(true));
    assert_eq!(label(app, row.clone()).as_deref(), Some("New mission"));

    app.click("page.today");
    assert!(app.find(row.clone()).is_some());
    assert!(app.find("overview.ready").is_none());
    assert!(app.find("overview.working").is_some());
    app.click("sessions.row.main");
    app.update(|w, cx| actions::dispatch(w, cx, "session.next"));
    assert!(app.workspace(|w, _| w.session_id() == id));
    app.click("sessions.row.main");
    assert!(app.workspace(|w, _| w.session_id() == sessions::MAIN));
    app.press("secondary-k");
    wait_until(app, |app| {
        app.find(("palette.row", 0usize))
            .is_some_and(|r| r.label() == Some("New mission") && r.description() == r.label())
    });
    assert_eq!(
        (0usize..)
            .map_while(|i| app.find(("palette.row", i)))
            .filter(|r| {
                r.label() == Some("New mission")
                    && matches!(r.description(), Some("New mission" | "Tab"))
            })
            .count(),
        1
    );
    app.input("New mission");
    let chat_row = |app: &mut VisualTestContext| {
        (0usize..4).find(|&i| {
            app.find(("palette.row", i)).is_some_and(|r| {
                r.label() == Some("New mission")
                    && r.description() == Some("New mission · Conductor")
            })
        })
    };
    wait_until(app, |app| chat_row(app).is_some());
    let index = chat_row(app).unwrap();
    app.click(("palette.row", index));
    wait_until(app, |app| app.find("chat.composer").is_some());
    assert!(app.workspace(|w, _| w.session_id() == id && w.shown() == doc.as_ref()));

    app.click("page.today");
    app.click("menu.new");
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
fn the_menu_picks_the_mission_being_made_and_then_the_one_made(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("menu.new");
    wait_until(app, |app| app.find("chat.send").is_some());
    app.input("pong");
    app.press("enter");
    wait_until(app, |app| {
        label(app, "title.session").as_deref() == Some("pong")
    });

    new_session_form(app);
    let selected = |app: &mut VisualTestContext, id| app.find(id).unwrap().selected();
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
    assert_eq!(selected(app, "sessions.row.main"), Some(false));
    assert_eq!(label(app, "title.session").as_deref(), Some("Provisioned"));
}

#[gpui_kit::test]
fn needs_you_shows_live_asks_with_inline_actions_and_cmd_j(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());

    app.update(|_, cx| chat::ask(repo_path.clone(), "wait ask-gate; ask".into(), cx));
    std::fs::write(app.sb.path("claude/ask-gate"), "").unwrap();
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&repo_path, 0, cx)
                .is_some_and(|c| c.read(cx).state(cx) == chat::State::Waiting)
        })
    });

    assert!(app.find("overview.page").is_none());
    act(app, "panel.events");
    assert!(
        app.find(("right.turn", 0usize))
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.contains("Write notes.txt"))
    );
    app.update(|w, cx| w.hover(("right.turn.open", 0usize), cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text().contains("Write notes.txt")
        }));
    });
    assert_eq!(
        app.find(("right.turn.open", 0usize)).unwrap().description(),
        Some("Waiting for you")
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

    app.click("page.today");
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
    wait_until(app, |cx| cx.find("overview.needs").is_none());
}

#[gpui_kit::test]
fn overview_question_card_disables_send_until_an_option_is_picked(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());

    app.update(|_, cx| chat::ask(repo_path.clone(), "question".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| kernel::waiting::Waiting::get(cx).entries().next().is_some())
    });

    app.click("page.today");
    assert_eq!(
        app.find(("needs.opt", 0usize)).unwrap().selected(),
        Some(false)
    );
    assert_eq!(
        app.find(("needs.opt", 1usize)).unwrap().selected(),
        Some(false)
    );
    assert_eq!(
        app.find(("needs.answer", 0usize)).unwrap().disabled(),
        Some(true)
    );

    app.click(("needs.answer", 0usize));
    assert!(app.find("overview.needs").is_some());
    assert!(app.find("ask.sheet").is_none());

    app.click(("needs.opt", 1usize));
    assert_eq!(
        app.find(("needs.opt", 1usize)).unwrap().selected(),
        Some(true)
    );
    assert_eq!(app.find(("needs.answer", 0usize)).unwrap().disabled(), None);

    app.click(("needs.answer", 0usize));
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&repo_path, 0, cx).is_some_and(|chat| {
                chat.read(cx).feed(cx).any(|(_, item)| {
                    matches!(item, kernel::session::Item::Text(t) if t.contains("Right"))
                })
            })
        })
    });
    wait_until(app, |cx| cx.find("overview.needs").is_none());
}

#[gpui_kit::test]
fn events_list_live_turns_with_stop_events_and_processes(cx: &mut TestAppContext) {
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

    act(app, "panel.events");
    wait_until(app, |cx| cx.find(("right.turn", 0usize)).is_some());
    assert!(app.find("right.working").is_some_and(|e| e.visible()));
    assert!(app.find(("right.stop", 0usize)).is_some());
    assert_eq!(
        label(app, ("right.event", 0usize)).as_deref(),
        Some("Build cache warmed")
    );
    assert!(app.find("right.processes").is_some_and(|e| e.visible()));
    assert!(app.find(("right.proc", 0usize)).is_some());
    assert!(app.find(("right.proc.log", 0usize)).is_none());

    app.update(|w, cx| {
        w.hover(("right.turn", 0usize), cx);
        w.click(("right.stop", 0usize), cx);
    });
    settle(app);
    wait_until(app, |cx| cx.find(("right.turn", 0usize)).is_none());
    assert!(app.find("right.working").is_none());

    app.click(("right.proc", 0usize));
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
fn the_conductor_names_its_mission_once(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("menu.new");
    wait_until(app, |app| app.find("chat.composer").is_some());
    app.click("chat.composer");
    app.input(r#"act {"action": "name", "args": {"name": "Faster search"}}"#);
    app.press("enter");
    wait_until(app, |app| {
        label(app, "title.session").as_deref() == Some("Faster search")
    });
    let (ws, id) = app.workspace(|w, _| (w.id().unwrap().to_owned(), w.session_id().to_owned()));
    let again = sessions::name_mission(&app.sb.state, &ws, &id, "Other").unwrap_err();
    assert_eq!(
        again.to_string(),
        "The owner named this session; keep its name."
    );
}

#[gpui_kit::test]
fn the_menu_scrolls_many_missions_between_its_pages_and_its_foot(cx: &mut TestAppContext) {
    let mut last_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = repo(sb, "api");
        for i in 0..16 {
            let branch = format!("s-{i:02}");
            let tree = sb.path(&format!("worktrees/api-{branch}"));
            sb.git(
                &api,
                &["worktree", "add", "-b", &branch, tree.to_str().unwrap()],
            );
            let set = sessions::adopt(
                &sb.state,
                &ws,
                &format!("Session {i:02}"),
                &[tree.display().to_string()],
            )
            .unwrap();
            if i == 15 {
                last_id = set.id;
            }
        }
    });
    app.simulate_resize(size(px(1400.), px(700.)));
    let menu = app.find("rail").unwrap().bounds();
    for id in [
        "workspaces",
        "page.history",
        "menu.machine",
        "rail.settings",
    ] {
        let at = app.find(id).unwrap_or_else(|| panic!("missing {id}"));
        assert!(
            at.visible() && at.bounds().bottom() <= menu.bottom(),
            "{id}"
        );
    }

    let last = SharedString::from(format!("sessions.row.{last_id}"));
    let viewport = app.find("middle").unwrap().bounds();
    let before = app.find(last.clone()).unwrap().bounds();
    assert!(
        before.bottom() > viewport.bottom(),
        "16th session should start below the scroll viewport"
    );
    app.update(|w, cx| {
        w.scroll("middle", ScrollDelta::Pixels(point(px(0.), px(-2000.))), cx);
    });
    let after = app.find(last.clone()).unwrap().bounds();
    assert!(
        after.top() >= viewport.top() && after.bottom() <= viewport.bottom() + px(1.),
        "16th session should scroll into view: {after:?} vs {viewport:?}"
    );
    app.click(last);
    assert_eq!(app.workspace(|w, _| w.session_id().to_owned()), last_id);
}

#[gpui_kit::test]
fn overview_header_waiting_and_completed_cards_stay_bounded_at_narrow_130_percent(
    cx: &mut TestAppContext,
) {
    let long_ws = "Very Long Workspace Name For Overview Header Truncation Check";
    let long_repo = "very-long-repository-name-for-overview-waiting-card-meta-truncation";
    let app = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        sb.state.save_workspace(long_ws.into(), Some(ws)).unwrap();
        repo(sb, long_repo);
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(900.), px(700.)));

    let page = app.find("overview.page").unwrap().bounds();
    let finish = app.find("overview.finish").unwrap().bounds();
    let history = app.find("overview.history").unwrap().bounds();
    let dispatch = app.find("overview.dispatch").unwrap().bounds();
    assert!(app.find("overview.jump").is_none());
    assert!((finish.center().y - history.center().y).abs() < px(2.));
    assert!((history.center().y - dispatch.center().y).abs() < px(2.));
    assert!(dispatch.right() <= page.right() + px(1.));

    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());
    let long_cmd = "cargo test --workspace --all-targets -- very-long-unbroken-command-argument-that-must-truncate-without-pushing-deny-and-allow-buttons-off-the-card-edge-at-130-percent";
    let long_done = "Completed refactoring every module across the workspace with a very long final status summary line that must truncate inside the completed card instead of overflowing the Dismiss button";
    let prompt = format!(r#"wait ask-gate; ask Bash {{"command":"{long_cmd}"}}; say {long_done}"#);
    app.update(|_, cx| chat::ask(repo_path.clone(), prompt, cx));
    std::fs::write(app.sb.path("claude/ask-gate"), "").unwrap();
    app.click("page.today");
    wait_until(app, |cx| cx.find(("needs.deny", 0usize)).is_some());
    let page = app.find("overview.page").unwrap().bounds();
    let preview = app.find(("needs.preview", 0usize)).unwrap().bounds();
    let deny = app.find(("needs.deny", 0usize)).unwrap().bounds();
    let allow = app.find(("needs.allow", 0usize)).unwrap().bounds();
    assert!((deny.center().y - allow.center().y).abs() < px(2.));
    assert!(preview.right() <= deny.left() + px(1.));
    assert!(preview.size.height <= px(64.));
    assert!(allow.right() <= page.right() + px(1.));

    app.click(("needs.allow", 0usize));
    wait_until(app, |cx| {
        cx.find(("overview.completed.open", 0usize)).is_some()
    });
    let open = app
        .find(("overview.completed.open", 0usize))
        .unwrap()
        .bounds();
    let dismiss = app
        .find("overview.completed.dismiss.main")
        .unwrap()
        .bounds();
    assert!(open.right() <= dismiss.left() + px(1.));
    assert!(dismiss.right() <= page.right() + px(1.));
}

#[gpui_kit::test]
fn docs_and_history_open_on_leader_move_and_act(cx: &mut TestAppContext) {
    use detached_core::sessions;
    use kernel::doc::Doc;

    let app = &mut open_app_with(cx, |sb| {
        let dir = repo(sb, "app");
        std::fs::create_dir_all(dir.join("docs/decisions")).unwrap();
        sb.commit(
            &dir,
            "docs/INDEX.md",
            "- docs/arch.md — arch — read when working on arch.\n",
            "index",
        );
        sb.commit(
            &dir,
            "docs/arch.md",
            "# Arch\n\n## Overview\n\nHello.\n",
            "arch",
        );
        sb.commit(
            &dir,
            "docs/decisions/2026-01-01-choice.md",
            "# Choice\n\nDecided.\n",
            "decision",
        );
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        for (branch, name) in [
            ("old-work-a", "Alpha archive"),
            ("old-work-b", "Beta archive"),
        ] {
            let tree = sb.path(branch).display().to_string();
            sb.git(&dir, &["worktree", "add", "-b", branch, &tree]);
            let set = sessions::adopt(&sb.state, &ws, name, &[tree]).unwrap();
            sessions::archive(&sb.state, &ws, &set.id).unwrap();
        }
    });

    // Leader D opens Docs screen, loads docs via Interest, j/k/Ctrl+N/P move, Enter opens file.
    app.press("secondary-shift-space");
    app.press("d");
    wait_until(app, |cx| cx.find(("docs.screen.row", 1usize)).is_some());
    assert_eq!(
        app.find(("docs.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    app.press("j");
    assert_eq!(
        app.find(("docs.screen.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    app.press("ctrl-p");
    assert_eq!(
        app.find(("docs.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    app.press("enter");
    assert!(app.find("docs.screen").is_none());
    wait_until(app, |cx| {
        matches!(cx.workspace(|w, _| w.shown().cloned()), Some(Doc::File(_)))
            && cx.find("markdown").is_some()
    });

    // Leader A opens History with the keyboard in its search; Enter reads what is found first.
    app.press("secondary-shift-space");
    app.press("a");
    wait_until(app, |cx| cx.find(("history.mission", 1usize)).is_some());
    app.input("beta");
    wait_until(app, |cx| cx.find(("history.mission", 1usize)).is_none());
    app.press("enter");
    wait_until(app, |cx| cx.find("history.bringBack").is_some());
    app.click("history.bringBack");
    wait_until(app, |cx| {
        cx.workspace(|w, _| w.session_name() == "Beta archive")
    });
    assert!(app.find("history.page").is_none());
}

#[gpui_kit::test]
fn overview_hides_zero_summary_duplicate_jump_and_neutral_pills_and_docks_dispatch(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let idle = worktree(sb, "api", "idle");
        sessions::adopt(&sb.state, &ws, "Idle", &[idle.display().to_string()]).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| app.find("overview.working.0").is_some());

    assert!(app.find("overview.jump").is_none());
    assert!(app.find("overview.summary").is_none());

    let heading = app.find("overview.heading").unwrap().bounds();
    let dispatch_el = app.find("overview.dispatch").unwrap();
    assert_eq!(dispatch_el.role(), Some(gpui_kit::Role::Button));
    let dispatch = dispatch_el.bounds();
    assert!((heading.center().y - dispatch.center().y).abs() < px(4.));

    app.update(|w, cx| w.hover("overview.dispatch", cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text().contains("Find a session, chat, tab, or !123")
        }));
    });

    assert!(app.update(|w, cx| {
        w.render_frame(cx);
        w.within("overview.working.0")
            .try_find("overview.pill")
            .is_none()
    }));
    assert!(
        app.find("overview.working.0")
            .unwrap()
            .description()
            .is_some_and(|d| d.contains("No activity"))
    );

    let idle_tree = app.sb.path("api-idle");
    app.sb.commit(&idle_tree, "work.txt", "done\n", "ready");
    let canonical = detached_core::os::canonical(&idle_tree).unwrap();
    app.update(|_, cx| kernel::invalidate::status(cx, canonical.to_str().unwrap()).detach());
    wait_until(app, |app| app.find("overview.ready.0").is_some());

    assert_eq!(
        label(app, "overview.summary").as_deref(),
        Some("1 ready for review")
    );
    let heading = app.find("overview.heading").unwrap().bounds();
    let summary = app.find("overview.summary").unwrap().bounds();
    assert!((heading.center().y - summary.center().y).abs() < px(6.));
    app.update(|w, cx| w.hover("overview.summary", cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text() == "1 ready for review"
        }));
    });
    let heading_text = label(app, "overview.heading").unwrap();
    app.update(|w, cx| w.hover("overview.heading", cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible() && t.path().contains(&"tooltip-popup".into()) && t.text() == heading_text
        }));
    });
    assert!(app.update(|w, cx| {
        w.render_frame(cx);
        w.within("overview.ready.0")
            .try_find("overview.pill")
            .is_some_and(|p| p.label() == Some("Ready for review"))
    }));
}
