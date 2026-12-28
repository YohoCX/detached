//! Fake Jira Cloud (REST v3, Basic auth, ADF), Data Center (REST v2, Bearer, wiki), and Agile REST.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::http::{Reply, Req};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraSeed {
    pub user: String,
    pub email: String,
    pub cloud_token: String,
    pub dc_token: String,
    pub projects: Vec<JiraProjectSeed>,
    pub issues: Vec<JiraIssueSeed>,
    #[serde(default)]
    pub cloud_search_jql_only: bool,
    #[serde(default)]
    pub agile_disabled: bool,
    #[serde(default)]
    pub fail_transitions: bool,
    #[serde(default)]
    pub boards: Vec<JiraBoardSeed>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraBoardColumnSeed {
    pub name: String,
    pub status_ids: Vec<String>,
    pub min: Option<u32>,
    pub max: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraSprintSeed {
    pub id: u64,
    pub name: String,
    pub state: String,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    #[serde(default)]
    pub issue_keys: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraBoardSeed {
    pub id: u64,
    pub name: String,
    /// `"scrum"` or `"kanban"`.
    pub board_type: String,
    pub project_key: Option<String>,
    #[serde(default)]
    pub columns: Vec<JiraBoardColumnSeed>,
    #[serde(default)]
    pub sprints: Vec<JiraSprintSeed>,
    #[serde(default)]
    pub issue_keys: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraProjectSeed {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub issue_types: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraCommentSeed {
    pub id: String,
    pub author: String,
    pub body_wiki: String,
    pub body_adf: Value,
    pub created: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraTransitionSeed {
    pub id: String,
    pub name: String,
    pub to_status: String,
    #[serde(default)]
    pub to_status_id: String,
    pub to_category: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraUserFieldSeed {
    pub id: String,
    pub name: String,
    pub users: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraIssueSeed {
    pub key: String,
    pub project: String,
    pub summary: String,
    pub status: String,
    #[serde(default)]
    pub status_id: String,
    /// `"new"`, `"indeterminate"`, `"done"`.
    pub status_category: String,
    pub issue_type: String,
    pub priority: Option<String>,
    pub assignee: Option<String>,
    pub reporter: Option<String>,
    #[serde(default)]
    pub user_fields: Vec<JiraUserFieldSeed>,
    #[serde(default)]
    pub parent_key: Option<String>,
    pub description_wiki: String,
    pub description_adf: Value,
    pub updated: String,
    #[serde(default)]
    pub comments: Vec<JiraCommentSeed>,
    #[serde(default)]
    pub transitions: Vec<JiraTransitionSeed>,
}

impl Default for JiraSeed {
    fn default() -> Self {
        Self::sample()
    }
}

impl JiraSeed {
    pub fn sample() -> Self {
        let transitions = default_transitions;
        Self {
            user: "Jane Dev".into(),
            email: "dev@example.com".into(),
            cloud_token: "jira-cloud-token".into(),
            dc_token: "jira-dc-token".into(),
            projects: vec![
                JiraProjectSeed {
                    key: "DET".into(),
                    name: "Detached".into(),
                    issue_types: vec!["Bug".into(), "Story".into(), "Task".into()],
                },
                JiraProjectSeed {
                    key: "OPS".into(),
                    name: "Operations".into(),
                    issue_types: vec!["Task".into(), "Incident".into()],
                },
            ],
            issues: vec![
                JiraIssueSeed {
                    key: "DET-101".into(),
                    project: "DET".into(),
                    summary: "Fix login timeout on slow networks".into(),
                    status: "In Progress".into(),
                    status_id: "3".into(),
                    status_category: "indeterminate".into(),
                    issue_type: "Bug".into(),
                    priority: Some("High".into()),
                    assignee: Some("Jane Dev".into()),
                    reporter: Some("Alex PM".into()),
                    user_fields: vec![JiraUserFieldSeed {
                        id: "customfield_10200".into(),
                        name: "Tester".into(),
                        users: vec!["Kate QA".into()],
                    }],
                    parent_key: Some("DET-10".into()),
                    description_wiki:
                        "h2. Problem\n\nRequests *time out* after {{5s}} on slow links.\n\n* Raise timeout\n* Add [docs|https://example.com/docs]\n\n{code:rust}\nlet timeout = 30;\n{code}"
                            .into(),
                    description_adf: json!({
                        "version": 1,
                        "type": "doc",
                        "content": [
                            {
                                "type": "heading",
                                "attrs": { "level": 2 },
                                "content": [{ "type": "text", "text": "Problem" }]
                            },
                            {
                                "type": "paragraph",
                                "content": [
                                    { "type": "text", "text": "Requests " },
                                    { "type": "text", "text": "time out", "marks": [{ "type": "strong" }] },
                                    { "type": "text", "text": " after " },
                                    { "type": "text", "text": "5s", "marks": [{ "type": "code" }] },
                                    { "type": "text", "text": " on slow links." }
                                ]
                            },
                            {
                                "type": "bulletList",
                                "content": [
                                    {
                                        "type": "listItem",
                                        "content": [{
                                            "type": "paragraph",
                                            "content": [{ "type": "text", "text": "Raise timeout" }]
                                        }]
                                    },
                                    {
                                        "type": "listItem",
                                        "content": [{
                                            "type": "paragraph",
                                            "content": [
                                                { "type": "text", "text": "Add " },
                                                {
                                                    "type": "text",
                                                    "text": "docs",
                                                    "marks": [{ "type": "link", "attrs": { "href": "https://example.com/docs" } }]
                                                }
                                            ]
                                        }]
                                    }
                                ]
                            },
                            {
                                "type": "codeBlock",
                                "attrs": { "language": "rust" },
                                "content": [{ "type": "text", "text": "let timeout = 30;" }]
                            }
                        ]
                    }),
                    updated: "2026-12-16T09:30:00.000+0000".into(),
                    comments: vec![JiraCommentSeed {
                        id: "c-1".into(),
                        author: "Alex PM".into(),
                        body_wiki: "Please verify on *staging* too.".into(),
                        body_adf: json!({
                            "version": 1,
                            "type": "doc",
                            "content": [{
                                "type": "paragraph",
                                "content": [
                                    { "type": "text", "text": "Please verify on " },
                                    { "type": "text", "text": "staging", "marks": [{ "type": "strong" }] },
                                    { "type": "text", "text": " too." }
                                ]
                            }]
                        }),
                        created: "2026-12-16T09:15:00.000+0000".into(),
                    }],
                    transitions: transitions(),
                },
                JiraIssueSeed {
                    key: "DET-102".into(),
                    project: "DET".into(),
                    summary: "Add keyboard shortcut for issue search".into(),
                    status: "To Do".into(),
                    status_id: "1".into(),
                    status_category: "new".into(),
                    issue_type: "Story".into(),
                    priority: Some("Medium".into()),
                    assignee: Some("Jane Dev".into()),
                    reporter: Some("Jane Dev".into()),
                    user_fields: vec![],
                    parent_key: None,
                    description_wiki: "Allow jumping straight into the JQL bar.".into(),
                    description_adf: json!({
                        "version": 1,
                        "type": "doc",
                        "content": [{
                            "type": "paragraph",
                            "content": [{ "type": "text", "text": "Allow jumping straight into the JQL bar." }]
                        }]
                    }),
                    updated: "2026-12-15T14:00:00.000+0000".into(),
                    comments: vec![],
                    transitions: transitions(),
                },
                JiraIssueSeed {
                    key: "OPS-7".into(),
                    project: "OPS".into(),
                    summary: "Rotate staging TLS certificates".into(),
                    status: "Done".into(),
                    status_id: "5".into(),
                    status_category: "done".into(),
                    issue_type: "Task".into(),
                    priority: Some("Low".into()),
                    assignee: Some("Sam Ops".into()),
                    reporter: Some("Sam Ops".into()),
                    user_fields: vec![],
                    parent_key: None,
                    description_wiki: "Certificates rotated and verified.".into(),
                    description_adf: json!({
                        "version": 1,
                        "type": "doc",
                        "content": [{
                            "type": "paragraph",
                            "content": [{ "type": "text", "text": "Certificates rotated and verified." }]
                        }]
                    }),
                    updated: "2026-12-14T10:00:00.000+0000".into(),
                    comments: vec![],
                    transitions: transitions(),
                },
            ],
            cloud_search_jql_only: false,
            agile_disabled: false,
            fail_transitions: false,
            boards: vec![
                JiraBoardSeed {
                    id: 1,
                    name: "DET Scrum".into(),
                    board_type: "scrum".into(),
                    project_key: Some("DET".into()),
                    columns: vec![
                        JiraBoardColumnSeed {
                            name: "To Do".into(),
                            status_ids: vec!["1".into()],
                            min: None,
                            max: None,
                        },
                        JiraBoardColumnSeed {
                            name: "In Progress".into(),
                            status_ids: vec!["3".into()],
                            min: None,
                            max: Some(2),
                        },
                        JiraBoardColumnSeed {
                            name: "In Review".into(),
                            status_ids: vec!["4".into()],
                            min: None,
                            max: Some(2),
                        },
                        JiraBoardColumnSeed {
                            name: "Done".into(),
                            status_ids: vec!["5".into()],
                            min: None,
                            max: None,
                        },
                    ],
                    sprints: vec![JiraSprintSeed {
                        id: 10,
                        name: "Sprint 14".into(),
                        state: "active".into(),
                        start_date: Some("2026-12-07T09:00:00.000Z".into()),
                        end_date: Some("2026-12-21T09:00:00.000Z".into()),
                        issue_keys: vec!["DET-101".into(), "DET-102".into()],
                    }],
                    issue_keys: vec!["DET-101".into(), "DET-102".into()],
                },
                JiraBoardSeed {
                    id: 2,
                    name: "OPS Kanban".into(),
                    board_type: "kanban".into(),
                    project_key: Some("OPS".into()),
                    columns: vec![
                        JiraBoardColumnSeed {
                            name: "To Do".into(),
                            status_ids: vec!["1".into()],
                            min: None,
                            max: None,
                        },
                        JiraBoardColumnSeed {
                            name: "In Progress".into(),
                            status_ids: vec!["3".into(), "4".into()],
                            min: Some(1),
                            max: Some(3),
                        },
                        JiraBoardColumnSeed {
                            name: "Done".into(),
                            status_ids: vec!["5".into()],
                            min: None,
                            max: None,
                        },
                    ],
                    sprints: vec![],
                    issue_keys: vec!["OPS-7".into()],
                },
            ],
        }
    }
}

pub(crate) fn check_auth(seed: &JiraSeed, cloud: bool, req: &Req) -> bool {
    let expected = if cloud {
        format!(
            "Basic {}",
            base64_encode(format!("{}:{}", seed.email, seed.cloud_token).as_bytes())
        )
    } else {
        format!("Bearer {}", seed.dc_token)
    };
    req.header("authorization") == Some(expected.as_str())
}

pub(crate) fn route(
    seed: &mut JiraSeed,
    origin: &str,
    cloud: bool,
    req: &Req,
    rest: &str,
) -> Reply {
    let segs: Vec<&str> = rest.trim_matches('/').split('/').collect();
    match (req.method.as_str(), segs.as_slice()) {
        ("GET", ["myself"]) => Reply::json(
            200,
            json!({
                "accountId": "user-1",
                "name": seed.user,
                "displayName": seed.user,
                "emailAddress": seed.email,
            }),
        ),
        ("GET", ["project"]) => Reply::json(
            200,
            json!(
                seed.projects
                    .iter()
                    .map(|p| json!({ "key": p.key, "name": p.name }))
                    .collect::<Vec<_>>()
            ),
        ),
        ("GET", ["project", key]) => match find_project(seed, key) {
            Some(p) => Reply::json(
                200,
                json!({
                    "key": p.key,
                    "name": p.name,
                    "issueTypes": project_issue_types(p),
                }),
            ),
            None => Reply::json(
                404,
                json!({ "errorMessages": [format!("Project {key} does not exist")] }),
            ),
        },
        ("GET", ["issue", "createmeta", project, "issuetypes"]) => {
            match find_project(seed, project) {
                Some(p) => {
                    let types = project_issue_types(p);
                    let body = if cloud {
                        json!({ "issueTypes": types })
                    } else {
                        json!({ "values": types })
                    };
                    Reply::json(200, body)
                }
                None => Reply::json(
                    404,
                    json!({ "errorMessages": [format!("Project {project} does not exist")] }),
                ),
            }
        }
        ("GET", ["issue", "createmeta"]) => {
            let key = req.param("projectKeys").unwrap_or_default();
            let projects: Vec<Value> = find_project(seed, &key)
                .map(|p| {
                    json!({
                        "key": p.key,
                        "name": p.name,
                        "issuetypes": project_issue_types(p),
                    })
                })
                .into_iter()
                .collect();
            Reply::json(200, json!({ "projects": projects }))
        }
        ("POST", ["issue"]) => create_issue(seed, cloud, req),
        ("GET", ["search"]) if cloud && seed.cloud_search_jql_only => Reply::json(
            410,
            json!({ "errorMessages": ["The requested API has been removed. Use /rest/api/3/search/jql"] }),
        ),
        ("GET", ["search"]) => search(seed, origin, cloud, req),
        ("GET", ["search", "jql"]) => search_jql(seed, origin, cloud, req),
        ("GET", ["issue", key]) => match seed.issues.iter().find(|i| i.key == *key) {
            Some(issue) => Reply::json(
                200,
                issue_json(origin, issue, cloud, req.param("expand").as_deref()),
            ),
            None => Reply::json(
                404,
                json!({ "errorMessages": [format!("Issue {key} does not exist")] }),
            ),
        },
        ("GET", ["issue", key, "transitions"]) => {
            match seed.issues.iter().find(|i| i.key == *key) {
                Some(issue) => {
                    let transitions: Vec<Value> = issue
                        .transitions
                        .iter()
                        .filter(|t| t.to_status != issue.status)
                        .map(|t| {
                            let sid = effective_status_id(&t.to_status_id, &t.to_status);
                            json!({
                                "id": t.id,
                                "name": t.name,
                                "to": {
                                    "id": sid,
                                    "name": t.to_status,
                                    "statusCategory": { "key": t.to_category }
                                }
                            })
                        })
                        .collect();
                    Reply::json(200, json!({ "transitions": transitions }))
                }
                None => Reply::json(
                    404,
                    json!({ "errorMessages": [format!("Issue {key} does not exist")] }),
                ),
            }
        }
        ("POST", ["issue", key, "transitions"]) => {
            if seed.fail_transitions {
                return Reply::json(500, json!({ "errorMessages": ["Transition failed"] }));
            }
            let tid = req.body["transition"]["id"].as_str().unwrap_or_default();
            let Some(issue) = seed.issues.iter_mut().find(|i| i.key == *key) else {
                return Reply::json(
                    404,
                    json!({ "errorMessages": [format!("Issue {key} does not exist")] }),
                );
            };
            let Some(tr) = issue.transitions.iter().find(|t| t.id == tid).cloned() else {
                return Reply::json(
                    400,
                    json!({ "errorMessages": [format!("Invalid transition {tid}")] }),
                );
            };
            issue.status_id = effective_status_id(&tr.to_status_id, &tr.to_status);
            issue.status = tr.to_status;
            issue.status_category = tr.to_category;
            Reply {
                status: 204,
                headers: vec![],
                body: None,
                text: None,
            }
        }
        ("POST", ["issue", key, "comment"]) => add_comment(seed, cloud, req, key),
        ("PUT", ["issue", key, "assignee"]) => set_assignee(seed, cloud, req, key),
        _ => Reply::json(404, json!({ "errorMessages": ["Not found"] })),
    }
}

fn default_transitions() -> Vec<JiraTransitionSeed> {
    vec![
        JiraTransitionSeed {
            id: "11".into(),
            name: "To Do".into(),
            to_status: "To Do".into(),
            to_status_id: "1".into(),
            to_category: "new".into(),
        },
        JiraTransitionSeed {
            id: "21".into(),
            name: "In Progress".into(),
            to_status: "In Progress".into(),
            to_status_id: "3".into(),
            to_category: "indeterminate".into(),
        },
        JiraTransitionSeed {
            id: "31".into(),
            name: "In Review".into(),
            to_status: "In Review".into(),
            to_status_id: "4".into(),
            to_category: "indeterminate".into(),
        },
        JiraTransitionSeed {
            id: "41".into(),
            name: "Done".into(),
            to_status: "Done".into(),
            to_status_id: "5".into(),
            to_category: "done".into(),
        },
    ]
}

fn find_project<'a>(seed: &'a JiraSeed, key: &str) -> Option<&'a JiraProjectSeed> {
    seed.projects
        .iter()
        .find(|p| p.key.eq_ignore_ascii_case(key))
}

fn project_issue_types(p: &JiraProjectSeed) -> Vec<Value> {
    let fallback = ["Bug", "Story", "Task"];
    let names: Vec<&str> = if p.issue_types.is_empty() {
        fallback.to_vec()
    } else {
        p.issue_types.iter().map(String::as_str).collect()
    };
    names
        .into_iter()
        .enumerate()
        .map(|(i, name)| json!({ "id": (i + 1).to_string(), "name": name, "subtask": false }))
        .collect()
}

fn add_comment(seed: &mut JiraSeed, cloud: bool, req: &Req, key: &str) -> Reply {
    let user = seed.user.clone();
    let Some(issue) = seed.issues.iter_mut().find(|i| i.key == key) else {
        return Reply::json(
            404,
            json!({ "errorMessages": [format!("Issue {key} does not exist")] }),
        );
    };
    let (body_wiki, body_adf) = if cloud {
        if req.body["body"]["type"].as_str() != Some("doc") {
            return Reply::json(
                400,
                json!({ "errorMessages": ["Cloud comment body must be an ADF doc"] }),
            );
        }
        (String::new(), req.body["body"].clone())
    } else {
        let Some(text) = req.body["body"].as_str() else {
            return Reply::json(
                400,
                json!({ "errorMessages": ["Data Center comment body must be a string"] }),
            );
        };
        (text.to_string(), Value::Null)
    };
    let id = format!("c-{}", issue.comments.len() + 1);
    let created = "2026-12-17T00:00:00.000+0000".to_string();
    let body_out = if cloud {
        body_adf.clone()
    } else {
        Value::String(body_wiki.clone())
    };
    issue.comments.push(JiraCommentSeed {
        id: id.clone(),
        author: user.clone(),
        body_wiki,
        body_adf,
        created: created.clone(),
    });
    Reply::json(
        201,
        json!({
            "id": id,
            "author": { "displayName": user },
            "body": body_out,
            "created": created,
        }),
    )
}

fn set_assignee(seed: &mut JiraSeed, cloud: bool, req: &Req, key: &str) -> Reply {
    let user = seed.user.clone();
    let Some(issue) = seed.issues.iter_mut().find(|i| i.key == key) else {
        return Reply::json(
            404,
            json!({ "errorMessages": [format!("Issue {key} does not exist")] }),
        );
    };
    let field = if cloud { "accountId" } else { "name" };
    let Some(val) = req.body.as_object().and_then(|o| o.get(field)) else {
        return Reply::json(
            400,
            json!({ "errorMessages": [format!("Missing {field}")] }),
        );
    };
    issue.assignee = match val {
        Value::Null => None,
        Value::String(s) if cloud && s == "user-1" => Some(user),
        Value::String(s) => Some(s.clone()),
        _ => {
            return Reply::json(
                400,
                json!({ "errorMessages": [format!("Invalid {field}")] }),
            );
        }
    };
    Reply {
        status: 204,
        headers: vec![],
        body: None,
        text: None,
    }
}

fn create_issue(seed: &mut JiraSeed, cloud: bool, req: &Req) -> Reply {
    let f = &req.body["fields"];
    let Some(proj_key) = f["project"]["key"].as_str() else {
        return Reply::json(400, json!({ "errorMessages": ["Missing project.key"] }));
    };
    let Some(proj_key) = find_project(seed, proj_key).map(|p| p.key.clone()) else {
        return Reply::json(
            400,
            json!({ "errorMessages": [format!("Unknown project {proj_key}")] }),
        );
    };
    let Some(issue_type) = f["issuetype"]["name"].as_str().filter(|s| !s.is_empty()) else {
        return Reply::json(400, json!({ "errorMessages": ["Missing issuetype.name"] }));
    };
    let Some(summary) = f["summary"].as_str().filter(|s| !s.trim().is_empty()) else {
        return Reply::json(400, json!({ "errorMessages": ["Missing summary"] }));
    };
    let desc = &f["description"];
    let (description_wiki, description_adf) = if desc.is_null() {
        (
            String::new(),
            json!({ "version": 1, "type": "doc", "content": [] }),
        )
    } else if cloud {
        if desc["type"].as_str() != Some("doc") {
            return Reply::json(
                400,
                json!({ "errorMessages": ["Cloud description must be an ADF doc"] }),
            );
        }
        (String::new(), desc.clone())
    } else {
        let Some(text) = desc.as_str() else {
            return Reply::json(
                400,
                json!({ "errorMessages": ["Data Center description must be a string"] }),
            );
        };
        (text.to_string(), Value::Null)
    };
    let next = seed
        .issues
        .iter()
        .filter(|i| i.project.eq_ignore_ascii_case(&proj_key))
        .filter_map(|i| {
            i.key
                .rsplit_once('-')
                .and_then(|(_, n)| n.parse::<u32>().ok())
        })
        .max()
        .unwrap_or(0)
        + 1;
    let key = format!("{proj_key}-{next}");
    seed.issues.push(JiraIssueSeed {
        key: key.clone(),
        project: proj_key,
        summary: summary.to_string(),
        status: "To Do".into(),
        status_id: "1".into(),
        status_category: "new".into(),
        issue_type: issue_type.to_string(),
        priority: Some("Medium".into()),
        assignee: None,
        reporter: Some(seed.user.clone()),
        user_fields: vec![],
        parent_key: None,
        description_wiki,
        description_adf,
        updated: "2026-12-17T00:00:00.000+0000".into(),
        comments: vec![],
        transitions: default_transitions(),
    });
    Reply::json(201, json!({ "id": next.to_string(), "key": key }))
}

pub(crate) fn route_avatar(req: &Req, rest: &str) -> Reply {
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let file = rest.trim_matches('/');
    if req.method != "GET" || file.is_empty() || file == "missing.png" {
        return Reply::json(404, json!({ "errorMessages": ["Avatar not found"] }));
    }
    match file {
        "empty.png" => Reply::bytes(200, "image/png", Vec::new()),
        "svg-as-png.png" => Reply::bytes(
            200,
            "image/png",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"/>".to_vec(),
        ),
        _ => Reply::bytes(200, "image/png", PNG_1X1.to_vec()),
    }
}

pub(crate) fn route_agile(
    seed: &mut JiraSeed,
    origin: &str,
    cloud: bool,
    req: &Req,
    rest: &str,
) -> Reply {
    if seed.agile_disabled {
        return Reply::json(
            404,
            json!({ "errorMessages": ["Jira Software Agile API is not available"] }),
        );
    }
    let segs: Vec<&str> = rest.trim_matches('/').split('/').collect();
    match (req.method.as_str(), segs.as_slice()) {
        ("GET", ["board"]) => {
            let project = req.param("projectKeyOrId");
            let start_at = param_usize(req, "startAt", 0);
            let max_results = param_usize(req, "maxResults", 50);
            let matched: Vec<&JiraBoardSeed> = seed
                .boards
                .iter()
                .filter(|b| {
                    project.as_deref().is_none_or(|want| {
                        b.project_key
                            .as_deref()
                            .is_some_and(|k| k.eq_ignore_ascii_case(want))
                    })
                })
                .collect();
            let total = matched.len();
            let values: Vec<Value> = matched
                .into_iter()
                .skip(start_at)
                .take(max_results)
                .map(|b| {
                    json!({
                        "id": b.id,
                        "name": b.name,
                        "type": b.board_type,
                        "location": b.project_key.as_ref().map(|k| json!({ "projectKey": k })),
                    })
                })
                .collect();
            let is_last = start_at + values.len() >= total;
            Reply::json(
                200,
                json!({
                    "startAt": start_at,
                    "maxResults": max_results,
                    "isLast": is_last,
                    "values": values,
                }),
            )
        }
        ("GET", ["board", id, "configuration"]) => {
            let Some(board) = id
                .parse::<u64>()
                .ok()
                .and_then(|id| seed.boards.iter().find(|b| b.id == id))
            else {
                return Reply::json(404, json!({ "errorMessages": ["Board not found"] }));
            };
            let columns: Vec<Value> = board
                .columns
                .iter()
                .map(|c| {
                    let mut col = json!({
                        "name": c.name,
                        "statuses": c.status_ids.iter().map(|s| json!({ "id": s })).collect::<Vec<_>>(),
                    });
                    if let Some(min) = c.min {
                        col["min"] = json!(min);
                    }
                    if let Some(max) = c.max {
                        col["max"] = json!(max);
                    }
                    col
                })
                .collect();
            Reply::json(
                200,
                json!({
                    "id": board.id,
                    "name": board.name,
                    "columnConfig": { "columns": columns },
                }),
            )
        }
        ("GET", ["board", id, "sprint"]) => {
            let Some(board) = id
                .parse::<u64>()
                .ok()
                .and_then(|id| seed.boards.iter().find(|b| b.id == id))
            else {
                return Reply::json(404, json!({ "errorMessages": ["Board not found"] }));
            };
            let state = req.param("state");
            let start_at = param_usize(req, "startAt", 0);
            let max_results = param_usize(req, "maxResults", 50);
            let matched: Vec<&JiraSprintSeed> = board
                .sprints
                .iter()
                .filter(|s| {
                    state.as_deref().is_none_or(|want| {
                        want.split(',')
                            .any(|w| w.trim().eq_ignore_ascii_case(&s.state))
                    })
                })
                .collect();
            let total = matched.len();
            let values: Vec<Value> = matched
                .into_iter()
                .skip(start_at)
                .take(max_results)
                .map(|s| {
                    json!({
                        "id": s.id,
                        "name": s.name,
                        "state": s.state,
                        "startDate": s.start_date,
                        "endDate": s.end_date,
                    })
                })
                .collect();
            Reply::json(
                200,
                json!({
                    "startAt": start_at,
                    "maxResults": max_results,
                    "isLast": start_at + values.len() >= total,
                    "values": values,
                }),
            )
        }
        ("GET", ["board", board_id, "sprint", sprint_id, "issue"]) => {
            let Some(board) = board_id
                .parse::<u64>()
                .ok()
                .and_then(|id| seed.boards.iter().find(|b| b.id == id))
            else {
                return Reply::json(404, json!({ "errorMessages": ["Board not found"] }));
            };
            let Some(sprint) = sprint_id
                .parse::<u64>()
                .ok()
                .and_then(|id| board.sprints.iter().find(|s| s.id == id))
            else {
                return Reply::json(404, json!({ "errorMessages": ["Sprint not found"] }));
            };
            let issues: Vec<&JiraIssueSeed> = issues_by_keys(seed, &sprint.issue_keys)
                .into_iter()
                .filter(|i| {
                    board
                        .project_key
                        .as_deref()
                        .is_none_or(|p| i.project.eq_ignore_ascii_case(p))
                })
                .collect();
            paged_issues(seed, origin, cloud, req, &issues)
        }
        ("GET", ["sprint", id, "issue"]) => {
            let Some(sprint) = id.parse::<u64>().ok().and_then(|id| {
                seed.boards
                    .iter()
                    .flat_map(|b| &b.sprints)
                    .find(|s| s.id == id)
            }) else {
                return Reply::json(404, json!({ "errorMessages": ["Sprint not found"] }));
            };
            let issues = issues_by_keys(seed, &sprint.issue_keys);
            paged_issues(seed, origin, cloud, req, &issues)
        }
        ("GET", ["board", id, "issue"]) => {
            let Some(board) = id
                .parse::<u64>()
                .ok()
                .and_then(|id| seed.boards.iter().find(|b| b.id == id))
            else {
                return Reply::json(404, json!({ "errorMessages": ["Board not found"] }));
            };
            let issues: Vec<&JiraIssueSeed> = if !board.issue_keys.is_empty() {
                issues_by_keys(seed, &board.issue_keys)
            } else {
                seed.issues
                    .iter()
                    .filter(|i| {
                        board
                            .project_key
                            .as_deref()
                            .is_none_or(|p| i.project.eq_ignore_ascii_case(p))
                    })
                    .collect()
            };
            paged_issues(seed, origin, cloud, req, &issues)
        }
        _ => Reply::json(404, json!({ "errorMessages": ["Not found"] })),
    }
}

fn param_usize(req: &Req, name: &str, default: usize) -> usize {
    req.param(name)
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn issues_by_keys<'a>(seed: &'a JiraSeed, keys: &[String]) -> Vec<&'a JiraIssueSeed> {
    keys.iter()
        .filter_map(|k| seed.issues.iter().find(|i| i.key == *k))
        .collect()
}

fn paged_issues(
    seed: &JiraSeed,
    origin: &str,
    cloud: bool,
    req: &Req,
    list: &[&JiraIssueSeed],
) -> Reply {
    let jql = req.param("jql").unwrap_or_default();
    let start_at = param_usize(req, "startAt", 0);
    let max_results = param_usize(req, "maxResults", 50);
    let ref_day = reference_day(seed);
    let matched: Vec<&JiraIssueSeed> = list
        .iter()
        .copied()
        .filter(|issue| matches_jql(issue, &seed.user, &jql, ref_day))
        .collect();
    let total = matched.len();
    let page: Vec<Value> = matched
        .into_iter()
        .skip(start_at)
        .take(max_results)
        .map(|issue| issue_json(origin, issue, cloud, None))
        .collect();
    Reply::json(
        200,
        json!({
            "startAt": start_at,
            "maxResults": max_results,
            "total": total,
            "issues": page,
        }),
    )
}
fn search(seed: &JiraSeed, origin: &str, cloud: bool, req: &Req) -> Reply {
    let jql = req.param("jql").unwrap_or_default();
    let start_at: usize = req
        .param("startAt")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let max_results: usize = req
        .param("maxResults")
        .and_then(|v| v.parse().ok())
        .unwrap_or(50);
    let ref_day = reference_day(seed);
    let matched: Vec<&JiraIssueSeed> = seed
        .issues
        .iter()
        .filter(|issue| matches_jql(issue, &seed.user, &jql, ref_day))
        .collect();
    let total = matched.len();
    let page: Vec<Value> = matched
        .into_iter()
        .skip(start_at)
        .take(max_results)
        .map(|issue| issue_json(origin, issue, cloud, None))
        .collect();
    Reply::json(
        200,
        json!({
            "startAt": start_at,
            "maxResults": max_results,
            "total": total,
            "issues": page,
        }),
    )
}

fn search_jql(seed: &JiraSeed, origin: &str, cloud: bool, req: &Req) -> Reply {
    if req.param("startAt").is_some() {
        return Reply::json(
            400,
            json!({ "errorMessages": ["startAt is not supported on /search/jql"] }),
        );
    }
    let jql = req.param("jql").unwrap_or_default();
    let offset: usize = req
        .param("nextPageToken")
        .and_then(|v| v.strip_prefix("page-").and_then(|n| n.parse().ok()))
        .unwrap_or(0);
    let max_results: usize = req
        .param("maxResults")
        .and_then(|v| v.parse().ok())
        .unwrap_or(50);
    let ref_day = reference_day(seed);
    let matched: Vec<&JiraIssueSeed> = seed
        .issues
        .iter()
        .filter(|issue| matches_jql(issue, &seed.user, &jql, ref_day))
        .collect();
    let total = matched.len();
    let page: Vec<Value> = matched
        .into_iter()
        .skip(offset)
        .take(max_results)
        .map(|issue| issue_json(origin, issue, cloud, None))
        .collect();
    let next_offset = offset + page.len();
    let mut body = json!({
        "issues": page,
        "isLast": next_offset >= total,
    });
    if next_offset < total {
        body["nextPageToken"] = json!(format!("page-{next_offset}"));
    }
    Reply::json(200, body)
}

fn effective_status_id(explicit: &str, status: &str) -> String {
    if !explicit.is_empty() {
        return explicit.to_string();
    }
    match status {
        "To Do" => "1",
        "In Progress" => "3",
        "In Review" => "4",
        "Done" => "5",
        _ => "0",
    }
    .into()
}

fn parse_day(iso: &str) -> Option<i64> {
    let date = iso.get(..10)?;
    let mut parts = date.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn reference_day(seed: &JiraSeed) -> i64 {
    seed.issues
        .iter()
        .filter_map(|i| parse_day(&i.updated))
        .max()
        .unwrap_or(0)
}

fn matches_jql(issue: &JiraIssueSeed, current_user: &str, jql: &str, ref_day: i64) -> bool {
    let lower = jql.to_ascii_lowercase();
    let body = lower.split("order by").next().unwrap_or(&lower).trim();
    if body.is_empty() {
        return true;
    }
    body.split(" or ").any(|branch| {
        branch
            .split(" and ")
            .all(|clause| matches_clause(issue, current_user, clause.trim(), ref_day))
    })
}

fn matches_clause(issue: &JiraIssueSeed, current_user: &str, clause: &str, ref_day: i64) -> bool {
    let clause = clause.trim_matches(['(', ')', ' ']);
    if clause.is_empty() {
        return true;
    }
    if clause.contains("assignee = currentuser()") {
        issue.assignee.as_deref() == Some(current_user)
    } else if clause.contains("resolution = unresolved") {
        issue.status_category != "done"
    } else if let Some(val) = clause.strip_prefix("statuscategory !=") {
        !matches_category(&issue.status_category, val.trim().trim_matches(['"', '\'']))
    } else if let Some(val) = clause.strip_prefix("statuscategory =") {
        matches_category(&issue.status_category, val.trim().trim_matches(['"', '\'']))
    } else if let Some(val) = clause.strip_prefix("updated >=") {
        let days = val
            .trim()
            .strip_prefix('-')
            .and_then(|s| s.strip_suffix('d'))
            .and_then(|n| n.parse::<i64>().ok());
        match (days, parse_day(&issue.updated)) {
            (Some(d), Some(day)) => day >= ref_day - d,
            _ => true,
        }
    } else if let Some(val) = clause.strip_prefix("project =") {
        let want = val.trim().trim_matches(['"', '\'']);
        issue.project.eq_ignore_ascii_case(want)
    } else if let Some(val) = clause.strip_prefix("key =") {
        let want = val.trim().trim_matches(['"', '\'']);
        issue.key.eq_ignore_ascii_case(want)
    } else if let Some(val) = clause.strip_prefix("status =") {
        let want = val.trim().trim_matches(['"', '\'']);
        issue.status.eq_ignore_ascii_case(want)
    } else if let Some(val) = clause
        .strip_prefix("text ~")
        .or_else(|| clause.strip_prefix("summary ~"))
    {
        let want = val.trim().trim_matches(['"', '\'']);
        let hay = format!("{} {} {}", issue.key, issue.summary, issue.description_wiki)
            .to_ascii_lowercase();
        hay.contains(want)
    } else {
        true
    }
}

fn matches_category(cat: &str, want: &str) -> bool {
    match want {
        "done" => cat == "done",
        "in progress" | "indeterminate" => cat == "indeterminate",
        "to do" | "new" => cat == "new",
        _ => cat.eq_ignore_ascii_case(want),
    }
}

fn user_slug(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "user".into()
    } else {
        slug.to_string()
    }
}

fn user_json(origin: &str, cloud: bool, name: &str) -> Value {
    let slug = user_slug(name);
    let prefix = if cloud { "jira-cloud" } else { "jira-dc" };
    let url = format!("{origin}/{prefix}/avatar/{slug}.png");
    json!({
        "accountId": slug,
        "displayName": name,
        "avatarUrls": { "48x48": url, "24x24": url },
    })
}

fn issue_json(origin: &str, issue: &JiraIssueSeed, cloud: bool, expand: Option<&str>) -> Value {
    let desc = if cloud {
        issue.description_adf.clone()
    } else {
        Value::String(issue.description_wiki.clone())
    };
    let comments: Vec<Value> = issue
        .comments
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "author": user_json(origin, cloud, &c.author),
                "body": if cloud { c.body_adf.clone() } else { Value::String(c.body_wiki.clone()) },
                "created": c.created,
            })
        })
        .collect();
    let status_id = effective_status_id(&issue.status_id, &issue.status);
    let mut fields = json!({
        "summary": issue.summary,
        "status": {
            "id": status_id,
            "name": issue.status,
            "statusCategory": { "key": issue.status_category }
        },
        "issuetype": { "name": issue.issue_type },
        "priority": issue.priority.as_ref().map(|p| json!({ "name": p })),
        "assignee": issue.assignee.as_ref().map(|a| user_json(origin, cloud, a)),
        "reporter": issue.reporter.as_ref().map(|r| user_json(origin, cloud, r)),
        "project": { "key": issue.project },
        "description": desc,
        "comment": { "comments": comments },
        "updated": issue.updated,
        "customfield_10001": 5,
    });
    if let Some(parent) = &issue.parent_key {
        fields["parent"] = json!({ "key": parent });
        fields["epic"] = json!({ "key": parent });
    }
    let mut names = serde_json::Map::new();
    names.insert("assignee".into(), json!("Assignee"));
    names.insert("reporter".into(), json!("Reporter"));
    names.insert("customfield_10001".into(), json!("Story Points"));
    let mut schema = serde_json::Map::new();
    schema.insert("customfield_10001".into(), json!({ "type": "number" }));
    for uf in &issue.user_fields {
        names.insert(uf.id.clone(), json!(uf.name));
        match uf.users.as_slice() {
            [] => {}
            [one] => {
                fields[&uf.id] = user_json(origin, cloud, one);
                schema.insert(uf.id.clone(), json!({ "type": "user" }));
            }
            many => {
                fields[&uf.id] = json!(
                    many.iter()
                        .map(|u| user_json(origin, cloud, u))
                        .collect::<Vec<_>>()
                );
                schema.insert(uf.id.clone(), json!({ "type": "array", "items": "user" }));
            }
        }
    }
    let mut out = json!({
        "key": issue.key,
        "fields": fields,
    });
    let has_expand = |k: &str| expand.unwrap_or_default().split(',').any(|e| e.trim() == k);
    if has_expand("names") {
        out["names"] = Value::Object(names);
    }
    if has_expand("schema") {
        out["schema"] = Value::Object(schema);
    }
    out
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
