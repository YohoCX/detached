//! Issue tracker provider contract (`TrackerProvider`), built-in `JiraTracker`,
//! and stdio JSON-RPC `PluginTracker`.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::jira::{self, JiraBoard, JiraBoardColumn, JiraBoardType, JiraSprint};
use crate::plugins::{self, Cmd, Plugin};
use crate::state::AppState;
use crate::types::VerifyResult;

pub use crate::jira::{
    Assignee, JiraAvatar as Avatar, JiraComment as Comment, JiraIssue as Issue,
    JiraPerson as Person, JiraTransition as Transition, JiraUserField as UserField, StatusCategory,
    branch_name, extract_keys, issue_brief, resolve_transition,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TrackerSource {
    Jira { account_id: String },
    Plugin { scope: plugins::Scope, id: String },
}

impl TrackerSource {
    pub fn is_jira(&self) -> bool {
        matches!(self, Self::Jira { .. })
    }

    /// My open issues.
    pub fn default_query(&self) -> &'static str {
        if self.is_jira() {
            crate::jira::DEFAULT_JQL
        } else {
            ""
        }
    }

    pub fn storage_key(&self) -> String {
        match self {
            Self::Jira { account_id } => account_id.clone(),
            Self::Plugin {
                scope: plugins::Scope::Global,
                id,
            } => format!("plugin.global.{id}"),
            Self::Plugin {
                scope: plugins::Scope::Workspace(ws),
                id,
            } => format!("plugin.ws.{ws}.{id}"),
        }
    }

    pub fn matches_selector(&self, label: &str, selector: &str) -> bool {
        let want = selector.trim();
        if want.is_empty() {
            return false;
        }
        match self {
            Self::Jira { account_id } => {
                account_id.eq_ignore_ascii_case(want)
                    || label.eq_ignore_ascii_case(want)
                    || want.eq_ignore_ascii_case("jira")
            }
            Self::Plugin { id, .. } => {
                id.eq_ignore_ascii_case(want) || label.eq_ignore_ascii_case(want)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerInfo {
    pub source: TrackerSource,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerProject {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub issue_types: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueDetail {
    pub issue: Issue,
    #[serde(default)]
    pub transitions: Vec<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transitions_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<TrackerSource>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchPage {
    #[serde(default)]
    pub issues: Vec<Issue>,
    #[serde(default)]
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub total: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BoardKind {
    Scrum,
    Kanban,
}

fn default_kanban() -> BoardKind {
    BoardKind::Kanban
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    pub id: String,
    pub name: String,
    #[serde(default = "default_kanban", alias = "boardType")]
    pub kind: BoardKind,
    #[serde(default, alias = "projectKey")]
    pub project: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardColumn {
    pub name: String,
    #[serde(default, alias = "statusIds")]
    pub statuses: Vec<String>,
    #[serde(default)]
    pub min: Option<u32>,
    #[serde(default)]
    pub max: Option<u32>,
    #[serde(default)]
    pub category: Option<StatusCategory>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sprint {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub start_date: Option<String>,
    #[serde(default)]
    pub end_date: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardData {
    pub board: Option<Board>,
    #[serde(default)]
    pub columns: Vec<BoardColumn>,
    #[serde(default)]
    pub sprint: Option<Sprint>,
    #[serde(default)]
    pub issues: Vec<Issue>,
    #[serde(default)]
    pub fallback: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionResult {
    pub key: String,
    pub status: String,
    #[serde(default = "unknown_category")]
    pub status_category: StatusCategory,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentResult {
    #[serde(default)]
    pub id: String,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignResult {
    pub key: String,
    #[serde(default)]
    pub assignee: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateIssue {
    pub project: String,
    pub issue_type: String,
    pub summary: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedIssue {
    pub key: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub web_url: String,
}

fn unknown_category() -> StatusCategory {
    StatusCategory::Unknown
}

pub trait TrackerProvider: Sync {
    fn verify(&self) -> Result<VerifyResult>;
    fn projects(&self) -> Result<Vec<TrackerProject>>;
    fn issue_types(&self, project: &str) -> Result<Vec<String>> {
        Ok(self
            .projects()?
            .into_iter()
            .find(|p| p.key.eq_ignore_ascii_case(project))
            .map(|p| p.issue_types)
            .unwrap_or_default())
    }
    fn search(&self, query: &str, cursor: Option<&str>, limit: u32) -> Result<SearchPage>;
    fn issue(&self, key: &str) -> Result<IssueDetail>;
    fn transitions(&self, key: &str) -> Result<Vec<Transition>> {
        let detail = self.issue(key)?;
        match detail.transitions_error {
            Some(err) => Err(Error::Other(err)),
            None => Ok(detail.transitions),
        }
    }
    fn boards(&self, project: Option<&str>) -> Result<Vec<Board>>;
    fn board(&self, board: Option<&Board>, fallback_query: &str) -> Result<BoardData>;
    fn transition(&self, key: &str, to: &str) -> Result<TransitionResult>;
    fn comment(&self, key: &str, body: &str) -> Result<CommentResult>;
    fn assign(&self, key: &str, to: Assignee) -> Result<AssignResult>;
    fn create(&self, input: &CreateIssue) -> Result<CreatedIssue>;
}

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
        let Some(board) = board else {
            let page = self.search(fallback_query, None, 50)?;
            return Ok(BoardData {
                board: None,
                columns: fallback_columns(),
                sprint: None,
                issues: page.issues,
                fallback: true,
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

/// Active tracker sources in precedence order: workspace plugins > global plugins > built-in Jira.
pub fn sources(state: &AppState, ws: Option<&str>) -> Vec<TrackerInfo> {
    let ws = ws.filter(|w| !w.is_empty());
    let mut plugin_list: Vec<Plugin> = plugins::list(state, ws)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.shadowed && p.state == plugins::State::On && p.manifest.tracker.is_some())
        .collect();
    plugin_list.sort_by_key(|p| (p.scope == plugins::Scope::Global, p.manifest.id.clone()));

    let mut out = Vec::new();
    for p in plugin_list {
        let label = if p.manifest.name.is_empty() {
            p.manifest.id.clone()
        } else {
            p.manifest.name.clone()
        };
        out.push(TrackerInfo {
            source: TrackerSource::Plugin {
                scope: p.scope,
                id: p.manifest.id,
            },
            label,
        });
    }
    for acc in jira::list_accounts(state) {
        let label = if acc.label.is_empty() {
            acc.base_url
        } else {
            acc.label
        };
        out.push(TrackerInfo {
            source: TrackerSource::Jira { account_id: acc.id },
            label,
        });
    }
    out
}

pub fn open<'a>(
    state: &'a AppState,
    ws: Option<&str>,
    source: &TrackerSource,
) -> Result<Box<dyn TrackerProvider + 'a>> {
    match source {
        TrackerSource::Jira { account_id } => {
            if !jira::list_accounts(state)
                .iter()
                .any(|a| a.id == *account_id)
            {
                return Err(Error::Other(format!("Unknown Jira account {account_id}")));
            }
            Ok(Box::new(JiraTracker::new(state, account_id.clone())))
        }
        TrackerSource::Plugin { scope, id } => {
            let ws = ws.filter(|w| !w.is_empty());
            let plugin = plugins::list(state, ws)?
                .into_iter()
                .find(|p| p.scope == *scope && p.manifest.id == *id)
                .ok_or_else(|| Error::Other(format!("Tracker plugin {id} is missing")))?;
            plugin.require_on()?;
            if plugin.manifest.tracker.is_none() {
                return Err(Error::Other(format!("{id} is not a tracker plugin")));
            }
            Ok(Box::new(PluginTracker::new(state, plugin)))
        }
    }
}

pub(crate) fn active_sources(state: &AppState, ws: Option<&str>) -> Result<Vec<TrackerInfo>> {
    let all = sources(state, ws);
    if all.is_empty() {
        return Err(Error::Other(
            "No issue tracker configured. Add a Jira account or enable a tracker plugin.".into(),
        ));
    }
    Ok(all)
}

pub fn resolve_source(
    state: &AppState,
    ws: Option<&str>,
    selector: Option<&str>,
) -> Result<TrackerInfo> {
    let all = active_sources(state, ws)?;
    match selector.map(str::trim).filter(|s| !s.is_empty()) {
        Some(want) => all
            .into_iter()
            .find(|info| info.source.matches_selector(&info.label, want))
            .ok_or_else(|| Error::Other(format!("Unknown tracker {want:?}"))),
        None => Ok(all.into_iter().next().unwrap()),
    }
}

/// Maps each project prefix to its owning tracker source (workspace plugin > global plugin > Jira).
pub fn project_sources(state: &AppState, ws: Option<&str>) -> BTreeMap<String, TrackerSource> {
    project_sources_checked(state, ws).unwrap_or_default()
}
pub use crate::jira::{project_sources_checked, tracker_transitions as transitions, verified_user};

/// Lists projects across all active trackers, deduplicated by prefix with precedence order.
pub fn all_projects(
    state: &AppState,
    ws: Option<&str>,
) -> Result<Vec<(TrackerInfo, TrackerProject)>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut last_err = None;
    for info in active_sources(state, ws)? {
        match jira::cached_projects(state, ws, &info.source) {
            Ok(list) => {
                let fresh = list.into_iter().filter(|p| seen.insert(p.key.clone()));
                out.extend(fresh.map(|p| (info.clone(), p)));
            }
            Err(e) => last_err = Some(e),
        }
    }
    match last_err {
        Some(err) if out.is_empty() => Err(err),
        _ => Ok(out),
    }
}

/// Resolves an issue's provider by explicit source/selector, else prefix map, else first source that finds it.
pub fn get_issue(
    state: &AppState,
    ws: Option<&str>,
    source: Option<&TrackerSource>,
    key: &str,
) -> Result<(TrackerInfo, IssueDetail)> {
    if let Some(src) = source {
        let info = sources(state, ws)
            .into_iter()
            .find(|i| &i.source == src)
            .unwrap_or_else(|| TrackerInfo {
                source: src.clone(),
                label: fallback_label(src),
            });
        return Ok((info, open(state, ws, src)?.issue(key)?));
    }
    let all = jira::ordered_sources(state, ws, key)?;
    let mut err = None;
    for info in all {
        match open(state, ws, &info.source).and_then(|p| p.issue(key)) {
            Ok(detail) => return Ok((info, detail)),
            Err(e) => _ = err.get_or_insert(e),
        }
    }
    Err(err.unwrap_or_else(|| Error::Other(format!("Issue {key} not found"))))
}

pub fn source_for_key(
    state: &AppState,
    ws: Option<&str>,
    selector: Option<&str>,
    key: &str,
) -> Result<TrackerInfo> {
    if selector.is_some_and(|s| !s.trim().is_empty()) {
        return resolve_source(state, ws, selector);
    }
    let all = active_sources(state, ws)?;
    if let [only] = &all[..] {
        return Ok(only.clone());
    }
    if let Some(prefix) = key.split('-').next()
        && let Some((_, mapped)) = project_sources(state, ws)
            .into_iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(prefix))
        && let Some(info) = all.into_iter().find(|i| i.source == mapped)
    {
        return Ok(info);
    }
    Ok(get_issue(state, ws, None, key)?.0)
}

pub fn source_for_project(
    state: &AppState,
    ws: Option<&str>,
    selector: Option<&str>,
    project: &str,
) -> Result<TrackerInfo> {
    if selector.is_some_and(|s| !s.trim().is_empty()) {
        return resolve_source(state, ws, selector);
    }
    let all = active_sources(state, ws)?;
    if let [only] = &all[..] {
        return Ok(only.clone());
    }
    let mut unread = String::new();
    for info in &all {
        match jira::cached_projects(state, ws, &info.source) {
            Ok(list) if list.iter().any(|p| p.key.eq_ignore_ascii_case(project)) => {
                return Ok(info.clone());
            }
            Ok(_) => {}
            Err(e) => unread += &format!(" The projects of {} cannot be read: {e}", info.label),
        }
    }
    let names: Vec<_> = all.iter().map(|i| i.label.as_str()).collect();
    Err(Error::Other(format!(
        "Project {project} is in none of the trackers: {}.{unread}",
        names.join(", ")
    )))
}

fn fallback_label(source: &TrackerSource) -> String {
    match source {
        TrackerSource::Jira { account_id } => account_id.clone(),
        TrackerSource::Plugin { id, .. } => id.clone(),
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

pub fn fallback_columns() -> Vec<BoardColumn> {
    vec![
        BoardColumn {
            name: "To Do".into(),
            statuses: Vec::new(),
            min: None,
            max: None,
            category: Some(StatusCategory::Todo),
        },
        BoardColumn {
            name: "In Progress".into(),
            statuses: Vec::new(),
            min: None,
            max: None,
            category: Some(StatusCategory::InProgress),
        },
        BoardColumn {
            name: "Done".into(),
            statuses: Vec::new(),
            min: None,
            max: None,
            category: Some(StatusCategory::Done),
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::env::consts::EXE_SUFFIX;
    use std::fs;

    use detached_forge_fake::Forge;

    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::jira::{JiraAccountInput, JiraFlavor};

    fn install_fake_plugin(
        sb: &Sandbox,
        scope: &plugins::Scope,
        id: &str,
        name: &str,
        prefix: &str,
        tag: &str,
    ) -> Plugin {
        let dir = sb.path(&format!("src-{id}-{tag}"));
        fs::create_dir_all(&dir).unwrap();
        let bin_name = format!("fake_tracker{EXE_SUFFIX}");
        fs::copy(crate::testutil::fake_tracker(), dir.join(&bin_name)).unwrap();
        let toml = format!(
            r#"detached = 2
id = "{id}"
name = "{name}"
version = "0.1.0"

[tracker]
run = ["./{bin_name}", "--prefix", "{prefix}", "--tag", "{tag}"]
"#
        );
        fs::write(dir.join("plugin.toml"), toml).unwrap();
        let installed = plugins::install(&sb.state, &dir, scope).unwrap();
        plugins::set_on(&sb.state, &installed, true).unwrap();
        plugins::accept(&sb.state, &installed).unwrap();
        plugins::list(
            &sb.state,
            match scope {
                plugins::Scope::Workspace(ws) => Some(ws.as_str()),
                plugins::Scope::Global => None,
            },
        )
        .unwrap()
        .into_iter()
        .find(|p| p.scope == *scope && p.manifest.id == id)
        .unwrap()
    }

    #[test]
    fn jira_tracker_implements_full_contract_against_forge_fake() {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let acc = jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Work Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();

        let tracker = JiraTracker::new(&sb.state, &acc.id);
        assert_eq!(
            tracker.verify().unwrap(),
            VerifyResult::Ok {
                user: "Jane Dev".into()
            }
        );
        let projs = tracker.projects().unwrap();
        assert!(projs.iter().any(|p| p.key == "DET"));
        assert!(
            tracker
                .issue_types("DET")
                .unwrap()
                .iter()
                .any(|t| t == "Bug")
        );

        let page = tracker.search("project = DET", None, 50).unwrap();
        assert!(page.issues.iter().any(|i| i.key == "DET-101"));

        let detail = tracker.issue("DET-101").unwrap();
        assert_eq!(detail.issue.key, "DET-101");
        assert!(!detail.transitions.is_empty());

        let boards = tracker.boards(Some("DET")).unwrap();
        assert!(!boards.is_empty());
        let data = tracker.board(boards.first(), "").unwrap();
        assert!(!data.fallback);
        assert!(!data.columns.is_empty());
        assert!(data.issues.iter().any(|i| i.key == "DET-101"));

        let moved = tracker.transition("DET-101", "In Review").unwrap();
        assert_eq!(moved.status, "In Review");
        let commented = tracker.comment("DET-101", "Looks good").unwrap();
        assert_eq!(commented.key, "DET-101");
        let assigned = tracker.assign("DET-101", Assignee::Me).unwrap();
        assert_eq!(assigned.assignee.as_deref(), Some("Jane Dev"));
        let created = tracker
            .create(&CreateIssue {
                project: "DET".into(),
                issue_type: "Bug".into(),
                summary: "Tracker create test".into(),
                description: "Details".into(),
            })
            .unwrap();
        assert!(created.key.starts_with("DET-"));
    }

    #[test]
    fn plugin_tracker_implements_full_contract_against_fake_tracker() {
        let sb = Sandbox::new();
        let plugin =
            install_fake_plugin(&sb, &plugins::Scope::Global, "linear", "Linear", "ENG", "");
        let tracker = PluginTracker::new(&sb.state, plugin);

        assert_eq!(
            tracker.verify().unwrap(),
            VerifyResult::Ok {
                user: "Alice Dev".into()
            }
        );
        let projs = tracker.projects().unwrap();
        assert_eq!(projs.len(), 1);
        assert_eq!(projs[0].key, "ENG");
        assert_eq!(projs[0].issue_types, vec!["Bug", "Feature", "Task"]);
        assert_eq!(
            tracker.issue_types("ENG").unwrap(),
            vec!["Bug", "Feature", "Task"]
        );

        let page = tracker.search("", None, 1).unwrap();
        assert_eq!(page.issues.len(), 1);
        assert_eq!(page.next_cursor.as_deref(), Some("1"));
        let page2 = tracker.search("", page.next_cursor.as_deref(), 1).unwrap();
        assert_eq!(page2.issues.len(), 1);
        assert_eq!(page2.next_cursor, None);

        let detail = tracker.issue("ENG-1").unwrap();
        assert_eq!(detail.issue.summary, "Fix PTY leak");
        assert_eq!(detail.transitions.len(), 4);

        let boards = tracker.boards(Some("ENG")).unwrap();
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].id, "board_ENG");
        let data = tracker.board(boards.first(), "").unwrap();
        assert_eq!(data.columns.len(), 3);
        assert_eq!(data.issues.len(), 2);

        let moved = tracker.transition("ENG-1", "In Review").unwrap();
        assert_eq!(moved.status, "In Review");
        let commented = tracker.comment("ENG-1", "Opened MR !84.").unwrap();
        assert_eq!(commented.key, "ENG-1");
        assert!(!commented.id.is_empty());
        let assigned = tracker.assign("ENG-1", Assignee::None).unwrap();
        assert_eq!(assigned.assignee, None);
        let created = tracker
            .create(&CreateIssue {
                project: "ENG".into(),
                issue_type: "Bug".into(),
                summary: "Race on close".into(),
                description: "Steps...".into(),
            })
            .unwrap();
        assert_eq!(created.key, "ENG-3");
        assert_eq!(created.status, "Todo");

        let refreshed = tracker.issue("ENG-1").unwrap();
        assert_eq!(refreshed.issue.status, "In Review");
        assert_eq!(refreshed.issue.assignee, None);
        assert_eq!(refreshed.issue.comments.len(), 2);
    }

    #[test]
    fn prefix_precedence_prefers_workspace_plugin_over_global_plugin_over_jira() {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let jira_acc = jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Jira".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        let ws_id = sb.state.save_workspace("Work".into(), None).unwrap();
        let map = project_sources(&sb.state, Some(&ws_id));
        assert_eq!(
            map.get("DET"),
            Some(&TrackerSource::Jira {
                account_id: jira_acc.id.clone()
            })
        );

        install_fake_plugin(
            &sb,
            &plugins::Scope::Global,
            "global-t",
            "Global T",
            "DET",
            "global",
        );
        let map = project_sources(&sb.state, Some(&ws_id));
        assert_eq!(
            map.get("DET"),
            Some(&TrackerSource::Plugin {
                scope: plugins::Scope::Global,
                id: "global-t".into()
            })
        );
        assert_eq!(
            map.get("OPS"),
            Some(&TrackerSource::Jira {
                account_id: jira_acc.id.clone()
            })
        );

        install_fake_plugin(
            &sb,
            &plugins::Scope::Workspace(ws_id.clone()),
            "ws-t",
            "Workspace T",
            "DET",
            "ws",
        );
        let map = project_sources(&sb.state, Some(&ws_id));
        assert_eq!(
            map.get("DET"),
            Some(&TrackerSource::Plugin {
                scope: plugins::Scope::Workspace(ws_id.clone()),
                id: "ws-t".into()
            })
        );
        let (_, detail) = get_issue(&sb.state, Some(&ws_id), None, "DET-1").unwrap();
        assert!(
            detail.issue.summary.contains("[ws]"),
            "{}",
            detail.issue.summary
        );
    }
}
