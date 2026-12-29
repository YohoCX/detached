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
fn no_words_of_an_adf_node_are_lost() {
    let text = |t: &str| json!([{ "type": "text", "text": t }]);
    let task = |state: &str, t: &str| json!({ "type": "taskItem", "attrs": { "state": state }, "content": text(t) });
    let deeper = json!({ "type": "taskList", "content": [task("TODO", "Deeper")] });
    let outer = json!({ "type": "paragraph", "content": text("Outer") });
    let doc = json!({ "type": "doc", "content": [
        { "type": "taskList", "content": [task("TODO", "Write"), task("DONE", "Ship"), deeper] },
        { "type": "bulletList", "content": [{ "type": "listItem", "content": [outer, deeper] }] },
        { "type": "decisionList", "content": [{ "type": "decisionItem", "content": text("Use v3") }] },
        { "type": "expand", "attrs": { "title": "Rollout" }, "content": [
            { "type": "paragraph", "content": [
                { "type": "status", "attrs": { "text": "IN REVIEW" } },
                { "type": "text", "text": " due " },
                { "type": "date", "attrs": { "timestamp": "1735689600000" } }
            ] }
        ] },
        { "type": "blockCard", "attrs": { "url": "https://example.com/spec" } },
        { "type": "mediaSingle", "content": [{ "type": "media", "attrs": { "alt": "plan.png" } }] },
        { "type": "mediaSingle", "content": [{ "type": "media", "attrs": { "id": "1" } }] },
        { "type": "later", "content": text("Later words") }
    ] });
    assert_eq!(
        markup::render(&doc, true),
        "- [ ] Write\n- [x] Ship\n  - [ ] Deeper\n\n- Outer\n  - [ ] Deeper\n\n- Use v3\n\n\
         **Rollout**\n\nIN REVIEW due 2025-01-01\n\nhttps://example.com/spec\n\nplan.png\n\n\
         attachment\n\nLater words"
    );
}

#[test]
fn wiki_fences_are_known_wherever_they_stand() {
    for (wiki, want) in [
        (
            "{code:java}foo();{code}\nh2. After",
            "```java\nfoo();\n```\n## After",
        ),
        (
            "Before {code}\n  foo();\nbar(); {code} after",
            "Before\n```\n  foo();\nbar();\n```\nafter",
        ),
        (
            "{noformat:title=Logs}use {code} here{noformat}\nh2. Done",
            "```\nuse {code} here\n```\n## Done",
        ),
        (
            "{code:title=A.java|java}\n{quote}\n{code}",
            "```java\n{quote}\n```",
        ),
        ("{code:rust}\nlet x = 1;", "```rust\nlet x = 1;\n```"),
        ("{quote}Said{quote}", "> Said"),
        ("The {code} macro\nh2. Next", "The {code} macro\n## Next"),
        (
            "Use {{a {code} b}}\n|a {code}|b|",
            "Use {{a {code} b}}\n\n| a {code} | b |\n| --- | --- |",
        ),
    ] {
        assert_eq!(markup::wiki_to_markdown(wiki), want, "{wiki}");
    }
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

    let cloud = save_cloud(&sb, &forge_cloud, "jira-cloud-token");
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
    sb.state.tokens.set(&cloud.id, "wrong-token").unwrap();
    assert!(get_issue(&sb.state, None, "OPS-7").is_ok(), "on 401 too");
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
fn a_board_shows_its_part_of_every_sprint_that_runs() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    let sprint = |id, state: &str, keys: &[&str]| detached_forge_fake::JiraSprintSeed {
        id,
        name: format!("Sprint {id}"),
        state: state.into(),
        start_date: Some("2026-12-07T09:00:00.000Z".into()),
        end_date: Some("2026-12-21T09:00:00.000Z".into()),
        issue_keys: keys.iter().map(|k| k.to_string()).collect(),
    };
    seed.boards[0].sprints = vec![
        sprint(10, "active", &["DET-101", "OPS-7"]),
        sprint(11, "active", &["DET-102", "DET-101"]),
        sprint(12, "future", &["DET-103"]),
    ];
    forge.seed_jira(seed);
    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");
    let board = &boards(&sb.state, Some(&cloud.id), Some("DET")).unwrap()[0];
    let got = board_issues(&sb.state, Some(&cloud.id), board).unwrap();
    let keys: Vec<_> = got.issues.iter().map(|i| i.key.as_str()).collect();
    assert_eq!(keys, ["DET-101", "DET-102"]);
    let sprint = got.sprint.unwrap();
    assert_eq!(sprint.name, "Sprint 10, Sprint 11");
    assert_eq!((sprint.start_date, sprint.end_date), (None, None));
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
fn an_issue_is_looked_for_in_every_tracker_and_never_made_in_a_wrong_one() {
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

    let source = |project| crate::tracker::source_for_project(&sb.state, None, None, project);
    let err = source("ZZZ").unwrap_err().to_string();
    assert!(err.contains("Linear, Work Cloud"), "{err}");

    sb.state.tokens.set(&cloud.id, "wrong-token").unwrap();
    let err = source("OPS").unwrap_err().to_string();
    assert!(err.contains("Work Cloud cannot be read: 401"), "{err}");

    remove_account(&sb.state, &cloud.id).unwrap();
    assert_eq!(source("ZZZ").unwrap().label, "Linear");
}

#[test]
fn quotes_rules_tables_and_deeper_lists_reach_jira_cloud_and_come_back() {
    let md = "> Quoted **note**\n> \n> # no heading\n\n---\n\n\
              | A | B |\n| --- | --- |\n| `a \\| b` | **two** |\n| 1 |  |\n\n\
              - Parent\n  - Child\n    1. Deep\n\n- Sibling\n\nlatency\n>= 5";
    let adf = markup::markdown_to_adf(md);
    let kinds: Vec<_> = (adf["content"].as_array().unwrap().iter())
        .map(|b| b["type"].as_str().unwrap())
        .collect();
    let want = [
        "blockquote",
        "rule",
        "table",
        "bulletList",
        "bulletList",
        "paragraph",
    ];
    assert_eq!(kinds, want);
    let quote = &adf["content"][0]["content"];
    assert!(
        quote
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["type"] == "paragraph")
    );
    let back = markup::adf_to_markdown(&adf);
    assert_eq!(back, md.replace("latency\n", "latency "));
}

#[test]
fn an_address_out_of_the_browser_names_the_site_of_the_cloud() {
    for (address, want, flavor) in [
        (
            "https://team.atlassian.net/jira/your-work",
            "https://team.atlassian.net",
            JiraFlavor::Cloud,
        ),
        (
            "https://Team.Atlassian.Net/browse/DET-1?a=b#top",
            "https://Team.Atlassian.Net",
            JiraFlavor::Cloud,
        ),
        (
            "team.atlassian.net",
            "team.atlassian.net",
            JiraFlavor::Cloud,
        ),
        (
            " https://example.com/jira/ ",
            "https://example.com/jira",
            JiraFlavor::DataCenter,
        ),
    ] {
        assert_eq!(site(address), want);
        assert_eq!(flavor_of(address, ""), flavor, "{address}");
    }
}

#[test]
fn branch_name_sanitizes_unsafe_plugin_keys() {
    assert_eq!(
        branch_name("DET-101", "Fix login timeout"),
        "DET-101-fix-login-timeout"
    );
    let sb = Sandbox::new();
    let repo = sb.clone_pair("work");
    let env = sb.state.env();
    for key in [
        "ENG 1..2~^:?*\\",
        "-D",
        "a/b.lock",
        "foo@{bar}",
        "///..",
        "   ",
    ] {
        let name = branch_name(key, "Fix bug");
        assert!(!name.starts_with('-'), "{key:?} -> {name:?}");
        let ok = crate::git::runner::run(
            &env,
            &repo,
            &["check-ref-format", "--branch", &name],
            crate::git::runner::Kind::Read,
            crate::git::runner::Opts::default(),
        )
        .unwrap();
        assert_eq!(ok.code, 0, "{key:?} -> {name:?}: {}", ok.stderr);
    }
}

#[test]
fn caches_project_sources_and_cloud_410_without_caching_errors() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    seed.cloud_search_jql_only = true;
    forge.seed_jira(seed);
    let cloud = save_cloud(&sb, &forge, "wrong-token");
    let dc = save_dc(&sb, &forge, "jira-dc-token");
    let cloud_src = crate::tracker::TrackerSource::Jira {
        account_id: cloud.id.clone(),
    };
    let dc_src = crate::tracker::TrackerSource::Jira {
        account_id: dc.id.clone(),
    };
    let ws_id = sb.state.save_workspace("Work".into(), None).unwrap();

    // Failed project fetches must not be cached as empty.
    let map = crate::tracker::project_sources(&sb.state, Some(&ws_id));
    assert_eq!(map.get("DET"), Some(&dc_src));

    sb.state.tokens.set(&cloud.id, "jira-cloud-token").unwrap();
    let map = crate::tracker::project_sources(&sb.state, Some(&ws_id));
    assert_eq!(map.get("DET"), Some(&cloud_src));

    let count = |path: &str| {
        forge
            .requests()
            .into_iter()
            .filter(|r| r.path == path)
            .count()
    };
    let cloud_before = count("/jira-cloud/rest/api/3/project");
    let dc_before = count("/jira-dc/rest/api/2/project");
    let _ = crate::tracker::project_sources(&sb.state, Some(&ws_id));
    let _ = crate::tracker::source_for_project(&sb.state, Some(&ws_id), None, "OPS").unwrap();
    let ops = crate::tracker::source_for_key(&sb.state, Some(&ws_id), None, "OPS-1").unwrap();
    assert_eq!(ops.source, cloud_src);
    assert_eq!(count("/jira-cloud/rest/api/3/issue/OPS-1"), 0);
    let _ = crate::tracker::get_issue(&sb.state, Some(&ws_id), None, "DET-101").unwrap();
    assert_eq!(count("/jira-cloud/rest/api/3/project"), cloud_before);
    assert_eq!(count("/jira-dc/rest/api/2/project"), dc_before);

    let p1 = search(&sb.state, Some(&cloud.id), "", 0, 1, None).unwrap();
    let p2 = search(&sb.state, Some(&cloud.id), "", 0, 1, None).unwrap();
    assert_eq!((p1.issues.len(), p2.issues.len()), (1, 1));
    assert_eq!(count("/jira-cloud/rest/api/3/search"), 1);
    assert_eq!(count("/jira-cloud/rest/api/3/search/jql"), 2);
}

#[test]
fn verified_user_returns_error_without_caching_failure() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");
    let src = crate::tracker::TrackerSource::Jira {
        account_id: cloud.id,
    };

    forge.fail("/myself");
    let err = verified_user(&sb.state, None, &src)
        .unwrap_err()
        .to_string();
    assert!(err.contains("500"), "{err}");

    forge.fail("");
    assert_eq!(verified_user(&sb.state, None, &src).unwrap(), "Jane Dev");
}

#[test]
fn failed_transitions_keep_the_issue_and_surface_the_error() {
    use crate::tracker::{IssueDetail, JiraTracker, TrackerProvider};

    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");
    let tracker = JiraTracker::new(&sb.state, &cloud.id);

    forge.fail("/transitions");
    let detail = tracker.issue("DET-101").unwrap();
    assert_eq!(detail.issue.key, "DET-101");
    assert!(detail.transitions.is_empty());
    let err = detail.transitions_error.as_deref().unwrap();
    assert!(err.contains("500"), "{err}");

    let list_err = tracker.transitions("DET-101").unwrap_err().to_string();
    assert!(list_err.contains("500"), "{list_err}");
    let move_err = tracker
        .transition("DET-101", "Done")
        .unwrap_err()
        .to_string();
    assert!(move_err.contains("500"), "{move_err}");
    assert!(!move_err.contains("No transitions"), "{move_err}");

    let legacy = json!({ "issue": detail.issue });
    let decoded: IssueDetail = serde_json::from_value(legacy).unwrap();
    assert_eq!(decoded.transitions_error, None);
    let encoded = serde_json::to_value(&decoded).unwrap();
    assert!(encoded.get("transitionsError").is_none());
}

#[test]
fn board_issues_omit_description_and_comments_while_get_issue_reads_them() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");
    let dc = save_dc(&sb, &forge, "jira-dc-token");
    let all = boards(&sb.state, Some(&cloud.id), None).unwrap();

    let scrum = board_issues(&sb.state, Some(&cloud.id), &all[0]).unwrap();
    assert_eq!(scrum.issues.len(), 2);
    for issue in &scrum.issues {
        assert!(issue.description.is_empty(), "{}", issue.key);
        assert!(issue.comments.is_empty(), "{}", issue.key);
    }

    let kanban = board_issues(&sb.state, Some(&dc.id), &all[1]).unwrap();
    assert_eq!(kanban.issues.len(), 1);
    assert!(kanban.issues[0].description.is_empty());
    assert!(kanban.issues[0].comments.is_empty());

    let full = get_issue(&sb.state, Some(&cloud.id), "DET-101").unwrap();
    assert!(full.description.contains("Raise timeout"));
    assert_eq!(full.comments.len(), 1);
    assert!(full.comments[0].body.contains("staging"));
}

#[test]
fn board_reports_more_when_a_limit_is_reached() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let make_seed = |count: usize, jql_only: bool, agile_disabled: bool| {
        let mut seed = detached_forge_fake::JiraSeed::sample();
        seed.cloud_search_jql_only = jql_only;
        seed.agile_disabled = agile_disabled;
        seed.issues.truncate(1);
        seed.issues[0].status = "To Do".into();
        seed.issues[0].status_id = "1".into();
        seed.issues[0].status_category = "new".into();
        let mut keys = vec![seed.issues[0].key.clone()];
        for n in 1..count {
            let mut more = seed.issues[0].clone();
            more.key = format!("DET-{}", 1000 + n);
            keys.push(more.key.clone());
            seed.issues.push(more);
        }
        seed.boards[0].sprints[0].issue_keys = keys;
        seed
    };

    let cloud = save_cloud(&sb, &forge, "jira-cloud-token");

    // Fallback board (4 pages = 200): exact fit sets more = false, over 200 sets more = true.
    forge.seed_jira(make_seed(200, false, true));
    let exact = load_board(&sb.state, Some(&cloud.id), None, "").unwrap();
    assert_eq!(exact.issues.len(), 200);
    assert!(!exact.more);

    forge.seed_jira(make_seed(205, false, true));
    let cut = load_board(&sb.state, Some(&cloud.id), None, "").unwrap();
    assert_eq!(cut.issues.len(), 200);
    assert!(cut.more);

    // Cursor-paged Cloud /search/jql fallback also sets more = true past 200.
    forge.seed_jira(make_seed(205, true, true));
    let cut_jql = load_board(&sb.state, Some(&cloud.id), None, "").unwrap();
    assert_eq!(cut_jql.issues.len(), 200);
    assert!(cut_jql.more);

    // Agile board (20 pages = 1000): over 1000 sets more = true.
    forge.seed_jira(make_seed(1005, false, false));
    let board = &boards(&sb.state, Some(&cloud.id), Some("DET")).unwrap()[0];
    let agile = load_board(&sb.state, Some(&cloud.id), Some(board), "").unwrap();
    assert_eq!(agile.issues.len(), 1000);
    assert!(agile.more);
}
