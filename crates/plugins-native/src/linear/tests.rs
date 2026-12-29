use super::*;
use crate::test_http::FakeServer;

fn sample_issue() -> Value {
    json!({
        "id": "uuid-1",
        "identifier": "ENG-42",
        "title": "Fix login timeout",
        "description": "Details in **Markdown**",
        "url": "https://linear.app/acme/issue/ENG-42",
        "updatedAt": "2024-02-29T12:30:45.000Z",
        "priorityLabel": "High",
        "state": {"id": "st-2", "name": "In Progress", "type": "started"},
        "assignee": {"name": "Ada"},
        "creator": {"name": "Grace"},
        "team": {
            "id": "t-1",
            "key": "ENG",
            "states": {
                "nodes": [
                    {"id": "st-3", "name": "Done", "type": "completed", "position": 3},
                    {"id": "st-1", "name": "Todo", "type": "unstarted", "position": 1},
                    {"id": "st-2", "name": "In Progress", "type": "started", "position": 2},
                ]
            }
        },
        "labels": {"nodes": [{"name": "Bug"}]},
        "comments": {
            "nodes": [{
                "id": "cm-1",
                "body": "Investigating",
                "createdAt": "2024-02-29T13:00:00Z",
                "user": {"name": "Ada"},
            }]
        }
    })
}

fn issue_with_key(key: &str) -> Value {
    let mut issue = sample_issue();
    issue["identifier"] = json!(key);
    issue
}

#[test]
fn linear_tracker_methods_work_against_loopback_fake() {
    let issue = sample_issue();
    let srv = FakeServer::queued(vec![
        (200, json!({"data": {"viewer": {"name": "Ada", "email": "ada@example"}}}).to_string()),
        (200, json!({"data": {"teams": {"nodes": [{"key": "ENG", "name": "Engineering"}]}}}).to_string()),
        (200, json!({"data": {"issues": {"nodes": [issue.clone()], "pageInfo": {"hasNextPage": true, "endCursor": "cur-2"}}}}).to_string()),
        (200, json!({"data": {"issue": issue.clone()}}).to_string()),
        (200, json!({"data": {"teams": {"nodes": [{"id": "t-1", "key": "ENG", "name": "Engineering"}, {"id": "t-2", "key": "OPS", "name": "Ops"}]}}}).to_string()),
        (200, json!({"data": {"team": {"states": issue["team"]["states"], "activeCycle": {"id": "cy-1", "name": "Cycle 7", "startsAt": "2024-02-01", "endsAt": "2024-02-14"}, "issues": {"nodes": [issue.clone()]}}}}).to_string()),
        // transition: fetch_issue + issueUpdate
        (200, json!({"data": {"issue": issue.clone()}}).to_string()),
        (200, json!({"data": {"issueUpdate": {"success": true}}}).to_string()),
        // comment: fetch_issue + commentCreate
        (200, json!({"data": {"issue": issue.clone()}}).to_string()),
        (200, json!({"data": {"commentCreate": {"success": true, "comment": {"id": "cm-2"}}}}).to_string()),
        // assign: fetch_issue + viewer + issueUpdate
        (200, json!({"data": {"issue": issue.clone()}}).to_string()),
        (200, json!({"data": {"viewer": {"id": "u-1", "name": "Ada"}}}).to_string()),
        (200, json!({"data": {"issueUpdate": {"success": true}}}).to_string()),
        // create: teams + issueCreate
        (200, json!({"data": {"teams": {"nodes": [{"id": "t-1", "key": "ENG"}]}}}).to_string()),
        (200, json!({"data": {"issueCreate": {"success": true, "issue": {"identifier": "ENG-43", "url": "https://linear.app/acme/issue/ENG-43", "state": {"name": "Todo"}}}}}).to_string()),
    ]);

    let linear = Linear::new(&srv.base_url, "lin_api_key", DEFAULT_QUERY);

    let v = linear.handle("tracker/verify", &json!({})).unwrap();
    assert_eq!(v, json!({"ok": true, "user": "Ada"}));

    let p = linear.handle("tracker/projects", &json!({})).unwrap();
    assert_eq!(p["projects"][0]["key"], "ENG");
    assert_eq!(p["projects"][0]["issueTypes"], json!(["Issue"]));

    let s = linear
        .handle(
            "tracker/search",
            &json!({"query": "team:ENG login", "limit": 10}),
        )
        .unwrap();
    assert_eq!(s["issues"][0]["key"], "ENG-42");
    assert_eq!(s["issues"][0]["statusCategory"], "inProgress");
    assert_eq!(s["issues"][0]["issueType"], "Bug");
    assert_eq!(s["issues"][0]["updated"], 1_709_209_845);
    assert_eq!(s["nextCursor"], "cur-2");

    let detail = linear
        .handle("tracker/issue", &json!({"key": "ENG-42"}))
        .unwrap();
    assert_eq!(detail["issue"]["comments"][0]["author"], "Ada");
    let tnames: Vec<&str> = detail["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(tnames, ["Todo", "In Progress", "Done"]);

    let boards = linear
        .handle("tracker/boards", &json!({"project": "eng"}))
        .unwrap();
    assert_eq!(boards["boards"].as_array().unwrap().len(), 1);
    assert_eq!(boards["boards"][0]["id"], "t-1");

    let board = linear
        .handle("tracker/board", &json!({"board": "t-1"}))
        .unwrap();
    assert_eq!(board["sprint"]["name"], "Cycle 7");
    assert_eq!(board["columns"].as_array().unwrap().len(), 3);
    assert_eq!(board["issues"][0]["key"], "ENG-42");
    assert_eq!(board["more"], false);

    let tr = linear
        .handle(
            "tracker/transition",
            &json!({"key": "ENG-42", "to": "done"}),
        )
        .unwrap();
    assert_eq!(
        tr,
        json!({"key": "ENG-42", "status": "Done", "statusCategory": "done"})
    );

    let cm = linear
        .handle(
            "tracker/comment",
            &json!({"key": "ENG-42", "body": "Shipped"}),
        )
        .unwrap();
    assert_eq!(cm, json!({"id": "cm-2", "key": "ENG-42"}));

    let asgn = linear
        .handle("tracker/assign", &json!({"key": "ENG-42", "to": "me"}))
        .unwrap();
    assert_eq!(asgn, json!({"key": "ENG-42", "assignee": "Ada"}));

    let created = linear
        .handle(
            "tracker/create",
            &json!({"project": "ENG", "issueType": "Issue", "summary": "New task", "description": "Body"}),
        )
        .unwrap();
    assert_eq!(
        created,
        json!({"key": "ENG-43", "status": "Todo", "webUrl": "https://linear.app/acme/issue/ENG-43"})
    );

    let reqs = srv.taken();
    assert!(
        reqs.iter()
            .all(|r| r.auth.as_deref() == Some("lin_api_key"))
    );
    let search_body: Value = serde_json::from_str(&reqs[2].body).unwrap();
    assert_eq!(
        search_body["variables"]["filter"],
        json!({"team": {"key": {"eqIgnoreCase": "ENG"}}, "title": {"containsIgnoreCase": "login"}})
    );
}

#[test]
fn linear_board_filters_old_done_pages_issues_and_reports_more() {
    let states = sample_issue()["team"]["states"].clone();
    let mut responses = vec![
        // Paged teams for boards.
        (
            200,
            json!({"data": {"teams": {
                "nodes": [{"id": "t-1", "key": "ENG", "name": "Engineering"}],
                "pageInfo": {"hasNextPage": true, "endCursor": "team-2"}
            }}})
            .to_string(),
        ),
        (
            200,
            json!({"data": {"teams": {
                "nodes": [{"id": "t-2", "key": "OPS", "name": "Ops"}],
                "pageInfo": {"hasNextPage": false, "endCursor": null}
            }}})
            .to_string(),
        ),
        // Two-page board that finishes within the page cap.
        (
            200,
            json!({"data": {"team": {
                "states": states.clone(),
                "activeCycle": null,
                "issues": {
                    "nodes": [issue_with_key("ENG-1")],
                    "pageInfo": {"hasNextPage": true, "endCursor": "cur-1"}
                }
            }}})
            .to_string(),
        ),
        (
            200,
            json!({"data": {"team": {
                "issues": {
                    "nodes": [issue_with_key("ENG-2")],
                    "pageInfo": {"hasNextPage": false, "endCursor": null}
                }
            }}})
            .to_string(),
        ),
    ];
    // Board hitting MAX_BOARD_PAGES still has hasNextPage == true.
    for page in 0..MAX_BOARD_PAGES {
        let mut team = json!({
            "issues": {
                "nodes": [issue_with_key(&format!("ENG-{}", 10 + page))],
                "pageInfo": {"hasNextPage": true, "endCursor": format!("cap-{page}")}
            }
        });
        if page == 0 {
            team["states"] = states.clone();
            team["activeCycle"] = Value::Null;
        }
        responses.push((200, json!({"data": {"team": team}}).to_string()));
    }

    let srv = FakeServer::queued(responses);
    let linear = Linear::new(&srv.base_url, "lin_api_key", DEFAULT_QUERY);

    let boards = linear.handle("tracker/boards", &json!({})).unwrap();
    let team_ids: Vec<&str> = boards["boards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].as_str().unwrap())
        .collect();
    assert_eq!(team_ids, ["t-1", "t-2"]);

    let complete = linear
        .handle("tracker/board", &json!({"board": "t-1"}))
        .unwrap();
    let keys: Vec<&str> = complete["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["ENG-1", "ENG-2"]);
    assert_eq!(complete["more"], false);

    let cut = linear
        .handle("tracker/board", &json!({"board": "t-1"}))
        .unwrap();
    assert_eq!(cut["issues"].as_array().unwrap().len(), MAX_BOARD_PAGES);
    assert_eq!(cut["more"], true);

    let reqs = srv.taken();
    let first_board: Value = serde_json::from_str(&reqs[2].body).unwrap();
    let or = first_board["variables"]["filter"]["or"].as_array().unwrap();
    assert_eq!(
        or[0],
        json!({"state": {"type": {"nin": ["completed", "canceled"]}}})
    );
    let since = or[1]["updatedAt"]["gte"].as_str().unwrap();
    let cutoff = parse_rfc3339(since).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let delta = now - cutoff;
    assert!(
        (DONE_DAYS * 86_400 - 60..=DONE_DAYS * 86_400 + 60).contains(&delta),
        "cutoff delta {delta}s not ~{DONE_DAYS}d"
    );
    let second_page: Value = serde_json::from_str(&reqs[3].body).unwrap();
    assert_eq!(second_page["variables"]["after"], "cur-1");
}

#[test]
fn linear_surfaces_http_and_graphql_errors() {
    let srv = FakeServer::queued(vec![
        (401, "Invalid token".into()),
        (
            200,
            json!({"errors": [{"message": "Rate limited"}]}).to_string(),
        ),
    ]);
    let linear = Linear::new(&srv.base_url, "bad", DEFAULT_QUERY);
    let e1 = linear.handle("tracker/verify", &json!({})).unwrap_err();
    assert!(e1.message.contains("401") && e1.message.contains("Invalid token"));
    let e2 = linear.handle("tracker/verify", &json!({})).unwrap_err();
    assert!(e2.message.contains("Rate limited"));
}
