use crate::common::*;
use detached_app::settings;
use detached_core::skills::{BLOCK, Config};
use detached_core::store::{Kind, RepoStore};
use gpui_kit::TestAppContext;
use std::path::Path;

fn skill(dir: &Path, text: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), text).unwrap();
}

fn label(cx: &mut TestApp, id: &'static str) -> String {
    cx.find(id).unwrap().label().unwrap().to_string()
}

#[gpui_kit::test]
fn the_skills_page_lists_each_skill_with_its_source_and_stops_reading_agents(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        let claude = sb.path("claude").display().to_string();
        let mut env = sb.state.env.write().unwrap();
        env.vars.push(("CLAUDE_CONFIG_DIR".into(), claude));
        drop(env);
        let r = repo(sb, "main");
        let local = [("SKILL.md".into(), b"local".to_vec())].into();
        let store = RepoStore::open(&sb.state, &r).unwrap();
        store
            .write(&sb.state, Kind::Skills, "lint", &local)
            .unwrap();
        skill(&r.join(".detached/skills/team"), "team");
        skill(
            &sb.path("home/.agents/skills/lint"),
            "---\ndescription: Lints\n---\n",
        );
    });
    let main = cx.sb.path("repos/main").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(main.clone()), cx));
    cx.update(|_, cx| settings::open(cx, "skills"));
    wait_until(cx, |cx| cx.find("skills.Agents.lint").is_some());
    assert_eq!(label(cx, "skills.Local.lint"), "lint · local");
    assert_eq!(
        label(cx, "skills.Shared.team"),
        "team · shared · needs acceptance on the Sharing page"
    );
    assert_eq!(
        label(cx, "skills.Agents.lint"),
        "lint · ~/.agents · overridden by local"
    );
    let agents = cx.sb.path("home/.agents/skills").display().to_string();
    assert_eq!(
        label(cx, "skills.folder.Agents"),
        format!("~/.agents: {agents}")
    );
    assert_eq!(label(cx, "skills.folder.Agents.path"), agents);
    assert_eq!(cx.find("skills.agents").unwrap().checked(), Some(true));
    cx.click("skills.agents");
    wait_until(cx, |cx| cx.find("skills.Agents.lint").is_none());
    assert_eq!(
        label(cx, "skills.folder.Agents"),
        format!("~/.agents: {agents} · not read")
    );
    assert_eq!(cx.find("skills.agents").unwrap().checked(), Some(false));
    let config = cx.update(|_, cx| kernel::core(cx).get_settings().block::<Config>(BLOCK));
    assert_eq!(
        config,
        Some(Config {
            agents: false,
            ..Config::default()
        })
    );
}

#[gpui_kit::test]
fn the_skills_page_reads_and_edits_the_selected_host(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use kernel::remote::{LinkState, Remote};
    use kernel::workspace::Workspace;

    let host = cx.new_app();
    let sb = Sandbox::new();
    skill(&sb.path("home/.agents/skills/host"), "Host skill");
    let Sandbox { dir: _dir, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());

    let app = &mut open_app_with(cx, |sb| {
        skill(&sb.path("home/.agents/skills/client"), "Client skill");
    });
    let remote =
        host.read(|host| app.update(|_, cx| Remote::loopback("home".into(), workspace, host, cx)));
    wait_until(app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| w.switch_scope(&scope, cx));
    app.update(|_, cx| settings::open(cx, "skills"));
    wait_until(app, |cx| cx.find("skills.Agents.host").is_some());
    assert!(app.find("skills.Agents.client").is_none());
    app.click("skills.agents");
    wait_until(app, |cx| {
        cx.find("skills.agents").and_then(|toggle| toggle.checked()) == Some(false)
    });
    assert!(app.find("skills.Agents.host").is_none());
    assert!(!host.read(|cx| {
        kernel::core(cx)
            .get_settings()
            .block::<Config>(BLOCK)
            .unwrap()
            .agents
    }));
    assert!(
        app.sb
            .state
            .get_settings()
            .block::<Config>(BLOCK)
            .unwrap_or_default()
            .agents
    );
}

#[gpui_kit::test]
fn retry_recovers_a_shared_skill_and_returns_to_an_empty_list(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let root = repo(sb, "main");
        skill(&root.join(".detached/skills/team"), "team skill");
    });
    let state = |cx: &mut gpui_kit::VisualTestContext| {
        format!(
            "error={:?}, loading={}, retry={:?}, team={:?}, empty={:?}, sharing={}, confirm={}",
            cx.find("skills.error")
                .and_then(|e| e.label().map(str::to_owned)),
            cx.find("skills.loading").is_some(),
            cx.find("skills.retry").map(|e| e.disabled()),
            cx.find("skills.Shared.team")
                .and_then(|e| e.label().map(str::to_owned)),
            cx.find("skills.empty")
                .and_then(|e| e.label().map(str::to_owned)),
            cx.find("settings.sharing").is_some(),
            cx.find("sharing.focus.team.Shared.confirm").is_some(),
        )
    };
    let root = app.sb.path("repos/main");
    let store = root.join(".git");
    let saved = app.sb.path("parked-git");
    let name = root.display().to_string();
    app.workspace(|w, cx| w.set_current(Some(name), cx));
    std::fs::rename(&store, &saved).unwrap();
    app.update(|_, cx| settings::open(cx, "skills"));
    wait_until_or(app, |cx| cx.find("skills.error").is_some(), state);
    assert!(app.find("skills.loading").is_none());
    assert!(app.find("skills.retry").is_some());
    assert!(app.find("skills.Shared.team").is_none());
    std::fs::rename(&saved, &store).unwrap();
    app.click("skills.retry");
    wait_until_or(app, |cx| cx.find("skills.Shared.team").is_some(), state);
    assert!(app.find("skills.error").is_none());
    assert_eq!(
        label(app, "skills.Shared.team"),
        "team · shared · needs acceptance on the Sharing page"
    );
    reveal_setting(app, "skills.review.Shared.team");
    app.click("skills.review.Shared.team");
    wait_until_or(app, |cx| cx.find("settings.sharing").is_some(), state);
    reveal_setting(app, "sharing.focus.review");
    app.click("sharing.focus.review");
    wait_until_or(
        app,
        |cx| cx.find("sharing.focus.team.Shared.confirm").is_some(),
        state,
    );
    reveal_setting(app, "sharing.backToSkills");
    app.click("sharing.backToSkills");
    wait_until_or(app, |cx| cx.find("skills.Shared.team").is_some(), state);
    std::fs::rename(
        root.join(".detached/skills/team"),
        app.sb.path("parked-team"),
    )
    .unwrap();
    app.click("skills.refresh");
    wait_until_or(app, |cx| cx.find("skills.empty").is_some(), state);
    assert_eq!(label(app, "skills.empty"), "No skills found.");
    for stale in ["skills.error", "skills.loading", "skills.Shared.team"] {
        assert!(app.find(stale).is_none());
    }
}

#[gpui_kit::test]
fn skills_untrusted_review_subrow_and_long_name_hold_layout_at_130_percent(
    cx: &mut TestAppContext,
) {
    let long = "very-long-untrusted-skill-name-for-layout-stability-regression";
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "main");
        sb.state.change_text_size(|_| 130).unwrap();
        skill(&r.join(".detached/skills").join(long), "long skill");
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(768.)));
    let main = cx.sb.path("repos/main").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(main), cx));
    cx.update(|_, cx| settings::open(cx, "skills"));

    let row_id = format!("skills.Shared.{long}");
    let review_id = format!("skills.review.Shared.{long}");
    wait_until(cx, |cx| cx.find(review_id.clone()).is_some());

    let page = cx.find("settings.skills").unwrap().bounds();
    let row_b = cx.find(row_id).unwrap().bounds();
    let review_b = cx.find(review_id).unwrap().bounds();
    assert!(
        review_b.top() >= row_b.bottom() - gpui_kit::px(1.),
        "Review in Sharing sits on a sub-row below skill row: {review_b:?} vs {row_b:?}"
    );
    assert!(
        row_b.right() <= page.right() + gpui_kit::px(1.),
        "skill row stays inside page: {row_b:?} vs {page:?}"
    );
    assert!(
        review_b.right() <= page.right() + gpui_kit::px(1.),
        "Review in Sharing stays inside page: {review_b:?} vs {page:?}"
    );
}

#[gpui_kit::test]
fn skills_repo_picker_switches_to_other_repo_without_changing_current(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let a = repo(sb, "api");
        let w = repo(sb, "web");
        skill(&a.join(".detached/skills/api-only"), "api skill");
        skill(&w.join(".detached/skills/web-only"), "web skill");
    });
    let api = cx.sb.path("repos/api").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    cx.update(|_, cx| settings::open(cx, "skills"));
    wait_until(cx, |cx| {
        cx.find("settings.project")
            .is_some_and(|e| e.label() == Some("Project · api"))
            && cx.find("skills.Shared.api-only").is_some()
    });
    assert!(cx.find("skills.Shared.web-only").is_none());

    let chosen = (0usize..4)
        .find(|&n| {
            cx.find(("settings.nav.project", n))
                .is_some_and(|e| e.label() == Some("web"))
        })
        .unwrap();
    cx.click(("settings.nav.project", chosen));
    wait_until(cx, |cx| {
        cx.find("skills.Shared.web-only").is_some() && cx.find("skills.Shared.api-only").is_none()
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn the_skills_page_lists_a_plugin_skill_and_its_toggle_hides_it_from_agent_read(
    cx: &mut TestAppContext,
) {
    use detached_core::plugins;
    use kernel::host::{self, Identity};

    let app = &mut open_app_with(cx, |sb| {
        let claude = sb.path("claude").display().to_string();
        let mut env = sb.state.env.write().unwrap();
        env.vars.push(("CLAUDE_CONFIG_DIR".into(), claude));
        drop(env);
        repo(sb, "main");
        let src = sb.path("outline");
        std::fs::create_dir_all(src.join("skills/find-docs")).unwrap();
        std::fs::write(
            src.join("plugin.toml"),
            "detached = 1\nid = \"outline\"\nname = \"Outline\"\n",
        )
        .unwrap();
        skill(
            &src.join("skills/find-docs"),
            "---\ndescription: Search Outline first\n---\nSearch Outline.",
        );
        skill(&sb.path("claude/skills/find-docs"), "User copy.");
        let p = plugins::install(&sb.state, &src, &plugins::Scope::Global).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
    });
    let main = app.sb.path("repos/main").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(main), cx));
    app.update(|_, cx| settings::open(cx, "skills"));
    wait_until(app, |cx| {
        cx.find("skills.Plugin.outline.find-docs").is_some()
            && cx.find("skills.toggle.Plugin.outline.find-docs").is_some()
    });
    assert_eq!(
        label(app, "skills.Plugin.outline.find-docs"),
        "find-docs · Outline"
    );
    assert!(
        label(app, "skills.folder.Plugin.outline").starts_with("Outline: "),
        "{}",
        label(app, "skills.folder.Plugin.outline")
    );
    assert_eq!(
        label(app, "skills.User.find-docs"),
        "find-docs · ~/.claude · overridden by plugin"
    );
    assert_eq!(
        app.find("skills.toggle.Plugin.outline.find-docs")
            .unwrap()
            .checked(),
        Some(true)
    );

    let read_skills = |app: &mut TestApp| {
        let task = app.update(|_, cx| {
            host::query(
                cx,
                &Identity::owner(),
                r#"{ skills(query: "outline") { name body } }"#,
            )
        });
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(task).unwrap()
    };
    let before = read_skills(app);
    assert_eq!(before["data"]["skills"][0]["name"], "find-docs");

    app.click("skills.toggle.Plugin.outline.find-docs");
    wait_until(app, |cx| {
        cx.find("skills.toggle.Plugin.outline.find-docs")
            .and_then(|t| t.checked())
            == Some(false)
    });
    assert_eq!(
        label(app, "skills.Plugin.outline.find-docs"),
        "find-docs · Outline · turned off"
    );

    let after = read_skills(app);
    assert_eq!(after["data"]["skills"], serde_json::json!([]));
}
