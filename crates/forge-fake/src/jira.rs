//! Fake Jira Cloud (REST v3, Basic auth, ADF) and Data Center (REST v2, Bearer, wiki).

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
    pub to_category: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraIssueSeed {
    pub key: String,
    pub project: String,
    pub summary: String,
    pub status: String,
    /// `"new"`, `"indeterminate"`, `"done"`.
    pub status_category: String,
    pub issue_type: String,
    pub priority: Option<String>,
    pub assignee: Option<String>,
    pub reporter: Option<String>,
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
                    status_category: "indeterminate".into(),
                    issue_type: "Bug".into(),
                    priority: Some("High".into()),
                    assignee: Some("Jane Dev".into()),
                    reporter: Some("Alex PM".into()),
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
                    status_category: "new".into(),
                    issue_type: "Story".into(),
                    priority: Some("Medium".into()),
                    assignee: Some("Jane Dev".into()),
                    reporter: Some("Jane Dev".into()),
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
                    status_category: "done".into(),
                    issue_type: "Task".into(),
                    priority: Some("Low".into()),
                    assignee: Some("Sam Ops".into()),
                    reporter: Some("Sam Ops".into()),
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

pub(crate) fn route(seed: &mut JiraSeed, cloud: bool, req: &Req, rest: &str) -> Reply {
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
        ("GET", ["search"]) => search(seed, cloud, req),
        ("GET", ["search", "jql"]) => search_jql(seed, cloud, req),
        ("GET", ["issue", key]) => match seed.issues.iter().find(|i| i.key == *key) {
            Some(issue) => Reply::json(200, issue_json(issue, cloud)),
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
                            json!({
                                "id": t.id,
                                "name": t.name,
                                "to": {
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
            to_category: "new".into(),
        },
        JiraTransitionSeed {
            id: "21".into(),
            name: "In Progress".into(),
            to_status: "In Progress".into(),
            to_category: "indeterminate".into(),
        },
        JiraTransitionSeed {
            id: "31".into(),
            name: "In Review".into(),
            to_status: "In Review".into(),
            to_category: "indeterminate".into(),
        },
        JiraTransitionSeed {
            id: "41".into(),
            name: "Done".into(),
            to_status: "Done".into(),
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
        status_category: "new".into(),
        issue_type: issue_type.to_string(),
        priority: Some("Medium".into()),
        assignee: None,
        reporter: Some(seed.user.clone()),
        description_wiki,
        description_adf,
        updated: "2026-12-17T00:00:00.000+0000".into(),
        comments: vec![],
        transitions: default_transitions(),
    });
    Reply::json(201, json!({ "id": next.to_string(), "key": key }))
}

fn search(seed: &JiraSeed, cloud: bool, req: &Req) -> Reply {
    let jql = req.param("jql").unwrap_or_default();
    let start_at: usize = req
        .param("startAt")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let max_results: usize = req
        .param("maxResults")
        .and_then(|v| v.parse().ok())
        .unwrap_or(50);
    let matched: Vec<&JiraIssueSeed> = seed
        .issues
        .iter()
        .filter(|issue| matches_jql(issue, &seed.user, &jql))
        .collect();
    let total = matched.len();
    let page: Vec<Value> = matched
        .into_iter()
        .skip(start_at)
        .take(max_results)
        .map(|issue| issue_json(issue, cloud))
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

fn search_jql(seed: &JiraSeed, cloud: bool, req: &Req) -> Reply {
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
    let matched: Vec<&JiraIssueSeed> = seed
        .issues
        .iter()
        .filter(|issue| matches_jql(issue, &seed.user, &jql))
        .collect();
    let total = matched.len();
    let page: Vec<Value> = matched
        .into_iter()
        .skip(offset)
        .take(max_results)
        .map(|issue| issue_json(issue, cloud))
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

fn matches_jql(issue: &JiraIssueSeed, current_user: &str, jql: &str) -> bool {
    let lower = jql.to_ascii_lowercase();
    let body = lower.split("order by").next().unwrap_or(&lower).trim();
    if body.is_empty() {
        return true;
    }
    for clause in body.split(" and ") {
        let clause = clause.trim();
        if clause.is_empty() {
            continue;
        }
        if clause.contains("assignee = currentuser()") {
            if issue.assignee.as_deref() != Some(current_user) {
                return false;
            }
        } else if clause.contains("resolution = unresolved") {
            if issue.status_category == "done" {
                return false;
            }
        } else if let Some(val) = clause.strip_prefix("project =") {
            let want = val.trim().trim_matches(['"', '\'']);
            if !issue.project.eq_ignore_ascii_case(want) {
                return false;
            }
        } else if let Some(val) = clause.strip_prefix("key =") {
            let want = val.trim().trim_matches(['"', '\'']);
            if !issue.key.eq_ignore_ascii_case(want) {
                return false;
            }
        } else if let Some(val) = clause.strip_prefix("status =") {
            let want = val.trim().trim_matches(['"', '\'']);
            if !issue.status.eq_ignore_ascii_case(want) {
                return false;
            }
        } else if let Some(val) = clause
            .strip_prefix("text ~")
            .or_else(|| clause.strip_prefix("summary ~"))
        {
            let want = val.trim().trim_matches(['"', '\'']);
            let hay = format!("{} {} {}", issue.key, issue.summary, issue.description_wiki)
                .to_ascii_lowercase();
            if !hay.contains(want) {
                return false;
            }
        }
    }
    true
}

fn issue_json(issue: &JiraIssueSeed, cloud: bool) -> Value {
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
                "author": { "displayName": c.author },
                "body": if cloud { c.body_adf.clone() } else { Value::String(c.body_wiki.clone()) },
                "created": c.created,
            })
        })
        .collect();
    json!({
        "key": issue.key,
        "fields": {
            "summary": issue.summary,
            "status": {
                "name": issue.status,
                "statusCategory": { "key": issue.status_category }
            },
            "issuetype": { "name": issue.issue_type },
            "priority": issue.priority.as_ref().map(|p| json!({ "name": p })),
            "assignee": issue.assignee.as_ref().map(|a| json!({ "displayName": a })),
            "reporter": issue.reporter.as_ref().map(|r| json!({ "displayName": r })),
            "project": { "key": issue.project },
            "description": desc,
            "comment": { "comments": comments },
            "updated": issue.updated,
        }
    })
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
