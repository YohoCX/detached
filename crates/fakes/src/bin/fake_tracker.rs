//! Fake tracker plugin speaking the `tracker/*` JSON-RPC 2.0 protocol over stdio, for tests.

use std::io::{self, BufRead, Write};

use serde_json::{Value, json};

struct State {
    prefix: String,
    user: String,
    project_name: String,
    board_name: String,
    omit_to_status: bool,
    no_web_url: bool,
    issues: Vec<Value>,
    next_num: u32,
}

impl State {
    fn from_args() -> Self {
        let mut prefix = "ENG".to_string();
        let mut tag = String::new();
        let mut user = "Alice Dev".to_string();
        let mut project_name = "Engineering".to_string();
        let mut board_name = None;
        let mut omit_to_status = false;
        let mut no_web_url = false;
        let mut count = 2u32;
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--prefix" => {
                    if let Some(v) = args.next() {
                        prefix = v;
                    }
                }
                "--tag" => {
                    if let Some(v) = args.next() {
                        tag = v;
                    }
                }
                "--user" => {
                    if let Some(v) = args.next() {
                        user = v;
                    }
                }
                "--project-name" => {
                    if let Some(v) = args.next() {
                        project_name = v;
                    }
                }
                "--board-name" => {
                    if let Some(v) = args.next() {
                        board_name = Some(v);
                    }
                }
                "--omit-to-status" => omit_to_status = true,
                "--no-web-url" => no_web_url = true,
                "--count" => {
                    if let Some(v) = args.next().and_then(|s| s.parse().ok()) {
                        count = v;
                    }
                }
                _ => {}
            }
        }
        let suffix = if tag.is_empty() {
            String::new()
        } else {
            format!(" [{tag}]")
        };
        let board_name = board_name.unwrap_or_else(|| format!("{prefix} Board{suffix}"));
        let mut issues = vec![
            json!({
                "key": format!("{prefix}-1"),
                "summary": format!("Fix PTY leak{suffix}"),
                "status": "In Progress",
                "statusCategory": "inProgress",
                "issueType": "Bug",
                "priority": "High",
                "assignee": user,
                "reporter": "Bob",
                "project": prefix,
                "description": "Steps to reproduce:\n- Open tab\n- Close tab",
                "comments": [{
                    "id": "c1",
                    "author": "Bob",
                    "body": "Seen on Linux.",
                    "created": 1700000000
                }],
                "webUrl": if no_web_url { String::new() } else { format!("https://tracker.example/issue/{prefix}-1") },
                "updated": 1700000100
            }),
            json!({
                "key": format!("{prefix}-2"),
                "summary": format!("Add board filter{suffix}"),
                "status": "Todo",
                "statusCategory": "todo",
                "issueType": "Feature",
                "priority": "Medium",
                "assignee": "Bob",
                "reporter": user,
                "project": prefix,
                "description": "Filter cards by text.",
                "comments": [],
                "webUrl": if no_web_url { String::new() } else { format!("https://tracker.example/issue/{prefix}-2") },
                "updated": 1700000050
            }),
        ];
        for n in 3..=count {
            issues.push(json!({
                "key": format!("{prefix}-{n}"),
                "summary": format!("Task {n}{suffix}"),
                "status": "Todo",
                "statusCategory": "todo",
                "issueType": "Task",
                "priority": "Medium",
                "assignee": "Bob",
                "reporter": user,
                "project": prefix,
                "description": "",
                "comments": [],
                "webUrl": if no_web_url { String::new() } else { format!("https://tracker.example/issue/{prefix}-{n}") },
                "updated": 1700000000 + n as i64
            }));
        }
        Self {
            prefix,
            user,
            project_name,
            board_name,
            omit_to_status,
            no_web_url,
            issues,
            next_num: count.max(2) + 1,
        }
    }

    fn transitions(&self) -> Value {
        let to = |status: &'static str| if self.omit_to_status { "" } else { status };
        json!([
            {"id": "st_todo", "name": "Todo", "toStatus": to("Todo"), "toCategory": "todo"},
            {"id": "st_prog", "name": "In Progress", "toStatus": to("In Progress"), "toCategory": "inProgress"},
            {"id": "st_review", "name": "In Review", "toStatus": to("In Review"), "toCategory": "inProgress"},
            {"id": "st_done", "name": "Done", "toStatus": to("Done"), "toCategory": "done"},
        ])
    }

    fn handle(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            "tracker/verify" => Ok(json!({ "ok": true, "user": self.user })),
            "tracker/pid" => Ok(json!({ "pid": std::process::id() })),
            "tracker/projects" => Ok(json!({
                "projects": [{
                    "key": self.prefix,
                    "name": self.project_name,
                    "issueTypes": ["Bug", "Feature", "Task"]
                }]
            })),
            "tracker/search" => {
                let query = params["query"].as_str().unwrap_or("").trim().to_lowercase();
                let limit = params["limit"].as_u64().unwrap_or(50) as usize;
                let offset = params["cursor"]
                    .as_str()
                    .and_then(|c| c.parse::<usize>().ok())
                    .unwrap_or(0);
                let matched: Vec<Value> = self
                    .issues
                    .iter()
                    .filter(|i| {
                        if query.is_empty() {
                            return true;
                        }
                        let hay = format!(
                            "{} {} {}",
                            i["key"].as_str().unwrap_or(""),
                            i["summary"].as_str().unwrap_or(""),
                            i["status"].as_str().unwrap_or(""),
                        )
                        .to_lowercase();
                        hay.contains(&query)
                    })
                    .cloned()
                    .collect();
                let page: Vec<Value> = matched.iter().skip(offset).take(limit).cloned().collect();
                let next = (offset + page.len() < matched.len())
                    .then(|| (offset + page.len()).to_string());
                Ok(json!({ "issues": page, "nextCursor": next }))
            }
            "tracker/issue" => {
                let key = params["key"].as_str().unwrap_or("");
                let issue = self
                    .issues
                    .iter()
                    .find(|i| i["key"].as_str() == Some(key))
                    .cloned()
                    .ok_or_else(|| format!("Issue {key} not found"))?;
                Ok(json!({ "issue": issue, "transitions": self.transitions() }))
            }
            "tracker/boards" => {
                let proj = params["project"].as_str();
                if proj.is_some_and(|p| !p.is_empty() && !p.eq_ignore_ascii_case(&self.prefix)) {
                    return Ok(json!({ "boards": [] }));
                }
                Ok(json!({
                    "boards": [{
                        "id": format!("board_{}", self.prefix),
                        "name": self.board_name,
                        "kind": "kanban",
                        "project": self.prefix
                    }]
                }))
            }
            "tracker/board" => {
                let board = params["board"].as_str().unwrap_or("");
                let expected = format!("board_{}", self.prefix);
                if board != expected {
                    return Err(format!("Unknown board {board}"));
                }
                Ok(json!({
                    "sprint": null,
                    "columns": [
                        {"name": "Todo", "statuses": ["Todo"], "min": null, "max": null},
                        {"name": "In Progress", "statuses": ["In Progress", "In Review"], "min": null, "max": 3},
                        {"name": "Done", "statuses": ["Done"], "min": null, "max": null}
                    ],
                    "issues": self.issues
                }))
            }
            "tracker/transition" => {
                let key = params["key"].as_str().unwrap_or("");
                let to = params["to"].as_str().unwrap_or("");
                let trs = self.transitions();
                let target = trs
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|t| {
                        t["id"].as_str() == Some(to)
                            || t["name"]
                                .as_str()
                                .is_some_and(|n| n.eq_ignore_ascii_case(to))
                            || t["toStatus"]
                                .as_str()
                                .is_some_and(|s| s.eq_ignore_ascii_case(to))
                    })
                    .ok_or_else(|| format!("Unknown transition {to:?}"))?;
                let status = target["name"].as_str().unwrap().to_string();
                let category = target["toCategory"].as_str().unwrap().to_string();
                let issue = self
                    .issues
                    .iter_mut()
                    .find(|i| i["key"].as_str() == Some(key))
                    .ok_or_else(|| format!("Issue {key} not found"))?;
                issue["status"] = json!(status);
                issue["statusCategory"] = json!(category);
                Ok(json!({
                    "key": key,
                    "status": status,
                    "statusCategory": category
                }))
            }
            "tracker/comment" => {
                let key = params["key"].as_str().unwrap_or("");
                let body = params["body"].as_str().unwrap_or("");
                if body.trim().is_empty() {
                    return Err("Comment body cannot be empty".into());
                }
                let issue = self
                    .issues
                    .iter_mut()
                    .find(|i| i["key"].as_str() == Some(key))
                    .ok_or_else(|| format!("Issue {key} not found"))?;
                let comments = issue["comments"].as_array_mut().unwrap();
                let cid = format!("c{}", comments.len() + 1);
                comments.push(json!({
                    "id": cid,
                    "author": self.user,
                    "body": body,
                    "created": 1700000200
                }));
                Ok(json!({ "id": cid, "key": key }))
            }
            "tracker/assign" => {
                let key = params["key"].as_str().unwrap_or("");
                let to = params["to"].as_str().unwrap_or("");
                let assignee = match to {
                    "me" => Some(self.user.clone()),
                    "none" => None,
                    other => return Err(format!("Unknown assignee {other:?}")),
                };
                let issue = self
                    .issues
                    .iter_mut()
                    .find(|i| i["key"].as_str() == Some(key))
                    .ok_or_else(|| format!("Issue {key} not found"))?;
                issue["assignee"] = match &assignee {
                    Some(name) => json!(name),
                    None => Value::Null,
                };
                Ok(json!({ "key": key, "assignee": assignee }))
            }
            "tracker/create" => {
                let project = params["project"].as_str().unwrap_or(&self.prefix);
                let issue_type = params["issueType"].as_str().unwrap_or("Task");
                let summary = params["summary"].as_str().unwrap_or("");
                let description = params["description"].as_str().unwrap_or("");
                if summary.trim().is_empty() {
                    return Err("Summary cannot be empty".into());
                }
                let key = format!("{project}-{}", self.next_num);
                self.next_num += 1;
                let web_url = if self.no_web_url {
                    String::new()
                } else {
                    format!("https://tracker.example/issue/{key}")
                };
                self.issues.push(json!({
                    "key": key,
                    "summary": summary,
                    "status": "Todo",
                    "statusCategory": "todo",
                    "issueType": issue_type,
                    "priority": null,
                    "assignee": null,
                    "reporter": self.user,
                    "project": project,
                    "description": description,
                    "comments": [],
                    "webUrl": web_url,
                    "updated": 1700000300
                }));
                Ok(json!({ "key": key, "status": "Todo", "webUrl": web_url }))
            }
            other => Err(format!("Unknown method {other}")),
        }
    }
}

fn main() {
    let mut state = State::from_args();
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(id) = req.get("id").cloned() else {
            continue;
        };
        let method = req["method"].as_str().unwrap_or("");
        if method == "tracker/hang" {
            loop {
                std::thread::park();
            }
        }
        let params = req.get("params").cloned().unwrap_or(json!({}));
        let reply = match state.handle(method, &params) {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(message) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": message } })
            }
        };
        let _ = serde_json::to_writer(&mut stdout, &reply);
        let _ = stdout.write_all(b"\n");
        let _ = stdout.flush();
    }
}
