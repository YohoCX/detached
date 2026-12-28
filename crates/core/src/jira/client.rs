use serde_json::Value;
use ureq::http::Request;

use super::avatar::resolve_url;
use super::{
    JiraAccount, JiraComment, JiraFlavor, JiraIssue, JiraPerson, JiraUser, JiraUserField,
    StatusCategory, api_base, auth_header, list_accounts, markup,
};
use crate::error::{Error, Result, unread};
use crate::forge;
use crate::state::AppState;

pub(super) struct Client {
    pub(super) account: JiraAccount,
    pub(super) base: String,
    pub(super) auth: String,
}

impl Client {
    pub(super) fn from_account(state: &AppState, account: JiraAccount) -> Result<Self> {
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

    pub(super) fn open(state: &AppState, account_id: Option<&str>) -> Result<Self> {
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

    pub(super) fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value)> {
        self.call_at(&self.base, method, path, body)
    }

    pub(super) fn agile_call(&self, path: &str) -> Result<(u16, Value)> {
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
        let fail = |e: ureq::Error| unread(&url, &e);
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

    pub(super) fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let (status, value) = self.call(method, path, body)?;
        if status >= 400 {
            return Err(jira_error(status, &value));
        }
        Ok(value)
    }

    pub(super) fn get(&self, path: &str) -> Result<Value> {
        self.send("GET", path, None)
    }

    pub(super) fn is_cloud(&self) -> bool {
        self.account.flavor == JiraFlavor::Cloud
    }
}

pub(super) fn jira_error(status: u16, v: &Value) -> Error {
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

pub(super) fn for_issue<T>(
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
            Ok((status @ (401 | 403 | 404), value)) => last_err = Some(jira_error(status, &value)),
            Ok((status, value)) => return Err(jira_error(status, &value)),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| Error::Other("No Jira account configured".into())))
}

pub(super) fn json_id(v: &Value) -> Option<String> {
    v.as_str()
        .map(String::from)
        .or_else(|| v.as_u64().map(|n| n.to_string()))
}

pub(super) fn parse_user(v: &Value) -> Option<JiraUser> {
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

pub(super) fn parse_category(v: &Value) -> StatusCategory {
    match v["key"].as_str().unwrap_or_default() {
        "new" => StatusCategory::Todo,
        "indeterminate" => StatusCategory::InProgress,
        "done" => StatusCategory::Done,
        _ => StatusCategory::Unknown,
    }
}

pub(super) fn parse_issue(client: &Client, v: &Value) -> Option<JiraIssue> {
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
