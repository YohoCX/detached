//! Jira integration: Cloud (REST v3, Basic, ADF), Data Center (REST v2, Bearer, wiki), and Agile REST.

mod avatar;
mod board;
mod client;
mod issues;
pub mod markup;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::capped::CapMap;
#[cfg(test)]
use crate::forge;
use crate::hash::sha256_hex;
use crate::plugins;
use crate::tracker::{self, TrackerInfo, TrackerProject, TrackerSource, Transition};
use crate::types::VerifyResult;
pub(crate) use avatar::AVATAR_TTL;
pub use avatar::fetch_avatar;
#[cfg(test)]
use avatar::{avatar_cache_key, resolve_url, sniff_image_mime, under_base};
pub use board::{board_issues, boards, fallback_board, load_board};
pub(crate) use issues::add_comment_id;
pub use issues::{
    assign, create_issue, get_issue, issue_types, myself, projects, resolve_transition, search,
    transition_issue, transition_issue_to, transitions, verify_account,
};

use crate::accounts::valid_base_url;
use crate::base64;
use crate::error::{Error, Result};
use crate::settings::Settings;
use crate::state::AppState;

pub const BLOCK: &str = "jira";
pub const DEFAULT_JQL: &str =
    "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC";

const CACHE_CAP: usize = 64;
const PROJECTS_TTL: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(crate) struct Cache(Mutex<CacheData>);

#[derive(Default)]
struct CacheData {
    projects: CapMap<String, (Instant, Vec<TrackerProject>), CACHE_CAP>,
    users: CapMap<String, String, CACHE_CAP>,
    jql_only: HashSet<(String, String)>,
}

impl Cache {
    fn lock(&self) -> MutexGuard<'_, CacheData> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn projects(&self, key: &str) -> Option<Vec<TrackerProject>> {
        let map = self.lock();
        let (at, list) = map.projects.get(key)?;
        (at.elapsed() < PROJECTS_TTL).then(|| list.clone())
    }

    pub(crate) fn set_projects(&self, key: String, list: Vec<TrackerProject>) {
        self.lock().projects.insert(key, (Instant::now(), list));
    }

    pub(crate) fn user(&self, key: &str) -> Option<String> {
        self.lock().users.get(key).cloned()
    }

    pub(crate) fn set_user(&self, key: String, user: String) {
        self.lock().users.insert(key, user);
    }

    pub(crate) fn is_jql_only(&self, account: &JiraAccount) -> bool {
        let key = (account.id.clone(), account.base_url.clone());
        self.lock().jql_only.contains(&key)
    }

    pub(crate) fn mark_jql_only(&self, account: &JiraAccount) {
        let mut data = self.lock();
        if data.jql_only.len() >= CACHE_CAP {
            data.jql_only.clear();
        }
        let key = (account.id.clone(), account.base_url.clone());
        data.jql_only.insert(key);
    }

    pub(crate) fn clear_account(&self, id: &str) {
        let mut data = self.lock();
        data.projects.clear();
        data.users.clear();
        data.jql_only.retain(|(acc, _)| acc != id);
    }
}

fn source_cache_key(state: &AppState, ws: Option<&str>, source: &TrackerSource) -> Option<String> {
    let raw = match source {
        TrackerSource::Jira { account_id } => {
            let acc = list_accounts(state)
                .into_iter()
                .find(|a| a.id == *account_id)?;
            let token = state
                .tokens
                .get(account_id)
                .ok()
                .flatten()
                .unwrap_or_default();
            format!(
                "jira\0{}\0{:?}\0{}\0{}\0{token}",
                acc.id, acc.flavor, acc.base_url, acc.email
            )
        }
        TrackerSource::Plugin { scope, id } => {
            let ws = ws.filter(|w| !w.is_empty());
            let p = plugins::list(state, ws)
                .ok()?
                .into_iter()
                .find(|p| p.scope == *scope && p.manifest.id == *id)?;
            let settings = serde_json::to_string(&p.settings).unwrap_or_default();
            format!("plugin\0{scope:?}\0{id}\0{}\0{settings}", p.hash)
        }
    };
    Some(sha256_hex(raw))
}

pub(crate) fn cached_projects(
    state: &AppState,
    ws: Option<&str>,
    source: &TrackerSource,
) -> Result<Vec<TrackerProject>> {
    let key = source_cache_key(state, ws, source);
    if let Some(ref k) = key
        && let Some(list) = state.jira_cache.projects(k)
    {
        return Ok(list);
    }
    let list = tracker::open(state, ws, source)?.projects()?;
    if let Some(k) = key {
        state.jira_cache.set_projects(k, list.clone());
    }
    Ok(list)
}

pub fn project_sources_checked(
    state: &AppState,
    ws: Option<&str>,
) -> Result<BTreeMap<String, TrackerSource>> {
    let mut map = BTreeMap::new();
    let mut last_err = None;
    for info in tracker::sources(state, ws) {
        match cached_projects(state, ws, &info.source) {
            Ok(list) => {
                for p in list {
                    map.entry(p.key).or_insert_with(|| info.source.clone());
                }
            }
            Err(e) => last_err = Some(e),
        }
    }
    if map.is_empty()
        && let Some(err) = last_err
    {
        return Err(err);
    }
    Ok(map)
}

pub(crate) fn ordered_sources(
    state: &AppState,
    ws: Option<&str>,
    key: &str,
) -> Result<Vec<TrackerInfo>> {
    let mut all = tracker::active_sources(state, ws)?;
    if all.len() > 1
        && let Some(prefix) = key.split('-').next()
        && let Some((_, mapped)) = tracker::project_sources(state, ws)
            .into_iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(prefix))
        && let Some(idx) = all.iter().position(|i| i.source == mapped)
    {
        let first = all.remove(idx);
        all.insert(0, first);
    }
    Ok(all)
}

pub fn tracker_transitions(
    state: &AppState,
    ws: Option<&str>,
    source: Option<&TrackerSource>,
    key: &str,
) -> Result<Vec<Transition>> {
    if let Some(src) = source {
        return tracker::open(state, ws, src)?.transitions(key);
    }
    let mut err = None;
    for info in ordered_sources(state, ws, key)? {
        match tracker::open(state, ws, &info.source).and_then(|p| p.transitions(key)) {
            Ok(list) => return Ok(list),
            Err(e) => _ = err.get_or_insert(e),
        }
    }
    Err(err.unwrap_or_else(|| Error::Other(format!("Issue {key} not found"))))
}

pub fn verified_user(state: &AppState, ws: Option<&str>, source: &TrackerSource) -> Result<String> {
    let key = source_cache_key(state, ws, source);
    if let Some(ref k) = key
        && let Some(user) = state.jira_cache.user(k)
    {
        return Ok(user);
    }
    match tracker::open(state, ws, source)?.verify()? {
        VerifyResult::Ok { user } if !user.is_empty() => {
            if let Some(k) = key {
                state.jira_cache.set_user(k, user.clone());
            }
            Ok(user)
        }
        VerifyResult::Ok { .. } => Err(Error::Other("It is not known who you are here".into())),
        VerifyResult::Failed { error, .. } => Err(Error::Other(error.to_string())),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JiraFlavor {
    Cloud,
    DataCenter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraAccount {
    pub id: String,
    pub flavor: JiraFlavor,
    pub base_url: String,
    #[serde(default)]
    pub email: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraAccountInput {
    pub id: Option<String>,
    pub flavor: JiraFlavor,
    pub base_url: String,
    #[serde(default)]
    pub email: String,
    pub label: String,
    /// None keeps the stored token when editing.
    pub token: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub accounts: Vec<JiraAccount>,
    /// Project key -> last chosen MR transition name (off by default on the form).
    pub mr_transitions: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StatusCategory {
    Todo,
    InProgress,
    Done,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraUser {
    pub name: String,
    pub email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraProject {
    pub key: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraPerson {
    pub name: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraUserField {
    pub name: String,
    #[serde(default)]
    pub users: Vec<JiraPerson>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraAvatar {
    pub mime: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraComment {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub author_avatar_url: Option<String>,
    /// Markdown.
    #[serde(default)]
    pub body: String,
    /// Unix seconds.
    #[serde(default)]
    pub created: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraIssue {
    pub key: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub status_id: String,
    #[serde(default = "unknown_category")]
    pub status_category: StatusCategory,
    #[serde(default)]
    pub issue_type: String,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub assignee_avatar_url: Option<String>,
    #[serde(default)]
    pub reporter: Option<String>,
    #[serde(default)]
    pub reporter_avatar_url: Option<String>,
    #[serde(default)]
    pub user_fields: Vec<JiraUserField>,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub parent_key: Option<String>,
    /// Markdown.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub comments: Vec<JiraComment>,
    #[serde(default)]
    pub web_url: String,
    /// Unix seconds.
    #[serde(default)]
    pub updated: i64,
}

fn unknown_category() -> StatusCategory {
    StatusCategory::Unknown
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraSearchPage {
    pub issues: Vec<JiraIssue>,
    pub total: Option<u32>,
    pub start_at: u32,
    pub max_results: u32,
    pub next_page_token: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Assignee {
    Me,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraTransition {
    pub id: String,
    pub name: String,
    pub to_status: String,
    #[serde(default)]
    pub to_status_id: String,
    pub to_category: StatusCategory,
}

impl JiraTransition {
    /// The status after it; a plugin may name only the transition.
    pub fn leads_to(&self) -> &str {
        if self.to_status.is_empty() {
            &self.name
        } else {
            &self.to_status
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JiraBoardType {
    Scrum,
    Kanban,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraBoard {
    pub id: u64,
    pub name: String,
    pub board_type: JiraBoardType,
    pub project_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraBoardColumn {
    pub name: String,
    pub status_ids: Vec<String>,
    pub min: Option<u32>,
    pub max: Option<u32>,
    #[serde(default)]
    pub category: Option<StatusCategory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraSprint {
    pub id: u64,
    pub name: String,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraBoardIssues {
    pub sprint: Option<JiraSprint>,
    pub issues: Vec<JiraIssue>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraBoardData {
    pub board: Option<JiraBoard>,
    pub columns: Vec<JiraBoardColumn>,
    pub sprint: Option<JiraSprint>,
    pub issues: Vec<JiraIssue>,
    pub fallback: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

fn new_id() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "jira-{:x}-{}",
        t.as_nanos(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

pub fn config_from(settings: &Settings) -> Config {
    settings.block(BLOCK).unwrap_or_default()
}

pub fn list_accounts(state: &AppState) -> Vec<JiraAccount> {
    config_from(&state.get_settings()).accounts
}

pub fn remembered_mr_transition(settings: &Settings, project: &str) -> Option<String> {
    config_from(settings).mr_transitions.get(project).cloned()
}

pub fn remember_mr_transition(
    state: &AppState,
    project: String,
    transition_name: Option<String>,
) -> Result<()> {
    state.change_block::<Config>(BLOCK, |cfg| match transition_name {
        Some(name) if !name.trim().is_empty() => {
            cfg.mr_transitions.insert(project, name);
        }
        _ => {
            cfg.mr_transitions.remove(&project);
        }
    })?;
    Ok(())
}

/// Creates or updates a Jira account; a `None` token keeps the stored one.
pub fn save_account(state: &AppState, input: JiraAccountInput) -> Result<JiraAccount> {
    let base_url = site(&input.base_url).to_string();
    if !valid_base_url(&base_url) {
        return Err(Error::Other("Base URL must start with https://".into()));
    }
    let email = input.email.trim().to_string();
    if input.flavor == JiraFlavor::Cloud && email.is_empty() {
        return Err(Error::Other("Jira Cloud requires an email address".into()));
    }
    let token = input
        .token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let existing = list_accounts(state);
    if let Some(id) = &input.id
        && !existing.iter().any(|a| a.id == *id)
    {
        return Err(Error::Other(format!("unknown Jira account {id}")));
    }
    let account = JiraAccount {
        id: input.id.unwrap_or_else(new_id),
        flavor: input.flavor,
        base_url,
        email,
        label: input.label.trim().to_string(),
    };
    let saved = account.clone();
    let write = || {
        state.change_block::<Config>(BLOCK, |cfg| {
            match cfg.accounts.iter_mut().find(|a| a.id == saved.id) {
                Some(a) => *a = saved.clone(),
                None => cfg.accounts.push(saved.clone()),
            }
        })
    };
    match token {
        Some(token) => {
            crate::accounts::store::with_token(&*state.tokens, &account.id, Some(token), write)?
        }
        None => write()?,
    };
    state.jira_cache.clear_account(&account.id);
    Ok(account)
}

/// Saves the account once the service takes its token.
pub fn sign_in(state: &AppState, input: JiraAccountInput) -> Result<JiraAccount> {
    let token = match input.token.as_deref().map_or("", str::trim) {
        "" => stored_token(state, &input)?,
        token => Some(token.to_string()),
    };
    if let Some(token) = token
        && valid_base_url(&input.base_url)
    {
        let account = JiraAccount {
            id: String::new(),
            flavor: input.flavor,
            base_url: site(&input.base_url).into(),
            email: input.email.trim().into(),
            label: String::new(),
        };
        if let VerifyResult::Failed { status, error } = issues::check(account, &token) {
            return Err(crate::accounts::refused(status, error.into()));
        }
    }
    save_account(state, input)
}

/// The token `input` keeps, when it is to open another address or belong to another email.
fn stored_token(state: &AppState, input: &JiraAccountInput) -> Result<Option<String>> {
    let accounts = list_accounts(state);
    let Some(was) = accounts.iter().find(|a| Some(&a.id) == input.id.as_ref()) else {
        return Ok(None);
    };
    let same = was.base_url == site(&input.base_url) && was.email == input.email.trim();
    if same {
        return Ok(None);
    }
    state.tokens.get(&was.id)
}

/// The site of the cloud that `address` lies in.
fn cloud_site(address: &str) -> Option<&str> {
    let host = address.find("://").map_or(0, |i| i + 3);
    let end = address[host..].find(['/', '?', '#']);
    let site = &address[..end.map_or(address.len(), |i| host + i)];
    (site.to_ascii_lowercase().ends_with(".atlassian.net")).then_some(site)
}

/// `address` as Jira answers at: a site of the cloud without a path, an own server with its own.
fn site(address: &str) -> &str {
    let address = address.trim();
    cloud_site(address).unwrap_or_else(|| address.trim_end_matches('/'))
}

/// The cloud by the address of its sites, or by the email that only it asks for.
pub fn flavor_of(base_url: &str, email: &str) -> JiraFlavor {
    match cloud_site(base_url.trim()).is_some() || !email.trim().is_empty() {
        true => JiraFlavor::Cloud,
        false => JiraFlavor::DataCenter,
    }
}

pub fn remove_account(state: &AppState, id: &str) -> Result<()> {
    crate::accounts::store::with_token(&*state.tokens, id, None, || {
        state.change_block::<Config>(BLOCK, |cfg| cfg.accounts.retain(|a| a.id != id))
    })?;
    state.jira_cache.clear_account(id);
    Ok(())
}

pub fn api_base(flavor: JiraFlavor, base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    match flavor {
        JiraFlavor::Cloud => format!("{base}/rest/api/3"),
        JiraFlavor::DataCenter => format!("{base}/rest/api/2"),
    }
}

fn auth_header(flavor: JiraFlavor, email: &str, token: &str) -> String {
    match flavor {
        JiraFlavor::Cloud => {
            let encoded = base64::encode(format!("{email}:{token}").as_bytes());
            format!("Basic {encoded}")
        }
        JiraFlavor::DataCenter => format!("Bearer {token}"),
    }
}

/// Detects Jira issue keys (`[A-Z][A-Z0-9_]+-\d+`) whose project is in `known_projects`.
pub fn extract_keys(text: &str, known_projects: &HashSet<String>) -> Vec<String> {
    if known_projects.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut i = 0;
    while i < bytes.len() {
        let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if prev_ok && bytes[i].is_ascii_uppercase() {
            let start = i;
            let mut j = i + 1;
            while j < bytes.len()
                && (bytes[j].is_ascii_uppercase() || bytes[j].is_ascii_digit() || bytes[j] == b'_')
            {
                j += 1;
            }
            if j > start + 1 && bytes.get(j) == Some(&b'-') {
                let num_start = j + 1;
                let mut k = num_start;
                while k < bytes.len() && bytes[k].is_ascii_digit() {
                    k += 1;
                }
                let next_ok = k == bytes.len() || !bytes[k].is_ascii_alphanumeric();
                if k > num_start && next_ok {
                    let project = &text[start..j];
                    if known_projects.contains(project) {
                        let key = &text[start..k];
                        if seen.insert(key.to_string()) {
                            out.push(key.to_string());
                        }
                    }
                    i = k;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

fn sanitize_key(key: &str) -> String {
    let mut out = String::new();
    let mut sep = false;
    for ch in key.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            if sep && !out.is_empty() {
                out.push('-');
            }
            out.push(ch);
            sep = false;
        } else {
            sep = true;
        }
    }
    out
}

/// Branch name `<KEY>-<slug of summary>`.
pub fn branch_name(key: &str, summary: &str) -> String {
    let key = sanitize_key(key);
    let mut slug = String::new();
    let mut dash = false;
    for ch in summary.chars() {
        if ch.is_ascii_alphanumeric() {
            if dash && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(ch.to_ascii_lowercase());
            dash = false;
            if slug.len() >= 48 {
                break;
            }
        } else {
            dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    match (key.is_empty(), slug.is_empty()) {
        (true, true) => "issue".into(),
        (true, false) => slug.to_string(),
        (false, true) => key,
        (false, false) => format!("{key}-{slug}"),
    }
}

/// Builds a markdown brief for an agent chat or mission from a Jira issue.
pub fn issue_brief(issue: &JiraIssue) -> String {
    let mut out = format!("# {}: {}\n\n", issue.key, issue.summary);
    out.push_str(&format!("- **URL**: {}\n", issue.web_url));
    out.push_str(&format!("- **Status**: {}\n", issue.status));
    if !issue.issue_type.is_empty() {
        out.push_str(&format!("- **Type**: {}\n", issue.issue_type));
    }
    if let Some(priority) = &issue.priority {
        out.push_str(&format!("- **Priority**: {priority}\n"));
    }
    if let Some(assignee) = &issue.assignee {
        out.push_str(&format!("- **Assignee**: {assignee}\n"));
    }
    if !issue.description.trim().is_empty() {
        out.push_str("\n## Description\n\n");
        out.push_str(issue.description.trim());
        out.push('\n');
    }
    let recent: Vec<&JiraComment> = issue
        .comments
        .iter()
        .rev()
        .take(5)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if !recent.is_empty() {
        out.push_str("\n## Recent comments\n\n");
        for comment in recent {
            out.push_str(&format!(
                "**{}**:\n{}\n\n",
                comment.author,
                comment.body.trim()
            ));
        }
    }
    out.trim_end().to_string()
}
