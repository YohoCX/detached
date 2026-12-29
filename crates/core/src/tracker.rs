//! Issue tracker provider contract (`TrackerProvider`), built-in `JiraTracker`,
//! and stdio JSON-RPC `PluginTracker`.

mod providers;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::jira;
use crate::plugins::{self, Plugin};
use crate::state::AppState;
use crate::types::VerifyResult;

pub use providers::{JiraTracker, PluginTracker};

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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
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
