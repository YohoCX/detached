use std::collections::HashSet;

use detached_forge_fake::Forge;
use serde_json::json;

use super::*;
use crate::git::testutil::Sandbox;

fn save_cloud(sb: &Sandbox, forge: &Forge, token: &str) -> JiraAccount {
    save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Work Cloud".into(),
            token: Some(token.into()),
        },
    )
    .unwrap()
}

fn save_dc(sb: &Sandbox, forge: &Forge, token: &str) -> JiraAccount {
    save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::DataCenter,
            base_url: forge.jira_dc(),
            email: String::new(),
            label: "Corp DC".into(),
            token: Some(token.into()),
        },
    )
    .unwrap()
}

#[test]
fn cloud_and_dc_search_detail_transitions_and_bad_token() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();

    // Cloud flavor: verify, myself, projects, default search, pagination, detail with ADF, transition
    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");
    assert_eq!(
        verify_account(&sb.state, &cloud.id).unwrap(),
        VerifyResult::Ok {
            user: "Jane Dev".into()
        }
    );
    let me = myself(&sb.state, Some(&cloud.id)).unwrap();
    assert_eq!(me.name, "Jane Dev");
    let projs = projects(&sb.state, Some(&cloud.id)).unwrap();
    assert_eq!(
        projs.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(),
        ["DET", "OPS"]
    );

    let page1 = search(&sb.state, Some(&cloud.id), "", 0, 1, None).unwrap();
    assert_eq!(page1.total, Some(2));
    assert_eq!(page1.issues.len(), 1);
    assert_eq!(page1.issues[0].key, "DET-101");

    let page2 = search(&sb.state, Some(&cloud.id), "", 1, 1, None).unwrap();
    assert_eq!(page2.issues.len(), 1);
    assert_eq!(page2.issues[0].key, "DET-102");

    let issue = get_issue(&sb.state, Some(&cloud.id), "DET-101").unwrap();
    assert_eq!(issue.summary, "Fix login timeout on slow networks");
    assert_eq!(issue.status, "In Progress");
    assert_eq!(issue.status_category, StatusCategory::InProgress);
    assert_eq!(issue.issue_type, "Bug");
    assert_eq!(issue.priority.as_deref(), Some("High"));
    assert_eq!(issue.assignee.as_deref(), Some("Jane Dev"));
    assert_eq!(issue.reporter.as_deref(), Some("Alex PM"));
    assert_eq!(issue.project, "DET");
    assert!(issue.description.contains("## Problem"));
    assert!(issue.description.contains("**time out**"));
    assert!(issue.description.contains("`5s`"));
    assert!(
        issue
            .description
            .contains("[docs](https://example.com/docs)")
    );
    assert!(
        issue
            .description
            .contains("```rust\nlet timeout = 30;\n```")
    );
    assert_eq!(issue.comments.len(), 1);
    assert!(issue.comments[0].body.contains("**staging**"));
    assert_eq!(
        issue.web_url,
        format!("{}/browse/DET-101", forge.jira_cloud())
    );

    let trs = transitions(&sb.state, Some(&cloud.id), "DET-101").unwrap();
    assert!(trs.iter().any(|t| t.name == "In Review"));
    let review = trs.iter().find(|t| t.name == "In Review").unwrap();
    transition_issue(&sb.state, Some(&cloud.id), "DET-101", &review.id).unwrap();
    let updated = get_issue(&sb.state, Some(&cloud.id), "DET-101").unwrap();
    assert_eq!(updated.status, "In Review");

    // Data Center flavor: Bearer auth, v2 routes, wiki description conversion
    let dc = save_dc(&sb, &forge, "jira-dc-token");
    assert_eq!(
        verify_account(&sb.state, &dc.id).unwrap(),
        VerifyResult::Ok {
            user: "Jane Dev".into()
        }
    );
    let dc_issue = get_issue(&sb.state, Some(&dc.id), "DET-101").unwrap();
    assert!(dc_issue.description.contains("## Problem"));
    assert!(dc_issue.description.contains("**time out**"));
    assert!(dc_issue.description.contains("`5s`"));
    assert!(
        dc_issue
            .description
            .contains("[docs](https://example.com/docs)")
    );
    assert!(
        dc_issue
            .description
            .contains("```rust\nlet timeout = 30;\n```")
    );
    assert_eq!(dc_issue.comments.len(), 1);
    assert!(dc_issue.comments[0].body.contains("**staging**"));

    let dc_search = search(&sb.state, Some(&dc.id), "project = OPS", 0, 20, None).unwrap();
    assert_eq!(dc_search.issues.len(), 1);
    assert_eq!(dc_search.issues[0].key, "OPS-7");

    // Bad token returns Failed on verify and Err on API calls
    let bad = save_cloud(&sb, &forge, "wrong-token");
    assert!(matches!(
        verify_account(&sb.state, &bad.id).unwrap(),
        VerifyResult::Failed {
            status: Some(401),
            ..
        }
    ));
    assert!(search(&sb.state, Some(&bad.id), "", 0, 10, None).is_err());

    // Editing without a new token keeps the stored token; removing deletes token
    let edited = save_account(
        &sb.state,
        JiraAccountInput {
            id: Some(dc.id.clone()),
            flavor: JiraFlavor::DataCenter,
            base_url: forge.jira_dc(),
            email: String::new(),
            label: "Renamed DC".into(),
            token: None,
        },
    )
    .unwrap();
    assert_eq!(edited.label, "Renamed DC");
    assert!(matches!(
        verify_account(&sb.state, &dc.id).unwrap(),
        VerifyResult::Ok { .. }
    ));
    remove_account(&sb.state, &dc.id).unwrap();
    assert!(sb.state.tokens.get(&dc.id).unwrap().is_none());
}

#[test]
fn adf_conversion_handles_headings_lists_quotes_tables_and_marks() {
    let doc = json!({
        "type": "doc",
        "version": 1,
        "content": [
            { "type": "heading", "attrs": { "level": 3 }, "content": [{ "type": "text", "text": "Scope" }] },
            { "type": "blockquote", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Quoted note" }] }] },
            {
                "type": "orderedList",
                "content": [
                    { "type": "listItem", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "First", "marks": [{ "type": "em" }] }] }] },
                    { "type": "listItem", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Second", "marks": [{ "type": "strike" }] }] }] }
                ]
            },
            {
                "type": "table",
                "content": [
                    { "type": "tableRow", "content": [
                        { "type": "tableHeader", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Col A" }] }] },
                        { "type": "tableHeader", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Col B" }] }] }
                    ]},
                    { "type": "tableRow", "content": [
                        { "type": "tableCell", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "1" }] }] },
                        { "type": "tableCell", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "2" }] }] }
                    ]}
                ]
            }
        ]
    });
    let md = markup::adf_to_markdown(&doc);
    assert!(md.contains("### Scope"), "{md}");
    assert!(md.contains("> Quoted note"), "{md}");
    assert!(md.contains("1. *First*"), "{md}");
    assert!(md.contains("2. ~~Second~~"), "{md}");
    assert!(md.contains("| Col A | Col B |"), "{md}");
    assert!(md.contains("| 1 | 2 |"), "{md}");
}

#[test]
fn key_detection_branch_slug_and_brief() {
    let known: HashSet<String> = ["DET", "MY_PROJ"].into_iter().map(String::from).collect();
    assert_eq!(
        extract_keys(
            "feat/DET-101-fix-timeout and MY_PROJ-9, UNKNOWN-5, fooDET-2, DET-3a",
            &known
        ),
        vec!["DET-101", "MY_PROJ-9"]
    );
    assert_eq!(
        extract_keys("DET-101_login DET-101", &known),
        vec!["DET-101"]
    );
    assert_eq!(
        branch_name("DET-101", "Fix login timeout on slow networks!"),
        "DET-101-fix-login-timeout-on-slow-networks"
    );
    let issue = JiraIssue {
        key: "DET-101".into(),
        summary: "Fix login".into(),
        status: "In Progress".into(),
        status_id: "3".into(),
        status_category: StatusCategory::InProgress,
        issue_type: "Bug".into(),
        priority: Some("High".into()),
        assignee: Some("Jane".into()),
        reporter: None,
        project: "DET".into(),
        parent_key: None,
        description: "Body text".into(),
        comments: vec![JiraComment {
            id: "1".into(),
            author: "Alex".into(),
            body: "Check staging".into(),
            created: 0,
        }],
        web_url: "https://example.atlassian.net/browse/DET-101".into(),
        updated: 0,
    };
    let brief = issue_brief(&issue);
    assert!(brief.contains("DET-101: Fix login"));
    assert!(brief.contains("https://example.atlassian.net/browse/DET-101"));
    assert!(brief.contains("Body text"));
    assert!(brief.contains("Check staging"));
}

#[test]
fn cloud_410_falls_back_to_search_jql_cursor_pagination() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    seed.cloud_search_jql_only = true;
    forge.seed_jira(seed);
    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");

    let page1 = search(&sb.state, Some(&cloud.id), "", 0, 1, None).unwrap();
    assert_eq!(page1.total, None);
    assert_eq!(page1.issues.len(), 1);
    assert_eq!(page1.issues[0].key, "DET-101");
    assert_eq!(page1.next_page_token.as_deref(), Some("page-1"));

    let page2 = search(
        &sb.state,
        Some(&cloud.id),
        "",
        1,
        1,
        page1.next_page_token.as_deref(),
    )
    .unwrap();
    assert_eq!(page2.total, None);
    assert_eq!(page2.issues.len(), 1);
    assert_eq!(page2.issues[0].key, "DET-102");
    assert_eq!(page2.next_page_token, None);

    let jql_hits = forge
        .requests()
        .into_iter()
        .filter(|r| r.path == "/jira-cloud/rest/api/3/search/jql")
        .count();
    assert_eq!(jql_hits, 2);
}

#[test]
fn multi_account_routes_projects_and_issues_across_accounts() {
    let sb = Sandbox::new();
    let forge_cloud = Forge::start().unwrap();
    let forge_dc = Forge::start().unwrap();

    let mut cloud_seed = detached_forge_fake::JiraSeed::sample();
    cloud_seed.projects.retain(|p| p.key == "DET");
    cloud_seed.issues.retain(|i| i.project == "DET");
    forge_cloud.seed_jira(cloud_seed);

    let mut dc_seed = detached_forge_fake::JiraSeed::sample();
    dc_seed.projects.retain(|p| p.key == "OPS");
    dc_seed.issues.retain(|i| i.project == "OPS");
    forge_dc.seed_jira(dc_seed);

    let cloud = save_cloud(&sb, &forge_cloud, "jira-cloud-token");
    let dc = save_dc(&sb, &forge_dc, "jira-dc-token");

    let map = all_known_projects(&sb.state).unwrap();
    assert_eq!(map.get("DET"), Some(&cloud.id));
    assert_eq!(map.get("OPS"), Some(&dc.id));

    // account_id = None falls back across accounts on 404 for get_issue, transitions, transition_issue.
    let ops = get_issue(&sb.state, None, "OPS-7").unwrap();
    assert_eq!(ops.key, "OPS-7");
    assert_eq!(ops.status, "Done");
    let trs = transitions(&sb.state, None, "OPS-7").unwrap();
    let in_prog = trs.iter().find(|t| t.name == "In Progress").unwrap();
    transition_issue(&sb.state, None, "OPS-7", &in_prog.id).unwrap();
    assert_eq!(
        get_issue(&sb.state, None, "OPS-7").unwrap().status,
        "In Progress"
    );
}

#[test]
fn agile_boards_columns_scrum_kanban_and_404_fallback() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    // Add a Done issue older than 14 days to OPS kanban to verify the 14-day filter.
    let mut old_done = seed.issues[2].clone();
    old_done.key = "OPS-1".into();
    old_done.summary = "Old archived rotation".into();
    old_done.updated = "2026-10-01T10:00:00.000+0000".into();
    seed.issues.push(old_done);
    seed.boards[1].issue_keys.push("OPS-1".into());
    forge.seed_jira(seed);

    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");
    let dc = save_dc(&sb, &forge, "jira-dc-token");

    // Boards (unfiltered and filtered by project) work on both Cloud and Data Center.
    let all = boards(&sb.state, Some(&cloud.id), None).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].name, "DET Scrum");
    assert_eq!(all[0].board_type, JiraBoardType::Scrum);
    assert_eq!(all[0].project_key.as_deref(), Some("DET"));
    assert_eq!(all[1].name, "OPS Kanban");
    assert_eq!(all[1].board_type, JiraBoardType::Kanban);
    assert_eq!(all[1].project_key.as_deref(), Some("OPS"));

    let det_only = boards(&sb.state, Some(&dc.id), Some("DET")).unwrap();
    assert_eq!(det_only.len(), 1);
    assert_eq!(det_only[0].id, all[0].id);

    // Columns with status ids and WIP min/max limits.
    let scrum_cols = board_columns(&sb.state, Some(&cloud.id), all[0].id).unwrap();
    assert_eq!(
        scrum_cols
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["To Do", "In Progress", "In Review", "Done"]
    );
    assert_eq!(scrum_cols[1].status_ids, ["3"]);
    assert_eq!(scrum_cols[1].max, Some(2));

    let kanban_cols = board_columns(&sb.state, Some(&dc.id), all[1].id).unwrap();
    assert_eq!(kanban_cols[1].status_ids, ["3", "4"]);
    assert_eq!(kanban_cols[1].min, Some(1));
    assert_eq!(kanban_cols[1].max, Some(3));

    // Scrum active sprint issues include status_id and parent_key.
    let scrum = board_issues(&sb.state, Some(&cloud.id), &all[0]).unwrap();
    assert_eq!(
        scrum.sprint.as_ref().map(|s| s.name.as_str()),
        Some("Sprint 14")
    );
    assert_eq!(
        scrum
            .issues
            .iter()
            .map(|i| i.key.as_str())
            .collect::<Vec<_>>(),
        ["DET-101", "DET-102"]
    );
    assert_eq!(scrum.issues[0].status_id, "3");
    assert_eq!(scrum.issues[0].parent_key.as_deref(), Some("DET-10"));

    // Kanban excludes Done issues older than 14 days while keeping recent Done issues.
    let kanban = board_issues(&sb.state, Some(&dc.id), &all[1]).unwrap();
    assert!(kanban.sprint.is_none());
    assert_eq!(
        kanban
            .issues
            .iter()
            .map(|i| i.key.as_str())
            .collect::<Vec<_>>(),
        ["OPS-7"]
    );

    // 404 on Agile API falls back to a 3-column board from JQL.
    let mut no_agile = detached_forge_fake::JiraSeed::sample();
    no_agile.agile_disabled = true;
    forge.seed_jira(no_agile);
    assert!(boards(&sb.state, Some(&cloud.id), None).unwrap().is_empty());
    let fallback = load_board(&sb.state, Some(&cloud.id), None, "").unwrap();
    assert!(fallback.fallback);
    assert!(fallback.board.is_none());
    assert_eq!(
        fallback
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c.category))
            .collect::<Vec<_>>(),
        [
            ("To Do", Some(StatusCategory::Todo)),
            ("In Progress", Some(StatusCategory::InProgress)),
            ("Done", Some(StatusCategory::Done)),
        ]
    );
    assert_eq!(
        fallback
            .issues
            .iter()
            .map(|i| i.key.as_str())
            .collect::<Vec<_>>(),
        ["DET-101", "DET-102"]
    );
}
