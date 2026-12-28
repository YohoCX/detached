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
fn adf_conversion_keeps_tasks_decisions_cards_media_status_dates_and_unknown_nodes() {
    let doc = json!({
        "type": "doc",
        "version": 1,
        "content": [
            {
                "type": "taskList",
                "content": [
                    { "type": "taskItem", "attrs": { "state": "TODO" }, "content": [{ "type": "text", "text": "Write tests" }] },
                    { "type": "taskItem", "attrs": { "state": "DONE" }, "content": [{ "type": "text", "text": "Ship fix" }] },
                    {
                        "type": "taskList",
                        "content": [
                            { "type": "taskItem", "attrs": { "state": "TODO" }, "content": [{ "type": "text", "text": "Nested step" }] }
                        ]
                    }
                ]
            },
            {
                "type": "bulletList",
                "content": [{
                    "type": "listItem",
                    "content": [
                        { "type": "paragraph", "content": [{ "type": "text", "text": "Outer" }] },
                        {
                            "type": "taskList",
                            "content": [
                                { "type": "taskItem", "attrs": { "state": "TODO" }, "content": [{ "type": "text", "text": "Under bullet" }] }
                            ]
                        }
                    ]
                }]
            },
            {
                "type": "decisionList",
                "content": [
                    { "type": "decisionItem", "content": [{ "type": "text", "text": "Use v3 API" }] }
                ]
            },
            {
                "type": "expand",
                "attrs": { "title": "Rollout notes" },
                "content": [
                    { "type": "paragraph", "content": [{ "type": "text", "text": "Deploy Friday" }] }
                ]
            },
            {
                "type": "paragraph",
                "content": [
                    { "type": "text", "text": "State " },
                    { "type": "status", "attrs": { "text": "IN REVIEW" } },
                    { "type": "text", "text": " due " },
                    { "type": "date", "attrs": { "timestamp": "1735689600000" } },
                    { "type": "text", "text": " / " },
                    { "type": "date", "attrs": { "timestamp": "1582152559" } }
                ]
            },
            { "type": "blockCard", "attrs": { "url": "https://example.com/spec" } },
            { "type": "embedCard", "attrs": { "url": "https://example.com/embed" } },
            {
                "type": "mediaSingle",
                "content": [
                    { "type": "media", "attrs": { "alt": "diagram.png" } }
                ]
            },
            {
                "type": "mediaSingle",
                "content": [
                    { "type": "media", "attrs": { "id": "m-1" } }
                ]
            },
            {
                "type": "later",
                "content": [{ "type": "text", "text": "Future words" }]
            }
        ]
    });
    let md = markup::adf_to_markdown(&doc);
    for want in [
        "- [ ] Write tests",
        "- [x] Ship fix",
        "  - [ ] Nested step",
        "- Outer\n  - [ ] Under bullet",
        "- Use v3 API",
        "**Rollout notes**",
        "Deploy Friday",
        "State IN REVIEW due 2025-01-01 / 2020-02-19",
        "https://example.com/spec",
        "https://example.com/embed",
        "diagram.png",
        "attachment",
        "Future words",
    ] {
        assert!(md.contains(want), "missing {want:?} in:\n{md}");
    }
    let issue = JiraIssue {
        key: "DET-101".into(),
        summary: "Checklist issue".into(),
        status: "To Do".into(),
        status_id: "1".into(),
        status_category: StatusCategory::Todo,
        issue_type: "Story".into(),
        priority: None,
        assignee: None,
        assignee_avatar_url: None,
        reporter: None,
        reporter_avatar_url: None,
        user_fields: vec![],
        project: "DET".into(),
        parent_key: None,
        description: markup::render(&doc, true),
        comments: vec![],
        web_url: "https://example.atlassian.net/browse/DET-101".into(),
        updated: 0,
    };
    let brief = issue_brief(&issue);
    assert!(brief.contains("- [ ] Write tests"), "{brief}");
    assert!(brief.contains("Future words"), "{brief}");
}

#[test]
fn wiki_fences_split_inline_close_at_end_and_match_their_own_tag() {
    assert_eq!(
        markup::wiki_to_markdown("{code:java}foo();{code}\nh2. After"),
        "```java\nfoo();\n```\n## After"
    );
    assert_eq!(
        markup::wiki_to_markdown("Before {code}foo();\nbar();{code} after"),
        "Before\n```\nfoo();\nbar();\n```\nafter"
    );
    assert_eq!(
        markup::wiki_to_markdown("{noformat:title=Logs}err=1\nerr=2{noformat}\nDone"),
        "```\nerr=1\nerr=2\n```\nDone"
    );
    assert_eq!(
        markup::wiki_to_markdown("{code}\n{noformat}\n{quote}\n{code}"),
        "```\n{noformat}\n{quote}\n```"
    );
    assert_eq!(
        markup::wiki_to_markdown("{code:rust}\nlet x = 1;"),
        "```rust\nlet x = 1;\n```"
    );
    assert_eq!(
        markup::wiki_to_markdown("{quote}Quoted text{quote}\nPlain text"),
        "> Quoted text\nPlain text"
    );
    assert_eq!(
        markup::wiki_to_markdown("Use {{a {code} b}} inline"),
        "Use {{a {code} b}} inline"
    );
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
        assignee_avatar_url: None,
        reporter: None,
        reporter_avatar_url: None,
        user_fields: vec![],
        project: "DET".into(),
        parent_key: None,
        description: "Body text".into(),
        comments: vec![JiraComment {
            id: "1".into(),
            author: "Alex".into(),
            author_avatar_url: None,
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
fn multi_account_routes_issues_across_accounts() {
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

    save_cloud(&sb, &forge_cloud, "jira-cloud-token");
    save_dc(&sb, &forge_dc, "jira-dc-token");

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
fn cloud_and_dc_writes_comments_assign_create_issue_types_and_transitions() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    // Give DET-102 distinct transition names vs target statuses to verify both lookup paths.
    seed.issues[1].transitions = vec![
        detached_forge_fake::JiraTransitionSeed {
            id: "21".into(),
            name: "Start Work".into(),
            to_status: "In Progress".into(),
            to_status_id: "3".into(),
            to_category: "indeterminate".into(),
        },
        detached_forge_fake::JiraTransitionSeed {
            id: "31".into(),
            name: "Send to QA".into(),
            to_status: "In Review".into(),
            to_status_id: "4".into(),
            to_category: "indeterminate".into(),
        },
        detached_forge_fake::JiraTransitionSeed {
            id: "41".into(),
            name: "Resolve".into(),
            to_status: "Done".into(),
            to_status_id: "5".into(),
            to_category: "done".into(),
        },
    ];
    forge.seed_jira(seed);

    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");
    let dc = save_dc(&sb, &forge, "jira-dc-token");

    let md = "## Update\n\nFixed **timeout** with *retry* in `client.rs` — see [MR !4](https://example.com/mr/4).\n\n- Added backoff\n- Updated tests\n\n1. Build\n2. Verify\n\n```rust\nlet retries = 3;\n```";

    // Cloud comment posts ADF and renders back cleanly.
    add_comment_id(&sb.state, Some(&cloud.id), "DET-101", md).unwrap();
    let cloud_comment = forge
        .writes()
        .into_iter()
        .find(|w| w.method == "POST" && w.path == "/jira-cloud/rest/api/3/issue/DET-101/comment")
        .expect("cloud comment write");
    assert_eq!(cloud_comment.body["body"]["type"], "doc");
    assert_eq!(cloud_comment.body["body"]["version"], 1);
    let blocks = cloud_comment.body["body"]["content"].as_array().unwrap();
    assert_eq!(blocks[0]["type"], "heading");
    assert_eq!(blocks[0]["attrs"]["level"], 2);
    assert_eq!(blocks[1]["type"], "paragraph");
    assert_eq!(blocks[2]["type"], "bulletList");
    assert_eq!(blocks[3]["type"], "orderedList");
    assert_eq!(blocks[4]["type"], "codeBlock");
    assert_eq!(blocks[4]["attrs"]["language"], "rust");
    let rendered_cloud = markup::adf_to_markdown(&cloud_comment.body["body"]);
    assert!(rendered_cloud.contains("## Update"), "{rendered_cloud}");
    assert!(rendered_cloud.contains("**timeout**"), "{rendered_cloud}");
    assert!(rendered_cloud.contains("*retry*"), "{rendered_cloud}");
    assert!(rendered_cloud.contains("`client.rs`"), "{rendered_cloud}");
    assert!(
        rendered_cloud.contains("[MR !4](https://example.com/mr/4)"),
        "{rendered_cloud}"
    );
    assert!(
        rendered_cloud.contains("```rust\nlet retries = 3;\n```"),
        "{rendered_cloud}"
    );

    // Data Center comment posts Jira wiki markup.
    add_comment_id(&sb.state, Some(&dc.id), "DET-101", md).unwrap();
    let dc_comment = forge
        .writes()
        .into_iter()
        .find(|w| w.method == "POST" && w.path == "/jira-dc/rest/api/2/issue/DET-101/comment")
        .expect("dc comment write");
    let wiki = dc_comment.body["body"].as_str().expect("wiki string");
    assert!(wiki.contains("h2. Update"), "{wiki}");
    assert!(wiki.contains("*timeout*"), "{wiki}");
    assert!(wiki.contains("_retry_"), "{wiki}");
    assert!(wiki.contains("{{client.rs}}"), "{wiki}");
    assert!(wiki.contains("[MR !4|https://example.com/mr/4]"), "{wiki}");
    assert!(wiki.contains("* Added backoff"), "{wiki}");
    assert!(wiki.contains("# Build"), "{wiki}");
    assert!(
        wiki.contains("{code:rust}\nlet retries = 3;\n{code}"),
        "{wiki}"
    );

    // Assign me / none on Cloud (accountId) and Data Center (name).
    assign(&sb.state, Some(&cloud.id), "DET-101", Assignee::None).unwrap();
    assert_eq!(
        get_issue(&sb.state, Some(&cloud.id), "DET-101")
            .unwrap()
            .assignee,
        None
    );
    assign(&sb.state, Some(&cloud.id), "DET-101", Assignee::Me).unwrap();
    assert_eq!(
        get_issue(&sb.state, Some(&cloud.id), "DET-101")
            .unwrap()
            .assignee
            .as_deref(),
        Some("Jane Dev")
    );
    assert!(forge.writes().iter().any(|w| {
        w.method == "PUT"
            && w.path == "/jira-cloud/rest/api/3/issue/DET-101/assignee"
            && w.body == json!({ "accountId": "user-1" })
    }));

    assign(&sb.state, Some(&dc.id), "DET-101", Assignee::None).unwrap();
    assert_eq!(
        get_issue(&sb.state, Some(&dc.id), "DET-101")
            .unwrap()
            .assignee,
        None
    );
    assign(&sb.state, Some(&dc.id), "DET-101", Assignee::Me).unwrap();
    assert_eq!(
        get_issue(&sb.state, Some(&dc.id), "DET-101")
            .unwrap()
            .assignee
            .as_deref(),
        Some("Jane Dev")
    );
    assert!(forge.writes().iter().any(|w| {
        w.method == "PUT"
            && w.path == "/jira-dc/rest/api/2/issue/DET-101/assignee"
            && w.body == json!({ "name": "Jane Dev" })
    }));

    // Issue types and create issue for both flavors.
    assert_eq!(
        issue_types(&sb.state, Some(&cloud.id), "DET").unwrap(),
        vec!["Bug", "Story", "Task"]
    );
    assert_eq!(
        issue_types(&sb.state, Some(&dc.id), "OPS").unwrap(),
        vec!["Task", "Incident"]
    );

    let cloud_key = create_issue(
        &sb.state,
        Some(&cloud.id),
        "DET",
        "Bug",
        "Retry hangs on DNS failure",
        "Seen with **slow** DNS and `dig`.",
    )
    .unwrap();
    assert_eq!(cloud_key, "DET-103");
    let created_cloud = get_issue(&sb.state, Some(&cloud.id), &cloud_key).unwrap();
    assert_eq!(created_cloud.summary, "Retry hangs on DNS failure");
    assert_eq!(created_cloud.status, "To Do");
    assert!(created_cloud.description.contains("**slow**"));
    assert!(created_cloud.description.contains("`dig`"));

    let dc_key = create_issue(
        &sb.state,
        Some(&dc.id),
        "OPS",
        "Incident",
        "TLS cert alert",
        "Run `cert-check` and see [runbook](https://example.com/rb).",
    )
    .unwrap();
    assert_eq!(dc_key, "OPS-8");
    let dc_create = forge
        .writes()
        .into_iter()
        .find(|w| w.method == "POST" && w.path == "/jira-dc/rest/api/2/issue")
        .expect("dc create write");
    let dc_desc = dc_create.body["fields"]["description"].as_str().unwrap();
    assert!(dc_desc.contains("{{cert-check}}"), "{dc_desc}");
    assert!(
        dc_desc.contains("[runbook|https://example.com/rb]"),
        "{dc_desc}"
    );

    // Transition by transition name (case-insensitive) and by target status name.
    let by_name = transition_issue_to(&sb.state, Some(&cloud.id), "DET-102", "start work").unwrap();
    assert_eq!(by_name.to_status, "In Progress");
    assert_eq!(
        get_issue(&sb.state, Some(&cloud.id), "DET-102")
            .unwrap()
            .status,
        "In Progress"
    );

    let by_status = transition_issue_to(&sb.state, Some(&dc.id), "DET-102", "in review").unwrap();
    assert_eq!(by_status.id, "31");
    assert_eq!(by_status.to_status, "In Review");
    assert_eq!(
        get_issue(&sb.state, Some(&dc.id), "DET-102")
            .unwrap()
            .status,
        "In Review"
    );

    // Unknown transition lists allowed transitions.
    let unknown = transition_issue_to(&sb.state, Some(&cloud.id), "DET-102", "Archived")
        .unwrap_err()
        .to_string();
    assert!(unknown.contains("Unknown transition"), "{unknown}");
    assert!(unknown.contains("Start Work -> In Progress"), "{unknown}");
    assert!(unknown.contains("Resolve -> Done"), "{unknown}");

    // Ambiguous target status lists allowed transitions.
    let ambiguous = resolve_transition(
        &[
            JiraTransition {
                id: "1".into(),
                name: "Close as Fixed".into(),
                to_status: "Closed".into(),
                to_status_id: String::new(),
                to_category: StatusCategory::Done,
            },
            JiraTransition {
                id: "2".into(),
                name: "Close as Won't Fix".into(),
                to_status: "Closed".into(),
                to_status_id: String::new(),
                to_category: StatusCategory::Done,
            },
        ],
        "closed",
    )
    .unwrap_err()
    .to_string();
    assert!(ambiguous.contains("Ambiguous transition"), "{ambiguous}");
    assert!(ambiguous.contains("Close as Fixed"), "{ambiguous}");
    assert!(ambiguous.contains("Close as Won't Fix"), "{ambiguous}");
}

#[test]
fn markdown_links_after_brackets_and_unclosed_code_fences() {
    let line = "[DET-101] Fixed in [MR !4](https://example.com/mr/4)";
    assert_eq!(
        markup::markdown_to_wiki(line),
        "[DET-101] Fixed in [MR !4|https://example.com/mr/4]"
    );
    let adf = markup::markdown_to_adf(line);
    assert_eq!(
        adf["content"][0]["content"],
        json!([
            { "type": "text", "text": "[DET-101] Fixed in " },
            {
                "type": "text",
                "text": "MR !4",
                "marks": [{ "type": "link", "attrs": { "href": "https://example.com/mr/4" } }]
            }
        ])
    );

    let checkbox = "[x] Done — [MR !4](https://example.com/mr/4)";
    assert_eq!(
        markup::markdown_to_wiki(checkbox),
        "[x] Done — [MR !4|https://example.com/mr/4]"
    );

    assert_eq!(
        markup::markdown_to_wiki("```rust\nlet x = 1;"),
        "{code:rust}\nlet x = 1;\n{code}"
    );
}

#[test]
fn a_board_has_all_its_issues() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    let keys: Vec<_> = (1000..1120).map(|n| format!("DET-{n}")).collect();
    for key in &keys {
        let mut issue = seed.issues[0].clone();
        issue.key = key.clone();
        seed.issues.push(issue);
    }
    seed.boards[0].sprints[0].issue_keys = keys.clone();
    forge.seed_jira(seed);
    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");
    let board = &boards(&sb.state, Some(&cloud.id), Some("DET")).unwrap()[0];
    let shown = board_issues(&sb.state, Some(&cloud.id), board).unwrap();
    let shown: Vec<_> = shown.issues.into_iter().map(|i| i.key).collect();
    assert_eq!(shown, keys);
}

#[test]
fn scrum_board_joins_all_active_sprints_for_its_board_only() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    let mut future_issue = seed.issues[0].clone();
    future_issue.key = "DET-103".into();
    seed.issues.push(future_issue);
    seed.boards[0].sprints = vec![
        detached_forge_fake::JiraSprintSeed {
            id: 10,
            name: "Sprint 14".into(),
            state: "active".into(),
            start_date: Some("2026-12-07T09:00:00.000Z".into()),
            end_date: Some("2026-12-21T09:00:00.000Z".into()),
            issue_keys: vec!["DET-101".into(), "OPS-7".into()],
        },
        detached_forge_fake::JiraSprintSeed {
            id: 11,
            name: "Sprint 15".into(),
            state: "active".into(),
            start_date: Some("2026-12-14T09:00:00.000Z".into()),
            end_date: Some("2026-12-28T09:00:00.000Z".into()),
            issue_keys: vec!["DET-102".into(), "DET-101".into()],
        },
        detached_forge_fake::JiraSprintSeed {
            id: 12,
            name: "Sprint 16".into(),
            state: "future".into(),
            start_date: None,
            end_date: None,
            issue_keys: vec!["DET-103".into()],
        },
    ];
    forge.seed_jira(seed);
    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");
    let board = &boards(&sb.state, Some(&cloud.id), Some("DET")).unwrap()[0];
    let got = board_issues(&sb.state, Some(&cloud.id), board).unwrap();
    let keys: Vec<_> = got.issues.iter().map(|i| i.key.as_str()).collect();
    assert_eq!(keys, ["DET-101", "DET-102"]);
    let sprint = got.sprint.unwrap();
    assert_eq!(sprint.name, "Sprint 14, Sprint 15");
    assert_eq!((sprint.start_date, sprint.end_date), (None, None));
    let paths: Vec<_> = forge.requests().into_iter().map(|r| r.path).collect();
    assert!(
        paths
            .iter()
            .any(|p| p == "/jira-cloud/rest/agile/1.0/board/1/sprint/10/issue"),
        "{paths:?}"
    );
    assert!(
        paths
            .iter()
            .any(|p| p == "/jira-cloud/rest/agile/1.0/board/1/sprint/11/issue"),
        "{paths:?}"
    );
    assert!(
        !paths
            .iter()
            .any(|p| p.starts_with("/jira-cloud/rest/agile/1.0/sprint/")),
        "{paths:?}"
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
    let columns = |account: &str, board| {
        let board = load_board(&sb.state, Some(account), Some(board), "");
        board.unwrap().columns
    };
    let scrum_cols = columns(&cloud.id, &all[0]);
    assert_eq!(
        scrum_cols
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["To Do", "In Progress", "In Review", "Done"]
    );
    assert_eq!(scrum_cols[1].status_ids, ["3"]);
    assert_eq!(scrum_cols[1].max, Some(2));

    let kanban_cols = columns(&dc.id, &all[1]);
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

#[test]
fn wiki_tables_convert_to_markdown_with_inline_markup_and_without_headers() {
    let wiki = "\
h2. Проверка
||Сценарий||Ожидание||
|Свой токен, без ребёнка|Свои больничные|
|{{a | b}} и [док|https://example.com]|*важно* и {{x || y}}|
Текст после таблицы";
    let md = markup::wiki_to_markdown(wiki);
    assert_eq!(
        md,
        "\
## Проверка

| Сценарий | Ожидание |
| --- | --- |
| Свой токен, без ребёнка | Свои больничные |
| `a \\| b` и [док](https://example.com) | **важно** и `x \\|\\| y` |

Текст после таблицы"
    );

    // Headerless rows (multi-row and single-row) still become Markdown tables.
    assert_eq!(
        markup::wiki_to_markdown("|A|B|\n|C|D|"),
        "| A | B |\n| --- | --- |\n| C | D |"
    );
    assert_eq!(
        markup::wiki_to_markdown("|only|row|"),
        "| only | row |\n| --- | --- |"
    );

    // Uneven rows pad to the widest row; escaped pipes stay escaped; code blocks stay untouched.
    assert_eq!(
        markup::wiki_to_markdown("||H1||H2||\n|a\\|b|c|extra|"),
        "| H1 | H2 |  |\n| --- | --- | --- |\n| a\\|b | c | extra |"
    );
    assert_eq!(
        markup::wiki_to_markdown("{code}\n||raw||table||\n|1|2|\n{code}"),
        "```\n||raw||table||\n|1|2|\n```"
    );

    // An existing Markdown table does not get a second separator row, and uneven ones pad with `---`.
    let existing = "| A | B |\n| --- | ---: |\n| 1 | 2 |";
    assert_eq!(markup::wiki_to_markdown(existing), existing);
    assert_eq!(
        markup::wiki_to_markdown("| A | B |\n| --- | --- |\n| 1 | 2 | 3 |"),
        "| A | B |  |\n| --- | --- | --- |\n| 1 | 2 | 3 |"
    );
}

#[test]
fn jira_timestamps_parse_colonless_offsets_and_missing_dates() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    seed.issues[0].updated = "2026-12-18T10:00:00.000+0500".into();
    seed.issues[0].comments = vec![
        detached_forge_fake::JiraCommentSeed {
            id: "c-offset".into(),
            author: "Alex PM".into(),
            body_wiki: "With +0500".into(),
            body_adf: json!({}),
            created: "2026-12-18T10:00:00.000+0500".into(),
        },
        detached_forge_fake::JiraCommentSeed {
            id: "c-colon".into(),
            author: "Alex PM".into(),
            body_wiki: "With +05:00".into(),
            body_adf: json!({}),
            created: "2026-12-18T10:00:00.000+05:00".into(),
        },
        detached_forge_fake::JiraCommentSeed {
            id: "c-missing".into(),
            author: "Jane Dev".into(),
            body_wiki: "No timestamp".into(),
            body_adf: json!({}),
            created: String::new(),
        },
    ];
    forge.seed_jira(seed);
    let dc = save_dc(&sb, &forge, "jira-dc-token");
    let issue = get_issue(&sb.state, Some(&dc.id), "DET-101").unwrap();
    let want = forge::opt_time(&json!("2026-12-18T05:00:00Z")).unwrap();
    assert_eq!(issue.updated, want);
    assert_eq!(issue.comments[0].created, want);
    assert_eq!(issue.comments[1].created, want);
    assert_eq!(issue.comments[2].created, 0);
}

#[test]
fn issue_detail_parses_user_custom_fields_and_fetches_cached_avatars_with_auth() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    seed.issues[0]
        .user_fields
        .push(detached_forge_fake::JiraUserFieldSeed {
            id: "customfield_10201".into(),
            name: "Reviewer".into(),
            users: vec!["Bob Rev".into(), "Cara Rev".into()],
        });
    forge.seed_jira(seed);
    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");
    let dc = save_dc(&sb, &forge, "jira-dc-token");

    let issue = get_issue(&sb.state, Some(&cloud.id), "DET-101").unwrap();
    assert_eq!(issue.reporter.as_deref(), Some("Alex PM"));
    assert_eq!(issue.assignee.as_deref(), Some("Jane Dev"));
    assert!(
        issue
            .reporter_avatar_url
            .as_deref()
            .is_some_and(|u| u.ends_with("/jira-cloud/avatar/alex-pm.png"))
    );
    assert!(
        issue
            .assignee_avatar_url
            .as_deref()
            .is_some_and(|u| u.ends_with("/jira-cloud/avatar/jane-dev.png"))
    );
    assert!(
        issue.comments[0]
            .author_avatar_url
            .as_deref()
            .is_some_and(|u| u.ends_with("/jira-cloud/avatar/alex-pm.png"))
    );
    // Custom user fields are kept with display names from `names`; non-user fields (Story Points) are ignored.
    assert_eq!(issue.user_fields.len(), 2);
    assert_eq!(issue.user_fields[0].name, "Reviewer");
    assert_eq!(
        issue.user_fields[0]
            .users
            .iter()
            .map(|u| u.name.as_str())
            .collect::<Vec<_>>(),
        ["Bob Rev", "Cara Rev"]
    );
    assert_eq!(issue.user_fields[1].name, "Tester");
    assert_eq!(issue.user_fields[1].users[0].name, "Kate QA");

    // Fetch avatar through the fake with Cloud Basic auth; second call serves from disk cache.
    let url = issue.assignee_avatar_url.as_deref().unwrap();
    let avatar = fetch_avatar(&sb.state, Some(&cloud.id), url).unwrap();
    assert_eq!(avatar.mime, "image/png");
    assert!(avatar.bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    let avatar_hits = || {
        forge
            .requests()
            .into_iter()
            .filter(|r| r.path == "/jira-cloud/avatar/jane-dev.png")
            .count()
    };
    assert_eq!(avatar_hits(), 1);
    let cached = fetch_avatar(&sb.state, Some(&cloud.id), url).unwrap();
    assert_eq!(cached, avatar);
    assert_eq!(avatar_hits(), 1, "second fetch must hit disk cache");
    assert!(sb.state.cache_dir.join("jira-avatars").exists());

    // Data Center Bearer auth works too, and wrong token gets 401.
    let dc_issue = get_issue(&sb.state, Some(&dc.id), "DET-101").unwrap();
    let dc_url = dc_issue.reporter_avatar_url.as_deref().unwrap();
    let dc_avatar = fetch_avatar(&sb.state, Some(&dc.id), dc_url).unwrap();
    assert_eq!(dc_avatar.mime, "image/png");

    let bad = save_cloud(&sb, &forge, "wrong-token");
    let err = fetch_avatar(&sb.state, Some(&bad.id), url).unwrap_err();
    assert!(err.to_string().contains("401"), "{err}");

    // Byte sniffing overrides a wrong Content-Type header, and 0-byte 200 responses are rejected.
    let svg_url = format!("{}/avatar/svg-as-png.png", forge.jira_cloud());
    let svg = fetch_avatar(&sb.state, Some(&cloud.id), &svg_url).unwrap();
    assert_eq!(svg.mime, "image/svg+xml");

    let empty_url = format!("{}/avatar/empty.png", forge.jira_cloud());
    let err = fetch_avatar(&sb.state, Some(&cloud.id), &empty_url).unwrap_err();
    assert!(err.to_string().contains("Empty"), "{err}");
    let empty_key = avatar_cache_key(&cloud.id, &empty_url);
    assert!(
        !sb.state
            .cache_dir
            .join("jira-avatars")
            .join(format!("{empty_key}.png"))
            .exists()
    );
}

#[test]
fn avatar_sniffing_and_url_resolution() {
    assert_eq!(
        sniff_image_mime(
            b"<?xml version=\"1.0\"?><!-- c --><!DOCTYPE svg><svg viewBox=\"0 0 1 1\"/>"
        ),
        Some("image/svg+xml")
    );
    assert_eq!(
        sniff_image_mime("\u{feff}  <svg></svg>".as_bytes()),
        Some("image/svg+xml")
    );
    assert_eq!(
        sniff_image_mime(b"<!DOCTYPE html><html><body><svg></svg></body></html>"),
        None
    );
    assert_eq!(sniff_image_mime(b"<html><svg/></html>"), None);
    assert_eq!(sniff_image_mime(b"<svgx></svgx>"), None);
    assert_eq!(
        resolve_url(
            "https://jira.example.com/rest/api/2",
            "//cdn.example.com/a.png"
        )
        .as_deref(),
        Some("https://cdn.example.com/a.png")
    );
    assert_eq!(
        resolve_url("https://jira.example.com/rest/api/2", "/secure/useravatar").as_deref(),
        Some("https://jira.example.com/secure/useravatar")
    );
}

#[test]
fn credentials_go_only_under_the_base_url() {
    let base = "https://corp.example/jira/";
    assert!(under_base(
        "https://corp.example/jira/secure/useravatar?id=1",
        base
    ));
    assert!(under_base("https://corp.example:443/jira", base));
    assert!(!under_base(
        "https://corp.example/other-app/avatar.png",
        base
    ));
    assert!(!under_base("https://corp.example/jira-other/a.png", base));
    assert!(!under_base(
        "https://corp.example/jira/../other-app/a.png",
        base
    ));
    assert!(!under_base(
        "https://corp.example/jira/%2E%2E/other-app/a.png",
        base
    ));
    assert!(!under_base(
        "https://corp.example/jira/..;/other-app/a.png",
        base
    ));
    assert!(!under_base("http://corp.example/jira/a.png", base));
    assert!(!under_base("https://evil.example/jira/a.png", base));
    assert!(under_base(
        "https://x.atlassian.net/secure/a.png",
        "https://x.atlassian.net"
    ));
}

#[test]
fn the_cloud_is_known_by_its_address_or_an_email() {
    for (address, email, cloud) in [
        ("https://team.atlassian.net/", "", true),
        ("https://jira.example.com", "me@example.com", true),
        ("https://jira.example.com", " ", false),
    ] {
        let flavor = flavor_of(address, email);
        assert_eq!(flavor == JiraFlavor::Cloud, cloud, "{address} {email}");
    }
}

#[test]
fn an_account_that_cannot_be_removed_keeps_its_token() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let account = save_dc(&sb, &forge, "jira-dc-token");
    let settings = sb.state.config_dir.join("settings.json");
    std::fs::remove_file(&settings).unwrap();
    std::fs::create_dir(&settings).unwrap();
    assert!(remove_account(&sb.state, &account.id).is_err());
    let token = sb.state.tokens.get(&account.id).unwrap();
    assert_eq!(token.as_deref(), Some("jira-dc-token"));
}

#[test]
fn an_address_changed_without_a_token_is_tried_with_the_one_it_has() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let account = save_dc(&sb, &forge, "jira-dc-token");
    let edit = |base_url: String, label: &str| {
        let input = JiraAccountInput {
            id: Some(account.id.clone()),
            flavor: JiraFlavor::DataCenter,
            base_url,
            email: String::new(),
            label: label.into(),
            token: None,
        };
        sign_in(&sb.state, input)
    };
    assert!(edit(format!("{}/nowhere", forge.jira_dc()), "").is_err());
    assert_eq!(list_accounts(&sb.state), std::slice::from_ref(&account));
    edit(forge.jira_dc(), "Renamed").unwrap();
    assert_eq!(list_accounts(&sb.state)[0].label, "Renamed");
}

#[test]
fn an_account_whose_token_cannot_be_removed_stays() {
    let mut sb = Sandbox::new();
    sb.state.tokens = std::sync::Arc::new(crate::accounts::store::Locked::default());
    let forge = Forge::start().unwrap();
    let account = save_dc(&sb, &forge, "jira-dc-token");
    assert!(remove_account(&sb.state, &account.id).is_err());
    assert_eq!(list_accounts(&sb.state), [account]);
}

#[test]
fn multi_tracker_lookup_and_project_resolution_handle_collisions_and_errors() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");

    let dir = sb.path("plugin-dup");
    std::fs::create_dir_all(&dir).unwrap();
    let bin = format!("fake_tracker{}", std::env::consts::EXE_SUFFIX);
    std::fs::copy(crate::testutil::fake_tracker(), dir.join(&bin)).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        format!(
            "detached = 2\nid = \"dup\"\nname = \"Linear\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\", \"--prefix\", \"DET\", \"--tag\", \"lin\"]\n"
        ),
    )
    .unwrap();
    let installed =
        crate::plugins::install(&sb.state, &dir, &crate::plugins::Scope::Global).unwrap();
    crate::plugins::set_on(&sb.state, &installed, true).unwrap();
    crate::plugins::accept(&sb.state, &installed).unwrap();

    // DET is owned by both Linear (DET-1) and Jira (DET-101); lookup falls through on 404.
    let (info, detail) = crate::tracker::get_issue(&sb.state, None, None, "DET-101").unwrap();
    assert_eq!(
        info.source,
        crate::tracker::TrackerSource::Jira {
            account_id: cloud.id.clone(),
        }
    );
    assert_eq!(detail.issue.key, "DET-101");

    // Multiple trackers refuse an unknown project instead of silently picking the first tracker.
    let err = crate::tracker::source_for_project(&sb.state, None, None, "ZZZ")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Linear") && err.contains("Work Cloud"),
        "{err}"
    );

    // When one tracker fails to list projects, source_for_project reports it instead of falling back.
    sb.state.tokens.set(&cloud.id, "wrong-token").unwrap();
    let err = crate::tracker::source_for_project(&sb.state, None, None, "OPS")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Linear") && err.contains("Work Cloud") && err.contains("401"),
        "{err}"
    );

    // With only one tracker configured, an unknown project still resolves to it.
    remove_account(&sb.state, &cloud.id).unwrap();
    let sole = crate::tracker::source_for_project(&sb.state, None, None, "ZZZ").unwrap();
    assert_eq!(sole.label, "Linear");

    // Jira multi-account lookup continues past 403 and 401 to find the issue on a later account.
    let sb2 = Sandbox::new();
    let forbidden = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = forbidden.local_addr().unwrap();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        if let Ok((mut s, _)) = forbidden.accept() {
            let _ = BufReader::new(&s)
                .lines()
                .map_while(std::io::Result::ok)
                .take_while(|l| !l.is_empty())
                .count();
            let body = r#"{"errorMessages":["Forbidden"]}"#;
            let _ = write!(
                s,
                "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    save_account(
        &sb2.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::DataCenter,
            base_url: format!("http://{addr}"),
            email: String::new(),
            label: "Forbidden DC".into(),
            token: Some("tok".into()),
        },
    )
    .unwrap();
    save_cloud(&sb2, &forge, "wrong-token");
    save_dc(&sb2, &forge, "jira-dc-token");

    let ops = get_issue(&sb2.state, None, "OPS-7").unwrap();
    assert_eq!(ops.key, "OPS-7");
}

#[test]
fn markdown_to_adf_preserves_quotes_rules_tables_and_nested_lists() {
    let input = "\
> Quoted **note**
> second line

---

| Col A | Col B |
| --- | --- |
| `a | b` | **two** |

- Parent
  - Child
    1. Deep
- Sibling";
    let adf = markup::markdown_to_adf(input);
    let blocks = adf["content"].as_array().unwrap();
    assert_eq!(blocks.len(), 4, "{adf}");
    assert_eq!(blocks[0]["type"], "blockquote", "{adf}");
    assert_eq!(blocks[1]["type"], "rule", "{adf}");
    assert_eq!(blocks[2]["type"], "table", "{adf}");
    let rows = blocks[2]["content"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{adf}");
    assert_eq!(rows[0]["content"][0]["type"], "tableHeader", "{adf}");
    assert_eq!(rows[1]["content"][0]["type"], "tableCell", "{adf}");
    assert_eq!(rows[1]["content"].as_array().unwrap().len(), 2, "{adf}");
    assert_eq!(blocks[3]["type"], "bulletList", "{adf}");
    let items = blocks[3]["content"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{adf}");
    assert_eq!(items[0]["content"][1]["type"], "bulletList", "{adf}");
    assert_eq!(
        items[0]["content"][1]["content"][0]["content"][1]["type"], "orderedList",
        "{adf}"
    );

    let md = markup::adf_to_markdown(&adf);
    for want in [
        "> Quoted **note**",
        "second line",
        "---",
        "| Col A | Col B |",
        "| `a \\| b` | **two** |",
        "- Parent\n  - Child\n    1. Deep",
        "\n- Sibling",
    ] {
        assert!(md.contains(want), "missing {want:?} in:\n{md}");
    }
}

#[test]
fn cloud_browser_url_is_recognized_and_trimmed_to_site() {
    for (address, email, want) in [
        (
            "https://team.atlassian.net/jira/your-work",
            "",
            JiraFlavor::Cloud,
        ),
        (
            "https://Team.Atlassian.Net/browse/DET-1?tab=1#top",
            "",
            JiraFlavor::Cloud,
        ),
        (
            "https://evil.example/.atlassian.net",
            "",
            JiraFlavor::DataCenter,
        ),
        ("https://jira.example.com/jira/", "", JiraFlavor::DataCenter),
    ] {
        assert_eq!(flavor_of(address, email), want, "{address}");
    }

    let sb = Sandbox::new();
    let cloud = save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: "https://team.atlassian.net/jira/your-work".into(),
            email: "dev@example.com".into(),
            label: "Cloud".into(),
            token: None,
        },
    )
    .unwrap();
    assert_eq!(cloud.base_url, "https://team.atlassian.net");

    let dc = save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::DataCenter,
            base_url: "https://jira.example.com/jira/".into(),
            email: String::new(),
            label: "DC".into(),
            token: None,
        },
    )
    .unwrap();
    assert_eq!(dc.base_url, "https://jira.example.com/jira");
}
