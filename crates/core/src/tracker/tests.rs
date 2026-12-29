use std::env::consts::EXE_SUFFIX;
use std::fs;

use detached_forge_fake::Forge;

use super::*;
use crate::git::testutil::Sandbox;
use crate::jira::{JiraAccountInput, JiraFlavor};

fn install_fake_plugin(
    sb: &Sandbox,
    scope: &plugins::Scope,
    id: &str,
    name: &str,
    prefix: &str,
    tag: &str,
) -> Plugin {
    let dir = sb.path(&format!("src-{id}-{tag}"));
    fs::create_dir_all(&dir).unwrap();
    let bin_name = format!("fake_tracker{EXE_SUFFIX}");
    fs::copy(crate::testutil::fake_tracker(), dir.join(&bin_name)).unwrap();
    let toml = format!(
        r#"detached = 2
id = "{id}"
name = "{name}"
version = "0.1.0"

[tracker]
run = ["./{bin_name}", "--prefix", "{prefix}", "--tag", "{tag}"]
"#
    );
    fs::write(dir.join("plugin.toml"), toml).unwrap();
    let installed = plugins::install(&sb.state, &dir, scope).unwrap();
    plugins::set_on(&sb.state, &installed, true).unwrap();
    plugins::accept(&sb.state, &installed).unwrap();
    plugins::list(
        &sb.state,
        match scope {
            plugins::Scope::Workspace(ws) => Some(ws.as_str()),
            plugins::Scope::Global => None,
        },
    )
    .unwrap()
    .into_iter()
    .find(|p| p.scope == *scope && p.manifest.id == id)
    .unwrap()
}

#[test]
fn jira_tracker_implements_full_contract_against_forge_fake() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let acc = jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Work Cloud".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();

    let tracker = JiraTracker::new(&sb.state, &acc.id);
    assert_eq!(
        tracker.verify().unwrap(),
        VerifyResult::Ok {
            user: "Jane Dev".into()
        }
    );
    let projs = tracker.projects().unwrap();
    assert!(projs.iter().any(|p| p.key == "DET"));
    assert!(
        tracker
            .issue_types("DET")
            .unwrap()
            .iter()
            .any(|t| t == "Bug")
    );

    let page = tracker.search("project = DET", None, 50).unwrap();
    assert!(page.issues.iter().any(|i| i.key == "DET-101"));

    let detail = tracker.issue("DET-101").unwrap();
    assert_eq!(detail.issue.key, "DET-101");
    assert!(!detail.transitions.is_empty());

    let boards = tracker.boards(Some("DET")).unwrap();
    assert!(!boards.is_empty());
    let data = tracker.board(boards.first(), "").unwrap();
    assert!(!data.fallback);
    assert!(!data.columns.is_empty());
    assert!(data.issues.iter().any(|i| i.key == "DET-101"));

    let moved = tracker.transition("DET-101", "In Review").unwrap();
    assert_eq!(moved.status, "In Review");
    let commented = tracker.comment("DET-101", "Looks good").unwrap();
    assert_eq!(commented.key, "DET-101");
    let assigned = tracker.assign("DET-101", Assignee::Me).unwrap();
    assert_eq!(assigned.assignee.as_deref(), Some("Jane Dev"));
    let created = tracker
        .create(&CreateIssue {
            project: "DET".into(),
            issue_type: "Bug".into(),
            summary: "Tracker create test".into(),
            description: "Details".into(),
        })
        .unwrap();
    assert!(created.key.starts_with("DET-"));
}

#[test]
fn plugin_tracker_implements_full_contract_against_fake_tracker() {
    let sb = Sandbox::new();
    let plugin = install_fake_plugin(&sb, &plugins::Scope::Global, "linear", "Linear", "ENG", "");
    let tracker = PluginTracker::new(&sb.state, plugin);

    assert_eq!(
        tracker.verify().unwrap(),
        VerifyResult::Ok {
            user: "Alice Dev".into()
        }
    );
    let projs = tracker.projects().unwrap();
    assert_eq!(projs.len(), 1);
    assert_eq!(projs[0].key, "ENG");
    assert_eq!(projs[0].issue_types, vec!["Bug", "Feature", "Task"]);
    assert_eq!(
        tracker.issue_types("ENG").unwrap(),
        vec!["Bug", "Feature", "Task"]
    );

    let page = tracker.search("", None, 1).unwrap();
    assert_eq!(page.issues.len(), 1);
    assert_eq!(page.next_cursor.as_deref(), Some("1"));
    let page2 = tracker.search("", page.next_cursor.as_deref(), 1).unwrap();
    assert_eq!(page2.issues.len(), 1);
    assert_eq!(page2.next_cursor, None);

    let detail = tracker.issue("ENG-1").unwrap();
    assert_eq!(detail.issue.summary, "Fix PTY leak");
    assert_eq!(detail.transitions.len(), 4);

    let boards = tracker.boards(Some("ENG")).unwrap();
    assert_eq!(boards.len(), 1);
    assert_eq!(boards[0].id, "board_ENG");
    let data = tracker.board(boards.first(), "").unwrap();
    assert_eq!(data.columns.len(), 3);
    assert_eq!(data.issues.len(), 2);

    let moved = tracker.transition("ENG-1", "In Review").unwrap();
    assert_eq!(moved.status, "In Review");
    let commented = tracker.comment("ENG-1", "Opened MR !84.").unwrap();
    assert_eq!(commented.key, "ENG-1");
    assert!(!commented.id.is_empty());
    let assigned = tracker.assign("ENG-1", Assignee::None).unwrap();
    assert_eq!(assigned.assignee, None);
    let created = tracker
        .create(&CreateIssue {
            project: "ENG".into(),
            issue_type: "Bug".into(),
            summary: "Race on close".into(),
            description: "Steps...".into(),
        })
        .unwrap();
    assert_eq!(created.key, "ENG-3");
    assert_eq!(created.status, "Todo");

    let refreshed = tracker.issue("ENG-1").unwrap();
    assert_eq!(refreshed.issue.status, "In Review");
    assert_eq!(refreshed.issue.assignee, None);
    assert_eq!(refreshed.issue.comments.len(), 2);
}

#[test]
fn prefix_precedence_prefers_workspace_plugin_over_global_plugin_over_jira() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let jira_acc = jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Jira".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();
    let ws_id = sb.state.save_workspace("Work".into(), None).unwrap();
    let map = project_sources(&sb.state, Some(&ws_id));
    assert_eq!(
        map.get("DET"),
        Some(&TrackerSource::Jira {
            account_id: jira_acc.id.clone()
        })
    );

    install_fake_plugin(
        &sb,
        &plugins::Scope::Global,
        "global-t",
        "Global T",
        "DET",
        "global",
    );
    let map = project_sources(&sb.state, Some(&ws_id));
    assert_eq!(
        map.get("DET"),
        Some(&TrackerSource::Plugin {
            scope: plugins::Scope::Global,
            id: "global-t".into()
        })
    );
    assert_eq!(
        map.get("OPS"),
        Some(&TrackerSource::Jira {
            account_id: jira_acc.id.clone()
        })
    );

    install_fake_plugin(
        &sb,
        &plugins::Scope::Workspace(ws_id.clone()),
        "ws-t",
        "Workspace T",
        "DET",
        "ws",
    );
    let map = project_sources(&sb.state, Some(&ws_id));
    assert_eq!(
        map.get("DET"),
        Some(&TrackerSource::Plugin {
            scope: plugins::Scope::Workspace(ws_id.clone()),
            id: "ws-t".into()
        })
    );
    let (_, detail) = get_issue(&sb.state, Some(&ws_id), None, "DET-1").unwrap();
    assert!(
        detail.issue.summary.contains("[ws]"),
        "{}",
        detail.issue.summary
    );
}

#[test]
fn plugin_fallback_board_pages_and_reports_more() {
    let install_with_count = |sb: &Sandbox, id: &str, count: usize| {
        let dir = sb.path(&format!("src-{id}"));
        fs::create_dir_all(&dir).unwrap();
        let bin_name = format!("fake_tracker{EXE_SUFFIX}");
        fs::copy(crate::testutil::fake_tracker(), dir.join(&bin_name)).unwrap();
        let toml = format!(
            "detached = 2\nid = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\n\n\
             [tracker]\nrun = [\"./{bin_name}\", \"--prefix\", \"ENG\", \"--count\", \"{count}\"]\n"
        );
        fs::write(dir.join("plugin.toml"), toml).unwrap();
        let installed = plugins::install(&sb.state, &dir, &plugins::Scope::Global).unwrap();
        plugins::set_on(&sb.state, &installed, true).unwrap();
        plugins::accept(&sb.state, &installed).unwrap();
        plugins::list(&sb.state, None)
            .unwrap()
            .into_iter()
            .find(|p| p.manifest.id == id)
            .unwrap()
    };

    let sb = Sandbox::new();
    let p60 = install_with_count(&sb, "paged-60", 60);
    let data = PluginTracker::new(&sb.state, p60).board(None, "").unwrap();
    assert_eq!(data.issues.len(), 60);
    assert!(!data.more);

    let p205 = install_with_count(&sb, "paged-205", 205);
    let cut = PluginTracker::new(&sb.state, p205).board(None, "").unwrap();
    assert_eq!(cut.issues.len(), 200);
    assert!(cut.more);

    let legacy: BoardData = serde_json::from_value(serde_json::json!({
        "board": null,
        "columns": [],
        "issues": []
    }))
    .unwrap();
    assert!(!legacy.more);
    assert!(serde_json::to_value(&legacy).unwrap().get("more").is_none());
}
