use crate::common::*;
use detached_app::settings;
use detached_core::settings::Settings;
use detached_core::settings::repo_defaults::{defaults_of, effective};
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

/// Unfolds the skills of `repo`, the one exception, in Settings › Repositories.
fn open_skills(cx: &mut TestApp, repo: &str) {
    cx.update(|_, cx| settings::open_repositories(cx, Some(repo.to_owned())));
    let toggle = ("repos.exception.skills.toggle", 0usize);
    reveal_setting(cx, toggle);
    cx.click(toggle);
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
    open_skills(cx, &main);
    wait_until(cx, |cx| cx.find("ex.0.skills.Agents.lint").is_some());
    assert_eq!(label(cx, "ex.0.skills.state.Local.lint"), "local");
    assert_eq!(
        label(cx, "ex.0.skills.state.Shared.team"),
        "shared, waits for your yes"
    );
    assert_eq!(
        label(cx, "ex.0.skills.state.Agents.lint"),
        "~/.agents, the one of local is used"
    );
    let agents = cx.sb.path("home/.agents/skills").display().to_string();
    assert_eq!(label(cx, "ex.0.skills.folder.Agents.path"), agents);
    assert_eq!(cx.find("ex.0.skills.agents").unwrap().checked(), Some(true));
    reveal_setting(cx, "ex.0.skills.agents");
    cx.click("ex.0.skills.agents");
    wait_until(cx, |cx| cx.find("ex.0.skills.Agents.lint").is_none());
    assert_eq!(
        cx.find("ex.0.skills.agents").unwrap().checked(),
        Some(false)
    );
    let own = |s: &Settings| effective(s, &s.workspaces[0].id, &main).skills;
    let own = cx.settings(own);
    assert!(own.is_own() && !own.value.agents && own.value.disabled.is_empty());
    assert!(cx.settings(|s| defaults_of(s, &s.workspaces[0].id).skills.agents));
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
    app.update(|_, cx| settings::open_repositories(cx, None));
    reveal_setting(app, "repos.default.skills.toggle");
    app.click("repos.default.skills.toggle");
    wait_until(app, |cx| cx.find("ws.skills.Agents.host").is_some());
    assert!(app.find("ws.skills.Agents.client").is_none());
    app.click("ws.skills.agents");
    wait_until(app, |cx| {
        cx.find("ws.skills.agents")
            .and_then(|toggle| toggle.checked())
            == Some(false)
    });
    assert!(app.find("ws.skills.Agents.host").is_none());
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
            cx.find("ex.0.skills.error")
                .and_then(|e| e.label().map(str::to_owned)),
            cx.find("ex.0.skills.loading").is_some(),
            cx.find("ex.0.skills.retry").map(|e| e.disabled()),
            cx.find("ex.0.skills.Shared.team")
                .and_then(|e| e.label().map(str::to_owned)),
            cx.find("ex.0.skills.empty")
                .and_then(|e| e.label().map(str::to_owned)),
            cx.find("settings.sharing").is_some(),
            cx.find("sharing.focus.team.Shared.confirm").is_some(),
        )
    };
    let root = app.sb.path("repos/main");
    let store = root.join(".git");
    let saved = app.sb.path("parked-git");
    let name = root.display().to_string();
    std::fs::rename(&store, &saved).unwrap();
    open_skills(app, &name);
    wait_until_or(app, |cx| cx.find("ex.0.skills.error").is_some(), state);
    assert!(app.find("ex.0.skills.loading").is_none());
    assert!(app.find("ex.0.skills.retry").is_some());
    assert!(app.find("ex.0.skills.Shared.team").is_none());
    std::fs::rename(&saved, &store).unwrap();
    reveal_setting(app, "ex.0.skills.retry");
    app.click("ex.0.skills.retry");
    wait_until_or(
        app,
        |cx| cx.find("ex.0.skills.Shared.team").is_some(),
        state,
    );
    assert!(app.find("ex.0.skills.error").is_none());
    assert_eq!(
        label(app, "ex.0.skills.state.Shared.team"),
        "shared, waits for your yes"
    );
    reveal_setting(app, "ex.0.skills.review.Shared.team");
    app.click("ex.0.skills.review.Shared.team");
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
    wait_until_or(
        app,
        |cx| cx.find("ex.0.skills.Shared.team").is_some(),
        state,
    );
    std::fs::rename(
        root.join(".detached/skills/team"),
        app.sb.path("parked-team"),
    )
    .unwrap();
    reveal_setting(app, "ex.0.skills.refresh");
    app.click("ex.0.skills.refresh");
    wait_until_or(app, |cx| cx.find("ex.0.skills.empty").is_some(), state);
    assert_eq!(label(app, "ex.0.skills.empty"), "No skills yet");
    for stale in [
        "ex.0.skills.error",
        "ex.0.skills.loading",
        "ex.0.skills.Shared.team",
    ] {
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
    open_skills(cx, &main);

    let row_id = format!("ex.0.skills.Shared.{long}");
    let review_id = format!("ex.0.skills.review.Shared.{long}");
    wait_until(cx, |cx| cx.find(review_id.clone()).is_some());

    let page = cx.find("ex.0.settings.skills").unwrap().bounds();
    let row_b = cx.find(row_id).unwrap().bounds();
    let review_b = cx.find(review_id).unwrap().bounds();
    assert!(
        review_b.bottom() <= row_b.bottom() + gpui_kit::px(1.),
        "The way to Sharing sits in its skill's row: {review_b:?} vs {row_b:?}"
    );
    assert!(
        row_b.right() <= page.right() + gpui_kit::px(1.),
        "skill row stays inside page: {row_b:?} vs {page:?}"
    );
    assert!(
        review_b.right() <= page.right() + gpui_kit::px(1.),
        "The way to Sharing stays inside page: {review_b:?} vs {page:?}"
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
    open_skills(app, &main);
    wait_until(app, |cx| {
        cx.find("ex.0.skills.Plugin.outline.find-docs").is_some()
            && cx
                .find("ex.0.skills.toggle.Plugin.outline.find-docs")
                .is_some()
    });
    assert_eq!(
        label(app, "ex.0.skills.state.Plugin.outline.find-docs"),
        "Outline"
    );
    assert_eq!(label(app, "ex.0.skills.folder.Plugin.outline"), "Outline");
    let folder = label(app, "ex.0.skills.folder.Plugin.outline.path");
    assert!(folder.ends_with("skills"), "{folder}");
    assert_eq!(
        label(app, "ex.0.skills.state.User.find-docs"),
        "~/.claude, the one of plugin is used"
    );
    assert_eq!(
        app.find("ex.0.skills.toggle.Plugin.outline.find-docs")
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

    app.click("ex.0.skills.toggle.Plugin.outline.find-docs");
    wait_until(app, |cx| {
        cx.find("ex.0.skills.toggle.Plugin.outline.find-docs")
            .and_then(|t| t.checked())
            == Some(false)
    });
    assert_eq!(
        label(app, "ex.0.skills.state.Plugin.outline.find-docs"),
        "Outline, off"
    );

    let after = read_skills(app);
    assert_eq!(after["data"]["skills"], serde_json::json!([]));
}
