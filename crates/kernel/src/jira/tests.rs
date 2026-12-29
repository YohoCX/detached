
use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::sync::Arc;

use detached_core::git::testutil::Sandbox;
use detached_core::jira::{JiraAccountInput, JiraFlavor};
use detached_core::plugins;
use detached_forge_fake::Forge;
use gpui::TestAppContext;

use super::*;
use crate::calls::JiraEdit;
use crate::resource::Interest;
use crate::wait_until;
use crate::workspace::Workspace;

fn install_tracker_plugin(
    core: &AppState,
    dir_root: &std::path::Path,
    scope: &plugins::Scope,
    id: &str,
    prefix: &str,
    tag: &str,
) {
    let dir = dir_root.join(format!("plugin-{id}-{tag}"));
    fs::create_dir_all(&dir).unwrap();
    let bin = format!("fake_tracker{EXE_SUFFIX}");
    fs::copy(detached_core::testutil::fake_tracker(), dir.join(&bin)).unwrap();
    fs::write(
            dir.join("plugin.toml"),
            format!(
                "detached = 2\nid = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\", \"--prefix\", \"{prefix}\", \"--tag\", \"{tag}\"]\n"
            ),
        )
        .unwrap();
    let installed = plugins::install(core, &dir, scope).unwrap();
    plugins::set_on(core, &installed, true).unwrap();
    plugins::accept(core, &installed).unwrap();
}

#[gpui::test]
fn caches_issue_resource_and_refreshes_on_transition(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let cloud = jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Cloud".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();
    let cloud_src = TrackerSource::Jira {
        account_id: cloud.id.clone(),
    };
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, crate::settings::loaded);

    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let projects = cx.update(|cx| Interest::new(super::projects(cx, scope.clone()), cx));
    wait_until(cx, |cx| projects.read(cx).value.is_some());
    let map = cx.read(|cx| projects.read(cx).value.clone().unwrap());
    assert_eq!(map.get("DET"), Some(&cloud_src));
    assert_eq!(map.get("OPS"), Some(&cloud_src));

    let issue =
        cx.update(|cx| Interest::new(super::issue(cx, scope.clone(), None, "DET-101".into()), cx));
    wait_until(cx, |cx| issue.read(cx).value.is_some());
    let detail = cx.read(|cx| issue.read(cx).value.clone().unwrap());
    assert_eq!(detail.issue.status, "In Progress");
    let to_review = detail
        .transitions
        .iter()
        .find(|t| t.name == "In Review")
        .unwrap()
        .id
        .clone();

    let done = cx.read(|cx| {
        scope.edit_jira(
            cx,
            JiraEdit::Transition {
                source: None,
                key: "DET-101".into(),
                to: to_review,
            },
        )
    });
    cx.foreground_executor().block_test(done).unwrap();

    wait_until(cx, |cx| {
        issue
            .read(cx)
            .value
            .as_ref()
            .is_some_and(|d| d.issue.status == "In Review")
    });

    let boards_res = cx.update(|cx| {
        Interest::new(
            super::boards(cx, scope.clone(), Some(cloud_src.clone())),
            cx,
        )
    });
    wait_until(cx, |cx| boards_res.read(cx).value.is_some());
    let loaded_boards = cx.read(|cx| boards_res.read(cx).value.clone().unwrap());
    assert_eq!(loaded_boards.me.as_deref(), Some("Jane Dev"));
    assert_eq!(loaded_boards.boards.len(), 2);

    let board_res = cx.update(|cx| {
        Interest::new(
            super::board_data(
                cx,
                scope.clone(),
                Some(cloud_src.clone()),
                Some(loaded_boards.boards[0].clone()),
                String::new(),
            ),
            cx,
        )
    });
    wait_until(cx, |cx| board_res.read(cx).value.is_some());
    let data = cx.read(|cx| board_res.read(cx).value.clone().unwrap());
    assert_eq!(data.columns.len(), 4);
    assert_eq!(data.issues[0].status, "In Review");
}

#[gpui::test]
fn kernel_projects_apply_workspace_plugin_over_global_plugin_over_jira(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let cloud = jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Cloud".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();
    let ws_id = sb.state.save_workspace("Work".into(), None).unwrap();
    for (scope, id, prefix, tag) in [
        (plugins::Scope::Global, "global-tracker", "DET", "global"),
        (
            plugins::Scope::Workspace(ws_id.clone()),
            "ws-tracker",
            "DET",
            "ws",
        ),
        (plugins::Scope::Global, "linear", "ENG", "linear"),
    ] {
        install_tracker_plugin(&sb.state, sb.dir.path(), &scope, id, prefix, tag);
    }

    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, crate::settings::loaded);

    let scope = Scope::local(ws_id.clone());
    let projects = cx.update(|cx| Interest::new(super::projects(cx, scope.clone()), cx));
    wait_until(cx, |cx| projects.read(cx).value.is_some());
    let map = cx.read(|cx| projects.read(cx).value.clone().unwrap());
    assert_eq!(
        map.get("DET"),
        Some(&TrackerSource::Plugin {
            scope: plugins::Scope::Workspace(ws_id),
            id: "ws-tracker".into(),
        })
    );
    assert_eq!(
        map.get("ENG"),
        Some(&TrackerSource::Plugin {
            scope: plugins::Scope::Global,
            id: "linear".into(),
        })
    );
    assert_eq!(
        map.get("OPS"),
        Some(&TrackerSource::Jira {
            account_id: cloud.id,
        })
    );

    let issue =
        cx.update(|cx| Interest::new(super::issue(cx, scope.clone(), None, "DET-1".into()), cx));
    wait_until(cx, |cx| issue.read(cx).value.is_some());
    let detail = cx.read(|cx| issue.read(cx).value.clone().unwrap());
    assert!(
        detail.issue.summary.contains("[ws]"),
        "{}",
        detail.issue.summary
    );
}

#[test]
fn jira_act_without_account_returns_clear_error_and_card_includes_fields() {
    let sb = Sandbox::new();
    let act = TrackerAct::Transition {
        key: "DET-101".into(),
        to: "Done".into(),
        tracker: None,
    };
    let err = prepare_act(&sb.state, None, &act).err().unwrap();
    assert!(err.contains("No Jira account"), "{err}");

    let jira_info = TrackerInfo {
        source: TrackerSource::Jira {
            account_id: "j1".into(),
        },
        label: "Cloud".into(),
    };
    let comment_card = act_card(&Prepared {
        info: jira_info.clone(),
        op: PreparedOp::Comment {
            key: "DET-101".into(),
            summary: "Fix login".into(),
            status: "In Progress".into(),
            body: "Opened MR !9".into(),
        },
    });
    let input = comment_card.input.unwrap();
    assert_eq!(input["op"], "comment");
    assert_eq!(input["key"], "DET-101");
    assert_eq!(input["summary"], "Fix login");
    assert_eq!(input["body"], "Opened MR !9");

    let create_card = act_card(&Prepared {
        info: jira_info,
        op: PreparedOp::Create {
            project: "DET".into(),
            issue_type: "Bug".into(),
            summary: "Crash".into(),
            description: "Repro steps".into(),
        },
    });
    let input = create_card.input.unwrap();
    assert_eq!(input["op"], "create");
    assert_eq!(input["project"], "DET");
    assert_eq!(input["summary"], "Crash");
    assert_eq!(input["description"], "Repro steps");
}
