use std::collections::HashSet;

use serde_json::Value;

use super::client::{Client, jira_error, json_id, parse_issue};
use super::issues::search;
use super::{
    JiraBoard, JiraBoardColumn, JiraBoardData, JiraBoardIssues, JiraBoardType, JiraIssue,
    JiraSprint, StatusCategory,
};
use crate::error::Result;
use crate::forge;
use crate::state::AppState;

const AGILE_FIELDS: &str =
    "summary,status,issuetype,priority,assignee,reporter,project,updated,parent,epic";
const KANBAN_JQL: &str = "statusCategory != Done OR updated >= -14d";
const AGILE_PAGE: u32 = 50;
const MAX_PAGES: u32 = 20;
const FALLBACK_PAGES: u32 = 4;

pub fn boards(
    state: &AppState,
    account_id: Option<&str>,
    project: Option<&str>,
) -> Result<Vec<JiraBoard>> {
    let client = Client::open(state, account_id)?;
    let proj = project
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| format!("&projectKeyOrId={}", forge::enc(p)))
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut start_at = 0u32;
    for _ in 0..MAX_PAGES {
        let path = format!("/board?startAt={start_at}&maxResults={AGILE_PAGE}{proj}");
        let (status, v) = client.agile_call(&path)?;
        if status == 404 && start_at == 0 {
            return Ok(Vec::new());
        }
        if status >= 400 {
            return Err(jira_error(status, &v));
        }
        let values = v["values"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        for item in values {
            let Some(id) = item["id"].as_u64() else {
                continue;
            };
            let name = item["name"].as_str().unwrap_or_default().to_string();
            let board_type = match item["type"].as_str() {
                Some(t) if t.eq_ignore_ascii_case("scrum") => JiraBoardType::Scrum,
                _ => JiraBoardType::Kanban,
            };
            let project_key = item["location"]["projectKey"].as_str().map(String::from);
            out.push(JiraBoard {
                id,
                name,
                board_type,
                project_key,
            });
        }
        let is_last = v["isLast"].as_bool().unwrap_or(false);
        if is_last || values.is_empty() {
            break;
        }
        start_at = start_at.saturating_add(values.len() as u32);
    }
    Ok(out)
}

fn parse_board_columns(v: &Value) -> Vec<JiraBoardColumn> {
    v["columnConfig"]["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|col| {
            let name = col["name"].as_str().unwrap_or_default().to_string();
            let status_ids = col["statuses"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| json_id(&s["id"]))
                .collect();
            let min = col["min"].as_u64().map(|n| n as u32);
            let max = col["max"].as_u64().map(|n| n as u32);
            JiraBoardColumn {
                name,
                status_ids,
                min,
                max,
                category: None,
            }
        })
        .collect()
}

fn parse_sprint(v: &Value) -> Option<JiraSprint> {
    Some(JiraSprint {
        id: v["id"].as_u64()?,
        name: v["name"].as_str().unwrap_or_default().to_string(),
        start_date: v["startDate"].as_str().map(String::from),
        end_date: v["endDate"].as_str().map(String::from),
    })
}

pub fn board_issues(
    state: &AppState,
    account_id: Option<&str>,
    board: &JiraBoard,
) -> Result<JiraBoardIssues> {
    let client = Client::open(state, account_id)?;
    match board.board_type {
        JiraBoardType::Scrum => {
            let (status, sv) =
                client.agile_call(&format!("/board/{}/sprint?state=active", board.id))?;
            if status >= 400 {
                return Err(jira_error(status, &sv));
            }
            let active = sv["values"].as_array().into_iter().flatten();
            let sprints: Vec<_> = active.filter_map(parse_sprint).collect();
            let mut issues: Vec<JiraIssue> = Vec::new();
            let mut more = false;
            for sprint in &sprints {
                // Jira Cloud is to move these addresses to /rest/software/1.0.
                let path = format!(
                    "/board/{}/sprint/{}/issue?fields={AGILE_FIELDS}",
                    board.id, sprint.id
                );
                let (batch, has_more) = paginate_agile_issues(&client, &path)?;
                more |= has_more;
                issues.extend(batch);
            }
            let mut seen = HashSet::new();
            issues.retain(|i| seen.insert(i.key.clone()));
            let sprint = sprints.into_iter().reduce(|all, next| JiraSprint {
                name: format!("{}, {}", all.name, next.name),
                start_date: None,
                end_date: None,
                ..all
            });
            Ok(JiraBoardIssues {
                sprint,
                issues,
                more,
            })
        }
        JiraBoardType::Kanban => {
            let jql = forge::enc(KANBAN_JQL);
            let (issues, more) = paginate_agile_issues(
                &client,
                &format!("/board/{}/issue?jql={jql}&fields={AGILE_FIELDS}", board.id),
            )?;
            Ok(JiraBoardIssues {
                sprint: None,
                issues,
                more,
            })
        }
    }
}

fn paginate_agile_issues(client: &Client, base_path: &str) -> Result<(Vec<JiraIssue>, bool)> {
    let mut out = Vec::new();
    let mut start_at = 0u32;
    let mut more = false;
    for page in 0..MAX_PAGES {
        let sep = if base_path.contains('?') { '&' } else { '?' };
        let path = format!("{base_path}{sep}startAt={start_at}&maxResults={AGILE_PAGE}");
        let (status, v) = client.agile_call(&path)?;
        if status >= 400 {
            return Err(jira_error(status, &v));
        }
        let items = v["issues"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        out.extend(items.iter().filter_map(|item| parse_issue(client, item)));
        let total = v["total"].as_u64().map(|t| t as u32);
        let next_start = start_at.saturating_add(items.len() as u32);
        if items.is_empty() || total.is_some_and(|t| next_start >= t) {
            break;
        }
        if page + 1 == MAX_PAGES {
            more = true;
        }
        start_at = next_start;
    }
    Ok((out, more))
}

pub fn fallback_board(
    state: &AppState,
    account_id: Option<&str>,
    jql: &str,
) -> Result<JiraBoardData> {
    let mut issues = Vec::new();
    let mut start_at = 0u32;
    let mut token: Option<String> = None;
    let mut more = false;
    for page_ix in 0..FALLBACK_PAGES {
        let page = search(
            state,
            account_id,
            jql,
            start_at,
            AGILE_PAGE,
            token.as_deref(),
        )?;
        let count = page.issues.len() as u32;
        issues.extend(page.issues);
        if count == 0 {
            break;
        }
        let next_start = start_at.saturating_add(count);
        let has_next = if let Some(next_tok) = page.next_page_token {
            token = Some(next_tok);
            true
        } else {
            page.total.is_some_and(|total| next_start < total)
        };
        if !has_next {
            break;
        }
        if page_ix + 1 == FALLBACK_PAGES {
            more = true;
        }
        start_at = next_start;
    }
    Ok(JiraBoardData {
        board: None,
        columns: fallback_columns(),
        sprint: None,
        issues,
        fallback: true,
        more,
    })
}

pub fn load_board(
    state: &AppState,
    account_id: Option<&str>,
    board: Option<&JiraBoard>,
    fallback_jql: &str,
) -> Result<JiraBoardData> {
    let Some(board) = board else {
        return fallback_board(state, account_id, fallback_jql);
    };
    let client = Client::open(state, account_id)?;
    let (status, v) = client.agile_call(&format!("/board/{}/configuration", board.id))?;
    if status == 404 {
        return fallback_board(state, account_id, fallback_jql);
    }
    if status >= 400 {
        return Err(jira_error(status, &v));
    }
    let columns = parse_board_columns(&v);
    let loaded = board_issues(state, account_id, board)?;
    Ok(JiraBoardData {
        board: Some(board.clone()),
        columns,
        sprint: loaded.sprint,
        issues: loaded.issues,
        fallback: false,
        more: loaded.more,
    })
}

fn fallback_columns() -> Vec<JiraBoardColumn> {
    vec![
        JiraBoardColumn {
            name: "To Do".into(),
            status_ids: Vec::new(),
            min: None,
            max: None,
            category: Some(StatusCategory::Todo),
        },
        JiraBoardColumn {
            name: "In Progress".into(),
            status_ids: Vec::new(),
            min: None,
            max: None,
            category: Some(StatusCategory::InProgress),
        },
        JiraBoardColumn {
            name: "Done".into(),
            status_ids: Vec::new(),
            min: None,
            max: None,
            category: Some(StatusCategory::Done),
        },
    ]
}
