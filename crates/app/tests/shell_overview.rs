use std::path::PathBuf;
use std::time::Duration;

use crate::common::*;
use detached_app::{actions, chat};
use detached_core::adapters::{BLOCK, CLAUDE, CODEX, Config};
use detached_core::backend::Limit;
use detached_core::limits;
use detached_core::sessions;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    ElementId, ScrollDelta, SharedString, TestAppContext, VisualTestContext, point, px, size,
};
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
