use std::env::consts::EXE_SUFFIX;
use std::fs;

use crate::common::*;
use detached_app::actions;
use detached_core::api;
use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
use detached_core::plugins;
use detached_core::types::{AccountInput, Provider};
use detached_forge_fake::{Forge, Kind, Project, Seed};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, TestAppContext, VisualTestContext};

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id)?.label().map(String::from)
}

fn row_texts(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Vec<String> {
    let id = id.into();
    cx.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::texts(w)
            .into_iter()
            .filter(|t| t.visible() && t.path().contains(&id))
            .map(|t| t.text().to_string())
            .collect()
    })
}

fn pick_menu_item(cx: &mut VisualTestContext, name: &str) {
    let item = (0usize..20)
        .map(|n| ("menu.item", n))
        .find(|&id| label(cx, id).as_deref() == Some(name))
        .unwrap_or_else(|| panic!("menu item {name:?}"));
    cx.click(item);
}

fn install_fake_tracker(sb: &Sandbox, id: &str, name: &str, prefix: &str) {
    install_fake_tracker_in(sb, &plugins::Scope::Global, id, name, prefix, true);
}

fn install_fake_tracker_in(
    sb: &Sandbox,
    scope: &plugins::Scope,
    id: &str,
    name: &str,
    prefix: &str,
    on: bool,
) -> plugins::Plugin {
    let dir = sb.path(&format!("plugin-{id}"));
    fs::create_dir_all(&dir).unwrap();
    let bin = format!("fake_tracker{EXE_SUFFIX}");
    fs::copy(detached_core::testutil::fake_tracker(), dir.join(&bin)).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        format!(
            "detached = 2\nid = \"{id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\", \"--prefix\", \"{prefix}\"]\n"
        ),
    )
    .unwrap();
    let p = plugins::install(&sb.state, &dir, scope).unwrap();
    plugins::accept(&sb.state, &p).unwrap();
    plugins::set_on(&sb.state, &p, on).unwrap();
    p
}

#[gpui_kit::test]
fn plugin_tracker_drives_branch_chip_board_and_source_picker(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.git(&r, &["switch", "-c", "ENG-1-fix-pty-leak"]);
        install_fake_tracker(sb, "linear", "Linear", "ENG");
        jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: cloud_url.clone(),
                email: "dev@example.com".into(),
                label: "Work Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
    });
    let cx = &mut app;
    cx.click("sessions.row.main");

    // The tag in the mission's head resolves ENG-1 from the plugin tracker.
    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("ENG-1 In Progress")
    });

    // Transition ENG-1 via the chip menu.
    cx.click("branch.jira");
    move_issue(cx, "In Review");
    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("ENG-1 In Review")
    });

    // Open Issues (Leader L): Linear plugin is the first source in precedence order.
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| cx.find(("jira.row", 0usize)).is_some());
    assert_eq!(label(cx, "jira.account").as_deref(), Some("Linear"));
    assert!(
        row_texts(cx, ("jira.row", 0usize))
            .iter()
            .any(|t| t == "ENG-1")
    );

    // Switch to Board mode and verify plugin columns, branch link chip, and transition.
    cx.update(|w, cx| w.within("jira.mode").click(("option", 1usize), cx));
    wait_until(cx, |cx| {
        cx.find("jira.board.card.ENG-1").is_some()
            && cx.find("jira.board.card.ENG-2").is_some()
            && cx.find("jira.board.branch.ENG-1").is_some()
    });
    assert_eq!(label(cx, "jira.board.picker").as_deref(), Some("ENG Board"));

    // Transition ENG-1 to Done via card context menu.
    cx.update(|w, cx| w.right_click("jira.board.card.ENG-1", cx));
    settle(cx);
    pick_menu_item(cx, "Move to › Done");
    wait_until(cx, |cx| {
        label(cx, "jira.board.card.ENG-1").is_some_and(|l| l.contains("(Done)"))
    });

    // Switch source in the header picker to Work Cloud (Jira) and verify Jira board loads.
    cx.click("jira.account");
    wait_until(cx, |cx| {
        (0usize..20).any(|n| label(cx, ("menu.item", n)).as_deref() == Some("Work Cloud"))
    });
    pick_menu_item(cx, "Work Cloud");
    wait_until(cx, |cx| {
        label(cx, "jira.account").as_deref() == Some("Work Cloud")
            && cx.find("jira.board.card.DET-101").is_some()
    });
}

#[gpui_kit::test]
fn plugin_tracker_offers_mr_open_transition(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let gitlab_url = forge.gitlab();
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.git(
            &r,
            &[
                "remote",
                "add",
                "origin",
                &format!("{gitlab_url}/group/app.git"),
            ],
        );
        sb.git(
            &r,
            &["update-ref", "refs/remotes/origin/ENG-1-mr-test", "HEAD"],
        );
        sb.git(
            &r,
            &[
                "switch",
                "-c",
                "ENG-1-mr-test",
                "--track",
                "origin/ENG-1-mr-test",
            ],
        );
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![],
                pipelines: vec![],
                issues: vec![],
                git: None,
            }],
        });
        api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                base_url: gitlab_url.clone(),
                username: "tester".into(),
                label: "GitLab".into(),
                token: Some("gitlab-token".into()),
            },
        )
        .unwrap();
        install_fake_tracker(sb, "linear", "Linear", "ENG");
    });
    let cx = &mut app;
    cx.click("sessions.row.main");

    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("ENG-1 In Progress")
    });
    cx.update(|w, cx| actions::dispatch(w, cx, "mr.create"));
    wait_until(cx, |cx| cx.find("mr.jiraMove").is_some());
}

#[gpui_kit::test]
fn opening_jira_chip_before_sources_load_keeps_jira_source(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.git(&r, &["switch", "-c", "DET-101-bugfix"]);
        install_fake_tracker(sb, "linear", "Linear", "ENG");
        jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: cloud_url.clone(),
                email: "dev@example.com".into(),
                label: "Work Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
    });
    let cx = &mut app;
    cx.click("sessions.row.main");

    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("DET-101 In Progress")
    });
    cx.click("branch.jira");
    wait_until(cx, |cx| cx.find("issue.open").is_some());
    cx.click("issue.open");
    wait_until(cx, |cx| {
        label(cx, "jira.account").as_deref() == Some("Work Cloud")
            && cx.find(("jira.row", 0usize)).is_some()
    });
    assert!(
        row_texts(cx, ("jira.row", 0usize))
            .iter()
            .any(|t| t == "DET-101")
    );
}

#[gpui_kit::test]
fn branch_chip_reloads_when_plugin_takes_over_prefix(cx: &mut TestAppContext) {
    let mut ws_plugin = None;
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.git(&r, &["switch", "-c", "ENG-1-takeover"]);
        install_fake_tracker(sb, "linear-global", "Linear Global", "ENG");
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        ws_plugin = Some(install_fake_tracker_in(
            sb,
            &plugins::Scope::Workspace(ws),
            "linear-ws",
            "Linear WS",
            "ENG",
            false,
        ));
    });
    let ws_plugin = ws_plugin.unwrap();
    let cx = &mut app;
    cx.click("sessions.row.main");

    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("ENG-1 In Progress")
    });
    cx.click("branch.jira");
    move_issue(cx, "In Review");
    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("ENG-1 In Review")
    });

    // Enabling the workspace plugin transfers ENG ownership; the chip must reload from it.
    cx.update(|_, cx| {
        let scope = kernel::workspace::Workspace::get(cx).scope().clone();
        scope
            .edit_plugin(cx, kernel::plugins::Edit::Enable((&ws_plugin).into(), true))
            .detach();
    });
    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("ENG-1 In Progress")
    });
}
