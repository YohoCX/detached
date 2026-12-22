//! The read tool's executor: a query of the subset, checked against the SDL and run over a snapshot.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

use detached_core::council::tree;
use detached_core::docs::{Doc, Section};
use detached_core::env::Env;
use detached_core::playbooks;
use detached_core::processes::{Agents, gate};
use detached_core::skills::{self, Skill, Source};
use detached_core::types::{FileChange, MergeRequest, RepoInfo, RepoStatus};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::gql::{Pos, Selection, Value as Gql, parse_query};
use crate::inbox::Message;

mod context;
mod forge;
mod snap;
mod validate;

use context::{
    kind, playbook_info_row, tracker_issue_row, tracker_transition_row, usage_report_row,
};
use snap::load_disk_councils;
pub use snap::{
    CouncilDisk, CouncilSnap, FindingSnap, Need, ProcSnap, RepoSnap, SessionSnap, Snap,
};
use validate::{SDL, check, field, named};

const SIZE: usize = 256 * 1024;
const LOG_LINES: usize = 100;

type ReadOffsets = HashMap<String, usize>;

pub fn run(snap: &Snap, query: &str) -> Result<(Value, Vec<Need>, ReadOffsets), String> {
    let doc = parse_query(query).map_err(|e| format!("The query does not parse: {e}"))?;
    let mut shadowed = HashSet::new();
    let set = check(&doc, &mut shadowed)?;
    let disk_councils = load_disk_councils(snap, set);
    let c = Ctx {
        snap,
        disk_councils: &disk_councils,
        shadowed,
        needs: RefCell::default(),
        env: OnceCell::new(),
        available: OnceCell::new(),
        mission: OnceCell::new(),
        full_mrs: RefCell::default(),
        errors: RefCell::default(),
        read: RefCell::default(),
        size: Cell::new(r#"{"data":}"#.len()),
    };
    let mut out = json!({"data": object(&c, "Query", Node::Query, set, &mut vec![])});
    if c.over() {
        return Err(
            "The result is larger than 256 KB: select fewer fields, pass a limit, or read messages with inboxPage.".into(),
        );
    }
    if (snap.session_needs_repos || !snap.awaiting_repos.is_empty())
        && let Ok(Some(available)) = c.available()
    {
        out["extensions"] = json!({
            "workspace": {
                "availableCount": available.len(),
                "attachedCount": snap.repos.len(),
                "awaitingCount": snap.awaiting_repos.len(),
                "nextStep": c.next_step(),
            },
        });
    }
    if let Ok(Some(mission)) = c.mission() {
        out["extensions"]["mission"] = mission.clone();
    }
    let errors = c.errors.into_inner();
    if !errors.is_empty() {
        out["errors"] = errors.into();
    }
    Ok((out, c.needs.into_inner(), c.read.into_inner()))
}

struct Ctx<'a> {
    snap: &'a Snap,
    disk_councils: &'a [CouncilSnap],
    needs: RefCell<Vec<Need>>,
    env: OnceCell<Env>,
    available: OnceCell<Result<Vec<RepoInfo>, String>>,
    mission: OnceCell<Result<Value, String>>,
    full_mrs: RefCell<HashMap<(String, u64), MergeRequest>>,
    errors: RefCell<Vec<Value>>,
    read: RefCell<ReadOffsets>,
    shadowed: HashSet<Pos>,
    /// The serialized result's bytes so far; the build stops once past SIZE.
    size: Cell<usize>,
}

#[derive(Clone, Copy)]
enum Node<'a> {
    Query,
    Workspace,
    Repo(&'a RepoSnap),
    Status(&'a RepoStatus, &'a str),
    File(&'a FileChange, &'a RepoStatus, &'a str),
    Session(&'a SessionSnap),
    Skill(&'a Skill),
    /// A doc's section, or the whole doc.
    Doc(&'a Doc, Option<&'a Section>),
    Council(&'a CouncilSnap),
    Participant(&'a [String; 4]),
    Finding(&'a FindingSnap),
    /// A value with fields of its own: a commit, a match.
    Row(&'a Value),
    Proc(&'a ProcSnap),
    Message(&'a Message, usize, usize),
}

enum Out<'a> {
    Value(Value),
    Node(Node<'a>),
    List(Vec<Node<'a>>),
    Row(Value),
    /// Values a resolver built, each with its fields.
    Rows(Vec<Value>),
}

type Args<'q> = [(&'q str, Gql<'q>)];
type Resolve = for<'a, 'q> fn(&Ctx<'a>, Node<'a>, &Args<'q>) -> Result<Out<'a>, String>;

/// Every SDL field's resolver, by type and field.
const RESOLVERS: &[(&str, &str, Resolve)] = &[
    ("Query", "schema", |_, _, _| val(SDL)),
    ("Query", "workspace", |_, _, _| {
        Ok(Out::Node(Node::Workspace))
    }),
    ("Query", "repo", |c, _, a| {
        Ok(c.repo(text(a, "path"))
            .map_or(Out::Value(Value::Null), Out::Node))
    }),
    ("Query", "mission", |c, _, _| {
        Ok(c.mission()?
            .map_or(Out::Value(Value::Null), |row| Out::Row(row.clone())))
    }),
    ("Mission", "revision", |_, n, _| {
        Ok(Out::Value(n.row()["revision"].clone()))
    }),
    ("Mission", "stage", |_, n, _| {
        Ok(Out::Value(n.row()["stage"].clone()))
    }),
    ("Mission", "goal", |_, n, _| {
        Ok(Out::Value(n.row()["goal"].clone()))
    }),
    ("Mission", "limits", |_, n, _| {
        Ok(Out::Value(n.row()["limits"].clone()))
    }),
    ("Mission", "acceptance", |_, n, _| {
        Ok(Out::Value(n.row()["acceptance"].clone()))
    }),
    ("Mission", "verification", |_, n, _| {
        Ok(Out::Value(n.row()["verification"].clone()))
    }),
    ("Mission", "missing", |_, n, _| {
        Ok(Out::Value(n.row()["missing"].clone()))
    }),
    ("Mission", "decisions", |_, n, _| {
        Ok(Out::Value(n.row()["decisions"].clone()))
    }),
    ("Mission", "playbook", |_, n, _| {
        Ok(Out::Value(n.row()["playbook"].clone()))
    }),
    ("Mission", "nextStep", |_, n, _| {
        Ok(Out::Value(n.row()["nextStep"].clone()))
    }),
    ("Mission", "approvedBy", |_, n, _| {
        Ok(Out::Value(n.row()["approvedBy"].clone()))
    }),
    ("Mission", "approvedAt", |_, n, _| {
        Ok(Out::Value(n.row()["approvedAt"].clone()))
    }),
    ("Query", "availableSearch", |c, _, a| {
        let path = text(a, "path").unwrap_or_default();
        let repo = c
            .available()?
            .and_then(|repos| repos.iter().find(|repo| repo.path == path))
            .or_else(|| c.snap.knowledge.iter().find(|repo| repo.path == path))
            .ok_or("Select a main repository from workspace.available or workspace.knowledge.")?;
        c.search(std::path::Path::new(&repo.path), a)
    }),
    ("Query", "playbooks", |c, _, a| {
        let repo = if let Some(path) = text(a, "repo") {
            let repo = c
                .repo(Some(path))
                .ok_or_else(|| format!("{path} is outside this session's repository scope"))?;
            Some(c.path(repo))
        } else {
            None
        };
        let core = c.snap.core.as_deref();
        if repo.is_some() && core.is_none() {
            return Err("The repo's store is unavailable".into());
        }
        let ws = c.snap.workspace.as_deref();
        let list =
            playbooks::list(core, repo, ws, c.snap.allow_plugins).map_err(|e| e.to_string())?;
        Ok(Out::Rows(list.into_iter().map(playbook_info_row).collect()))
    }),
    ("PlaybookInfo", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("PlaybookInfo", "source", |_, n, _| {
        Ok(Out::Value(n.row()["source"].clone()))
    }),
    ("PlaybookInfo", "plugin", |_, n, _| {
        Ok(Out::Value(n.row()["plugin"].clone()))
    }),
    ("PlaybookInfo", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("Query", "playbook", |c, _, a| {
        let repo = if let Some(path) = text(a, "repo") {
            let repo = c
                .repo(Some(path))
                .ok_or_else(|| format!("{path} is outside this session's repository scope"))?;
            Some(c.path(repo))
        } else {
            None
        };
        let core = c.snap.core.as_deref();
        if repo.is_some() && core.is_none() {
            return Err("The repo's store is unavailable".into());
        }
        let name = text(a, "name").unwrap_or_default();
        let ws = c.snap.workspace.as_deref();
        val(
            playbooks::resolve(name, core, repo, ws, c.snap.allow_plugins)
                .map_err(|e| e.to_string())?,
        )
    }),
    ("Query", "sessions", |c, _, a| {
        let of = |s: &&SessionSnap| text(a, "repo").is_none_or(|r| s.repo == r);
        Ok(Out::List(
            c.snap
                .sessions
                .iter()
                .filter(of)
                .map(Node::Session)
                .collect(),
        ))
    }),
    ("Query", "inbox", |c, _, a| {
        let all = boolean(a, "all") == Some(true);
        let mut shown = Vec::new();
        for m in c.snap.inbox.messages.iter().filter(|m| all || !m.read) {
            c.delivered(m, m.text.len());
            shown.push(Node::Message(m, 0, m.text.len()));
        }
        Ok(Out::List(shown))
    }),
    ("Query", "inboxPage", |c, _, a| c.inbox_page(a)),
    ("Query", "group", |c, _, _| {
        let of = |s: &&SessionSnap| c.snap.group.contains(&s.id);
        Ok(Out::List(
            c.snap
                .sessions
                .iter()
                .filter(of)
                .map(Node::Session)
                .collect(),
        ))
    }),
    ("Query", "trackerIssue", |c, _, a| {
        let core = c.snap.core.as_deref().ok_or("Tracker is unavailable")?;
        let ws = c.snap.workspace.as_deref();
        let key = text(a, "key").unwrap_or_default();
        let source = match text(a, "tracker").filter(|t| !t.trim().is_empty()) {
            Some(sel) => Some(
                detached_core::tracker::resolve_source(core, ws, Some(sel))
                    .map_err(|e| e.to_string())?
                    .source,
            ),
            None => None,
        };
        let (info, detail) = detached_core::tracker::get_issue(core, ws, source.as_ref(), key)
            .map_err(|e| e.to_string())?;
        Ok(Out::Row(tracker_issue_row(
            &detail.issue,
            Some(&detail.transitions),
            Some(&info.source),
        )))
    }),
    ("Query", "trackerSearch", |c, _, a| {
        let core = c.snap.core.as_deref().ok_or("Tracker is unavailable")?;
        let ws = c.snap.workspace.as_deref();
        let query = text(a, "query").unwrap_or_default();
        let sel = text(a, "tracker");
        let limit = int(a, "limit").map_or(20, |l| l.clamp(1, 50) as u32);
        let info =
            detached_core::tracker::resolve_source(core, ws, sel).map_err(|e| e.to_string())?;
        let provider =
            detached_core::tracker::open(core, ws, &info.source).map_err(|e| e.to_string())?;
        let page = provider
            .search(query, None, limit)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            page.issues
                .iter()
                .map(|i| tracker_issue_row(i, None, Some(&info.source)))
                .collect(),
        ))
    }),
    ("Query", "trackerProjects", |c, _, _| {
        let core = c.snap.core.as_deref().ok_or("Tracker is unavailable")?;
        let ws = c.snap.workspace.as_deref();
        let projects = detached_core::tracker::all_projects(core, ws).map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            projects
                .into_iter()
                .map(|(info, p)| {
                    json!({
                        "key": p.key,
                        "name": p.name,
                        "tracker": info.label,
                        "_issueTypes": p.issue_types,
                        "_source": info.source,
                    })
                })
                .collect(),
        ))
    }),
    ("Query", "jiraIssue", |c, _, a| {
        let core = c.snap.core.as_deref().ok_or("Jira is unavailable")?;
        let ws = c.snap.workspace.as_deref();
        let key = text(a, "key").unwrap_or_default();
        let (info, detail) =
            detached_core::tracker::get_issue(core, ws, None, key).map_err(|e| e.to_string())?;
        Ok(Out::Row(tracker_issue_row(
            &detail.issue,
            Some(&detail.transitions),
            Some(&info.source),
        )))
    }),
    ("Query", "jiraSearch", |c, _, a| {
        let core = c.snap.core.as_deref().ok_or("Jira is unavailable")?;
        let ws = c.snap.workspace.as_deref();
        let jql = text(a, "jql").unwrap_or_default();
        let limit = int(a, "limit").map_or(20, |l| l.clamp(1, 50) as u32);
        let info = detached_core::tracker::resolve_source(core, ws, Some("jira"))
            .or_else(|_| detached_core::tracker::resolve_source(core, ws, None))
            .map_err(|e| e.to_string())?;
        let provider =
            detached_core::tracker::open(core, ws, &info.source).map_err(|e| e.to_string())?;
        let page = provider
            .search(jql, None, limit)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            page.issues
                .iter()
                .map(|i| tracker_issue_row(i, None, Some(&info.source)))
                .collect(),
        ))
    }),
    ("Query", "jiraProjects", |c, _, _| {
        let core = c.snap.core.as_deref().ok_or("Jira is unavailable")?;
        let ws = c.snap.workspace.as_deref();
        let projects = detached_core::tracker::all_projects(core, ws).map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            projects
                .into_iter()
                .map(|(info, p)| {
                    json!({
                        "key": p.key,
                        "name": p.name,
                        "tracker": info.label,
                        "_issueTypes": p.issue_types,
                        "_source": info.source,
                    })
                })
                .collect(),
        ))
    }),
    ("Query", "skills", |c, _, a| {
        c.session_skills(text(a, "query"), text(a, "name"))
    }),
    ("Query", "externalDocs", |c, _, a| {
        let Some(ws) = &c.snap.plugins_ws else {
            return Ok(Out::Rows(vec![]));
        };
        let core = c
            .snap
            .core
            .as_deref()
            .ok_or("External docs are unavailable")?;
        let query = text(a, "query").unwrap_or_default();
        let provider = text(a, "provider");
        let limit = int(a, "limit").map_or(10, |l| l.clamp(1, 50) as usize);
        let cancel = detached_core::state::Cancel::default();
        let groups =
            detached_core::ext_docs::search(core, ws.as_deref(), query, provider, limit, &cancel)
                .map_err(|e| e.to_string())?;
        let rows = groups
            .into_iter()
            .flat_map(|g| g.hits)
            .map(|h| {
                json!({
                    "provider": h.provider,
                    "providerName": h.provider_name,
                    "id": h.id,
                    "title": h.title,
                    "collection": h.collection,
                    "url": h.url,
                    "snippet": h.snippet,
                    "updated": h.updated,
                })
            })
            .collect();
        Ok(Out::Rows(rows))
    }),
    ("Query", "externalDoc", |c, _, a| {
        let Some(ws) = &c.snap.plugins_ws else {
            return Ok(Out::Value(Value::Null));
        };
        let core = c
            .snap
            .core
            .as_deref()
            .ok_or("External docs are unavailable")?;
        let provider = text(a, "provider").unwrap_or_default();
        let id = text(a, "id").unwrap_or_default();
        let cancel = detached_core::state::Cancel::default();
        let doc = detached_core::ext_docs::get(core, ws.as_deref(), provider, id, &cancel)
            .map_err(|e| e.to_string())?;
        Ok(Out::Row(json!({
            "provider": doc.provider,
            "providerName": doc.provider_name,
            "id": doc.id,
            "title": doc.title,
            "collection": doc.collection,
            "url": doc.url,
            "markdown": doc.markdown,
            "updated": doc.updated,
        })))
    }),
    ("ExternalDocHit", "provider", |_, n, _| {
        Ok(Out::Value(n.row()["provider"].clone()))
    }),
    ("ExternalDocHit", "providerName", |_, n, _| {
        Ok(Out::Value(n.row()["providerName"].clone()))
    }),
    ("ExternalDocHit", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("ExternalDocHit", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("ExternalDocHit", "collection", |_, n, _| {
        Ok(Out::Value(n.row()["collection"].clone()))
    }),
    ("ExternalDocHit", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("ExternalDocHit", "snippet", |_, n, _| {
        Ok(Out::Value(n.row()["snippet"].clone()))
    }),
    ("ExternalDocHit", "updated", |_, n, _| {
        Ok(Out::Value(n.row()["updated"].clone()))
    }),
    ("ExternalDoc", "provider", |_, n, _| {
        Ok(Out::Value(n.row()["provider"].clone()))
    }),
    ("ExternalDoc", "providerName", |_, n, _| {
        Ok(Out::Value(n.row()["providerName"].clone()))
    }),
    ("ExternalDoc", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("ExternalDoc", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("ExternalDoc", "collection", |_, n, _| {
        Ok(Out::Value(n.row()["collection"].clone()))
    }),
    ("ExternalDoc", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("ExternalDoc", "markdown", |_, n, _| {
        Ok(Out::Value(n.row()["markdown"].clone()))
    }),
    ("ExternalDoc", "updated", |_, n, _| {
        Ok(Out::Value(n.row()["updated"].clone()))
    }),
    ("TrackerIssue", "key", |_, n, _| {
        Ok(Out::Value(n.row()["key"].clone()))
    }),
    ("TrackerIssue", "summary", |_, n, _| {
        Ok(Out::Value(n.row()["summary"].clone()))
    }),
    ("TrackerIssue", "status", |_, n, _| {
        Ok(Out::Value(n.row()["status"].clone()))
    }),
    ("TrackerIssue", "statusCategory", |_, n, _| {
        Ok(Out::Value(n.row()["statusCategory"].clone()))
    }),
    ("TrackerIssue", "issueType", |_, n, _| {
        Ok(Out::Value(n.row()["issueType"].clone()))
    }),
    ("TrackerIssue", "priority", |_, n, _| {
        Ok(Out::Value(n.row()["priority"].clone()))
    }),
    ("TrackerIssue", "assignee", |_, n, _| {
        Ok(Out::Value(n.row()["assignee"].clone()))
    }),
    ("TrackerIssue", "reporter", |_, n, _| {
        Ok(Out::Value(n.row()["reporter"].clone()))
    }),
    ("TrackerIssue", "project", |_, n, _| {
        Ok(Out::Value(n.row()["project"].clone()))
    }),
    ("TrackerIssue", "description", |_, n, _| {
        Ok(Out::Value(n.row()["description"].clone()))
    }),
    ("TrackerIssue", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("TrackerIssue", "comments", |_, n, _| {
        let rows = n.row()["comments"].as_array().cloned().unwrap_or_default();
        Ok(Out::Rows(rows))
    }),
    ("TrackerIssue", "transitions", |c, n, _| {
        if let Some(cached) = n.row().get("_transitions").and_then(Value::as_array) {
            return Ok(Out::Rows(cached.clone()));
        }
        let core = c.snap.core.as_deref().ok_or("Tracker is unavailable")?;
        let ws = c.snap.workspace.as_deref();
        let key = n.row()["key"].as_str().unwrap_or_default();
        let source = n.row().get("_source").and_then(|v| {
            serde_json::from_value::<detached_core::tracker::TrackerSource>(v.clone()).ok()
        });
        let (_, detail) = detached_core::tracker::get_issue(core, ws, source.as_ref(), key)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            detail
                .transitions
                .iter()
                .map(tracker_transition_row)
                .collect(),
        ))
    }),
    ("TrackerComment", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("TrackerComment", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("TrackerComment", "body", |_, n, _| {
        Ok(Out::Value(n.row()["body"].clone()))
    }),
    ("TrackerComment", "created", |_, n, _| {
        Ok(Out::Value(n.row()["created"].clone()))
    }),
    ("TrackerTransition", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("TrackerTransition", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("TrackerTransition", "toStatus", |_, n, _| {
        Ok(Out::Value(n.row()["toStatus"].clone()))
    }),
    ("TrackerTransition", "toCategory", |_, n, _| {
        Ok(Out::Value(n.row()["toCategory"].clone()))
    }),
    ("TrackerProject", "key", |_, n, _| {
        Ok(Out::Value(n.row()["key"].clone()))
    }),
    ("TrackerProject", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("TrackerProject", "tracker", |_, n, _| {
        Ok(Out::Value(n.row()["tracker"].clone()))
    }),
    ("TrackerProject", "issueTypes", |c, n, _| {
        if let Some(types) = n.row().get("_issueTypes").and_then(Value::as_array)
            && !types.is_empty()
        {
            return Ok(Out::Value(Value::Array(types.clone())));
        }
        let core = c.snap.core.as_deref().ok_or("Tracker is unavailable")?;
        let ws = c.snap.workspace.as_deref();
        let key = n.row()["key"].as_str().unwrap_or_default();
        let source = n.row().get("_source").and_then(|v| {
            serde_json::from_value::<detached_core::tracker::TrackerSource>(v.clone()).ok()
        });
        let types = match source {
            Some(src) => detached_core::tracker::open(core, ws, &src)
                .and_then(|p| p.issue_types(key))
                .map_err(|e| e.to_string())?,
            None => detached_core::jira::issue_types(core, None, key).map_err(|e| e.to_string())?,
        };
        val(types)
    }),
    ("Query", "usage", |c, _, a| {
        let core = c.snap.core.as_deref().ok_or("Usage is unavailable")?;
        let period_word = word(a, "period").unwrap_or("ALL");
        let group_word = word(a, "groupBy").unwrap_or("PROVIDER");
        let period = match period_word {
            "TODAY" => detached_core::usage::Period::Today,
            "DAYS_7" => detached_core::usage::Period::Days7,
            "DAYS_30" => detached_core::usage::Period::Days30,
            _ => detached_core::usage::Period::All,
        };
        let group = match group_word {
            "MODEL" => detached_core::usage::GroupBy::Model,
            "REPO" => detached_core::usage::GroupBy::Repo,
            "KIND" => detached_core::usage::GroupBy::Kind,
            "SESSION" => detached_core::usage::GroupBy::Session,
            "MISSION" => detached_core::usage::GroupBy::Mission,
            "DAY" => detached_core::usage::GroupBy::Day,
            _ => detached_core::usage::GroupBy::Provider,
        };
        let report = detached_core::usage::report(core, period).map_err(|e| e.to_string())?;
        let row = usage_report_row(period_word, group_word, group, &report);
        Ok(Out::Row(row))
    }),
    ("UsageReport", "period", |_, n, _| {
        Ok(Out::Value(n.row()["period"].clone()))
    }),
    ("UsageReport", "groupBy", |_, n, _| {
        Ok(Out::Value(n.row()["groupBy"].clone()))
    }),
    ("UsageReport", "totals", |_, n, _| {
        Ok(Out::Row(n.row()["totals"].clone()))
    }),
    ("UsageReport", "rows", |_, n, _| {
        Ok(Out::Rows(
            n.row()["rows"].as_array().cloned().unwrap_or_default(),
        ))
    }),
    ("UsageTotals", "turns", |_, n, _| {
        Ok(Out::Value(n.row()["turns"].clone()))
    }),
    ("UsageTotals", "inputTokens", |_, n, _| {
        Ok(Out::Value(n.row()["inputTokens"].clone()))
    }),
    ("UsageTotals", "outputTokens", |_, n, _| {
        Ok(Out::Value(n.row()["outputTokens"].clone()))
    }),
    ("UsageTotals", "cacheReadTokens", |_, n, _| {
        Ok(Out::Value(n.row()["cacheReadTokens"].clone()))
    }),
    ("UsageTotals", "cacheWriteTokens", |_, n, _| {
        Ok(Out::Value(n.row()["cacheWriteTokens"].clone()))
    }),
    ("UsageTotals", "totalTokens", |_, n, _| {
        Ok(Out::Value(n.row()["totalTokens"].clone()))
    }),
    ("UsageTotals", "durationMs", |_, n, _| {
        Ok(Out::Value(n.row()["durationMs"].clone()))
    }),
    ("UsageTotals", "reportedCostUsd", |_, n, _| {
        Ok(Out::Value(n.row()["reportedCostUsd"].clone()))
    }),
    ("UsageTotals", "estimatedCostUsd", |_, n, _| {
        Ok(Out::Value(n.row()["estimatedCostUsd"].clone()))
    }),
    ("UsageTotals", "limitShare", |_, n, _| {
        Ok(Out::Rows(
            n.row()["limitShare"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        ))
    }),
    ("UsageRow", "key", |_, n, _| {
        Ok(Out::Value(n.row()["key"].clone()))
    }),
    ("UsageRow", "label", |_, n, _| {
        Ok(Out::Value(n.row()["label"].clone()))
    }),
    ("UsageRow", "provider", |_, n, _| {
        Ok(Out::Value(n.row()["provider"].clone()))
    }),
    ("UsageRow", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("UsageRow", "totals", |_, n, _| {
        Ok(Out::Row(n.row()["totals"].clone()))
    }),
    ("UsageLimitShare", "window", |_, n, _| {
        Ok(Out::Value(n.row()["window"].clone()))
    }),
    ("UsageLimitShare", "percent", |_, n, _| {
        Ok(Out::Value(n.row()["percent"].clone()))
    }),
    ("Message", "id", |_, n, _| val(&n.message().id)),
    ("Message", "from", |_, n, _| val(&n.message().from)),
    ("Message", "replyTo", |_, n, _| val(&n.message().reply_to)),
    ("Message", "text", |c, n, _| {
        let Node::Message(m, start, end) = n else {
            unreachable!()
        };
        c.delivered(m, end);
        val(&m.text[start..end])
    }),
    ("Message", "cursor", |_, n, _| {
        let Node::Message(m, _, end) = n else {
            unreachable!()
        };
        val(format!("{end}:{}", m.id))
    }),
    ("Message", "complete", |_, n, _| {
        let Node::Message(m, _, end) = n else {
            unreachable!()
        };
        val(end == m.text.len())
    }),
    ("Message", "read", |_, n, _| val(n.message().read)),
    ("Message", "report", |_, n, _| val(n.message().report)),
    ("Query", "councils", |c, _, a| {
        let of = |p: &&CouncilSnap| {
            text(a, "run").is_none_or(|r| p.run == r) && text(a, "repo").is_none_or(|r| p.repo == r)
        };
        Ok(Out::List(
            c.snap
                .councils
                .iter()
                .chain(c.disk_councils)
                .filter(of)
                .map(Node::Council)
                .collect(),
        ))
    }),
    ("Council", "run", |_, n, _| val(&n.council().run)),
    ("Council", "repo", |_, n, _| val(&n.council().repo)),
    ("Council", "mode", |_, n, _| val(&n.council().mode)),
    ("Council", "stage", |_, n, _| val(&n.council().stage)),
    ("Council", "participants", |_, n, _| {
        Ok(Out::List(
            n.council()
                .participants
                .iter()
                .map(Node::Participant)
                .collect(),
        ))
    }),
    ("Council", "findings", |_, n, _| {
        Ok(Out::List(
            n.council().findings.iter().map(Node::Finding).collect(),
        ))
    }),
    ("Participant", "name", |_, n, _| val(&n.participant()[0])),
    ("Participant", "role", |_, n, _| val(&n.participant()[1])),
    ("Participant", "model", |_, n, _| val(&n.participant()[2])),
    ("Participant", "state", |_, n, _| val(&n.participant()[3])),
    ("Finding", "id", |_, n, _| val(&n.finding().id)),
    ("Finding", "severity", |_, n, _| val(&n.finding().severity)),
    ("Finding", "file", |_, n, _| val(&n.finding().file)),
    ("Finding", "line", |_, n, _| val(n.finding().line)),
    ("Finding", "title", |_, n, _| val(&n.finding().title)),
    ("Finding", "body", |_, n, _| val(&n.finding().body)),
    ("Finding", "verdict", |_, n, _| val(&n.finding().verdict)),
    ("Repo", "diff", |c, n, a| {
        let (base, head) = (text(a, "base").unwrap_or(""), text(a, "head").unwrap_or(""));
        let d = tree::diff(c.env()?, c.path(n), base, head, text(a, "path").as_slice());
        val(d.map_err(|e| e.to_string())?)
    }),
    ("Repo", "log", |c, n, a| {
        let limit = int(a, "limit").map_or(50, |l| l.clamp(0, 500) as usize);
        let rows = tree::log(c.env()?, c.path(n), text(a, "range").unwrap_or(""), limit);
        let rows = rows.map_err(|e| e.to_string())?;
        Ok(Out::Rows(rows.into_iter().map(|[sha, author, subject]| json!({"sha": sha, "author": author, "subject": subject})).collect()))
    }),
    ("Commit", "sha", |_, n, _| {
        Ok(Out::Value(n.row()["sha"].clone()))
    }),
    ("Commit", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("Commit", "subject", |_, n, _| {
        Ok(Out::Value(n.row()["subject"].clone()))
    }),
    ("Repo", "search", |c, n, a| c.search(c.path(n), a)),
    ("Repo", "file", |c, n, a| {
        let path = text(a, "path").unwrap_or_default();
        let rev = c.read_revision(c.path(n), a, "rev")?;
        let contents = tree::read_text(c.env()?, c.path(n), rev.as_deref(), path)
            .map_err(|e| e.to_string())?;
        Ok(Out::Row(c.read_result(
            c.path(n),
            Some(path),
            rev,
            contents,
        )))
    }),
    ("Repo", "diffRead", |c, n, a| {
        let base = text(a, "base").unwrap_or_default();
        let path = text(a, "path");
        let rev = c.read_revision(c.path(n), a, "head")?;
        let changes = match &rev {
            Some(head) => tree::diff(c.env()?, c.path(n), base, head, path.as_slice()),
            None => tree::working_diff(c.env()?, c.path(n), base, path),
        }
        .map_err(|e| e.to_string())?;
        Ok(Out::Row(c.read_result(c.path(n), path, rev, Some(changes))))
    }),
    ("FileRead", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("FileRead", "text", |_, n, _| {
        Ok(Out::Value(n.row()["text"].clone()))
    }),
    ("FileRead", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("FileRead", "source", |_, n, _| {
        Ok(Out::Value(n.row()["source"].clone()))
    }),
    ("FileRead", "revision", |_, n, _| {
        Ok(Out::Value(n.row()["revision"].clone()))
    }),
    ("Match", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("Match", "source", |_, n, _| {
        Ok(Out::Value(n.row()["source"].clone()))
    }),
    ("Match", "revision", |_, n, _| {
        Ok(Out::Value(n.row()["revision"].clone()))
    }),
    ("Match", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("Match", "line", |_, n, _| {
        Ok(Out::Value(n.row()["line"].clone()))
    }),
    ("Match", "text", |_, n, _| {
        Ok(Out::Value(n.row()["text"].clone()))
    }),
    ("Workspace", "repos", |c, _, _| {
        Ok(Out::List(c.snap.repos.iter().map(Node::Repo).collect()))
    }),
    ("Workspace", "available", |c, _, _| {
        Ok(c.available()?.map_or(Out::Value(Value::Null), |repos| {
            Out::Rows(
                repos
                    .iter()
                    .map(|r| json!({"name": r.name, "path": r.path}))
                    .collect(),
            )
        }))
    }),
    ("Workspace", "knowledge", |c, _, _| {
        Ok(Out::Rows(
            c.snap
                .knowledge
                .iter()
                .map(|r| json!({"name": r.name, "path": r.path}))
                .collect(),
        ))
    }),
    ("Workspace", "awaitingRepos", |c, _, _| {
        Ok(Out::Rows(
            c.snap
                .awaiting_repos
                .iter()
                .map(|member| {
                    json!({
                        "repo": member.repo,
                        "path": member.path,
                        "state": member.state.label(),
                        "error": member.error,
                    })
                })
                .collect(),
        ))
    }),
    ("Workspace", "nextStep", |c, _, _| val(c.next_step())),
    ("WorkspaceRepo", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("WorkspaceRepo", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("AwaitingRepo", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("AwaitingRepo", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("AwaitingRepo", "state", |_, n, _| {
        Ok(Out::Value(n.row()["state"].clone()))
    }),
    ("AwaitingRepo", "error", |_, n, _| {
        Ok(Out::Value(n.row()["error"].clone()))
    }),
    ("Workspace", "current", |c, _, _| {
        let current = c.snap.current.as_deref();
        Ok(c.repo(current).map_or(Out::Value(Value::Null), Out::Node))
    }),
    ("Repo", "path", |_, n, _| val(&n.repo().info.path)),
    ("Repo", "name", |_, n, _| val(&n.repo().info.name)),
    ("Repo", "readOnly", |_, n, _| val(n.repo().info.read_only)),
    ("Repo", "branch", |c, n, _| val(&c.status(n.repo())?.branch)),
    ("Repo", "ahead", |c, n, _| val(c.status(n.repo())?.ahead)),
    ("Repo", "behind", |c, n, _| val(c.status(n.repo())?.behind)),
    ("Repo", "status", |c, n, _| {
        Ok(Out::Node(Node::Status(
            c.status(n.repo())?,
            &n.repo().info.path,
        )))
    }),
    ("Repo", "mrs", |c, n, a| c.mrs(n.repo(), word(a, "state"))),
    ("Repo", "mr", |c, n, a| c.repo_mr(n.repo(), a)),
    ("Repo", "issue", |c, n, a| c.repo_issue(n.repo(), a)),
    ("Repo", "pipelines", |c, n, a| c.repo_pipelines(n.repo(), a)),
    ("Repo", "skills", |c, n, a| {
        c.skills(n.repo(), text(a, "query"))
    }),
    ("Repo", "docs", |c, n, a| c.docs(n.repo(), text(a, "query"))),
    ("Repo", "processes", |c, n, _| c.processes(n.repo())),
    ("Repo", "gateLog", |c, n, a| {
        if !c.snap.gate_logs {
            return Err("This session cannot read check logs.".into());
        }
        let core = c
            .snap
            .core
            .as_deref()
            .ok_or("The repo's store is unavailable")?;
        let id = text(a, "id").unwrap_or_default();
        let offset = u64::try_from(int(a, "offset").unwrap_or_default())
            .map_err(|_| "The log offset must be nonnegative.")?;
        let page = gate::log(core, c.path(n), id, offset).map_err(|e| e.to_string())?;
        Ok(Out::Row(
            json!({"text": page.text, "nextOffset": page.next_offset}),
        ))
    }),
    ("GateLog", "text", |_, n, _| {
        Ok(Out::Value(n.row()["text"].clone()))
    }),
    ("GateLog", "nextOffset", |_, n, _| {
        Ok(Out::Value(n.row()["nextOffset"].clone()))
    }),
    ("Status", "changed", |_, n, _| val(n.status().changes.len())),
    ("Status", "staged", |_, n, _| {
        val(n
            .status()
            .changes
            .iter()
            .filter(|f| !".?".contains(f.index))
            .count())
    }),
    ("Status", "conflicted", |_, n, _| {
        val(n.status().changes.iter().filter(|f| f.conflicted).count())
    }),
    ("Status", "files", |_, n, a| {
        let limit = int(a, "limit").map_or(usize::MAX, |l| l.max(0) as usize);
        let Node::Status(status, repo) = n else {
            unreachable!()
        };
        let files = status.changes.iter().take(limit);
        Ok(Out::List(
            files.map(|f| Node::File(f, status, repo)).collect(),
        ))
    }),
    ("FileChange", "path", |_, n, _| val(&n.file().path)),
    ("FileChange", "kind", |_, n, _| val(kind(n.file()))),
    ("FileChange", "repo", |_, n, _| {
        let Node::File(_, _, repo) = n else {
            unreachable!()
        };
        val(repo)
    }),
    ("FileChange", "source", |_, _, _| val("WORKTREE")),
    ("FileChange", "revision", |_, n, _| {
        let Node::File(_, status, _) = n else {
            unreachable!()
        };
        val(&status.head)
    }),
    ("MergeRequest", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("MergeRequest", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("MergeRequest", "description", |c, n, _| {
        c.mr_field(n.row(), "description")
    }),
    ("MergeRequest", "state", |_, n, _| {
        Ok(Out::Value(n.row()["state"].clone()))
    }),
    ("MergeRequest", "draft", |_, n, _| {
        Ok(Out::Value(n.row()["draft"].clone()))
    }),
    ("MergeRequest", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("MergeRequest", "sourceBranch", |_, n, _| {
        Ok(Out::Value(n.row()["sourceBranch"].clone()))
    }),
    ("MergeRequest", "targetBranch", |_, n, _| {
        Ok(Out::Value(n.row()["targetBranch"].clone()))
    }),
    ("MergeRequest", "mergeable", |c, n, _| {
        c.mr_field(n.row(), "mergeable")
    }),
    ("MergeRequest", "conflicts", |c, n, _| {
        c.mr_field(n.row(), "conflicts")
    }),
    ("MergeRequest", "blocking", |c, n, _| {
        c.mr_field(n.row(), "blocking")
    }),
    ("MergeRequest", "approvals", |c, n, _| {
        Ok(Out::Row(c.mr_row_full(n.row())?["approvals"].clone()))
    }),
    ("MergeRequest", "labels", |c, n, _| {
        c.mr_field(n.row(), "labels")
    }),
    ("MergeRequest", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("MergeRequest", "threads", |c, n, _| c.mr_threads(n.row())),
    ("MergeRequest", "pipelines", |c, n, _| {
        c.mr_pipelines(n.row())
    }),
    ("MergeRequest", "diff", |c, n, a| c.mr_diff(n.row(), a)),
    ("Approvals", "by", |_, n, _| {
        Ok(Out::Value(n.row()["by"].clone()))
    }),
    ("Approvals", "required", |_, n, _| {
        Ok(Out::Value(n.row()["required"].clone()))
    }),
    ("MrThread", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("MrThread", "resolved", |_, n, _| {
        Ok(Out::Value(n.row()["resolved"].clone()))
    }),
    ("MrThread", "resolvable", |_, n, _| {
        Ok(Out::Value(n.row()["resolvable"].clone()))
    }),
    ("MrThread", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("MrThread", "line", |_, n, _| {
        Ok(Out::Value(n.row()["line"].clone()))
    }),
    ("MrThread", "outdated", |_, n, _| {
        Ok(Out::Value(n.row()["outdated"].clone()))
    }),
    ("MrThread", "notes", |_, n, _| {
        Ok(Out::Rows(
            n.row()["notes"].as_array().cloned().unwrap_or_default(),
        ))
    }),
    ("MrNote", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("MrNote", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("MrNote", "body", |_, n, _| {
        Ok(Out::Value(n.row()["body"].clone()))
    }),
    ("MrNote", "created", |_, n, _| {
        Ok(Out::Value(n.row()["created"].clone()))
    }),
    ("MrDiff", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("MrDiff", "text", |_, n, _| {
        Ok(Out::Value(n.row()["text"].clone()))
    }),
    ("MrDiff", "nextOffset", |_, n, _| {
        Ok(Out::Value(n.row()["nextOffset"].clone()))
    }),
    ("MrDiff", "complete", |_, n, _| {
        Ok(Out::Value(n.row()["complete"].clone()))
    }),
    ("MrDiff", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("MrDiff", "base", |_, n, _| {
        Ok(Out::Value(n.row()["base"].clone()))
    }),
    ("MrDiff", "head", |_, n, _| {
        Ok(Out::Value(n.row()["head"].clone()))
    }),
    ("Issue", "number", |_, n, _| {
        Ok(Out::Value(n.row()["number"].clone()))
    }),
    ("Issue", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("Issue", "body", |_, n, _| {
        Ok(Out::Value(n.row()["body"].clone()))
    }),
    ("Issue", "state", |_, n, _| {
        Ok(Out::Value(n.row()["state"].clone()))
    }),
    ("Issue", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("Issue", "labels", |_, n, _| {
        Ok(Out::Value(n.row()["labels"].clone()))
    }),
    ("Issue", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("Issue", "comments", |_, n, _| {
        Ok(Out::Rows(
            n.row()["comments"].as_array().cloned().unwrap_or_default(),
        ))
    }),
    ("IssueComment", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("IssueComment", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("IssueComment", "body", |_, n, _| {
        Ok(Out::Value(n.row()["body"].clone()))
    }),
    ("IssueComment", "created", |_, n, _| {
        Ok(Out::Value(n.row()["created"].clone()))
    }),
    ("Pipeline", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("Pipeline", "status", |_, n, _| {
        Ok(Out::Value(n.row()["status"].clone()))
    }),
    ("Pipeline", "ref", |_, n, _| {
        Ok(Out::Value(n.row()["ref"].clone()))
    }),
    ("Pipeline", "sha", |_, n, _| {
        Ok(Out::Value(n.row()["sha"].clone()))
    }),
    ("Pipeline", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("Pipeline", "created", |_, n, _| {
        Ok(Out::Value(n.row()["created"].clone()))
    }),
    ("Pipeline", "jobs", |c, n, _| c.pipeline_jobs(n.row())),
    ("Job", "id", |_, n, _| Ok(Out::Value(n.row()["id"].clone()))),
    ("Job", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("Job", "stage", |_, n, _| {
        Ok(Out::Value(n.row()["stage"].clone()))
    }),
    ("Job", "status", |_, n, _| {
        Ok(Out::Value(n.row()["status"].clone()))
    }),
    ("Job", "duration", |_, n, _| {
        Ok(Out::Value(n.row()["duration"].clone()))
    }),
    ("Job", "log", |c, n, a| c.job_log(n.row(), a)),
    ("Skill", "name", |_, n, _| val(&n.skill().name)),
    ("Skill", "source", |_, n, _| {
        val(match n.skill().source {
            Source::Local => "LOCAL",
            Source::Shared => "SHARED",
            Source::Project => "PROJECT",
            Source::Plugin => "PLUGIN",
            Source::User => "USER",
            Source::Agents => "AGENTS",
        })
    }),
    ("Skill", "plugin", |_, n, _| {
        val(n.skill().plugin.as_ref().map(|p| &p.name))
    }),
    ("Skill", "description", |_, n, _| {
        val(&n.skill().description)
    }),
    ("Skill", "path", |_, n, _| val(&n.skill().path)),
    ("Skill", "body", |_, n, _| {
        val(skills::body(n.skill()).map_err(|e| e.to_string())?)
    }),
    ("Skill", "files", |_, n, _| {
        val(skills::files(n.skill()).map_err(|e| e.to_string())?)
    }),
    ("Skill", "file", |_, n, a| {
        let path = text(a, "path").unwrap_or_default();
        val(skills::read_file(n.skill(), path).map_err(|e| e.to_string())?)
    }),
    ("DocSection", "path", |_, n, _| val(&n.doc().0.path)),
    ("DocSection", "heading", |_, n, _| {
        val(n.doc().1.map(|s| &s.heading))
    }),
    ("DocSection", "line", |_, n, _| {
        val(n.doc().1.map_or(1, |s| s.line))
    }),
    ("DocSection", "text", |_, n, _| {
        let (d, s) = n.doc();
        val(s.map_or(&d.body, |s| &s.text))
    }),
    ("DocSection", "stale", |_, n, _| {
        let newer = n.doc().0.newer.iter();
        val(newer
            .map(|c| format!("{} {}", &c.sha[..c.sha.len().min(10)], c.subject))
            .collect::<Vec<_>>())
    }),
    ("Process", "name", |_, n, _| val(&n.proc().name)),
    ("Process", "command", |_, n, _| val(&n.proc().command)),
    ("Process", "agents", |_, n, _| {
        val(match n.proc().agents {
            Agents::Off => "OFF",
            Agents::Read => "READ",
            Agents::Start => "START",
        })
    }),
    ("Process", "state", |_, n, _| val(n.proc().state)),
    ("Process", "exitCode", |_, n, _| val(n.proc().exit)),
    ("Process", "ready", |_, n, _| val(n.proc().ready)),
    ("Process", "log", |_, n, a| {
        let p = n.proc();
        let log = p
            .log
            .as_ref()
            .ok_or_else(|| format!("{}'s definition does not let agents read its log.", p.name))?;
        let last = int(a, "last").map_or(LOG_LINES, |l| l.max(0) as usize);
        val(log[log.len().saturating_sub(last)..].join("\n"))
    }),
    ("Session", "id", |_, n, _| val(&n.session().id)),
    ("Session", "provider", |_, n, _| val(&n.session().provider)),
    ("Session", "model", |_, n, _| val(&n.session().model)),
    ("Session", "title", |_, n, _| val(&n.session().title)),
    ("Session", "state", |_, n, _| val(n.session().state)),
    ("Session", "repo", |c, n, _| {
        let repo = c.repo(Some(&n.session().repo));
        Ok(repo.map_or(Out::Value(Value::Null), Out::Node))
    }),
];

fn val<'a>(v: impl Serialize) -> Result<Out<'a>, String> {
    Ok(Out::Value(json!(v)))
}

fn arg<'v, 'q>(args: &'v Args<'q>, name: &str) -> Option<&'v Gql<'q>> {
    args.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
}

fn text<'v>(args: &'v Args<'_>, name: &str) -> Option<&'v str> {
    match arg(args, name)? {
        Gql::String(s) => Some(s),
        _ => None,
    }
}

fn word<'v>(args: &'v Args<'_>, name: &str) -> Option<&'v str> {
    match arg(args, name)? {
        Gql::Enum(e) => Some(e),
        _ => None,
    }
}

fn boolean(args: &Args<'_>, name: &str) -> Option<bool> {
    match arg(args, name)? {
        Gql::Boolean(b) => Some(*b),
        _ => None,
    }
}

fn int(args: &Args<'_>, name: &str) -> Option<i64> {
    match arg(args, name)? {
        Gql::Int(n) => Some(*n),
        _ => None,
    }
}

fn object<'a>(
    c: &Ctx<'a>,
    ty: &str,
    node: Node<'a>,
    set: &[Selection<'_>],
    path: &mut Vec<Value>,
) -> Value {
    let mut out = Map::new();
    c.charge("{},".len());
    for f in set.iter().filter_map(|s| match s {
        Selection::Field(f) => Some(f),
        _ => None,
    }) {
        if c.over() {
            break;
        }
        if c.shadowed.contains(&f.position) {
            continue;
        }
        let key = f.alias.unwrap_or(f.name);
        c.charge(key.len() + 4);
        path.push(key.into());
        let field = field(ty, f.name).expect("checked");
        let resolve = resolver(ty, f.name).expect("every field has a resolver");
        let v = match resolve(c, node, &f.arguments) {
            Ok(Out::Value(v)) => {
                c.charge(v.to_string().len());
                v
            }
            Ok(Out::Node(n)) => object(c, named(&field.field_type), n, &f.selection_set, path),
            Ok(Out::Row(r)) => object(
                c,
                named(&field.field_type),
                Node::Row(&r),
                &f.selection_set,
                path,
            ),
            Ok(Out::List(nodes)) => {
                c.charge("[]".len());
                let items = nodes.into_iter().enumerate().map(|(i, n)| {
                    path.push(i.into());
                    let v = object(c, named(&field.field_type), n, &f.selection_set, path);
                    path.pop();
                    v
                });
                items.collect()
            }
            Ok(Out::Rows(rows)) => {
                c.charge("[]".len());
                let items = rows.iter().enumerate().map(|(i, r)| {
                    path.push(i.into());
                    let v = object(
                        c,
                        named(&field.field_type),
                        Node::Row(r),
                        &f.selection_set,
                        path,
                    );
                    path.pop();
                    v
                });
                items.collect()
            }
            Err(e) => {
                c.error(e, path);
                Value::Null
            }
        };
        path.pop();
        out.insert(key.into(), v);
    }
    Value::Object(out)
}

fn resolver(ty: &str, name: &str) -> Option<Resolve> {
    let r = RESOLVERS.iter().find(|(t, f, _)| *t == ty && *f == name)?;
    Some(r.2)
}

#[cfg(test)]
mod tests;
