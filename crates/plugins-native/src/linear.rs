//! Linear GraphQL `[tracker]` stdio daemon (`detached-linear`).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::{RpcError, format_rfc3339, parse_rfc3339, post_json, serve_stdio};

const DEFAULT_API_URL: &str = "https://api.linear.app/graphql";
const DEFAULT_QUERY: &str = "assignee:me state:open";
const TIMEOUT: Duration = Duration::from_secs(25);
const PAGE_SIZE: u32 = 100;
const MAX_BOARD_PAGES: usize = 10;
const MAX_TEAM_PAGES: usize = 10;
const DONE_DAYS: i64 = 14;

const ISSUE_FIELDS: &str = "
id identifier title description url updatedAt priorityLabel
state { id name type }
assignee { name }
creator { name }
team { key }
labels { nodes { name } }
";

pub struct Linear {
    api_url: String,
    api_key: String,
    default_query: String,
}

impl Linear {
    pub fn from_env() -> Self {
        let env_or = |k: &str, def: &str| {
            std::env::var(k)
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| def.to_owned())
        };
        Self::new(
            env_or("LINEAR_API_URL", DEFAULT_API_URL),
            std::env::var("LINEAR_API_KEY").unwrap_or_default(),
            env_or("LINEAR_DEFAULT_QUERY", DEFAULT_QUERY),
        )
    }

    pub fn new(
        api_url: impl Into<String>,
        api_key: impl Into<String>,
        default_query: impl Into<String>,
    ) -> Self {
        Self {
            api_url: api_url.into(),
            api_key: api_key.into(),
            default_query: default_query.into(),
        }
    }

    pub fn handle(&self, method: &str, params: &Value) -> Result<Value, RpcError> {
        let res = match method {
            "tracker/verify" => self.verify(),
            "tracker/projects" => self.projects(),
            "tracker/search" => self.search(params),
            "tracker/issue" => self.issue(params),
            "tracker/boards" => self.boards(params),
            "tracker/board" => self.board(params),
            "tracker/transition" => self.transition(params),
            "tracker/comment" => self.comment(params),
            "tracker/assign" => self.assign(params),
            "tracker/create" => self.create(params),
            _ => return Err(RpcError::method_not_found(method)),
        };
        res.map_err(RpcError::internal)
    }

    fn gql(&self, query: &str, variables: Value) -> Result<Value, String> {
        let key = self.api_key.trim();
        if key.is_empty() {
            return Err("LINEAR_API_KEY is not set".into());
        }
        let payload = json!({"query": query, "variables": variables});
        let resp = post_json(&self.api_url, Some(key), &payload, TIMEOUT)
            .map_err(|e| format!("Linear request failed: {e}"))?;
        if !(200..300).contains(&resp.status) {
            let detail = String::from_utf8_lossy(&resp.body);
            let detail = detail.trim();
            return Err(if detail.is_empty() {
                format!("Linear HTTP {}", resp.status)
            } else {
                format!("Linear HTTP {}: {detail}", resp.status)
            });
        }
        let body: Value =
            serde_json::from_slice(&resp.body).map_err(|e| format!("Linear invalid JSON: {e}"))?;
        if let Some(errors) = body["errors"].as_array().filter(|a| !a.is_empty()) {
            let msgs: Vec<&str> = errors
                .iter()
                .map(|e| e["message"].as_str().unwrap_or("GraphQL error"))
                .collect();
            return Err(msgs.join("; "));
        }
        Ok(body.get("data").cloned().unwrap_or_else(|| json!({})))
    }

    fn verify(&self) -> Result<Value, String> {
        let data = self.gql("{ viewer { name email } }", json!({}))?;
        let v = &data["viewer"];
        let user = v["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| v["email"].as_str().filter(|s| !s.is_empty()))
            .unwrap_or_default();
        Ok(json!({"ok": !user.is_empty(), "user": user}))
    }

    fn teams(&self, fields: &str) -> Result<Vec<Value>, String> {
        let query = format!(
            "query($after: String) {{\
               teams(first: {PAGE_SIZE}, after: $after) {{\
                 nodes {{ {fields} }}\
                 pageInfo {{ hasNextPage endCursor }}\
               }}\
             }}"
        );
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TEAM_PAGES {
            let data = self.gql(&query, json!({"after": cursor}))?;
            let conn = &data["teams"];
            out.extend(nodes(conn).iter().cloned());
            let next = next_cursor(conn);
            if next.is_none() || next == cursor {
                break;
            }
            cursor = next;
        }
        Ok(out)
    }

    fn projects(&self) -> Result<Value, String> {
        let projects: Vec<Value> = self
            .teams("key name")?
            .iter()
            .map(|t| {
                json!({
                    "key": t["key"].as_str().unwrap_or_default(),
                    "name": t["name"].as_str().unwrap_or_default(),
                    "issueTypes": ["Issue"],
                })
            })
            .collect();
        Ok(json!({"projects": projects}))
    }

    fn search(&self, params: &Value) -> Result<Value, String> {
        let limit = params["limit"].as_u64().unwrap_or(50).clamp(1, 100);
        let cursor = params["cursor"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(Value::from)
            .unwrap_or(Value::Null);
        let filter = parse_filter(params["query"].as_str(), &self.default_query);
        let query = format!(
            "query($first: Int!, $after: String, $filter: IssueFilter) {{\
               issues(first: $first, after: $after, filter: $filter, orderBy: updatedAt) {{\
                 nodes {{ {ISSUE_FIELDS} }}\
                 pageInfo {{ hasNextPage endCursor }}\
               }}\
             }}"
        );
        let data = self.gql(
            &query,
            json!({"first": limit, "after": cursor, "filter": filter}),
        )?;
        let conn = &data["issues"];
        let info = &conn["pageInfo"];
        let issues: Vec<Value> = nodes(conn).iter().map(|n| format_issue(n, &[])).collect();
        let next_cursor = if info["hasNextPage"].as_bool() == Some(true) {
            info["endCursor"].clone()
        } else {
            Value::Null
        };
        Ok(json!({"issues": issues, "nextCursor": next_cursor}))
    }

    fn fetch_issue(&self, key: &str) -> Result<Value, String> {
        let query = format!(
            "query($id: String!) {{\
               issue(id: $id) {{\
                 {ISSUE_FIELDS}\
                 team {{ id key states {{ nodes {{ id name type position }} }} }}\
                 comments {{ nodes {{ id body createdAt user {{ name }} }} }}\
               }}\
             }}"
        );
        let data = self.gql(&query, json!({"id": key}))?;
        let node = &data["issue"];
        if !node.is_object() {
            return Err(format!("Issue {key} not found"));
        }
        Ok(node.clone())
    }

    fn issue(&self, params: &Value) -> Result<Value, String> {
        let key = req_key(params)?;
        let node = self.fetch_issue(key)?;
        let comments: Vec<Value> = nodes(&node["comments"])
            .iter()
            .map(|c| {
                json!({
                    "id": c["id"].as_str().unwrap_or_default(),
                    "author": c["user"]["name"].as_str().unwrap_or_default(),
                    "body": c["body"].as_str().unwrap_or_default(),
                    "created": c["createdAt"].as_str().and_then(parse_rfc3339).unwrap_or(0),
                })
            })
            .collect();
        let transitions: Vec<Value> = sorted_states(&node["team"]["states"])
            .into_iter()
            .map(|s| {
                let id = s["id"].as_str().unwrap_or_default();
                let name = s["name"].as_str().unwrap_or_default();
                json!({
                    "id": id,
                    "name": name,
                    "toStatus": name,
                    "toStatusId": id,
                    "toCategory": to_category(s["type"].as_str()),
                })
            })
            .collect();
        Ok(json!({"issue": format_issue(&node, &comments), "transitions": transitions}))
    }

    fn boards(&self, params: &Value) -> Result<Value, String> {
        let project = params["project"]
            .as_str()
            .map(str::trim)
            .unwrap_or_default();
        let mut out = Vec::new();
        for t in self.teams("id key name")? {
            let key = t["key"].as_str().unwrap_or_default();
            if !project.is_empty() && !key.eq_ignore_ascii_case(project) {
                continue;
            }
            out.push(json!({
                "id": t["id"].as_str().unwrap_or_default(),
                "name": t["name"].as_str().unwrap_or_default(),
                "kind": "kanban",
                "project": key,
            }));
        }
        Ok(json!({"boards": out}))
    }

    fn board(&self, params: &Value) -> Result<Value, String> {
        let team_id = params["board"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing board id".to_owned())?;
        let filter = board_filter();
        let query = format!(
            "query($id: String!, $filter: IssueFilter) {{\
               team(id: $id) {{\
                 states {{ nodes {{ id name type position }} }}\
                 activeCycle {{ id name startsAt endsAt }}\
                 issues(first: {PAGE_SIZE}, filter: $filter, orderBy: updatedAt) {{\
                   nodes {{ {ISSUE_FIELDS} }}\
                   pageInfo {{ hasNextPage endCursor }}\
                 }}\
               }}\
             }}"
        );
        let data = self.gql(&query, json!({"id": team_id, "filter": filter}))?;
        let team = &data["team"];
        if !team.is_object() {
            return Err(format!("Team {team_id} not found"));
        }
        let columns: Vec<Value> = sorted_states(&team["states"])
            .into_iter()
            .map(|s| {
                let id = s["id"].as_str().unwrap_or_default();
                let name = s["name"].as_str().unwrap_or_default();
                json!({"name": name, "statuses": [id, name], "min": null, "max": null})
            })
            .collect();
        let sprint = if team["activeCycle"].is_object() {
            let c = &team["activeCycle"];
            json!({
                "id": c["id"].as_str().unwrap_or_default(),
                "name": c["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Active cycle"),
                "startDate": c.get("startsAt").cloned().unwrap_or(Value::Null),
                "endDate": c.get("endsAt").cloned().unwrap_or(Value::Null),
            })
        } else {
            Value::Null
        };
        let mut issues: Vec<Value> = nodes(&team["issues"])
            .iter()
            .map(|n| format_issue(n, &[]))
            .collect();
        let mut cursor = next_cursor(&team["issues"]);
        let mut more = has_next_page(&team["issues"]) && cursor.is_none();
        if cursor.is_some() {
            let next_query = format!(
                "query($id: String!, $after: String, $filter: IssueFilter) {{\
                   team(id: $id) {{\
                     issues(first: {PAGE_SIZE}, after: $after, filter: $filter, orderBy: updatedAt) {{\
                       nodes {{ {ISSUE_FIELDS} }}\
                       pageInfo {{ hasNextPage endCursor }}\
                     }}\
                   }}\
                 }}"
            );
            for page in 1..MAX_BOARD_PAGES {
                let Some(after) = cursor.take() else {
                    break;
                };
                let data = self.gql(
                    &next_query,
                    json!({"id": team_id, "after": after, "filter": filter}),
                )?;
                let conn = &data["team"]["issues"];
                issues.extend(nodes(conn).iter().map(|n| format_issue(n, &[])));
                if !has_next_page(conn) {
                    break;
                }
                let next = next_cursor(conn);
                if page + 1 == MAX_BOARD_PAGES
                    || next.is_none()
                    || next.as_deref() == Some(after.as_str())
                {
                    more = true;
                    break;
                }
                cursor = next;
            }
        }
        Ok(json!({"sprint": sprint, "columns": columns, "issues": issues, "more": more}))
    }

    fn transition(&self, params: &Value) -> Result<Value, String> {
        let node = self.fetch_issue(req_key(params)?)?;
        let raw_to = params["to"].as_str().unwrap_or_default();
        let want = raw_to.trim();
        let states = nodes(&node["team"]["states"]);
        let found = states.iter().find(|s| {
            s["id"]
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case(want))
                || s["name"]
                    .as_str()
                    .is_some_and(|v| v.eq_ignore_ascii_case(want))
        });
        let Some(state) = found else {
            let names: Vec<&str> = states.iter().filter_map(|s| s["name"].as_str()).collect();
            return Err(format!(
                "Unknown state {raw_to:?}. Available: {}",
                names.join(", ")
            ));
        };
        self.gql(
            "mutation($id: String!, $stateId: String!) {\
               issueUpdate(id: $id, input: { stateId: $stateId }) { success }\
             }",
            json!({"id": node["id"], "stateId": state["id"]}),
        )?;
        Ok(json!({
            "key": node["identifier"].as_str().unwrap_or_default(),
            "status": state["name"].as_str().unwrap_or_default(),
            "statusCategory": to_category(state["type"].as_str()),
        }))
    }

    fn comment(&self, params: &Value) -> Result<Value, String> {
        let body = params["body"].as_str().map(str::trim).unwrap_or_default();
        if body.is_empty() {
            return Err("Comment body cannot be empty".into());
        }
        let node = self.fetch_issue(req_key(params)?)?;
        let data = self.gql(
            "mutation($issueId: String!, $body: String!) {\
               commentCreate(input: { issueId: $issueId, body: $body }) {\
                 success\
                 comment { id }\
               }\
             }",
            json!({"issueId": node["id"], "body": body}),
        )?;
        let cid = data["commentCreate"]["comment"]["id"]
            .as_str()
            .unwrap_or_default();
        Ok(json!({"id": cid, "key": node["identifier"].as_str().unwrap_or_default()}))
    }

    fn assign(&self, params: &Value) -> Result<Value, String> {
        let node = self.fetch_issue(req_key(params)?)?;
        let to = params["to"].as_str().unwrap_or_default();
        let (assignee_id, assignee_name) = match to {
            "me" => {
                let data = self.gql("{ viewer { id name } }", json!({}))?;
                (
                    data["viewer"].get("id").cloned().unwrap_or(Value::Null),
                    data["viewer"].get("name").cloned().unwrap_or(Value::Null),
                )
            }
            "none" => (Value::Null, Value::Null),
            other => return Err(format!("Unsupported assignee target {other:?}")),
        };
        self.gql(
            "mutation($id: String!, $assigneeId: String) {\
               issueUpdate(id: $id, input: { assigneeId: $assigneeId }) { success }\
             }",
            json!({"id": node["id"], "assigneeId": assignee_id}),
        )?;
        Ok(json!({
            "key": node["identifier"].as_str().unwrap_or_default(),
            "assignee": assignee_name,
        }))
    }

    fn create(&self, params: &Value) -> Result<Value, String> {
        let project = params["project"]
            .as_str()
            .map(str::trim)
            .unwrap_or_default();
        let summary = params["summary"]
            .as_str()
            .map(str::trim)
            .unwrap_or_default();
        let description = params["description"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(Value::from)
            .unwrap_or(Value::Null);
        if project.is_empty() || summary.is_empty() {
            return Err("project and summary are required".into());
        }
        let teams = self.teams("id key")?;
        let team = teams
            .iter()
            .find(|t| {
                t["key"]
                    .as_str()
                    .is_some_and(|k| k.eq_ignore_ascii_case(project))
            })
            .ok_or_else(|| format!("Unknown Linear team {project:?}"))?;
        let data = self.gql(
            "mutation($teamId: String!, $title: String!, $description: String) {\
               issueCreate(input: { teamId: $teamId, title: $title, description: $description }) {\
                 success\
                 issue { identifier url state { name } }\
               }\
             }",
            json!({"teamId": team["id"], "title": summary, "description": description}),
        )?;
        let created = &data["issueCreate"]["issue"];
        Ok(json!({
            "key": created["identifier"].as_str().unwrap_or_default(),
            "status": created["state"]["name"].as_str().unwrap_or_default(),
            "webUrl": created["url"].as_str().unwrap_or_default(),
        }))
    }
}

pub fn run() {
    let linear = Linear::from_env();
    serve_stdio(|method, params| linear.handle(method, params));
}

fn req_key(params: &Value) -> Result<&str, String> {
    params["key"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing issue key".to_owned())
}

fn nodes(container: &Value) -> &[Value] {
    container["nodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn has_next_page(container: &Value) -> bool {
    container["pageInfo"]["hasNextPage"].as_bool() == Some(true)
}

fn next_cursor(container: &Value) -> Option<String> {
    has_next_page(container)
        .then(|| container["pageInfo"]["endCursor"].as_str())
        .flatten()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn board_filter() -> Value {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let since = format_rfc3339(now - DONE_DAYS * 86_400);
    json!({
        "or": [
            {"state": {"type": {"nin": ["completed", "canceled"]}}},
            {"updatedAt": {"gte": since}},
        ]
    })
}

fn sorted_states(container: &Value) -> Vec<&Value> {
    let mut states: Vec<&Value> = nodes(container).iter().collect();
    states.sort_by(|a, b| {
        let pa = a["position"].as_f64().unwrap_or(0.0);
        let pb = b["position"].as_f64().unwrap_or(0.0);
        pa.total_cmp(&pb)
    });
    states
}

fn to_category(state_type: Option<&str>) -> &'static str {
    match state_type {
        Some("triage" | "backlog" | "unstarted") => "todo",
        Some("started") => "inProgress",
        Some("completed" | "canceled") => "done",
        _ => "unknown",
    }
}

fn format_issue(node: &Value, comments: &[Value]) -> Value {
    let state = &node["state"];
    let issue_type = nodes(&node["labels"])
        .iter()
        .find_map(|n| n["name"].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("Issue");
    let priority = node["priorityLabel"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(Value::from)
        .unwrap_or(Value::Null);
    json!({
        "key": node["identifier"].as_str().unwrap_or_default(),
        "summary": node["title"].as_str().unwrap_or_default(),
        "status": state["name"].as_str().unwrap_or_default(),
        "statusId": state["id"].as_str().unwrap_or_default(),
        "statusCategory": to_category(state["type"].as_str()),
        "issueType": issue_type,
        "priority": priority,
        "assignee": node["assignee"].get("name").cloned().unwrap_or(Value::Null),
        "reporter": node["creator"].get("name").cloned().unwrap_or(Value::Null),
        "project": node["team"]["key"].as_str().unwrap_or_default(),
        "description": node["description"].as_str().unwrap_or_default(),
        "comments": comments,
        "webUrl": node["url"].as_str().unwrap_or_default(),
        "updated": node["updatedAt"].as_str().and_then(parse_rfc3339).unwrap_or(0),
    })
}

fn parse_filter(raw: Option<&str>, default_query: &str) -> Value {
    let text = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_query);
    let mut flt = Map::new();
    let mut free = Vec::new();
    for tok in text.split_whitespace() {
        let low = tok.to_ascii_lowercase();
        if low == "assignee:me" {
            flt.insert("assignee".into(), json!({"isMe": {"eq": true}}));
        } else if low == "state:open" {
            flt.insert(
                "state".into(),
                json!({"type": {"nin": ["completed", "canceled"]}}),
            );
        } else if matches!(low.as_str(), "state:done" | "state:closed") {
            flt.insert(
                "state".into(),
                json!({"type": {"in": ["completed", "canceled"]}}),
            );
        } else if let Some((_, val)) = tok.split_once(':').filter(|(k, v)| {
            !v.is_empty() && matches!(k.to_ascii_lowercase().as_str(), "team" | "project")
        }) {
            flt.insert("team".into(), json!({"key": {"eqIgnoreCase": val}}));
        } else {
            free.push(tok);
        }
    }
    if !free.is_empty() {
        flt.insert(
            "title".into(),
            json!({"containsIgnoreCase": free.join(" ")}),
        );
    }
    Value::Object(flt)
}

#[cfg(test)]
mod tests;
