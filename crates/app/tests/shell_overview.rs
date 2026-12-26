use std::time::Duration;

use crate::common::*;
use detached_app::actions;
use detached_app::appearance::{Mode, set_mode};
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
use kit::tokens::height;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

#[gpui_kit::test]
fn the_menu_shows_a_saved_limit_and_hides_an_unsupported_backend(cx: &mut TestAppContext) {
    let now = detached_core::os::now() as u64 * 1000;
    let window = Limit {
        name: "Week".into(),
        used: 90.,
        resets: Some(now + 3_600_000),
        read_at: now - 2_100_000,
        of: vec![],
        disabled: false,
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
    assert!(app.find("rail.meter.claude").is_some_and(|e| e.visible()));
    for mode in [Mode::Light, Mode::Dark] {
        app.update(|_, cx| set_mode(mode, cx));
        let limit = app.find("rail.limit.claude").unwrap();
        assert!(limit.visible());
        assert!(
            limit.bounds().size.height <= height::menu_row() + px(1.),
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
fn antigravity_s_limits_are_read_after_the_agents_scan(cx: &mut TestAppContext) {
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
    wait_until(app, |app| app.find("settings.agents").is_some());
    let read = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            let limits = limits::Snapshot::load(kernel::core(cx)).unwrap();
            let left = limits.current(ANTIGRAVITY.id).iter().map(|l| 100. - l.used);
            left.map(|left| left.round() as i64).collect::<Vec<_>>()
        })
    };
    wait_until(app, |app| {
        let left = read(app);
        [69, 53, 75].iter().all(|n| left.contains(n))
    });
    app.press("escape");
    wait_until(app, |app| label(app, "rail.limit.antigravity").is_some());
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
        of: vec![],
        disabled: false,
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
                fresh("Week", 78., 72),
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
                of: vec![],
                disabled: false,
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
        Some("Antigravity 22% left"),
        "its default is a Gemini"
    );
    assert!(
        app.find("rail.limit.codex").is_none(),
        "its reset has passed"
    );

    let claude_el = app.find("rail.limit.claude").unwrap();
    let agy_el = app.find("rail.limit.antigravity").unwrap();
    assert!(claude_el.bounds().top() < agy_el.bounds().top());
    let claude_meter = app.find("rail.meter.claude").unwrap();
    let agy_meter = app.find("rail.meter.antigravity").unwrap();
    assert!(claude_meter.visible());
    assert!(agy_meter.visible());
    app.update(|w, _| {
        for (id, bar, name, word) in [
            ("rail.limit.claude", &claude_meter, "Claude", "17% left"),
            (
                "rail.limit.antigravity",
                &agy_meter,
                "Antigravity",
                "22% left",
            ),
        ] {
            let row = w.find(id).bounds();
            let of = |words: &str| {
                let mut shown = texts(w).into_iter().filter(|t| t.visible());
                let text = shown.find(|t| t.text() == words && t.path().contains(&id.into()));
                text.unwrap_or_else(|| panic!("no {words}")).bounds()
            };
            assert!(of(name).right() <= bar.bounds().left(), "{name}");
            assert!(of(word).right() <= row.right(), "{word}");
            assert!(bar.bounds().size.width > px(40.), "{name}");
        }
    });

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
        agy_tip.contains("Antigravity · Week, 22% left"),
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
fn the_menu_shows_the_active_models_limit_when_another_group_is_used_up(cx: &mut TestAppContext) {
    use detached_core::adapters::ANTIGRAVITY;
    let now = detached_core::os::now() as u64 * 1000;
    let bucket = |name: &str, used, of: &[&str]| Limit {
        name: name.into(),
        used,
        resets: Some(now + 3_600_000),
        read_at: now,
        of: of.iter().map(|&s| s.into()).collect(),
        disabled: false,
    };
    let app = &mut open_app_with(cx, |sb| {
        limits::record(
            &sb.state,
            ANTIGRAVITY.id,
            None,
            &[
                bucket("Week", 74., &["gemini"]),
                bucket("5h", 1., &["gemini"]),
                bucket("Claude and GPT models", 100., &["claude", "gpt"]),
            ],
        )
        .unwrap();
        let config = Config {
            antigravity: true,
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| label(app, "rail.limit.antigravity").is_some());
    assert_eq!(
        label(app, "rail.limit.antigravity").as_deref(),
        Some("Antigravity 26% left")
    );
    let tip = app
        .find("rail.limit.antigravity")
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(tip.contains("Antigravity · Week, 26% left"), "{tip}");
    assert!(
        tip.contains("Antigravity · Claude and GPT models, 0% left"),
        "{tip}"
    );
}

#[gpui_kit::test]
fn an_empty_mission_is_reachable_as_its_chat_tab(cx: &mut TestAppContext) {
    let mut id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        id = sessions::new_mission(&sb.state, None).unwrap().1.id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{id}")));
    wait_until(app, |app| app.find("chat.composer").is_some());
    let doc = app.workspace(|w, cx| {
        assert!(w.view(cx).session_tab_only());
        assert!(w.view(cx).session_repos().is_empty());
        assert!(matches!(w.view(cx).shown(), Some(Doc::Chat { n: 0, .. })));
        w.view(cx).shown().cloned()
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
    assert!(app.find("today.ready").is_none());
    open_all(app);
    app.update(|w, cx| actions::dispatch(w, cx, "session.next"));
    assert!(app.workspace(|w, cx| w.view(cx).session_id() == id));
    open_all(app);
    assert!(app.workspace(|w, cx| w.view(cx).session_id() == sessions::MAIN));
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
                r.label() == Some("New mission") && r.description() == Some("New mission · Lead")
            })
        })
    };
    wait_until(app, |app| chat_row(app).is_some());
    let index = chat_row(app).unwrap();
    app.click(("palette.row", index));
    wait_until(app, |app| app.find("chat.composer").is_some());
    assert!(
        app.workspace(|w, cx| w.view(cx).session_id() == id && w.view(cx).shown() == doc.as_ref())
    );

    app.press("secondary-w");
    wait_until(app, |app| {
        app.workspace(|w, cx| w.view(cx).session_id() == sessions::MAIN)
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
    app.input(r#"act {"action": "name", "args": {"name": "Faster search"}}"#);
    app.press("enter");
    wait_until(app, |app| {
        label(app, "title.session").as_deref() == Some("Faster search")
    });
    let (ws, id) = app.workspace(|w, cx| {
        (
            w.view(cx).id().unwrap().to_owned(),
            w.view(cx).session_id().to_owned(),
        )
    });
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
            if i == 0 {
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
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).session_id().to_owned()),
        last_id
    );
}

#[gpui_kit::test]
fn the_leader_opens_docs_and_history(cx: &mut TestAppContext) {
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

    // Leader D opens Docs with the keyboard in its filter; Enter opens what is found first.
    app.leader("d");
    wait_until(app, |cx| cx.find("docs.doc.docs/arch.md").is_some());
    app.input("choice");
    wait_until(app, |cx| cx.find("docs.doc.docs/arch.md").is_none());
    app.press("enter");
    wait_until(app, |cx| {
        let shown = cx.workspace(|w, cx| w.view(cx).shown().cloned());
        matches!(shown, Some(Doc::File(at)) if at.path.ends_with("-choice.md"))
            && cx.find("markdown").is_some()
    });

    // Leader A opens History with the keyboard in its search; Enter reads what is found first.
    app.leader("a");
    wait_until(app, |cx| cx.find(("history.mission", 1usize)).is_some());
    app.input("beta");
    wait_until(app, |cx| cx.find(("history.mission", 1usize)).is_none());
    app.press("enter");
    wait_until(app, |cx| cx.find("history.bringBack").is_some());
    app.click("history.bringBack");
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_name() == "Beta archive")
    });
    assert!(app.find("history.page").is_none());
}
