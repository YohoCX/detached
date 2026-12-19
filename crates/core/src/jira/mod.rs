//! Jira integration: Cloud (REST v3, Basic, ADF), Data Center (REST v2, Bearer, wiki), and Agile REST.

pub mod markup;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use ureq::http::Request;

use crate::accounts::valid_base_url;
use crate::error::{Error, Result};
use crate::forge;
use crate::settings::Settings;
use crate::state::AppState;
use crate::types::VerifyResult;

pub const BLOCK: &str = "jira";
pub const DEFAULT_JQL: &str =
    "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC";
const FIELDS: &str = "summary,status,issuetype,priority,assignee,reporter,project,description,comment,updated,parent";
const AGILE_FIELDS: &str = "summary,status,issuetype,priority,assignee,reporter,project,description,comment,updated,parent,epic";
const KANBAN_JQL: &str = "statusCategory != Done OR updated >= -14d";
const AGILE_PAGE: u32 = 50;
const MAX_PAGES: u32 = 20;
const AVATAR_MAX_BYTES: u64 = 1 << 20;
pub(crate) const AVATAR_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
const AVATAR_TYPES: [(&str, &str); 5] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("svg", "image/svg+xml"),
];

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraBoardData {
    pub board: Option<JiraBoard>,
    pub columns: Vec<JiraBoardColumn>,
    pub sprint: Option<JiraSprint>,
    pub issues: Vec<JiraIssue>,
    pub fallback: bool,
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
    let base_url = input.base_url.trim().trim_end_matches('/').to_string();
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
    if let Some(token) = token {
        state.tokens.set(&account.id, token)?;
    }
    let saved = account.clone();
    state.change_block::<Config>(BLOCK, |cfg| {
        match cfg.accounts.iter_mut().find(|a| a.id == saved.id) {
            Some(a) => *a = saved.clone(),
            None => cfg.accounts.push(saved.clone()),
        }
    })?;
    Ok(account)
}

pub fn remove_account(state: &AppState, id: &str) -> Result<()> {
    state.tokens.delete(id)?;
    state.change_block::<Config>(BLOCK, |cfg| {
        cfg.accounts.retain(|a| a.id != id);
    })?;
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
            let encoded = STANDARD.encode(format!("{email}:{token}"));
            format!("Basic {encoded}")
        }
        JiraFlavor::DataCenter => format!("Bearer {token}"),
    }
}

struct Client {
    account: JiraAccount,
    base: String,
    auth: String,
}

impl Client {
    fn from_account(state: &AppState, account: JiraAccount) -> Result<Self> {
        let token = state.tokens.get(&account.id)?.ok_or_else(|| {
            let name = if account.label.is_empty() {
                account.base_url.as_str()
            } else {
                account.label.as_str()
            };
            Error::Other(format!("No token stored for Jira account {name}"))
        })?;
        let base = api_base(account.flavor, &account.base_url);
        let auth = auth_header(account.flavor, &account.email, &token);
        Ok(Self {
            account,
            base,
            auth,
        })
    }

    fn open(state: &AppState, account_id: Option<&str>) -> Result<Self> {
        let accounts = list_accounts(state);
        let account = match account_id {
            Some(id) => accounts
                .into_iter()
                .find(|a| a.id == id)
                .ok_or_else(|| Error::Other(format!("Unknown Jira account {id}")))?,
            None => accounts
                .into_iter()
                .next()
                .ok_or_else(|| Error::Other("No Jira account configured".into()))?,
        };
        Self::from_account(state, account)
    }

    fn agile_base(&self) -> String {
        format!(
            "{}/rest/agile/1.0",
            self.account.base_url.trim_end_matches('/')
        )
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value)> {
        self.call_at(&self.base, method, path, body)
    }

    fn agile_call(&self, path: &str) -> Result<(u16, Value)> {
        self.call_at(&self.agile_base(), "GET", path, None)
    }

    fn call_at(
        &self,
        base: &str,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value)> {
        let url = format!("{base}{path}");
        let mut req = Request::builder()
            .method(method)
            .uri(&url)
            .header("Authorization", &self.auth)
            .header("Accept", "application/json");
        let bytes = match body {
            Some(b) => {
                req = req.header("Content-Type", "application/json");
                serde_json::to_vec(b)?
            }
            None => vec![],
        };
        let req = req.body(bytes).map_err(|e| Error::Other(e.to_string()))?;
        let fail = |e: ureq::Error| Error::Other(format!("{url}: {e}"));
        let mut resp = forge::http::agent(false).run(req).map_err(fail)?;
        let status = resp.status().as_u16();
        let raw = resp.body_mut().read_to_vec().map_err(fail)?;
        let value: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        if (300..400).contains(&status) {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("?");
            return Err(Error::Other(format!(
                "{status} redirect to {loc} not followed"
            )));
        }
        Ok((status, value))
    }

    fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let (status, value) = self.call(method, path, body)?;
        if status >= 400 {
            return Err(jira_error(status, &value));
        }
        Ok(value)
    }

    fn get(&self, path: &str) -> Result<Value> {
        self.send("GET", path, None)
    }

    fn is_cloud(&self) -> bool {
        self.account.flavor == JiraFlavor::Cloud
    }

    fn get_avatar(&self, url: &str) -> Result<JiraAvatar> {
        let mut current = url.to_string();
        let agent = forge::http::agent(false);
        for _ in 0..4 {
            if !allowed_avatar_url(&current) {
                return Err(Error::Other("Invalid Jira avatar URL".into()));
            }
            let mut req = Request::builder()
                .method("GET")
                .uri(&current)
                .header("Accept", "image/*");
            if under_base(&current, &self.account.base_url) {
                req = req.header("Authorization", &self.auth);
            }
            let req = req
                .body(Vec::<u8>::new())
                .map_err(|e| Error::Other(e.to_string()))?;
            let fail = |e: ureq::Error| Error::Other(format!("{current}: {e}"));
            let mut resp = agent.run(req).map_err(fail)?;
            let status = resp.status().as_u16();
            if (300..400).contains(&status) {
                let Some(loc) = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|loc| resolve_url(&current, loc))
                else {
                    return Err(Error::Other(format!("{status} invalid avatar redirect")));
                };
                current = loc;
                continue;
            }
            if status >= 400 {
                return Err(Error::Other(format!("avatar fetch failed ({status})")));
            }
            let header_mime = resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .and_then(|ct| ct.split(';').next())
                .map(|m| m.trim().to_ascii_lowercase());
            let bytes = resp
                .body_mut()
                .with_config()
                .limit(AVATAR_MAX_BYTES)
                .read_to_vec()
                .map_err(fail)?;
            if bytes.is_empty() {
                return Err(Error::Other("Empty avatar response".into()));
            }
            let mime = sniff_image_mime(&bytes)
                .or_else(|| header_mime.as_deref().and_then(canonical_avatar_mime))
                .ok_or_else(|| Error::Other("Unsupported avatar image format".into()))?;
            return Ok(JiraAvatar {
                mime: mime.to_string(),
                bytes,
            });
        }
        Err(Error::Other("Too many avatar redirects".into()))
    }
}

fn jira_error(status: u16, v: &Value) -> Error {
    let mut parts: Vec<String> = v["errorMessages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.as_str().map(String::from))
        .collect();
    if let Some(obj) = v["errors"].as_object() {
        for (k, val) in obj {
            if let Some(msg) = val.as_str() {
                parts.push(format!("{k}: {msg}"));
            }
        }
    }
    if parts.is_empty()
        && let Some(msg) = v["message"].as_str()
    {
        parts.push(msg.into());
    }
    let msg = if parts.is_empty() {
        "request failed".into()
    } else {
        parts.join("; ")
    };
    Error::Other(format!("{status} {msg}"))
}

pub fn verify_account(state: &AppState, id: &str) -> Result<VerifyResult> {
    let account = list_accounts(state)
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| Error::Other(format!("unknown Jira account {id}")))?;
    let Some(token) = state.tokens.get(id)? else {
        return Ok(VerifyResult::Failed {
            status: None,
            error: "no token stored".into(),
        });
    };
    let client = Client {
        base: api_base(account.flavor, &account.base_url),
        auth: auth_header(account.flavor, &account.email, &token),
        account,
    };
    Ok(match client.call("GET", "/myself", None) {
        Ok((status, v)) if (200..300).contains(&status) => match parse_user(&v) {
            Some(u) => VerifyResult::Ok { user: u.name },
            None => VerifyResult::Failed {
                status: Some(status),
                error: "no user name in the response".into(),
            },
        },
        Ok((status, v)) => VerifyResult::Failed {
            status: Some(status),
            error: jira_error(status, &v).to_string(),
        },
        Err(e) => VerifyResult::Failed {
            status: None,
            error: e.to_string(),
        },
    })
}

pub fn myself(state: &AppState, account_id: Option<&str>) -> Result<JiraUser> {
    let client = Client::open(state, account_id)?;
    let v = client.get("/myself")?;
    parse_user(&v).ok_or_else(|| Error::Other("Invalid Jira user response".into()))
}

pub fn projects(state: &AppState, account_id: Option<&str>) -> Result<Vec<JiraProject>> {
    let client = Client::open(state, account_id)?;
    let v = client.get("/project")?;
    let arr = v
        .as_array()
        .or_else(|| v["values"].as_array())
        .into_iter()
        .flatten();
    let mut out = Vec::new();
    for item in arr {
        if let Some(key) = item["key"].as_str() {
            out.push(JiraProject {
                key: key.to_string(),
                name: item["name"].as_str().unwrap_or(key).to_string(),
            });
        }
    }
    Ok(out)
}

/// Maps known project keys to their owning account id across all configured Jira accounts.
pub fn all_known_projects(state: &AppState) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for account in list_accounts(state) {
        if let Ok(list) = projects(state, Some(&account.id)) {
            for p in list {
                map.entry(p.key).or_insert_with(|| account.id.clone());
            }
        }
    }
    Ok(map)
}

/// Lists projects across all configured Jira accounts, deduplicated by key.
pub fn all_projects(state: &AppState) -> Result<Vec<JiraProject>> {
    let accounts = list_accounts(state);
    if accounts.is_empty() {
        return Err(Error::Other("No Jira account configured".into()));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut last_err = None;
    for account in accounts {
        match projects(state, Some(&account.id)) {
            Ok(list) => {
                for p in list {
                    if seen.insert(p.key.clone()) {
                        out.push(p);
                    }
                }
            }
            Err(e) => last_err = Some(e),
        }
    }
    if out.is_empty()
        && let Some(err) = last_err
    {
        return Err(err);
    }
    Ok(out)
}

pub fn search(
    state: &AppState,
    account_id: Option<&str>,
    jql: &str,
    start_at: u32,
    max_results: u32,
    page_token: Option<&str>,
) -> Result<JiraSearchPage> {
    let client = Client::open(state, account_id)?;
    let jql = if jql.trim().is_empty() {
        DEFAULT_JQL
    } else {
        jql.trim()
    };
    let max_results = max_results.clamp(1, 100);
    let enc_jql = forge::enc(jql);
    let v = if let Some(tok) = page_token.filter(|t| !t.is_empty())
        && client.is_cloud()
    {
        client.get(&format!(
            "/search/jql?jql={enc_jql}&maxResults={max_results}&fields={FIELDS}&nextPageToken={}",
            forge::enc(tok)
        ))?
    } else {
        let query =
            format!("jql={enc_jql}&startAt={start_at}&maxResults={max_results}&fields={FIELDS}");
        let (status, v) = client.call("GET", &format!("/search?{query}"), None)?;
        if status == 410 && client.is_cloud() {
            client.get(&format!(
                "/search/jql?jql={enc_jql}&maxResults={max_results}&fields={FIELDS}"
            ))?
        } else if status >= 400 {
            return Err(jira_error(status, &v));
        } else {
            v
        }
    };
    let issues = v["issues"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| parse_issue(&client, item))
        .collect::<Vec<_>>();
    let total = v["total"].as_u64().map(|t| t as u32);
    let next_page_token = v["nextPageToken"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from);
    Ok(JiraSearchPage {
        issues,
        total,
        start_at: v["startAt"].as_u64().unwrap_or(start_at as u64) as u32,
        max_results: v["maxResults"].as_u64().unwrap_or(max_results as u64) as u32,
        next_page_token,
    })
}

fn for_issue<T>(
    state: &AppState,
    account_id: Option<&str>,
    call: impl Fn(&Client) -> Result<(u16, Value)>,
    parse: impl Fn(&Client, Value) -> Result<T>,
) -> Result<T> {
    if let Some(id) = account_id {
        let client = Client::open(state, Some(id))?;
        let (status, value) = call(&client)?;
        if status >= 400 {
            return Err(jira_error(status, &value));
        }
        return parse(&client, value);
    }
    let accounts = list_accounts(state);
    if accounts.is_empty() {
        return Err(Error::Other("No Jira account configured".into()));
    }
    let mut last_err = None;
    for account in accounts {
        let client = match Client::from_account(state, account) {
            Ok(c) => c,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        match call(&client) {
            Ok((status, value)) if status < 400 => return parse(&client, value),
            Ok((404, value)) => last_err = Some(jira_error(404, &value)),
            Ok((status, value)) => return Err(jira_error(status, &value)),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| Error::Other("No Jira account configured".into())))
}

pub fn get_issue(state: &AppState, account_id: Option<&str>, key: &str) -> Result<JiraIssue> {
    let path = format!("/issue/{}?expand=names,schema", forge::enc(key));
    for_issue(
        state,
        account_id,
        |client| client.call("GET", &path, None),
        |client, v| {
            parse_issue(client, &v).ok_or_else(|| Error::Other(format!("Invalid Jira issue {key}")))
        },
    )
}

/// Fetches a Jira user avatar through the account's auth, caching bytes under `state.cache_dir`.
pub fn fetch_avatar(state: &AppState, account_id: Option<&str>, url: &str) -> Result<JiraAvatar> {
    let url = url.trim();
    if !allowed_avatar_url(url) {
        return Err(Error::Other("Invalid Jira avatar URL".into()));
    }
    let client = Client::open(state, account_id)?;
    let dir = state.cache_dir.join("jira-avatars");
    let key = avatar_cache_key(&client.account.id, url);
    if let Some(cached) = read_cached_avatar(&dir, &key) {
        return Ok(cached);
    }
    let avatar = client.get_avatar(url)?;
    write_cached_avatar(&dir, &key, &avatar);
    Ok(avatar)
}

pub fn transitions(
    state: &AppState,
    account_id: Option<&str>,
    key: &str,
) -> Result<Vec<JiraTransition>> {
    let path = format!("/issue/{}/transitions", forge::enc(key));
    for_issue(
        state,
        account_id,
        |client| client.call("GET", &path, None),
        |_, v| {
            let mut out = Vec::new();
            for item in v["transitions"].as_array().into_iter().flatten() {
                let Some(id) = item["id"].as_str() else {
                    continue;
                };
                let name = item["name"].as_str().unwrap_or(id).to_string();
                let to = &item["to"];
                let to_status = to["name"].as_str().unwrap_or(&name).to_string();
                let to_status_id = json_id(&to["id"]).unwrap_or_default();
                let to_category = parse_category(&to["statusCategory"]);
                out.push(JiraTransition {
                    id: id.to_string(),
                    name,
                    to_status,
                    to_status_id,
                    to_category,
                });
            }
            Ok(out)
        },
    )
}

pub fn transition_issue(
    state: &AppState,
    account_id: Option<&str>,
    key: &str,
    transition_id: &str,
) -> Result<()> {
    let path = format!("/issue/{}/transitions", forge::enc(key));
    let body = json!({ "transition": { "id": transition_id } });
    for_issue(
        state,
        account_id,
        |client| client.call("POST", &path, Some(&body)),
        |_, _| Ok(()),
    )
}

/// Matches a transition by id, transition name, or target status name (case-insensitive).
pub fn resolve_transition<'a>(list: &'a [JiraTransition], to: &str) -> Result<&'a JiraTransition> {
    let want = to.trim();
    if list.is_empty() {
        return Err(Error::Other(
            "No transitions are available for this issue".into(),
        ));
    }
    let describe = || {
        list.iter()
            .map(|t| {
                if t.name.eq_ignore_ascii_case(&t.to_status) {
                    format!("{} (id {})", t.name, t.id)
                } else {
                    format!("{} -> {} (id {})", t.name, t.to_status, t.id)
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    if !want.is_empty() {
        for matches in [
            list.iter().filter(|t| t.id == want).collect::<Vec<_>>(),
            list.iter()
                .filter(|t| t.name.eq_ignore_ascii_case(want))
                .collect::<Vec<_>>(),
            list.iter()
                .filter(|t| t.to_status.eq_ignore_ascii_case(want))
                .collect::<Vec<_>>(),
        ] {
            match matches.as_slice() {
                [one] => return Ok(one),
                [_, _, ..] => {
                    return Err(Error::Other(format!(
                        "Ambiguous transition {want:?}. Allowed transitions: {}",
                        describe()
                    )));
                }
                [] => {}
            }
        }
    }
    Err(Error::Other(format!(
        "Unknown transition {want:?}. Allowed transitions: {}",
        describe()
    )))
}

pub fn transition_issue_to(
    state: &AppState,
    account_id: Option<&str>,
    key: &str,
    to: &str,
) -> Result<JiraTransition> {
    let list = transitions(state, account_id, key)?;
    let chosen = resolve_transition(&list, to)?.clone();
    transition_issue(state, account_id, key, &chosen.id)?;
    Ok(chosen)
}

pub fn add_comment(
    state: &AppState,
    account_id: Option<&str>,
    key: &str,
    markdown: &str,
) -> Result<()> {
    add_comment_id(state, account_id, key, markdown).map(|_| ())
}

pub(crate) fn add_comment_id(
    state: &AppState,
    account_id: Option<&str>,
    key: &str,
    markdown: &str,
) -> Result<String> {
    if markdown.trim().is_empty() {
        return Err(Error::Other("Comment body cannot be empty".into()));
    }
    let path = format!("/issue/{}/comment", forge::enc(key));
    for_issue(
        state,
        account_id,
        |client| {
            let body = json!({ "body": markup::encode(markdown, client.is_cloud()) });
            client.call("POST", &path, Some(&body))
        },
        |_, v| Ok(json_id(&v["id"]).unwrap_or_default()),
    )
}

pub fn assign(
    state: &AppState,
    account_id: Option<&str>,
    key: &str,
    assignee: Assignee,
) -> Result<()> {
    let path = format!("/issue/{}/assignee", forge::enc(key));
    for_issue(
        state,
        account_id,
        |client| {
            let body = match (client.is_cloud(), assignee) {
                (true, Assignee::None) => json!({ "accountId": Value::Null }),
                (false, Assignee::None) => json!({ "name": Value::Null }),
                (true, Assignee::Me) => {
                    let me = client.get("/myself")?;
                    let id = me["accountId"].as_str().ok_or_else(|| {
                        Error::Other("Jira Cloud /myself response missing accountId".into())
                    })?;
                    json!({ "accountId": id })
                }
                (false, Assignee::Me) => {
                    let me = client.get("/myself")?;
                    let name = me["name"]
                        .as_str()
                        .or_else(|| me["key"].as_str())
                        .ok_or_else(|| {
                            Error::Other("Jira Data Center /myself response missing name".into())
                        })?;
                    json!({ "name": name })
                }
            };
            client.call("PUT", &path, Some(&body))
        },
        |_, _| Ok(()),
    )
}

pub fn issue_types(
    state: &AppState,
    account_id: Option<&str>,
    project: &str,
) -> Result<Vec<String>> {
    let project = project.trim();
    if project.is_empty() {
        return Err(Error::Other("Project key cannot be empty".into()));
    }
    let enc = forge::enc(project);
    let primary = format!("/issue/createmeta/{enc}/issuetypes");
    let legacy = format!("/issue/createmeta?projectKeys={enc}");
    for_issue(
        state,
        account_id,
        |client| {
            let (status, value) = client.call("GET", &primary, None)?;
            if status == 404 && !client.is_cloud() {
                let (st, v) = client.call("GET", &legacy, None)?;
                if st < 400
                    && v["projects"]
                        .as_array()
                        .is_none_or(|items| items.is_empty())
                {
                    return Ok((
                        404,
                        json!({ "errorMessages": [format!("Project {project} does not exist")] }),
                    ));
                }
                return Ok((st, v));
            }
            Ok((status, value))
        },
        |_, v| {
            let items = v["issueTypes"]
                .as_array()
                .or_else(|| v["values"].as_array())
                .or_else(|| v["projects"][0]["issuetypes"].as_array())
                .into_iter()
                .flatten();
            let mut out = Vec::new();
            for item in items {
                if item["subtask"].as_bool() == Some(true) {
                    continue;
                }
                if let Some(name) = item["name"].as_str()
                    && !out.iter().any(|existing: &String| existing == name)
                {
                    out.push(name.to_string());
                }
            }
            Ok(out)
        },
    )
}

pub fn create_issue(
    state: &AppState,
    account_id: Option<&str>,
    project: &str,
    issue_type: &str,
    summary: &str,
    description: &str,
) -> Result<String> {
    let project = project.trim();
    let issue_type = issue_type.trim();
    let summary = summary.trim();
    if project.is_empty() || issue_type.is_empty() || summary.is_empty() {
        return Err(Error::Other(
            "Project, issue type, and summary are required".into(),
        ));
    }
    let resolved_id = match account_id {
        Some(id) => Some(id.to_string()),
        None if list_accounts(state).len() > 1 => all_known_projects(state)?
            .into_iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(project))
            .map(|(_, id)| id),
        None => None,
    };
    let client = Client::open(state, resolved_id.as_deref())?;
    let mut fields = json!({
        "project": { "key": project },
        "issuetype": { "name": issue_type },
        "summary": summary,
    });
    if !description.trim().is_empty() {
        fields["description"] = markup::encode(description, client.is_cloud());
    }
    let v = client.send("POST", "/issue", Some(&json!({ "fields": fields })))?;
    v["key"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| Error::Other("Invalid Jira create issue response".into()))
}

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

pub fn board_columns(
    state: &AppState,
    account_id: Option<&str>,
    board_id: u64,
) -> Result<Vec<JiraBoardColumn>> {
    let client = Client::open(state, account_id)?;
    let (status, v) = client.agile_call(&format!("/board/{board_id}/configuration"))?;
    if status >= 400 {
        return Err(jira_error(status, &v));
    }
    Ok(parse_board_columns(&v))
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
            let Some(first) = sv["values"].as_array().and_then(|a| a.first()) else {
                return Ok(JiraBoardIssues {
                    sprint: None,
                    issues: Vec::new(),
                });
            };
            let Some(sprint_id) = first["id"].as_u64() else {
                return Ok(JiraBoardIssues {
                    sprint: None,
                    issues: Vec::new(),
                });
            };
            let sprint = JiraSprint {
                id: sprint_id,
                name: first["name"].as_str().unwrap_or_default().to_string(),
                start_date: first["startDate"].as_str().map(String::from),
                end_date: first["endDate"].as_str().map(String::from),
            };
            let issues = paginate_agile_issues(
                &client,
                &format!("/sprint/{sprint_id}/issue?fields={AGILE_FIELDS}"),
            )?;
            Ok(JiraBoardIssues {
                sprint: Some(sprint),
                issues,
            })
        }
        JiraBoardType::Kanban => {
            let jql = forge::enc(KANBAN_JQL);
            let issues = paginate_agile_issues(
                &client,
                &format!("/board/{}/issue?jql={jql}&fields={AGILE_FIELDS}", board.id),
            )?;
            Ok(JiraBoardIssues {
                sprint: None,
                issues,
            })
        }
    }
}

fn paginate_agile_issues(client: &Client, base_path: &str) -> Result<Vec<JiraIssue>> {
    let mut out = Vec::new();
    let mut start_at = 0u32;
    for _ in 0..MAX_PAGES {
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
        start_at = next_start;
    }
    Ok(out)
}

pub fn fallback_board(
    state: &AppState,
    account_id: Option<&str>,
    jql: &str,
) -> Result<JiraBoardData> {
    let mut issues = Vec::new();
    let mut start_at = 0u32;
    let mut token: Option<String> = None;
    for _ in 0..4 {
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
        if let Some(next_tok) = page.next_page_token {
            token = Some(next_tok);
            start_at = start_at.saturating_add(count);
        } else if page
            .total
            .is_some_and(|total| start_at.saturating_add(count) < total)
        {
            start_at = start_at.saturating_add(count);
        } else {
            break;
        }
    }
    Ok(JiraBoardData {
        board: None,
        columns: fallback_columns(),
        sprint: None,
        issues,
        fallback: true,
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

fn json_id(v: &Value) -> Option<String> {
    v.as_str()
        .map(String::from)
        .or_else(|| v.as_u64().map(|n| n.to_string()))
}

fn parse_user(v: &Value) -> Option<JiraUser> {
    let name = v["displayName"]
        .as_str()
        .or_else(|| v["emailAddress"].as_str())
        .or_else(|| v["name"].as_str())
        .or_else(|| v["accountId"].as_str())?;
    Some(JiraUser {
        name: name.to_string(),
        email: v["emailAddress"].as_str().map(String::from),
    })
}

fn parse_category(v: &Value) -> StatusCategory {
    match v["key"].as_str().unwrap_or_default() {
        "new" => StatusCategory::Todo,
        "indeterminate" => StatusCategory::InProgress,
        "done" => StatusCategory::Done,
        _ => StatusCategory::Unknown,
    }
}

fn parse_issue(client: &Client, v: &Value) -> Option<JiraIssue> {
    let key = v["key"].as_str()?.to_string();
    let f = &v["fields"];
    let summary = f["summary"].as_str().unwrap_or_default().to_string();
    let status = f["status"]["name"].as_str().unwrap_or_default().to_string();
    let status_id = json_id(&f["status"]["id"]).unwrap_or_default();
    let status_category = parse_category(&f["status"]["statusCategory"]);
    let issue_type = f["issuetype"]["name"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let priority = f["priority"]["name"].as_str().map(String::from);
    let assignee = parse_person(client, &f["assignee"]);
    let reporter =
        parse_person(client, &f["reporter"]).or_else(|| parse_person(client, &f["creator"]));
    let user_fields = parse_user_fields(client, v);
    let project = f["project"]["key"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| key.split('-').next().unwrap_or_default().to_string());
    let parent_key = f["parent"]["key"]
        .as_str()
        .or_else(|| f["epic"]["key"].as_str())
        .map(String::from);
    let description = markup::render(&f["description"], client.is_cloud());
    let comments = f["comment"]["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let author = parse_person(client, &c["author"]);
            JiraComment {
                id: c["id"].as_str().unwrap_or_default().to_string(),
                author: author.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
                author_avatar_url: author.and_then(|a| a.avatar_url),
                body: markup::render(&c["body"], client.is_cloud()),
                created: forge::opt_time(&c["created"]).unwrap_or(0),
            }
        })
        .collect();
    let web_url = format!("{}/browse/{key}", client.account.base_url);
    let updated = forge::opt_time(&f["updated"]).unwrap_or(0);
    Some(JiraIssue {
        key,
        summary,
        status,
        status_id,
        status_category,
        issue_type,
        priority,
        assignee: assignee.as_ref().map(|p| p.name.clone()),
        assignee_avatar_url: assignee.and_then(|p| p.avatar_url),
        reporter: reporter.as_ref().map(|p| p.name.clone()),
        reporter_avatar_url: reporter.and_then(|p| p.avatar_url),
        user_fields,
        project,
        parent_key,
        description,
        comments,
        web_url,
        updated,
    })
}

fn parse_person(client: &Client, v: &Value) -> Option<JiraPerson> {
    let name = v["displayName"]
        .as_str()
        .or_else(|| v["name"].as_str())
        .or_else(|| v["emailAddress"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(JiraPerson {
        name: name.to_string(),
        avatar_url: parse_avatar_url(client, v),
    })
}

fn parse_avatar_url(client: &Client, v: &Value) -> Option<String> {
    let urls = v["avatarUrls"].as_object()?;
    let raw = ["48x48", "32x32", "24x24", "16x16"]
        .into_iter()
        .find_map(|k| urls.get(k).and_then(Value::as_str))
        .or_else(|| urls.values().find_map(Value::as_str))?;
    resolve_url(&client.account.base_url, raw)
}

fn is_user_schema(s: &Value) -> bool {
    s["type"].as_str() == Some("user")
        || (s["type"].as_str() == Some("array") && s["items"].as_str() == Some("user"))
}

fn looks_like_user(v: &Value) -> bool {
    v.as_object().is_some_and(|o| {
        o.get("displayName").and_then(Value::as_str).is_some()
            && (o.get("avatarUrls").and_then(Value::as_object).is_some()
                || o.get("accountId").and_then(Value::as_str).is_some()
                || o.get("emailAddress").and_then(Value::as_str).is_some()
                || o.get("active").and_then(Value::as_bool).is_some())
    })
}

fn parse_user_fields(client: &Client, v: &Value) -> Vec<JiraUserField> {
    let Some(fields) = v["fields"].as_object() else {
        return Vec::new();
    };
    let names = v["names"].as_object();
    let schema = v["schema"].as_object();
    let mut out = Vec::new();
    for (id, val) in fields {
        if !id.starts_with("customfield_") || val.is_null() {
            continue;
        }
        let is_user = match schema.and_then(|m| m.get(id)) {
            Some(s) => is_user_schema(s),
            None => {
                looks_like_user(val)
                    || val
                        .as_array()
                        .is_some_and(|a| !a.is_empty() && a.iter().all(looks_like_user))
            }
        };
        if !is_user {
            continue;
        }
        let users: Vec<JiraPerson> = match val.as_array() {
            Some(arr) => arr.iter().filter_map(|u| parse_person(client, u)).collect(),
            None => parse_person(client, val).into_iter().collect(),
        };
        if users.is_empty() {
            continue;
        }
        let name = names
            .and_then(|m| m.get(id))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_string();
        out.push(JiraUserField { name, users });
    }
    out.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

fn url_origin(url: &str) -> Option<(String, String, Option<u16>)> {
    let uri: ureq::http::Uri = url.parse().ok()?;
    let scheme = uri.scheme_str()?.to_ascii_lowercase();
    let host = uri.host()?.to_ascii_lowercase();
    let port = uri.port_u16().or(match scheme.as_str() {
        "https" => Some(443),
        "http" => Some(80),
        _ => None,
    });
    Some((scheme, host, port))
}

/// Whether `url` is on `base`'s origin and under its path: only there may Jira's credentials go.
fn under_base(url: &str, base: &str) -> bool {
    let path = |u: &str| {
        let uri: ureq::http::Uri = u.parse().ok()?;
        Some(uri.path().trim_end_matches('/').to_string())
    };
    let (Some(p), Some(b)) = (path(url), path(base)) else {
        return false;
    };
    url_origin(url).is_some_and(|o| url_origin(base) == Some(o))
        && !(p.split('/')).any(|s| {
            // Tomcat resolves `..;x` and path parameters, so neither may pass for a plain name.
            let s = s.to_ascii_lowercase();
            s.starts_with("..") || s.contains(';') || s.contains("%2e") || s.contains("%3b")
        })
        && (p == b || p.starts_with(&format!("{b}/")))
}

fn allowed_avatar_url(url: &str) -> bool {
    let Some((scheme, host, _)) = url_origin(url) else {
        return false;
    };
    if scheme == "https" {
        return true;
    }
    cfg!(any(test, feature = "e2e"))
        && scheme == "http"
        && matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
}

fn resolve_url(base: &str, target: &str) -> Option<String> {
    let target = target.trim();
    if target.starts_with("https://") || target.starts_with("http://") {
        return Some(target.to_string());
    }
    if !target.starts_with('/') {
        return None;
    }
    let uri: ureq::http::Uri = base.parse().ok()?;
    let scheme = uri.scheme_str()?;
    if target.starts_with("//") {
        return Some(format!("{scheme}:{target}"));
    }
    let auth = uri.authority()?.as_str();
    Some(format!("{scheme}://{auth}{target}"))
}

fn canonical_avatar_mime(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/webp" => Some("image/webp"),
        "image/gif" => Some("image/gif"),
        "image/svg+xml" => Some("image/svg+xml"),
        _ => None,
    }
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if looks_like_svg(bytes) {
        Some("image/svg+xml")
    } else {
        None
    }
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let text = match std::str::from_utf8(head) {
        Ok(t) => t,
        Err(e) if e.error_len().is_none() => {
            std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or("")
        }
        Err(_) => return false,
    };
    let mut s = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(rest) = s.strip_prefix("<?") {
            let Some((_, after)) = rest.split_once("?>") else {
                return false;
            };
            s = after.trim_start();
        } else if let Some(rest) = s.strip_prefix("<!--") {
            let Some((_, after)) = rest.split_once("-->") else {
                return false;
            };
            s = after.trim_start();
        } else if s
            .as_bytes()
            .get(..9)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"<!doctype"))
        {
            let Some((doctype, after)) = s[9..].split_once('>') else {
                return false;
            };
            let kind = doctype.trim_start();
            if !kind
                .as_bytes()
                .get(..3)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"svg"))
                || kind
                    .as_bytes()
                    .get(3)
                    .is_some_and(|b| !b.is_ascii_whitespace())
            {
                return false;
            }
            s = after.trim_start();
        } else {
            break;
        }
    }
    s.as_bytes()
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"<svg"))
        && s.as_bytes()
            .get(4)
            .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
}

fn avatar_cache_key(account_id: &str, url: &str) -> String {
    let mut h = Sha256::new();
    h.update(account_id.as_bytes());
    h.update(b"\0");
    h.update(url.as_bytes());
    hex::encode(h.finalize())
}

fn read_cached_avatar(dir: &Path, key: &str) -> Option<JiraAvatar> {
    let now = SystemTime::now();
    for (ext, mime) in AVATAR_TYPES {
        let path = dir.join(format!("{key}.{ext}"));
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > AVATAR_TTL)
        {
            continue;
        }
        if let Ok(bytes) = fs::read(&path)
            && !bytes.is_empty()
        {
            return Some(JiraAvatar {
                mime: mime.to_string(),
                bytes,
            });
        }
    }
    None
}

fn write_cached_avatar(dir: &Path, key: &str, avatar: &JiraAvatar) {
    let Some((ext, _)) = AVATAR_TYPES.iter().find(|(_, m)| *m == avatar.mime) else {
        return;
    };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let dest = dir.join(format!("{key}.{ext}"));
    let _ = crate::store::atomic(&dest, &avatar.bytes);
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

/// Branch name `<KEY>-<slug of summary>`.
pub fn branch_name(key: &str, summary: &str) -> String {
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
    if slug.is_empty() {
        key.to_string()
    } else {
        format!("{key}-{slug}")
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
