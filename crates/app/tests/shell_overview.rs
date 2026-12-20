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
fn the_rail_loads_saved_limits_without_a_chat_and_hides_an_unsupported_backend(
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
fn the_rail_shows_antigravity_limits_after_agents_scan(cx: &mut TestAppContext) {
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
fn the_rail_shows_one_row_per_provider_in_order_with_hover_and_stale(cx: &mut TestAppContext) {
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
        label(app, "rail.limit.claude").is_some()
            && label(app, "rail.limit.antigravity").is_some()
            && label(app, "rail.limit.codex").is_some()
    });

    assert_eq!(
        label(app, "rail.limit.claude").as_deref(),
        Some("Claude 59% left")
    );
    assert_eq!(
        label(app, "rail.limit.antigravity").as_deref(),
        Some("Antigravity 18% left")
    );
    assert_eq!(
        label(app, "rail.limit.codex").as_deref(),
        Some("Codex stale")
    );

    let claude_el = app.find("rail.limit.claude").unwrap();
    let agy_el = app.find("rail.limit.antigravity").unwrap();
    let codex_el = app.find("rail.limit.codex").unwrap();
    assert!(
        claude_el.bounds().top() < agy_el.bounds().top()
            && agy_el.bounds().top() < codex_el.bounds().top(),
        "expected Claude, Antigravity, Codex order: {:?} / {:?} / {:?}",
        claude_el.bounds(),
        agy_el.bounds(),
        codex_el.bounds()
    );
    assert!(
        app.find("rail.meter.fill.claude")
            .is_some_and(|e| e.visible())
    );
    assert!(
        app.find("rail.meter.fill.antigravity")
            .is_some_and(|e| e.visible())
    );
    assert!(app.find("rail.meter.fill.codex").is_none());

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

    let codex_tip = hover_tip(app, "rail.limit.codex");
    assert!(
        codex_tip.contains("Codex · Week, stale · 12% left · 88% used"),
        "{codex_tip}"
    );
    assert!(codex_tip.contains("Reset time passed"), "{codex_tip}");
    assert!(codex_tip.contains("Data from 14 d"), "{codex_tip}");

    app.click("rail.limit.antigravity");
    assert!(app.find("usage").is_some_and(|e| e.visible()));
}

#[gpui_kit::test]
fn the_rail_falls_back_to_week_when_provider_has_no_5h_window(cx: &mut TestAppContext) {
    let now = detached_core::os::now() as u64 * 1000;
    let fresh = |name: &str, used| Limit {
        name: name.into(),
        used,
        resets: Some(now + 72 * 3_600_000),
        read_at: now,
    };
    let app = &mut open_app_with(cx, |sb| {
        limits::record(
            &sb.state,
            CLAUDE.id,
            None,
            &[fresh("Fable", 92.), fresh("Week", 35.)],
        )
        .unwrap();
        limits::record(
            &sb.state,
            CODEX.id,
            None,
            &[fresh("Alpha", 20.), fresh("Beta", 60.)],
        )
        .unwrap();
        let config = Config {
            claude: true,
            codex: true,
            codex_acp: false,
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| {
        label(app, "rail.limit.claude").is_some() && label(app, "rail.limit.codex").is_some()
    });
    assert_eq!(
        label(app, "rail.limit.claude").as_deref(),
        Some("Claude 65% left")
    );
    assert_eq!(
        label(app, "rail.limit.codex").as_deref(),
        Some("Codex 40% left")
    );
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
    app.click("rail.overview");
    app.click("title.rightRail");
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
        label(app, ("overview.completed.open", 0usize)).is_some_and(|s| s == "New mission")
    });
    app.click(("overview.completed.open", 0usize));
    wait_until(app, |app| {
        app.workspace(|w, _| {
            w.session_id() == mission
                && matches!(w.shown(), Some(Doc::Chat { repo: shown, n: 0 }) if shown == &repo)
        })
    });
    app.click("rail.overview");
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
    app.click(session_row.clone());
    app.click("sessions.fold");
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
    app.click("rail.overview");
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

    assert!(
        app.find("shell.right").is_none(),
        "right rail is hidden on first start"
    );
    app.click("title.rightRail");

    for id in [
        "workspaces",
        "title.needs",
        "title.newMission",
        "sync.fetch",
        "sync.pull",
        "sessions",
        "rail.overview",
        "rail.review",
        "sessions.row.main",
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
        "right.events",
    ] {
        assert!(app.find(id).is_some_and(|e| e.visible()), "missing {id}");
    }
    assert!(app.find("rail.plugins").is_none());
    assert!(app.find("rail.plugins.manage").is_none());
    assert!(app.find("right.working").is_none());
    assert!(app.find("right.processes").is_none());
    assert!(app.find("shell.rail").is_none());
    assert!(app.find("session.explorer").is_none());
    assert_eq!(app.find("rail.overview").unwrap().selected(), Some(true));
    assert_eq!(label(app, "rail.review.count").as_deref(), Some("1"));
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
    for id in [
        SharedString::from("sessions.row.main"),
        SharedString::from(format!("sessions.row.{ready_id}")),
        SharedString::from(format!("sessions.row.{working_id}")),
    ] {
        let row = app.find(id.clone()).unwrap();
        assert!(
            row.bounds().size.height <= rail::row() + px(2.),
            "{id} should stay one line when idle: {:?}",
            row.bounds()
        );
    }
    assert!(
        app.find(SharedString::from(format!(
            "sessions.row.{ready_id}.subLeft"
        )))
        .is_none()
    );
    let ready_tip = app
        .find(SharedString::from(format!("sessions.row.{ready_id}")))
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(
        ready_tip.contains("renewal · 1 repo · Ready for review"),
        "{ready_tip}"
    );
    let working_tip = app
        .find(SharedString::from(format!("sessions.row.{working_id}")))
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(
        working_tip.contains("checkout · 1 repo · ●1"),
        "{working_tip}"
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
    app.click("sessions.fold");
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
    assert!(app.find("shell.rail").is_some_and(|e| e.visible()));
    assert!(app.find("sessions").is_none());
    assert!(app.find("session.explorer").is_none());
    app.click("sessions.fold");
    assert!(app.find("sessions").is_some_and(|e| e.visible()));
    let row = SharedString::from(format!("sessions.row.{id}"));
    assert!(app.find("rail.chats").is_none());
    assert_eq!(app.find(row.clone()).unwrap().selected(), Some(true));
    assert_eq!(label(app, row.clone()).as_deref(), Some("New mission"));
    let Some(Doc::Chat { repo, n }) = &doc else {
        unreachable!()
    };
    let child = SharedString::from(format!("sessions.chat.{id}.{repo}.{n}"));
    let conductor_icon = SharedString::from(format!("{child}.conductor"));
    assert!(app.find(child.clone()).is_none());
    app.click(SharedString::from(format!("sessions.expand.{id}")));
    let chat_el = app.find(child).unwrap();
    assert!(chat_el.visible());
    assert!(!chat_el.label().unwrap().starts_with("Conductor · "));
    assert!(chat_el.description().unwrap().starts_with("Conductor · "));
    assert!(app.find(conductor_icon).is_some_and(|e| e.visible()));
    app.click("title.chatOnly");
    assert!(app.find("chat.only").is_some());
    app.click("title.chatTab");
    assert!(app.find("chat.only").is_none());
    assert!(app.find("doc.session-overview").is_none());

    app.click("rail.overview");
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

    app.click("rail.overview");
    app.click("title.newMission");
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
    if app.find("sessions").is_none() {
        app.click("sessions.fold");
    }
    let selected = |app: &mut VisualTestContext, id| app.find(id).unwrap().selected();
    assert!(app.find("rail.chats").is_none());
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
    assert!(app.find("rail.chats").is_none());
    assert_eq!(selected(app, "sessions.row.main"), Some(false));
    assert_eq!(label(app, "title.session").as_deref(), Some("Provisioned"));
}

#[gpui_kit::test]
fn the_rail_form_is_the_owners_choice_and_collapses_at_narrow_width(cx: &mut TestAppContext) {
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
    assert!(app.find("shell.right").is_none());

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
    assert!(app.find("shell.right").is_none());
    assert_eq!(
        label(app, "title.session").as_deref(),
        Some("Renewal 1 repo")
    );
    app.update(|w, cx| w.hover("title.session", cx));
    settle(app);
    app.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    settle(app);
    assert!(
        app.update(|w, cx| {
            w.render_frame(cx);
            gpui_kit::base::test_support::texts(w)
                .into_iter()
                .any(|t| t.visible() && t.text().contains("base "))
        }),
        "base SHA moves into title.session hover tooltip"
    );

    let slim = app.find(SharedString::from(format!("rail.session.{id}")));
    assert_eq!(slim.and_then(|e| e.selected()), Some(true));
    app.click("rail.session.main");
    assert!(app.workspace(|w, _| w.session_id() == sessions::MAIN));
    assert_eq!(
        app.find("rail.session.main").unwrap().selected(),
        Some(true)
    );

    app.press("secondary-2");
    assert!(app.find("sessions").is_some());
    assert!(app.find("rail.plugins").is_none());
    assert!(app.find("rail.plugins.manage").is_none());
    assert!(app.find("shell.rail").is_none());

    app.click("rail.overview");
    assert!(app.find("overview.page").is_some_and(|e| e.visible()));
    assert!(app.find("sessions").is_some());
    assert!(app.find("shell.rail").is_none());
    app.press("secondary-2");
    assert!(app.find("sessions").is_none());
    assert!(app.find("shell.rail").is_some());
    app.press("secondary-2");
    assert!(app.find("sessions").is_some());
    assert!(app.find("shell.right").is_none());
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
fn needs_you_shows_live_asks_with_inline_actions_and_cmd_j(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());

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
    assert_eq!(label(app, "title.needs").as_deref(), Some("Needs you · 1"));
    app.click("rail.overview");
    app.click("title.rightRail");
    assert_eq!(
        label(app, ("needs.preview", 0usize)).as_deref(),
        Some("Write notes.txt")
    );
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
    wait_until(app, |cx| cx.find("overview.needs").is_none());
    assert_eq!(label(app, "title.needs").as_deref(), Some("Needs you"));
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

    app.click("rail.overview");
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
    app.click("title.rightRail");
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

fn trigger_right_rail(cx: &mut VisualTestContext) {
    if cfg!(target_os = "windows") {
        cx.update(|w, cx| actions::dispatch(w, cx, "panel.rightRail"));
        settle(cx);
    } else {
        cx.press("secondary-alt-b");
    }
}

#[gpui_kit::test]
fn title_bar_right_rail_button_and_hotkey_toggle_rail_with_live_turn_count(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    assert!(app.find("title.rightRail").is_some_and(|e| e.visible()));
    assert!(app.find("shell.right").is_none());

    app.click("title.rightRail");
    assert!(app.find("shell.right").is_some());
    trigger_right_rail(app);
    assert!(app.find("shell.right").is_none());
    trigger_right_rail(app);
    assert!(app.find("shell.right").is_some());
    app.click("title.rightRail");
    assert!(app.find("shell.right").is_none());

    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());
    app.update(|_, cx| chat::ask(repo_path.clone(), "wait turn-gate; hi".into(), cx));
    wait_until(app, |cx| {
        label(cx, "title.rightRail").is_some_and(|l| l.contains("1 live"))
    });
    std::fs::write(app.sb.path("claude/turn-gate"), "").unwrap();
    wait_until(app, |cx| {
        label(cx, "title.rightRail").is_some_and(|l| !l.contains("live"))
    });
}

#[gpui_kit::test]
fn right_rail_hidden_and_hotkey_ignored_in_review_chat_only_and_new_session(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("sessions.row.main");
    assert!(app.find("shell.right").is_none());

    app.click("rail.review");
    assert!(app.find("title.rightRail").is_none());
    trigger_right_rail(app);
    assert!(app.find("shell.right").is_none());
    app.click("sessions.row.main");
    assert!(app.find("shell.right").is_none());

    app.click("title.chatOnly");
    wait_until(app, |cx| cx.find("chat.only").is_some());
    assert!(app.find("title.rightRail").is_none());
    trigger_right_rail(app);
    assert!(app.find("shell.right").is_none());
    app.click("title.sessionRoom");
    assert!(app.find("shell.right").is_none());

    app.click("sessions.new");
    wait_until(app, |cx| cx.find("title.rightRail").is_none());
    trigger_right_rail(app);
    assert!(app.find("shell.right").is_none());
    app.click("rail.session.main");
    assert!(app.find("shell.right").is_none());
}

#[gpui_kit::test]
fn slim_rail_scrolls_many_sessions_with_pinned_footer_and_repos_entry(cx: &mut TestAppContext) {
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
    assert!(app.find("rail.repos").is_some_and(|e| e.visible()));
    app.click("rail.repos");
    wait_until(app, |cx| cx.find("tab.repos").is_some());

    assert!(app.find("shell.rail").is_some());
    assert!(app.find("rail.sessions").is_some());
    let rail = app.find("shell.rail").unwrap().bounds();
    for id in [
        "rail.repos",
        "sessions.new",
        "sessions.archive",
        "rail.settings",
    ] {
        let btn = app.find(id).unwrap_or_else(|| panic!("missing {id}"));
        assert!(btn.visible(), "{id} must stay visible");
        assert!(
            btn.bounds().bottom() <= rail.bottom() + px(1.),
            "{id} overflowed bottom of slim rail: {:?} > {:?}",
            btn.bounds().bottom(),
            rail.bottom()
        );
    }

    let last = SharedString::from(format!("rail.session.{last_id}"));
    let viewport = app.find("rail.sessions").unwrap().bounds();
    let before = app.find(last.clone()).unwrap().bounds();
    assert!(
        before.bottom() > viewport.bottom(),
        "16th session should start below the scroll viewport"
    );
    app.update(|w, cx| {
        w.scroll(
            "rail.sessions",
            ScrollDelta::Pixels(point(px(0.), px(-2000.))),
            cx,
        );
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

    let needs_zero = app.find("title.needs").unwrap().bounds();
    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());
    let long_cmd = "cargo test --workspace --all-targets -- very-long-unbroken-command-argument-that-must-truncate-without-pushing-deny-and-allow-buttons-off-the-card-edge-at-130-percent";
    let long_done = "Completed refactoring every module across the workspace with a very long final status summary line that must truncate inside the completed card instead of overflowing the Dismiss button";
    let prompt = format!(r#"wait ask-gate; ask Bash {{"command":"{long_cmd}"}}; say {long_done}"#);
    app.update(|_, cx| chat::ask(repo_path.clone(), prompt, cx));
    wait_until(app, |cx| cx.find("doc.chat").is_some());
    std::fs::write(app.sb.path("claude/ask-gate"), "").unwrap();
    wait_until(app, |cx| {
        label(cx, "title.needs").as_deref() == Some("Needs you · 1")
    });
    let needs_one = app.find("title.needs").unwrap().bounds();
    assert!(needs_zero.size.width < needs_one.size.width);
    assert!(app.find("title.newMission").unwrap().bounds().right() <= px(900.));

    app.click("rail.overview");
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
fn docs_and_archive_screens_open_on_leader_move_act_and_open_tabs(cx: &mut TestAppContext) {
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

    // Leader D + Shift+Enter opens Docs dock tab.
    app.press("secondary-shift-space");
    app.press("d");
    wait_until(app, |cx| cx.find("docs.screen").is_some());
    app.press("shift-enter");
    assert!(app.find("docs.screen").is_none());
    wait_until(app, |cx| cx.find("docs.app").is_some());

    // Leader A opens Session Archive screen, Ctrl+N/P move, Enter resumes, Shift+Enter opens tab.
    app.press("secondary-shift-space");
    app.press("a");
    wait_until(app, |cx| cx.find(("archive.screen.row", 1usize)).is_some());
    assert_eq!(
        app.find(("archive.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    app.press("ctrl-n");
    assert_eq!(
        app.find(("archive.screen.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    app.press("ctrl-p");
    assert_eq!(
        app.find(("archive.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    let resumed = app
        .find(("archive.screen.row", 0usize))
        .unwrap()
        .label()
        .unwrap()
        .to_owned();
    app.press("enter");
    assert!(app.find("archive.screen").is_none());
    // Resuming selects the session when its job ends, which replaces the center.
    wait_until(app, |cx| {
        let id = cx.workspace(|w, _| {
            w.sessions()
                .iter()
                .find(|s| s.name == resumed && s.archived.is_none())
                .map(|s| s.id.clone())
        });
        id.is_some_and(|id| {
            cx.find(SharedString::from(format!("rail.session.{id}")))
                .or_else(|| cx.find(SharedString::from(format!("sessions.row.{id}"))))
                .is_some_and(|row| row.selected() == Some(true))
        })
    });

    app.press("secondary-shift-space");
    app.press("a");
    wait_until(app, |cx| cx.find("archive.screen").is_some());
    app.press("shift-enter");
    assert!(app.find("archive.screen").is_none());
    wait_until(app, |cx| cx.find("sessions.archive.page").is_some());
}

#[gpui_kit::test]
fn idle_session_rows_are_one_line_and_active_ones_expand_to_two(cx: &mut TestAppContext) {
    let mut idle_id = String::new();
    let mut busy_id = String::new();
    let mut busy_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let clean = worktree(sb, "api", "idle-branch");
        let active = worktree(sb, "web", "active-branch");
        busy_path = active.display().to_string();
        idle_id = sessions::adopt(&sb.state, &ws, "Idle", &[clean.display().to_string()])
            .unwrap()
            .id;
        busy_id = sessions::adopt(&sb.state, &ws, "Active", &[busy_path.clone()])
            .unwrap()
            .id;
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let idle_row = SharedString::from(format!("sessions.row.{idle_id}"));
    let idle_sub = SharedString::from(format!("sessions.row.{idle_id}.subLeft"));
    let busy_row = SharedString::from(format!("sessions.row.{busy_id}"));
    let busy_sub = SharedString::from(format!("sessions.row.{busy_id}.subLeft"));

    wait_until(app, |app| {
        app.find(idle_row.clone())
            .and_then(|e| e.description().map(str::to_owned))
            .is_some_and(|d| d.contains("idle-branch · 1 repo · clean"))
    });
    assert!(app.find(idle_sub).is_none());
    let idle_bounds = app.find(idle_row).unwrap().bounds();
    assert!(
        idle_bounds.size.height <= rail::row() + px(2.),
        "idle session must be one line: {idle_bounds:?}"
    );

    app.click(busy_row.clone());
    app.click("sessions.fold");
    app.update(|_, cx| chat::ask(busy_path.clone(), "wait busy-gate; say done".into(), cx));
    wait_until(app, |app| app.find(busy_sub.clone()).is_some());
    let busy_bounds = app.find(busy_row.clone()).unwrap().bounds();
    assert!(
        busy_bounds.size.height > rail::row() + px(4.),
        "active session expands to two lines: {busy_bounds:?}"
    );

    std::fs::write(app.sb.path("claude/busy-gate"), "").unwrap();
    wait_until(app, |app| app.find(busy_sub.clone()).is_none());
    assert!(app.find(busy_row).unwrap().bounds().size.height <= rail::row() + px(2.));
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
