//! Built-in `JiraTracker` and stdio JSON-RPC `PluginTracker`.

use serde_json::{Value, json};

use super::{
    AssignResult, Assignee, Board, BoardColumn, BoardData, BoardKind, CommentResult, CreateIssue,
    CreatedIssue, IssueDetail, SearchPage, Sprint, TrackerProject, TrackerProvider, Transition,
    TransitionResult, fallback_columns,
};
use crate::error::{Error, Result};
use crate::jira::{self, JiraBoard, JiraBoardColumn, JiraBoardType, JiraSprint};
use crate::plugins::{Cmd, Plugin};
use crate::state::AppState;
use crate::types::VerifyResult;

pub struct JiraTracker<'a> {
    state: &'a AppState,
    account_id: String,
}

impl<'a> JiraTracker<'a> {
    pub fn new(state: &'a AppState, account_id: impl Into<String>) -> Self {
        Self {
            state,
            account_id: account_id.into(),
        }
    }
}

impl TrackerProvider for JiraTracker<'_> {
    fn verify(&self) -> Result<VerifyResult> {
        jira::verify_account(self.state, &self.account_id)
    }

    fn projects(&self) -> Result<Vec<TrackerProject>> {
        Ok(jira::projects(self.state, Some(&self.account_id))?
            .into_iter()
            .map(|p| TrackerProject {
                key: p.key,
                name: p.name,
                issue_types: Vec::new(),
            })
            .collect())
    }

    fn issue_types(&self, project: &str) -> Result<Vec<String>> {
        jira::issue_types(self.state, Some(&self.account_id), project)
    }

    fn search(&self, query: &str, cursor: Option<&str>, limit: u32) -> Result<SearchPage> {
        let (start_at, page_token) = match cursor.filter(|c| !c.is_empty()) {
            Some(c) if c.starts_with("offset:") => {
                (c["offset:".len()..].parse::<u32>().unwrap_or(0), None)
            }
            Some(c) if c.starts_with("token:") => (0, Some(&c["token:".len()..])),
            Some(c) => (0, Some(c)),
            None => (0, None),
        };
        let page = jira::search(
            self.state,
            Some(&self.account_id),
            query,
            start_at,
            limit,
            page_token,
        )?;
        let next_cursor = if let Some(tok) = page.next_page_token {
            Some(format!("token:{tok}"))
        } else if page
            .total
            .is_some_and(|t| page.start_at.saturating_add(page.issues.len() as u32) < t)
        {
            Some(format!(
                "offset:{}",
                page.start_at.saturating_add(page.issues.len() as u32)
            ))
        } else {
            None
        };
        Ok(SearchPage {
            issues: page.issues,
            next_cursor,
            total: page.total,
        })
    }

    fn issue(&self, key: &str) -> Result<IssueDetail> {
        let account = Some(&*self.account_id);
        let issue = jira::get_issue(self.state, account, key)?;
        let (transitions, transitions_error) = match jira::transitions(self.state, account, key) {
            Ok(list) => (list, None),
            Err(e) => (Vec::new(), Some(e.to_string())),
        };
        Ok(IssueDetail {
            issue,
            transitions,
            transitions_error,
            source: None,
        })
    }

    fn transitions(&self, key: &str) -> Result<Vec<Transition>> {
        jira::transitions(self.state, Some(&self.account_id), key)
    }

    fn boards(&self, project: Option<&str>) -> Result<Vec<Board>> {
        Ok(jira::boards(self.state, Some(&self.account_id), project)?
            .into_iter()
            .map(board_from_jira)
            .collect())
    }

    fn board(&self, board: Option<&Board>, fallback_query: &str) -> Result<BoardData> {
        let jb = board.and_then(jira_board_from);
        let data = jira::load_board(
            self.state,
            Some(&self.account_id),
            jb.as_ref(),
            fallback_query,
        )?;
        Ok(BoardData {
            board: data.board.map(board_from_jira),
            columns: data.columns.into_iter().map(column_from_jira).collect(),
            sprint: data.sprint.map(sprint_from_jira),
            issues: data.issues,
            fallback: data.fallback,
            more: data.more,
        })
    }

    fn transition(&self, key: &str, to: &str) -> Result<TransitionResult> {
        let tr = jira::transition_issue_to(self.state, Some(&self.account_id), key, to)?;
        Ok(TransitionResult {
            key: key.to_string(),
            status: tr.to_status,
            status_category: tr.to_category,
        })
    }

    fn comment(&self, key: &str, body: &str) -> Result<CommentResult> {
        let id = jira::add_comment_id(self.state, Some(&self.account_id), key, body)?;
        Ok(CommentResult {
            id,
            key: key.to_string(),
        })
    }

    fn assign(&self, key: &str, to: Assignee) -> Result<AssignResult> {
        jira::assign(self.state, Some(&self.account_id), key, to)?;
        let assignee = match to {
            Assignee::Me => jira::myself(self.state, Some(&self.account_id))
                .ok()
                .map(|u| u.name),
            Assignee::None => None,
        };
        Ok(AssignResult {
            key: key.to_string(),
            assignee,
        })
    }

    fn create(&self, input: &CreateIssue) -> Result<CreatedIssue> {
        let key = jira::create_issue(
            self.state,
            Some(&self.account_id),
            &input.project,
            &input.issue_type,
            &input.summary,
            &input.description,
        )?;
        let (status, web_url) = match jira::get_issue(self.state, Some(&self.account_id), &key) {
            Ok(issue) => (issue.status, issue.web_url),
            Err(_) => (String::new(), String::new()),
        };
        Ok(CreatedIssue {
            key,
            status,
            web_url,
        })
    }
}

pub struct PluginTracker<'a> {
    state: &'a AppState,
    plugin: Plugin,
}

impl<'a> PluginTracker<'a> {
    pub fn new(state: &'a AppState, plugin: Plugin) -> Self {
        Self { state, plugin }
    }

    fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.state
            .plugin_rpc
            .call(self.state, &self.plugin, Cmd::Tracker, method, params)
    }
}

impl TrackerProvider for PluginTracker<'_> {
    fn verify(&self) -> Result<VerifyResult> {
        let v = self.call("tracker/verify", json!({}))?;
        if v["ok"].as_bool() == Some(true) {
            Ok(VerifyResult::Ok {
                user: v["user"].as_str().unwrap_or_default().to_string(),
            })
        } else {
            Ok(VerifyResult::Failed {
                status: None,
                error: v["error"].as_str().unwrap_or("verification failed").into(),
            })
        }
    }

    fn projects(&self) -> Result<Vec<TrackerProject>> {
        let v = self.call("tracker/projects", json!({}))?;
        let raw = v.get("projects").cloned().unwrap_or(Value::Array(vec![]));
        serde_json::from_value(raw)
            .map_err(|e| Error::Other(format!("tracker/projects: invalid response: {e}")))
    }

    fn search(&self, query: &str, cursor: Option<&str>, limit: u32) -> Result<SearchPage> {
        let v = self.call(
            "tracker/search",
            json!({
                "query": query,
                "cursor": cursor,
                "limit": limit.clamp(1, 100),
            }),
        )?;
        serde_json::from_value(v)
            .map_err(|e| Error::Other(format!("tracker/search: invalid response: {e}")))
    }

    fn issue(&self, key: &str) -> Result<IssueDetail> {
        let v = self.call("tracker/issue", json!({ "key": key }))?;
        serde_json::from_value(v)
            .map_err(|e| Error::Other(format!("tracker/issue: invalid response: {e}")))
    }

    fn boards(&self, project: Option<&str>) -> Result<Vec<Board>> {
        let v = self.call("tracker/boards", json!({ "project": project }))?;
        let raw = v.get("boards").cloned().unwrap_or(Value::Array(vec![]));
        serde_json::from_value(raw)
            .map_err(|e| Error::Other(format!("tracker/boards: invalid response: {e}")))
    }

    fn board(&self, board: Option<&Board>, fallback_query: &str) -> Result<BoardData> {
        const FALLBACK_PAGES: usize = 4;
        let Some(board) = board else {
            let mut issues = Vec::new();
            let mut cursor: Option<String> = None;
            let mut more = false;
            for page_ix in 0..FALLBACK_PAGES {
                let page = self.search(fallback_query, cursor.as_deref(), 50)?;
                let count = page.issues.len();
                issues.extend(page.issues);
                if count == 0 {
                    break;
                }
                let next = page.next_cursor.filter(|c| !c.is_empty());
                let has_next =
                    next.is_some() || page.total.is_some_and(|t| issues.len() < t as usize);
                if !has_next {
                    break;
                }
                if page_ix + 1 == FALLBACK_PAGES
                    || next.is_none()
                    || next.as_deref() == cursor.as_deref()
                {
                    more = true;
                    break;
                }
                cursor = next;
            }
            return Ok(BoardData {
                board: None,
                columns: fallback_columns(),
                sprint: None,
                issues,
                fallback: true,
                more,
            });
        };
        let v = self.call("tracker/board", json!({ "board": board.id }))?;
        let mut data: BoardData = serde_json::from_value(v)
            .map_err(|e| Error::Other(format!("tracker/board: invalid response: {e}")))?;
        data.board = Some(board.clone());
        data.fallback = false;
        Ok(data)
    }

    fn transition(&self, key: &str, to: &str) -> Result<TransitionResult> {
        let v = self.call("tracker/transition", json!({ "key": key, "to": to }))?;
        serde_json::from_value(v)
            .map_err(|e| Error::Other(format!("tracker/transition: invalid response: {e}")))
    }

    fn comment(&self, key: &str, body: &str) -> Result<CommentResult> {
        if body.trim().is_empty() {
            return Err(Error::Other("Comment body cannot be empty".into()));
        }
        let v = self.call("tracker/comment", json!({ "key": key, "body": body }))?;
        serde_json::from_value(v)
            .map_err(|e| Error::Other(format!("tracker/comment: invalid response: {e}")))
    }

    fn assign(&self, key: &str, to: Assignee) -> Result<AssignResult> {
        let v = self.call("tracker/assign", json!({ "key": key, "to": to }))?;
        serde_json::from_value(v)
            .map_err(|e| Error::Other(format!("tracker/assign: invalid response: {e}")))
    }

    fn create(&self, input: &CreateIssue) -> Result<CreatedIssue> {
        let (project, issue_type, summary) = (
            input.project.trim(),
            input.issue_type.trim(),
            input.summary.trim(),
        );
        if project.is_empty() || issue_type.is_empty() || summary.is_empty() {
            return Err(Error::Other(
                "Project, issue type, and summary are required".into(),
            ));
        }
        let v = self.call(
            "tracker/create",
            json!({
                "project": project,
                "issueType": issue_type,
                "summary": summary,
                "description": input.description,
            }),
        )?;
        serde_json::from_value(v)
            .map_err(|e| Error::Other(format!("tracker/create: invalid response: {e}")))
    }
}

fn board_from_jira(b: JiraBoard) -> Board {
    Board {
        id: b.id.to_string(),
        name: b.name,
        kind: match b.board_type {
            JiraBoardType::Scrum => BoardKind::Scrum,
            JiraBoardType::Kanban => BoardKind::Kanban,
        },
        project: b.project_key,
    }
}

fn jira_board_from(b: &Board) -> Option<JiraBoard> {
    Some(JiraBoard {
        id: b.id.parse().ok()?,
        name: b.name.clone(),
        board_type: match b.kind {
            BoardKind::Scrum => JiraBoardType::Scrum,
            BoardKind::Kanban => JiraBoardType::Kanban,
        },
        project_key: b.project.clone(),
    })
}

fn column_from_jira(c: JiraBoardColumn) -> BoardColumn {
    BoardColumn {
        name: c.name,
        statuses: c.status_ids,
        min: c.min,
        max: c.max,
        category: c.category,
    }
}

fn sprint_from_jira(s: JiraSprint) -> Sprint {
    Sprint {
        id: s.id.to_string(),
        name: s.name,
        start_date: s.start_date,
        end_date: s.end_date,
    }
}
