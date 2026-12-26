use std::collections::{BTreeMap, HashSet};

use serde_json::{Value, json};

use super::client::{
    Client, for_issue, jira_error, json_id, parse_category, parse_issue, parse_user,
};
use super::{
    Assignee, DEFAULT_JQL, JiraAccount, JiraIssue, JiraProject, JiraSearchPage, JiraTransition,
    JiraUser, api_base, auth_header, list_accounts, markup,
};
use crate::error::{Error, Result};
use crate::forge;
use crate::said::{Denied, NO_TOKEN};
use crate::state::AppState;
use crate::types::VerifyResult;

const FIELDS: &str = "summary,status,issuetype,priority,assignee,reporter,project,description,comment,updated,parent";

pub fn verify_account(state: &AppState, id: &str) -> Result<VerifyResult> {
    let account = list_accounts(state)
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| Error::Other(format!("unknown Jira account {id}")))?;
    let Some(token) = state.tokens.get(id)? else {
        return Ok(VerifyResult::Failed {
            status: None,
            error: Denied::NoToken(NO_TOKEN.into()),
        });
    };
    Ok(check(account, &token))
}

/// Who `token` signs in as.
pub(super) fn check(account: JiraAccount, token: &str) -> VerifyResult {
    let client = Client {
        base: api_base(account.flavor, &account.base_url),
        auth: auth_header(account.flavor, &account.email, token),
        account,
    };
    match client.call("GET", "/myself", None) {
        Ok((status, v)) if (200..300).contains(&status) => match parse_user(&v) {
            Some(u) => VerifyResult::Ok { user: u.name },
            None => VerifyResult::Failed {
                status: Some(status),
                error: "no user name in the response".into(),
            },
        },
        Ok((status, v)) => VerifyResult::Failed {
            status: Some(status),
            error: jira_error(status, &v).to_string().into(),
        },
        Err(e) => VerifyResult::Failed {
            status: None,
            error: e.to_string().into(),
        },
    }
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
