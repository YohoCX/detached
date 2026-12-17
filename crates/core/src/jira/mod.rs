//! Jira integration: Cloud (Basic auth, REST v3, ADF) and Data Center/Server (Bearer, REST v2, wiki).

pub mod markup;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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
const FIELDS: &str =
    "summary,status,issuetype,priority,assignee,reporter,project,description,comment,updated";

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
pub struct JiraComment {
    pub id: String,
    pub author: String,
    /// Markdown.
    pub body: String,
    /// Unix seconds.
    pub created: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraIssue {
    pub key: String,
    pub summary: String,
    pub status: String,
    pub status_category: StatusCategory,
    pub issue_type: String,
    pub priority: Option<String>,
    pub assignee: Option<String>,
    pub reporter: Option<String>,
    pub project: String,
    /// Markdown.
    pub description: String,
    pub comments: Vec<JiraComment>,
    pub web_url: String,
    /// Unix seconds.
    pub updated: i64,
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
    pub to_category: StatusCategory,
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

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value)> {
        let url = format!("{}{path}", self.base);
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
    let path = format!("/issue/{}?fields={FIELDS}", forge::enc(key));
    for_issue(
        state,
        account_id,
        |client| client.call("GET", &path, None),
        |client, v| {
            parse_issue(client, &v).ok_or_else(|| Error::Other(format!("Invalid Jira issue {key}")))
        },
    )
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
                let to_category = parse_category(&to["statusCategory"]);
                out.push(JiraTransition {
                    id: id.to_string(),
                    name,
                    to_status,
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
        |_, _| Ok(()),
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
    let status_category = parse_category(&f["status"]["statusCategory"]);
    let issue_type = f["issuetype"]["name"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let priority = f["priority"]["name"].as_str().map(String::from);
    let assignee = f["assignee"]["displayName"]
        .as_str()
        .or_else(|| f["assignee"]["name"].as_str())
        .map(String::from);
    let reporter = f["reporter"]["displayName"]
        .as_str()
        .or_else(|| f["reporter"]["name"].as_str())
        .map(String::from);
    let project = f["project"]["key"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| key.split('-').next().unwrap_or_default().to_string());
    let description = markup::render(&f["description"], client.is_cloud());
    let comments = f["comment"]["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| JiraComment {
            id: c["id"].as_str().unwrap_or_default().to_string(),
            author: c["author"]["displayName"]
                .as_str()
                .or_else(|| c["author"]["name"].as_str())
                .unwrap_or_default()
                .to_string(),
            body: markup::render(&c["body"], client.is_cloud()),
            created: forge::opt_time(&c["created"]).unwrap_or(0),
        })
        .collect();
    let web_url = format!("{}/browse/{key}", client.account.base_url);
    let updated = forge::opt_time(&f["updated"]).unwrap_or(0);
    Some(JiraIssue {
        key,
        summary,
        status,
        status_category,
        issue_type,
        priority,
        assignee,
        reporter,
        project,
        description,
        comments,
        web_url,
        updated,
    })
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
