//! The read tool's executor: a query of the subset, checked against the SDL and run over a snapshot.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use detached_core::council::tree;
use detached_core::docs::{Doc, Docs, Kind as DocKind, Section};
use detached_core::env::Env;
use detached_core::forge;
use detached_core::playbooks;
use detached_core::processes::{Agents, gate};
use detached_core::skills::{self, Skill, Source};
use detached_core::state::AppState;
use detached_core::types::{
    FileChange, Issue, MergeRequest, MrState, Pipeline, PipelineStatus, Project, Provider,
    RepoInfo, RepoStatus, Thread,
};
use graphql_parser::Pos;
use graphql_parser::query::{
    Definition, Document, OperationDefinition, Selection, SelectionSet, Value as Gql, parse_query,
};
use graphql_parser::schema::{self, ObjectType, Type, TypeDefinition, parse_schema};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::inbox::{Inbox, Message};

const SDL: &str = include_str!("schema.graphql");
const DEPTH: usize = 8;
const SIZE: usize = 256 * 1024;
const LOG_LINES: usize = 100;
const JOB_LOG_LINES: usize = 200;
const PAGE_BYTES: usize = 32 * 1024;
const DIFF_MAX_BYTES: usize = 128 * 1024;

static SCHEMA: LazyLock<schema::Document<'static, &'static str>> =
    LazyLock::new(|| parse_schema(SDL).expect("the SDL parses"));

/// A scoped snapshot with the backend handles for git and repo store reads.
#[derive(Default)]
pub struct Snap {
    pub repos: Vec<RepoSnap>,
    pub knowledge: Vec<RepoInfo>,
    pub catalog: Option<String>,
    pub mission: Option<(String, String)>,
    pub awaiting_repos: Vec<detached_core::sessions::Member>,
    pub session_needs_repos: bool,
    pub current: Option<String>,
    pub sessions: Vec<SessionSnap>,
    pub councils: Vec<CouncilSnap>,
    pub council_disk: Option<CouncilDisk>,
    pub env: Option<Env>,
    pub core: Option<Arc<AppState>>,
    pub workspace: Option<String>,
    pub allow_plugins: bool,
    pub gate_logs: bool,
    /// When set, limits `Repo.mr(number)` to that MR alone (Some(None) hides all MRs).
    pub subject_mr: Option<Option<u64>>,
    /// `None` denies all plugin reads; `Some(ws)` resolves plugins in that workspace.
    pub plugins_ws: Option<Option<String>>,
    /// The asking session's messages, and the ids of the others in its group.
    pub inbox: Arc<Inbox>,
    pub group: Vec<String>,
    /// Active skills across the session's sources; None until asked for and loaded.
    pub skills: Option<Result<Vec<Skill>, String>>,
}

pub struct CouncilDisk {
    pub owner: bool,
    pub askers: Vec<String>,
}

#[derive(Serialize)]
pub struct CouncilSnap {
    pub run: String,
    pub repo: String,
    pub mode: String,
    pub stage: Option<String>,
    /// Name, role, model and state.
    pub participants: Vec<[String; 4]>,
    pub findings: Vec<FindingSnap>,
}

#[derive(Serialize)]
pub struct FindingSnap {
    pub id: String,
    pub severity: String,
    pub file: String,
    pub line: u32,
    pub title: String,
    pub body: String,
    pub verdict: Option<String>,
}

fn council_snap(
    run: String,
    repo: String,
    mode: String,
    state: &detached_core::council::record::State,
) -> CouncilSnap {
    let findings = state.findings.iter().map(|f| FindingSnap {
        id: f.id.clone(),
        severity: serde_json::to_value(f.finding.severity)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default(),
        file: f.finding.file.clone(),
        line: f.finding.line,
        title: f.finding.title.clone(),
        body: f.finding.body.clone(),
        verdict: f
            .verdict
            .as_ref()
            .map(|_| detached_core::council::record::verdict(f)),
    });
    let participants = state.participants.iter().map(|x| {
        [
            x.name.clone(),
            x.role.clone(),
            x.model.clone(),
            format!("{:?}", x.status).to_lowercase(),
        ]
    });
    CouncilSnap {
        run,
        repo,
        mode,
        stage: state.stage.map(|s| format!("{s:?}").to_lowercase()),
        participants: participants.collect(),
        findings: findings.collect(),
    }
}

pub struct RepoSnap {
    pub info: RepoInfo,
    /// None while it loads.
    pub status: Option<Result<RepoStatus, String>>,
    /// By whether they are the open ones alone; a list not here was not asked for yet.
    pub mrs: Vec<(bool, Result<Vec<MergeRequest>, String>)>,
    /// The ones that load; None until asked for and loaded.
    pub skills: Option<Result<Vec<Skill>, String>>,
    /// None until asked for and loaded.
    pub docs: Option<Result<Docs, String>>,
    /// The definitions that load; None until asked for and loaded.
    pub processes: Option<Result<Vec<ProcSnap>, String>>,
}

pub struct ProcSnap {
    pub name: String,
    pub command: String,
    pub agents: Agents,
    pub state: &'static str,
    pub exit: Option<i32>,
    pub ready: bool,
    /// None where agents may not read it.
    pub log: Option<Vec<String>>,
}

pub struct SessionSnap {
    pub id: String,
    pub provider: String,
    pub model: Option<String>,
    pub title: Option<String>,
    pub state: &'static str,
    pub repo: String,
}

/// What a field found not loaded.
#[derive(Clone, Debug, PartialEq)]
pub enum Need {
    Status(String),
    Mrs(String, bool),
    Skills(String),
    SessionSkills,
    Docs(String),
    Processes(String),
}

type ReadOffsets = HashMap<String, usize>;

pub fn run(snap: &Snap, query: &str) -> Result<(Value, Vec<Need>, ReadOffsets), String> {
    let doc = parse_query::<&str>(query).map_err(|e| format!("The query does not parse: {e}"))?;
    let mut shadowed = HashSet::new();
    let set = check(&doc, &mut shadowed)?;
    let c = Ctx {
        snap,
        shadowed,
        needs: RefCell::default(),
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
    needs: RefCell<Vec<Need>>,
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

type Args<'q> = [(&'q str, Gql<'q, &'q str>)];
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
            "DAY" => detached_core::usage::GroupBy::Day,
            _ => detached_core::usage::GroupBy::Provider,
        };
        let report = detached_core::usage::report(core, period).map_err(|e| e.to_string())?;
        Ok(Out::Row(usage_report_row(
            period_word,
            group_word,
            group,
            &report,
        )))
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
        let want_run = text(a, "run");
        let want_repo = text(a, "repo");
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        for p in &c.snap.councils {
            if want_run.is_none_or(|r| p.run == r) && want_repo.is_none_or(|r| p.repo == r) {
                seen.insert((p.repo.clone(), p.run.clone()));
                rows.push(serde_json::to_value(p).map_err(|e| e.to_string())?);
            }
        }
        if let (Some(disk), Some(core)) = (&c.snap.council_disk, c.snap.core.as_deref()) {
            let mut seen_dirs = HashSet::new();
            for repo in c
                .snap
                .repos
                .iter()
                .map(|r| r.info.path.as_str())
                .filter(|r| want_repo.is_none_or(|w| *r == w))
            {
                let Ok(list) = detached_core::council::run::records_view(
                    core,
                    std::path::Path::new(repo),
                    true,
                ) else {
                    continue;
                };
                for (_, run, dir) in list {
                    if want_run.is_some_and(|w| run != w) || !seen_dirs.insert(dir.clone()) {
                        continue;
                    }
                    let Ok(events) = detached_core::council::record::read(&dir) else {
                        continue;
                    };
                    let state = detached_core::council::record::State::replay(&events);
                    let run_repo = state
                        .started
                        .as_ref()
                        .map_or(repo, |s| s.subject.repo.as_str());
                    if state.ended.is_none()
                        || want_repo.is_some_and(|w| w != run_repo)
                        || (!disk.owner
                            && (!c.snap.repos.iter().any(|r| r.info.path == run_repo)
                                || !state.askers.iter().any(|a| disk.askers.contains(a))))
                        || !seen.insert((run_repo.to_owned(), run.clone()))
                    {
                        continue;
                    }
                    let mode = state
                        .started
                        .as_ref()
                        .map(|s| s.mode.clone())
                        .unwrap_or_default();
                    let snap = council_snap(run, run_repo.to_owned(), mode, &state);
                    rows.push(serde_json::to_value(snap).map_err(|e| e.to_string())?);
                }
            }
        }
        Ok(Out::Rows(rows))
    }),
    ("Council", "run", |_, n, _| {
        Ok(Out::Value(n.row()["run"].clone()))
    }),
    ("Council", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("Council", "mode", |_, n, _| {
        Ok(Out::Value(n.row()["mode"].clone()))
    }),
    ("Council", "stage", |_, n, _| {
        Ok(Out::Value(n.row()["stage"].clone()))
    }),
    ("Council", "participants", |_, n, _| {
        Ok(Out::Rows(
            n.row()["participants"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        ))
    }),
    ("Council", "findings", |_, n, _| {
        Ok(Out::Rows(
            n.row()["findings"].as_array().cloned().unwrap_or_default(),
        ))
    }),
    ("Participant", "name", |_, n, _| {
        Ok(Out::Value(n.row()[0].clone()))
    }),
    ("Participant", "role", |_, n, _| {
        Ok(Out::Value(n.row()[1].clone()))
    }),
    ("Participant", "model", |_, n, _| {
        Ok(Out::Value(n.row()[2].clone()))
    }),
    ("Participant", "state", |_, n, _| {
        Ok(Out::Value(n.row()[3].clone()))
    }),
    ("Finding", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("Finding", "severity", |_, n, _| {
        Ok(Out::Value(n.row()["severity"].clone()))
    }),
    ("Finding", "file", |_, n, _| {
        Ok(Out::Value(n.row()["file"].clone()))
    }),
    ("Finding", "line", |_, n, _| {
        Ok(Out::Value(n.row()["line"].clone()))
    }),
    ("Finding", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("Finding", "body", |_, n, _| {
        Ok(Out::Value(n.row()["body"].clone()))
    }),
    ("Finding", "verdict", |_, n, _| {
        Ok(Out::Value(n.row()["verdict"].clone()))
    }),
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

fn playbook_info_row(info: playbooks::PlaybookInfo) -> Value {
    let source = match info.source {
        playbooks::Source::Local => "LOCAL",
        playbooks::Source::Shared => "SHARED",
        playbooks::Source::Plugin => "PLUGIN",
        playbooks::Source::Builtin => "BUILTIN",
    };
    json!({
        "name": info.name,
        "source": source,
        "plugin": info.plugin,
        "title": info.title,
    })
}

fn tracker_status_category(cat: detached_core::tracker::StatusCategory) -> &'static str {
    match cat {
        detached_core::tracker::StatusCategory::Todo => "todo",
        detached_core::tracker::StatusCategory::InProgress => "inProgress",
        detached_core::tracker::StatusCategory::Done => "done",
        detached_core::tracker::StatusCategory::Unknown => "unknown",
    }
}

fn tracker_transition_row(t: &detached_core::tracker::Transition) -> Value {
    json!({
        "id": t.id,
        "name": t.name,
        "toStatus": t.to_status,
        "toCategory": tracker_status_category(t.to_category),
    })
}

fn tracker_issue_row(
    issue: &detached_core::tracker::Issue,
    transitions: Option<&[detached_core::tracker::Transition]>,
    source: Option<&detached_core::tracker::TrackerSource>,
) -> Value {
    let category = tracker_status_category(issue.status_category);
    let comments: Vec<Value> = issue
        .comments
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "author": c.author,
                "body": c.body,
                "created": c.created.to_string(),
            })
        })
        .collect();
    let mut row = json!({
        "key": issue.key,
        "summary": issue.summary,
        "status": issue.status,
        "statusCategory": category,
        "issueType": issue.issue_type,
        "priority": issue.priority,
        "assignee": issue.assignee,
        "reporter": issue.reporter,
        "project": issue.project,
        "description": issue.description,
        "url": issue.web_url,
        "comments": comments,
    });
    if let Some(trs) = transitions {
        row["_transitions"] = Value::Array(trs.iter().map(tracker_transition_row).collect());
    }
    if let Some(src) = source {
        row["_source"] = json!(src);
    }
    row
}

impl<'a> Node<'a> {
    fn repo(self) -> &'a RepoSnap {
        let Node::Repo(r) = self else { unreachable!() };
        r
    }
    fn status(self) -> &'a RepoStatus {
        let Node::Status(s, _) = self else {
            unreachable!()
        };
        s
    }
    fn file(self) -> &'a FileChange {
        let Node::File(f, _, _) = self else {
            unreachable!()
        };
        f
    }
    fn skill(self) -> &'a Skill {
        let Node::Skill(s) = self else { unreachable!() };
        s
    }
    fn doc(self) -> (&'a Doc, Option<&'a Section>) {
        let Node::Doc(d, s) = self else {
            unreachable!()
        };
        (d, s)
    }
    fn proc(self) -> &'a ProcSnap {
        let Node::Proc(p) = self else { unreachable!() };
        p
    }
    fn session(self) -> &'a SessionSnap {
        let Node::Session(s) = self else {
            unreachable!()
        };
        s
    }
    fn message(self) -> &'a Message {
        let Node::Message(m, ..) = self else {
            unreachable!()
        };
        m
    }
    fn row(self) -> &'a Value {
        let Node::Row(v) = self else { unreachable!() };
        v
    }
}

impl<'a> Ctx<'a> {
    fn mission(&self) -> Result<Option<&Value>, String> {
        let Some(owner) = &self.snap.mission else {
            return Ok(None);
        };
        self.mission.get_or_init(|| {
            let core = self.snap.core.as_deref().ok_or("The mission store is unavailable.")?;
            let mission = detached_core::sessions::mission::get(core, owner).map_err(|e| e.to_string())?;
            let playbook = mission.brief.playbook.as_deref().unwrap_or({
                if !mission.brief.decisions.is_empty() { "brainstorm" }
                else if !mission.brief.loops.is_empty() { "loop" }
                else { "work" }
            });
            Ok(json!({
                "revision": mission.revision, "stage": mission.stage(), "goal": mission.brief.goal,
                "limits": mission.brief.limits, "acceptance": mission.brief.acceptance,
                "verification": mission.brief.verification, "missing": mission.missing(),
                "decisions": mission.brief.decisions, "playbook": playbook, "nextStep": mission.next_step(),
                "approvedBy": mission.approval.as_ref().map(|_| "owner"),
                "approvedAt": mission.approval.as_ref().map(|approval| approval.at.to_string()),
            }))
        }).as_ref().map(Some).map_err(String::clone)
    }

    fn read_revision(
        &self,
        repo: &std::path::Path,
        args: &Args<'_>,
        arg: &str,
    ) -> Result<Option<String>, String> {
        let revision = text(args, arg);
        if word(args, "source") == Some("WORKTREE") {
            if revision.is_some() {
                return Err(format!("Omit {arg} when reading the working tree."));
            }
            return Ok(None);
        }
        let revision = revision.ok_or_else(|| format!("Supply {arg} when reading a revision."))?;
        tree::revision(self.env()?, repo, revision)
            .map(Some)
            .map_err(|e| e.to_string())
    }

    fn read_result(
        &self,
        repo: &std::path::Path,
        path: Option<&str>,
        rev: Option<String>,
        text: Option<String>,
    ) -> Value {
        let source = if rev.is_some() {
            "REVISION"
        } else {
            "WORKTREE"
        };
        let revision = rev.or_else(|| tree::revision(self.env().ok()?, repo, "HEAD").ok());
        json!({"path": path, "text": text, "repo": repo, "source": source, "revision": revision})
    }

    fn search(&self, repo: &std::path::Path, args: &Args<'_>) -> Result<Out<'a>, String> {
        let limit = int(args, "limit").map_or(100, |l| l.clamp(0, 1000) as usize);
        let pattern = text(args, "pattern").unwrap_or_default();
        let rev = self.read_revision(repo, args, "rev")?;
        let matches = match rev.as_deref() {
            Some(rev) => tree::search(self.env()?, repo, rev, pattern, limit),
            None => tree::search_worktree(self.env()?, repo, pattern, limit),
        }
        .map_err(|e| e.to_string())?;
        let source = if rev.is_some() {
            "REVISION"
        } else {
            "WORKTREE"
        };
        let revision = rev.or_else(|| tree::revision(self.env().ok()?, repo, "HEAD").ok());
        Ok(Out::Rows(matches.into_iter().map(|(path, line, text)| json!({
            "path": path, "line": line, "text": text, "repo": repo, "source": source, "revision": revision,
        })).collect()))
    }

    fn available(&self) -> Result<Option<&[RepoInfo]>, String> {
        let Some(workspace) = &self.snap.catalog else {
            return Ok(None);
        };
        self.available
            .get_or_init(|| {
                let core = self
                    .snap
                    .core
                    .as_deref()
                    .ok_or("Workspace repositories are unavailable")?;
                detached_core::sessions::assembly_repositories(core, workspace)
                    .map_err(|e| e.to_string())
            })
            .as_deref()
            .map(Some)
            .map_err(String::clone)
    }

    fn next_step(&self) -> Option<&'static str> {
        let available = self.available().ok().flatten()?;
        if !self.snap.awaiting_repos.is_empty() {
            return Some(
                "Review awaitingRepos and resolve the checkout status before assigning its work.",
            );
        }
        if !self.snap.session_needs_repos {
            return None;
        }
        Some(if available.is_empty() {
            "Ask the owner to add a repository to this workspace."
        } else {
            "Select the needed repository from workspace.available and use assemble when ready to attach it."
        })
    }

    fn delivered(&self, m: &Message, end: usize) {
        if !m.read && (end > m.read_bytes || end == m.text.len()) {
            let mut read = self.read.borrow_mut();
            let bytes = read.entry(m.id.clone()).or_default();
            *bytes = (*bytes).max(end);
        }
    }

    fn inbox_page(&self, args: &Args<'_>) -> Result<Out<'a>, String> {
        // A JSON-escaped control byte can take six bytes in the result.
        const BYTES: usize = 32 * 1024;
        let limit = int(args, "limit").unwrap_or(50);
        if !(1..=100).contains(&limit) {
            return Err("The inbox page limit must be between 1 and 100.".into());
        }
        let messages = &self.snap.inbox.messages;
        let (mut index, mut start) = (0, 0);
        if let Some(cursor) = text(args, "after") {
            let invalid = "Invalid cursor for this inbox.";
            let (offset, id) = cursor.split_once(':').ok_or(invalid)?;
            index = messages.iter().position(|m| m.id == id).ok_or(invalid)?;
            let m = &messages[index];
            start = offset.parse().map_err(|_| invalid)?;
            if !m.text.is_char_boundary(start) {
                return Err(invalid.into());
            }
            if start == m.text.len() {
                index += 1;
                start = 0;
            } else if !m.read && start > m.read_bytes {
                return Err("Read the preceding inbox text before continuing.".into());
            }
        }
        let all = boolean(args, "all") == Some(true);
        let mut page = Vec::new();
        let mut left = BYTES;
        for m in &messages[index..] {
            if m.read && !all && start == 0 {
                continue;
            }
            if !page.is_empty() && m.text.len() > left {
                break;
            }
            let mut end = start + (m.text.len() - start).min(left);
            while !m.text.is_char_boundary(end) {
                end -= 1;
            }
            page.push(Node::Message(m, start, end));
            if end < m.text.len() || page.len() == limit as usize {
                break;
            }
            left -= end - start;
            start = 0;
        }
        Ok(Out::List(page))
    }

    fn env(&self) -> Result<&'a Env, String> {
        self.snap
            .env
            .as_ref()
            .ok_or_else(|| "git is not reachable here".into())
    }

    fn path(&self, n: Node<'a>) -> &'a std::path::Path {
        std::path::Path::new(&n.repo().info.path)
    }

    fn repo(&self, path: Option<&str>) -> Option<Node<'a>> {
        let r = self
            .snap
            .repos
            .iter()
            .find(|r| Some(r.info.path.as_str()) == path)?;
        Some(Node::Repo(r))
    }

    fn status(&self, r: &'a RepoSnap) -> Result<&'a RepoStatus, String> {
        match &r.status {
            Some(Ok(s)) => Ok(s),
            Some(Err(e)) => Err(format!("{}'s status: {e}", r.info.name)),
            None => {
                self.needs
                    .borrow_mut()
                    .push(Need::Status(r.info.path.clone()));
                Err(format!("{}'s status did not load in time", r.info.name))
            }
        }
    }

    fn mrs(&self, r: &'a RepoSnap, state: Option<&str>) -> Result<Out<'a>, String> {
        let open = state == Some("OPENED");
        let Some((_, listed)) = r.mrs.iter().find(|(o, _)| *o == open) else {
            let need = Need::Mrs(r.info.path.clone(), open);
            self.needs.borrow_mut().push(need);
            return Err(format!(
                "{}'s merge requests did not load in time",
                r.info.name
            ));
        };
        let listed = listed
            .as_ref()
            .map_err(|e| format!("{}'s merge requests: {e}", r.info.name))?;
        let of = |m: &&MergeRequest| state.is_none_or(|s| mr_state(&m.state) == s);
        Ok(Out::Rows(
            listed
                .iter()
                .filter(of)
                .map(|m| mr_row(&r.info.path, m, false))
                .collect(),
        ))
    }

    fn core(&self) -> Result<&AppState, String> {
        self.snap
            .core
            .as_deref()
            .ok_or_else(|| "Forge is unavailable.".into())
    }

    fn full_mr(&self, repo: &str, number: u64) -> Result<MergeRequest, String> {
        let key = (repo.to_string(), number);
        if let Some(cached) = self.full_mrs.borrow().get(&key) {
            return Ok(cached.clone());
        }
        let mr = forge::get_mr(self.core()?, std::path::Path::new(repo), number)
            .map_err(|e| e.to_string())?;
        self.full_mrs.borrow_mut().insert(key, mr.clone());
        Ok(mr)
    }

    fn mr_row_full(&self, row: &Value) -> Result<Value, String> {
        if row["_full"] == true || self.snap.core.is_none() {
            return Ok(row.clone());
        }
        let repo = row["_repo"].as_str().unwrap_or_default();
        let number = row["_number"].as_u64().unwrap_or_default();
        let mr = self.full_mr(repo, number)?;
        Ok(mr_row(repo, &mr, true))
    }

    fn mr_field(&self, row: &Value, field: &str) -> Result<Out<'a>, String> {
        Ok(Out::Value(self.mr_row_full(row)?[field].clone()))
    }

    fn repo_mr(&self, r: &'a RepoSnap, args: &Args<'_>) -> Result<Out<'a>, String> {
        let number = positive_u64(args, "number", "Merge request number")?;
        if self
            .snap
            .subject_mr
            .is_some_and(|allowed| allowed != Some(number))
        {
            return Ok(Out::Value(Value::Null));
        }
        let mr = self.full_mr(&r.info.path, number)?;
        Ok(Out::Row(mr_row(&r.info.path, &mr, true)))
    }

    fn repo_issue(&self, r: &'a RepoSnap, args: &Args<'_>) -> Result<Out<'a>, String> {
        let number = positive_u64(args, "number", "Issue number")?;
        let issue = forge::get_issue(self.core()?, std::path::Path::new(&r.info.path), number)
            .map_err(|e| e.to_string())?;
        Ok(Out::Row(issue_row(&issue)))
    }

    fn repo_pipelines(&self, r: &'a RepoSnap, args: &Args<'_>) -> Result<Out<'a>, String> {
        let all = boolean(args, "all") == Some(true);
        let list = forge::list_pipelines(self.core()?, std::path::Path::new(&r.info.path), all)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            list.iter().map(|p| pipeline_row(&r.info.path, p)).collect(),
        ))
    }

    fn mr_threads(&self, row: &Value) -> Result<Out<'a>, String> {
        let repo = row["_repo"].as_str().unwrap_or_default();
        let number = row["_number"].as_u64().unwrap_or_default();
        let threads = forge::mr_threads(self.core()?, std::path::Path::new(repo), number)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(threads.iter().map(thread_row).collect()))
    }

    fn mr_pipelines(&self, row: &Value) -> Result<Out<'a>, String> {
        let repo = row["_repo"].as_str().unwrap_or_default();
        let number = row["_number"].as_u64().unwrap_or_default();
        let list = forge::mr_pipelines(self.core()?, std::path::Path::new(repo), number)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            list.iter().map(|p| pipeline_row(repo, p)).collect(),
        ))
    }

    fn mr_diff(&self, row: &Value, args: &Args<'_>) -> Result<Out<'a>, String> {
        let repo = row["_repo"].as_str().unwrap_or_default();
        let number = row["_number"].as_u64().unwrap_or_default();
        let offset = usize::try_from(int(args, "offset").unwrap_or(0))
            .map_err(|_| "The diff offset must be nonnegative.")?;
        let limit =
            int(args, "limit").map_or(PAGE_BYTES, |l| l.clamp(1, DIFF_MAX_BYTES as i64) as usize);
        let path = text(args, "path");
        let mr = self.full_mr(repo, number)?;
        let base = match mr.provider {
            Provider::Gitlab | Provider::GitlabSelfHosted => mr.base_sha.clone(),
            _ => detached_core::api::merge_base(self.core()?, repo, &mr.base_sha, &mr.head_sha)
                .unwrap_or_else(|_| mr.base_sha.clone()),
        };
        let full = tree::diff(
            self.env()?,
            std::path::Path::new(repo),
            &base,
            &mr.head_sha,
            path.as_slice(),
        )
        .map_err(|e| e.to_string())?;
        let (chunk, next_offset, complete) = slice_utf8(&full, offset, limit);
        Ok(Out::Row(json!({
            "path": path,
            "text": chunk,
            "nextOffset": next_offset,
            "complete": complete,
            "repo": repo,
            "base": base,
            "head": mr.head_sha,
        })))
    }

    fn pipeline_jobs(&self, row: &Value) -> Result<Out<'a>, String> {
        let repo = row["_repo"].as_str().unwrap_or_default();
        let id = row["_id"].as_u64().unwrap_or_default();
        let project: Project =
            serde_json::from_value(row["_project"].clone()).map_err(|e| e.to_string())?;
        let stages = forge::pipeline_jobs(self.core()?, std::path::Path::new(repo), &project, id)
            .map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        for stage in stages {
            for job in stage.jobs {
                rows.push(json!({
                    "id": job.id.to_string(),
                    "name": job.name,
                    "stage": stage.name,
                    "status": pipeline_status(&job.status),
                    "duration": job.duration,
                    "_repo": repo,
                    "_project": row["_project"],
                    "_id": job.id,
                }));
            }
        }
        Ok(Out::Rows(rows))
    }

    fn job_log(&self, row: &Value, args: &Args<'_>) -> Result<Out<'a>, String> {
        let tail = int(args, "tail");
        let page = int(args, "page");
        if tail.is_some() && page.is_some() {
            return Err("Pass either tail or page, not both.".into());
        }
        if tail.is_some_and(|n| n <= 0) {
            return Err("tail must be positive.".into());
        }
        if page.is_some_and(|p| p <= 0) {
            return Err("page must be at least 1.".into());
        }
        if tail.is_none() && page.is_none() && row["status"].as_str() != Some("FAILED") {
            return Ok(Out::Value(Value::Null));
        }
        let repo = row["_repo"].as_str().unwrap_or_default();
        let id = row["_id"].as_u64().unwrap_or_default();
        let project: Project =
            serde_json::from_value(row["_project"].clone()).map_err(|e| e.to_string())?;
        let chunk = forge::job_log(self.core()?, std::path::Path::new(repo), &project, id, 0)
            .map_err(|e| e.to_string())?;
        let clean = forge::strip_ansi(&chunk.text);
        let text = if let Some(p) = page {
            let start = ((p as usize) - 1).saturating_mul(JOB_LOG_LINES);
            let joined = clean
                .lines()
                .skip(start)
                .take(JOB_LOG_LINES)
                .collect::<Vec<_>>()
                .join("\n");
            cap_head(&joined, PAGE_BYTES)
        } else {
            let want = tail.map_or(JOB_LOG_LINES, |n| n.min(5000) as usize);
            let lines: Vec<&str> = clean.lines().collect();
            let from = lines.len().saturating_sub(want);
            let joined = lines[from..].join("\n");
            cap_tail(&joined, PAGE_BYTES)
        };
        val(text)
    }

    fn skills(&self, r: &'a RepoSnap, query: Option<&str>) -> Result<Out<'a>, String> {
        match &r.skills {
            Some(Ok(all)) => Ok(Out::List(
                skills::find(all, query, None)
                    .into_iter()
                    .map(Node::Skill)
                    .collect(),
            )),
            Some(Err(e)) => Err(format!("{}'s skills: {e}", r.info.name)),
            None => {
                self.needs
                    .borrow_mut()
                    .push(Need::Skills(r.info.path.clone()));
                Err(format!("{}'s skills did not load in time", r.info.name))
            }
        }
    }

    fn session_skills(&self, query: Option<&str>, name: Option<&str>) -> Result<Out<'a>, String> {
        match &self.snap.skills {
            Some(Ok(all)) => Ok(Out::List(
                skills::find(all, query, name)
                    .into_iter()
                    .map(Node::Skill)
                    .collect(),
            )),
            Some(Err(e)) => Err(format!("skills: {e}")),
            None => {
                self.needs.borrow_mut().push(Need::SessionSkills);
                Err("skills did not load in time".into())
            }
        }
    }

    fn docs(&self, r: &'a RepoSnap, query: Option<&str>) -> Result<Out<'a>, String> {
        let docs = match &r.docs {
            Some(Ok(d)) => d,
            Some(Err(e)) => return Err(format!("{}'s docs: {e}", r.info.name)),
            None => {
                self.needs
                    .borrow_mut()
                    .push(Need::Docs(r.info.path.clone()));
                return Err(format!("{}'s docs did not load in time", r.info.name));
            }
        };
        if !docs.index
            && !docs
                .all
                .iter()
                .any(|d| d.error.is_none() && matches!(d.kind, DocKind::Plan | DocKind::Decision))
        {
            return Err(format!("{} has no docs/INDEX.md", r.info.name));
        }
        let hits = docs.find(query.unwrap_or_default()).into_iter();
        Ok(Out::List(
            hits.map(|h| Node::Doc(h.doc, h.section)).collect(),
        ))
    }

    fn processes(&self, r: &'a RepoSnap) -> Result<Out<'a>, String> {
        match &r.processes {
            Some(Ok(all)) => Ok(Out::List(all.iter().map(Node::Proc).collect())),
            Some(Err(e)) => Err(format!("{}'s processes: {e}", r.info.name)),
            None => {
                self.needs
                    .borrow_mut()
                    .push(Need::Processes(r.info.path.clone()));
                Err(format!("{}'s processes did not load in time", r.info.name))
            }
        }
    }

    fn error(&self, message: String, path: &[Value]) {
        let e = json!({"message": message, "path": path});
        let mut errors = self.errors.borrow_mut();
        if errors.is_empty() {
            self.charge(r#","errors":[]"#.len());
        }
        self.charge(e.to_string().len() + "null,".len());
        errors.push(e);
    }

    fn charge(&self, bytes: usize) {
        self.size.set(self.size.get() + bytes);
    }

    fn over(&self) -> bool {
        self.size.get() > SIZE
    }
}

fn kind(f: &FileChange) -> &'static str {
    let has = |c| f.index == c || f.worktree == c;
    match () {
        _ if f.conflicted => "CONFLICTED",
        _ if f.index == '?' => "UNTRACKED",
        _ if has('R') || has('C') => "RENAMED",
        _ if has('A') => "ADDED",
        _ if has('D') => "DELETED",
        _ => "MODIFIED",
    }
}

fn usage_totals_row(t: &detached_core::usage::Totals) -> Value {
    let shares: Vec<Value> = t
        .limit_share
        .iter()
        .map(|(window, share)| json!({"window": window, "percent": share.latest()}))
        .collect();
    json!({
        "turns": t.turns,
        "inputTokens": t.input_tokens,
        "outputTokens": t.output_tokens,
        "cacheReadTokens": t.cache_read_tokens,
        "cacheWriteTokens": t.cache_write_tokens,
        "totalTokens": t.total_tokens(),
        "durationMs": t.duration_ms,
        "reportedCostUsd": t.reported_cost,
        "estimatedCostUsd": t.estimated_cost,
        "limitShare": shares,
    })
}

fn usage_report_row(
    period: &str,
    group_by: &str,
    group: detached_core::usage::GroupBy,
    report: &detached_core::usage::Report,
) -> Value {
    use detached_core::usage::GroupBy;
    let map_rows = |rows: &[detached_core::usage::Row]| -> Vec<Value> {
        rows.iter()
            .map(|r| {
                json!({
                    "key": r.key,
                    "label": r.label,
                    "provider": Value::Null,
                    "repo": Value::Null,
                    "totals": usage_totals_row(&r.totals),
                })
            })
            .collect()
    };
    let rows: Vec<Value> = match group {
        GroupBy::Provider => map_rows(&report.by_provider),
        GroupBy::Model => map_rows(&report.by_model),
        GroupBy::Repo => map_rows(&report.by_repo),
        GroupBy::Kind => map_rows(&report.by_kind),
        GroupBy::Session => report
            .by_session
            .iter()
            .map(|s| {
                json!({
                    "key": s.id,
                    "label": s.title,
                    "provider": s.provider,
                    "repo": s.repo,
                    "totals": usage_totals_row(&s.totals),
                })
            })
            .collect(),
        GroupBy::Day => report
            .by_day
            .iter()
            .map(|d| {
                json!({
                    "key": d.day,
                    "label": d.day,
                    "provider": Value::Null,
                    "repo": Value::Null,
                    "totals": usage_totals_row(&d.totals),
                })
            })
            .collect(),
    };
    json!({
        "period": period,
        "groupBy": group_by,
        "totals": usage_totals_row(&report.totals),
        "rows": rows,
    })
}

fn mr_state(s: &MrState) -> &'static str {
    match s {
        MrState::Open => "OPENED",
        MrState::Merged => "MERGED",
        MrState::Closed => "CLOSED",
    }
}

fn pipeline_status(s: &PipelineStatus) -> &'static str {
    match s {
        PipelineStatus::Pending => "PENDING",
        PipelineStatus::Running => "RUNNING",
        PipelineStatus::Success => "SUCCESS",
        PipelineStatus::Failed => "FAILED",
        PipelineStatus::Canceled => "CANCELED",
        PipelineStatus::Skipped => "SKIPPED",
        PipelineStatus::Manual => "MANUAL",
    }
}

fn mr_row(repo: &str, m: &MergeRequest, full: bool) -> Value {
    json!({
        "id": m.number.to_string(),
        "title": m.title,
        "description": m.description,
        "state": mr_state(&m.state),
        "draft": m.draft,
        "author": m.author,
        "sourceBranch": m.source_branch,
        "targetBranch": m.target_branch,
        "mergeable": m.state == MrState::Open && m.blocking.is_none() && !m.has_conflicts,
        "conflicts": m.has_conflicts,
        "blocking": m.blocking,
        "approvals": {
            "by": m.approved_by,
            "required": m.approvals_required,
        },
        "labels": m.labels,
        "url": m.web_url,
        "_repo": repo,
        "_number": m.number,
        "_full": full,
    })
}

fn thread_row(t: &Thread) -> Value {
    let notes: Vec<Value> = t
        .notes
        .iter()
        .map(|n| {
            json!({
                "id": n.id,
                "author": n.author,
                "body": n.body,
                "created": n.time.to_string(),
            })
        })
        .collect();
    json!({
        "id": t.id,
        "resolved": t.resolved,
        "resolvable": t.resolvable,
        "path": t.position.as_ref().map(|p| p.path.as_str()),
        "line": t.position.as_ref().map(|p| p.line),
        "outdated": t.position.as_ref().is_some_and(|p| p.outdated),
        "notes": notes,
    })
}

fn issue_row(i: &Issue) -> Value {
    let comments: Vec<Value> = i
        .notes
        .iter()
        .map(|n| {
            json!({
                "id": n.id,
                "author": n.author,
                "body": n.body,
                "created": n.time.to_string(),
            })
        })
        .collect();
    json!({
        "number": i.number,
        "title": i.title,
        "body": i.description,
        "state": i.state,
        "author": i.author,
        "labels": i.labels,
        "url": i.web_url,
        "comments": comments,
    })
}

fn pipeline_row(repo: &str, p: &Pipeline) -> Value {
    json!({
        "id": p.id.to_string(),
        "status": pipeline_status(&p.status),
        "ref": p.ref_,
        "sha": p.sha,
        "url": p.web_url,
        "created": p.created.to_string(),
        "_repo": repo,
        "_id": p.id,
        "_project": p.project,
    })
}

fn positive_u64(args: &Args<'_>, name: &str, label: &str) -> Result<u64, String> {
    let n = int(args, name).unwrap_or_default();
    if n <= 0 {
        return Err(format!("{label} must be positive."));
    }
    Ok(n as u64)
}

fn slice_utf8(s: &str, offset: usize, limit: usize) -> (&str, Option<usize>, bool) {
    if offset >= s.len() {
        return ("", None, true);
    }
    let mut start = offset;
    while start > 0 && !s.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + limit).min(s.len());
    while end > start && !s.is_char_boundary(end) {
        end -= 1;
    }
    if end == start {
        end = start + s[start..].chars().next().map_or(0, char::len_utf8);
    }
    let complete = end >= s.len();
    (&s[start..end], (!complete).then_some(end), complete)
}

fn cap_head(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_string();
    }
    let mut end = limit;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn cap_tail(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_string();
    }
    let mut start = s.len() - limit;
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_string()
}

fn arg<'v, 'q>(args: &'v Args<'q>, name: &str) -> Option<&'v Gql<'q, &'q str>> {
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
        Gql::Int(n) => n.as_i64(),
        _ => None,
    }
}

fn object<'a, 'q>(
    c: &Ctx<'a>,
    ty: &str,
    node: Node<'a>,
    set: &SelectionSet<'q, &'q str>,
    path: &mut Vec<Value>,
) -> Value {
    let mut out = Map::new();
    c.charge("{},".len());
    for f in set.items.iter().filter_map(|s| match s {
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

fn types() -> impl Iterator<Item = &'static TypeDefinition<'static, &'static str>> {
    SCHEMA.definitions.iter().filter_map(|d| match d {
        schema::Definition::TypeDefinition(t) => Some(t),
        _ => None,
    })
}

fn objects() -> impl Iterator<Item = &'static ObjectType<'static, &'static str>> {
    types().filter_map(|t| match t {
        TypeDefinition::Object(o) => Some(o),
        _ => None,
    })
}

fn field(ty: &str, name: &str) -> Option<&'static schema::Field<'static, &'static str>> {
    let o = objects().find(|o| o.name == ty)?;
    o.fields.iter().find(|f| f.name == name)
}

fn values(ty: &str) -> Option<Vec<&'static str>> {
    types().find_map(|t| match t {
        TypeDefinition::Enum(e) if e.name == ty => Some(e.values.iter().map(|v| v.name).collect()),
        _ => None,
    })
}

fn named<'t>(t: &Type<'t, &'t str>) -> &'t str {
    match t {
        Type::NamedType(n) => n,
        Type::ListType(t) | Type::NonNullType(t) => named(t),
    }
}

/// The query's selection, once it is in the subset and fits the SDL.
fn check<'d>(
    doc: &'d Document<'d, &'d str>,
    shadowed: &mut HashSet<Pos>,
) -> Result<&'d SelectionSet<'d, &'d str>, String> {
    let no = |what: &str| Err(format!("{what} are not supported: queries only."));
    let set = match &doc.definitions[..] {
        _ if doc
            .definitions
            .iter()
            .any(|d| matches!(d, Definition::Fragment(_))) =>
        {
            return no("Fragments");
        }
        [Definition::Operation(op)] => match op {
            OperationDefinition::SelectionSet(s) => s,
            OperationDefinition::Query(q) if !q.variable_definitions.is_empty() => {
                return no("Variables");
            }
            OperationDefinition::Query(q) if !q.directives.is_empty() => return no("Directives"),
            OperationDefinition::Query(q) => &q.selection_set,
            OperationDefinition::Mutation(_) => return no("Mutations"),
            OperationDefinition::Subscription(_) => return no("Subscriptions"),
        },
        _ => return Err("One query at a time.".into()),
    };
    if depth(set) > DEPTH {
        return Err(format!("The query is deeper than {DEPTH}."));
    }
    check_set(set, "Query", shadowed)?;
    Ok(set)
}

fn depth<'q>(set: &SelectionSet<'q, &'q str>) -> usize {
    let inner = set.items.iter().map(|s| match s {
        Selection::Field(f) => depth(&f.selection_set),
        Selection::InlineFragment(f) => depth(&f.selection_set),
        Selection::FragmentSpread(_) => 0,
    });
    inner.max().map_or(0, |d| d + 1)
}

fn check_set<'q>(
    set: &SelectionSet<'q, &'q str>,
    ty: &str,
    shadowed: &mut HashSet<Pos>,
) -> Result<(), String> {
    let no = |what: &str| Err(format!("{what} are not supported: queries only."));
    let mut keys = HashMap::new();
    for s in &set.items {
        let f = match s {
            Selection::Field(f) => f,
            _ => return no("Fragments"),
        };
        // An overwritten field must not acknowledge text missing from the response.
        if let Some(previous) = keys.insert(f.alias.unwrap_or(f.name), f.position) {
            shadowed.insert(previous);
        }
        if !f.directives.is_empty() {
            return no("Directives");
        }
        if f.name.starts_with("__") {
            return Err("Introspection is not supported: `{ schema }` returns the SDL.".into());
        }
        let field = field(ty, f.name).ok_or_else(|| format!("{ty} has no field `{}`.", f.name))?;
        for (name, v) in &f.arguments {
            if matches!(v, Gql::Variable(_)) {
                return no("Variables");
            }
            let a = field.arguments.iter().find(|a| a.name == *name);
            let a = a.ok_or_else(|| format!("`{}` takes no argument `{name}`.", f.name))?;
            if !fits(v, &a.value_type) {
                return Err(format!("`{}`'s `{name}` is a {}.", f.name, a.value_type));
            }
        }
        for a in &field.arguments {
            let given = f.arguments.iter().any(|(n, _)| *n == a.name);
            if matches!(a.value_type, Type::NonNullType(_)) && !given {
                return Err(format!("`{}` needs `{}`.", f.name, a.name));
            }
        }
        let inner = named(&field.field_type);
        match (
            objects().any(|o| o.name == inner),
            f.selection_set.items.is_empty(),
        ) {
            (true, true) => {
                return Err(format!(
                    "`{}` needs a selection of {inner}'s fields.",
                    f.name
                ));
            }
            (true, false) => check_set(&f.selection_set, inner, shadowed)?,
            (false, false) => {
                return Err(format!("`{}` is a {inner}: it takes no selection.", f.name));
            }
            (false, true) => {}
        }
    }
    Ok(())
}

fn fits<'q, 't>(v: &Gql<'q, &'q str>, ty: &Type<'t, &'t str>) -> bool {
    match (v, ty) {
        (Gql::Null, t) => !matches!(t, Type::NonNullType(_)),
        (v, Type::NonNullType(t)) => fits(v, t),
        (Gql::List(l), Type::ListType(t)) => l.iter().all(|v| fits(v, t)),
        (Gql::String(_), Type::NamedType("String" | "ID"))
        | (Gql::Int(_), Type::NamedType("Int"))
        | (Gql::Boolean(_), Type::NamedType("Boolean")) => true,
        (Gql::Enum(e), Type::NamedType(n)) => values(n).is_some_and(|v| v.contains(e)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap() -> Snap {
        let file = |path: &str, index, worktree| FileChange {
            path: path.into(),
            orig_path: None,
            index,
            worktree,
            conflicted: false,
        };
        let status = RepoStatus {
            branch: Some("main".into()),
            head: None,
            upstream: None,
            upstream_gone: false,
            ahead: 1,
            behind: 0,
            changes: vec![file("a.rs", 'M', '.'), file("new", '?', '?')],
            last_commit: None,
            in_progress: None,
        };
        let info = RepoInfo {
            path: "/w/app".into(),
            name: "app".into(),
            folder: "/w".into(),
            worktree_of: None,
            read_only: false,
        };
        Snap {
            repos: vec![RepoSnap {
                info,
                status: Some(Ok(status)),
                mrs: vec![],
                skills: None,
                docs: None,
                processes: None,
            }],
            current: Some("/w/app".into()),
            ..Snap::default()
        }
    }

    fn refused(query: &str) -> String {
        run(&snap(), query)
            .err()
            .unwrap_or_else(|| panic!("{query} ran"))
    }

    #[test]
    fn the_cookbook_s_queries_pass_the_schema() {
        let book = playbooks::load("cookbook", None).unwrap();
        let blocks: Vec<&str> = (book.split("```graphql\n").skip(1))
            .map(|b| b.split("```").next().unwrap())
            .collect();
        assert!(blocks.len() > 15);
        for q in blocks {
            run(&Snap::default(), q).unwrap_or_else(|e| panic!("{q}{e}"));
        }
    }

    #[test]
    fn a_queue_over_256_kib_fits_in_inbox_pages() {
        let mut snap = Snap::default();
        for i in 0..20 {
            Arc::make_mut(&mut snap.inbox).messages.push(Message {
                id: i.to_string(),
                from: "sender".into(),
                text: "\0".repeat(16 * 1024),
                reply_to: None,
                read: false,
                read_bytes: 0,
                report: false,
                worker: None,
            });
        }
        assert!(run(&snap, "{ inbox { text } }").is_err());
        let mut after = Value::Null;
        for i in (0..20).step_by(2) {
            let (out, _, read) = run(
                &snap,
                &format!("{{ inboxPage(after: {after}) {{ id text cursor }} }}"),
            )
            .unwrap();
            assert!(out.to_string().len() < SIZE);
            let rows = out["data"]["inboxPage"].as_array().unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0]["id"], i.to_string());
            assert_eq!(rows[1]["id"], (i + 1).to_string());
            assert_eq!(read.len(), 2);
            after = rows[1]["cursor"].clone();
        }
    }

    #[test]
    fn every_sdl_field_has_a_resolver_and_every_resolver_a_field() {
        for o in objects() {
            for f in &o.fields {
                assert!(resolver(o.name, f.name).is_some(), "{}.{}", o.name, f.name);
            }
        }
        for (ty, name, _) in RESOLVERS {
            assert!(field(ty, name).is_some(), "{ty}.{name} is not in the SDL");
        }
    }

    #[test]
    fn a_query_reads_the_snapshot_and_names_what_was_not_loaded() {
        let (out, needs, _) = run(
            &snap(),
            "{ schema workspace { current { name branch ahead status { changed staged \
                files(limit: 1) { path kind } } m: mrs(state: OPENED) { id } } } }",
        )
        .unwrap();
        assert_eq!(out["data"]["schema"], SDL);
        let current = &out["data"]["workspace"]["current"];
        assert_eq!(
            current["status"],
            json!({"changed": 2, "staged": 1, "files": [{"path": "a.rs", "kind": "MODIFIED"}]})
        );
        assert_eq!(
            (&current["branch"], &current["ahead"]),
            (&json!("main"), &json!(1))
        );
        assert_eq!(current["m"], Value::Null);
        assert_eq!(
            out["errors"][0]["path"],
            json!(["workspace", "current", "m"])
        );
        assert_eq!(needs, [Need::Mrs("/w/app".into(), true)]);
    }

    #[test]
    fn what_is_outside_the_subset_or_the_limits_is_refused_by_name() {
        for (query, said) in [
            ("{ ...F } fragment F on Query { schema }", "Fragments"),
            (
                "{ workspace { ... on Workspace { current { name } } } }",
                "Fragments",
            ),
            (
                "query($p: String!) { repo(path: $p) { name } }",
                "Variables",
            ),
            ("{ repo(path: $p) { name } }", "Variables"),
            ("{ schema @include(if: true) }", "Directives"),
            ("{ __schema { types { name } } }", "Introspection"),
            ("subscription { schema }", "Subscriptions"),
            ("mutation { schema }", "Mutations"),
            (
                "{ a { b { c { d { e { f { g { h { i } } } } } } } } }",
                "deeper than 8",
            ),
            ("{ workspace { nope } }", "Workspace has no field `nope`"),
            ("{ repo { name } }", "`repo` needs `path`"),
            (
                "{ workspace { current { mrs(state: OPEN) { id } } } }",
                "`mrs`'s `state`",
            ),
            ("{ workspace }", "needs a selection"),
            ("{ schema { x } }", "takes no selection"),
        ] {
            let e = refused(query);
            assert!(e.contains(said), "{query}: {e}");
        }
        let mut big = snap();
        let Some(Ok(status)) = &mut big.repos[0].status else {
            unreachable!()
        };
        let f = status.changes[0].clone();
        status.changes = (0..4000)
            .map(|i| FileChange {
                path: format!("{i:0>80}"),
                ..f.clone()
            })
            .collect();
        let e = run(
            &big,
            "{ workspace { repos { status { files { path } } } } }",
        )
        .unwrap_err();
        assert!(e.contains("256 KB"), "{e}");
        assert!(
            run(
                &big,
                "{ workspace { repos { status { files(limit: 10) { path } } } } }"
            )
            .is_ok()
        );
    }

    #[test]
    fn aliases_stop_the_build_once_past_the_limit() {
        let mut snap = snap();
        snap.repos[0].status = None;
        let aliases: String = (0..20_000)
            .map(|i| format!("s{i}: status {{ changed }} "))
            .collect();
        let query = format!("{{ workspace {{ repos {{ {aliases} }} }} }}");
        assert!(run(&snap, &query).unwrap_err().contains("256 KB"));
        let doc = parse_query::<&str>(&query).unwrap();
        let mut shadowed = HashSet::new();
        let set = check(&doc, &mut shadowed).unwrap();
        let c = Ctx {
            snap: &snap,
            shadowed,
            needs: RefCell::default(),
            available: OnceCell::new(),
            mission: OnceCell::new(),
            full_mrs: RefCell::default(),
            errors: RefCell::default(),
            read: RefCell::default(),
            size: Cell::default(),
        };
        object(&c, "Query", Node::Query, set, &mut vec![]);
        assert!(c.needs.borrow().len() < 5000);
    }

    #[test]
    fn skills_query_returns_plugin_skill_body_files_and_file_text() {
        let dir = tempfile::tempdir().unwrap();
        let skill_dir = dir.path().join("find-docs");
        std::fs::create_dir_all(skill_dir.join("references")).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\ndescription: Search Outline before asking\n---\nSearch Outline first.",
        )
        .unwrap();
        std::fs::write(skill_dir.join("references/api.md"), "POST /api/search").unwrap();
        let mut snap = snap();
        let (_, needs, _) = run(&snap, r#"{ skills(query: "outline") { name } }"#).unwrap();
        assert_eq!(needs, [Need::SessionSkills]);
        snap.skills = Some(Ok(vec![Skill {
            name: "find-docs".into(),
            source: Source::Plugin,
            repo: None,
            plugin: Some(detached_core::skills::PluginSource {
                id: "outline".into(),
                name: "Outline".into(),
            }),
            path: skill_dir,
            description: Some("Search Outline before asking".into()),
            hash: None,
            trusted: true,
            disabled: false,
            error: None,
            overridden: None,
        }]));
        let (out, needs, _) = run(
            &snap,
            r#"{ skills(query: "outline") { name source plugin description body files guide: file(path: "references/api.md") } }"#,
        )
        .unwrap();
        assert!(needs.is_empty());
        assert!(out.get("errors").is_none(), "{out}");
        assert_eq!(
            out["data"]["skills"],
            json!([{
                "name": "find-docs",
                "source": "PLUGIN",
                "plugin": "Outline",
                "description": "Search Outline before asking",
                "body": "---\ndescription: Search Outline before asking\n---\nSearch Outline first.",
                "files": ["SKILL.md", "references/api.md"],
                "guide": "POST /api/search",
            }])
        );
        let (empty, _, _) = run(&snap, r#"{ skills(query: "nonexistent") { name } }"#).unwrap();
        assert_eq!(empty["data"]["skills"], json!([]));
    }

    #[test]
    fn usage_query_returns_period_totals_and_grouped_rows() {
        let sb = detached_core::git::testutil::Sandbox::new();
        let now = detached_core::os::now_ms() as i64;
        let store = detached_core::run_record::Store::open_global(&sb.state).unwrap();
        store
            .save_turn(&detached_core::run_record::TurnRecord {
                id: "u1".into(),
                session: "s1".into(),
                provider: "claude".into(),
                kind: detached_core::run_record::TurnKind::Mission,
                finished_at_ms: now,
                metrics: detached_core::run_record::Metrics {
                    model: Some("claude-sonnet-4".into()),
                    tokens: Some((400, 100)),
                    cache_read: Some(50),
                    cache_write: Some(25),
                    duration_ms: 1200,
                    limit_share: vec![detached_core::run_record::LimitShare {
                        window: "5h".into(),
                        percent: 1.5,
                        resets_at_ms: 10,
                    }],
                },
                outcome: detached_core::run_record::TurnOutcome::Stopped(
                    detached_core::backend::StopReason::EndTurn,
                ),
                cost: Some(0.03),
                cost_per_turn: true,
                scope: None,
                effort: None,
            })
            .unwrap();
        store
            .save_turn(&detached_core::run_record::TurnRecord {
                id: "u2".into(),
                session: "s2".into(),
                provider: "codex".into(),
                kind: detached_core::run_record::TurnKind::Worker,
                finished_at_ms: now - 40 * 86_400_000,
                metrics: detached_core::run_record::Metrics {
                    model: Some("gpt-5".into()),
                    tokens: Some((900, 100)),
                    ..Default::default()
                },
                outcome: detached_core::run_record::TurnOutcome::Stopped(
                    detached_core::backend::StopReason::EndTurn,
                ),
                cost: None,
                cost_per_turn: true,
                scope: None,
                effort: None,
            })
            .unwrap();
        let _dir = sb.dir;
        let snap = Snap {
            core: Some(Arc::new(sb.state)),
            ..Snap::default()
        };
        let (out, needs, _) = run(
            &snap,
            "{ usage(period: DAYS_7, groupBy: PROVIDER) { period groupBy totals { turns inputTokens outputTokens cacheReadTokens cacheWriteTokens totalTokens durationMs reportedCostUsd estimatedCostUsd limitShare { window percent } } rows { key label totals { turns totalTokens } } } }",
        )
        .unwrap();
        assert!(needs.is_empty());
        let usage = &out["data"]["usage"];
        assert_eq!(usage["period"], "DAYS_7");
        assert_eq!(usage["groupBy"], "PROVIDER");
        assert_eq!(usage["totals"]["turns"], 1);
        assert_eq!(usage["totals"]["totalTokens"], 575);
        assert_eq!(usage["totals"]["reportedCostUsd"], 0.03);
        assert_eq!(usage["totals"]["estimatedCostUsd"], Value::Null);
        assert_eq!(
            usage["totals"]["limitShare"],
            json!([{"window": "5h", "percent": 1.5}])
        );
        assert_eq!(usage["rows"][0]["key"], "claude");
        assert_eq!(usage["rows"][0]["label"], "Claude Agent");

        let (all, _, _) = run(
            &snap,
            "{ usage(period: ALL, groupBy: KIND) { totals { turns } rows { key label } } }",
        )
        .unwrap();
        assert_eq!(all["data"]["usage"]["totals"]["turns"], 2);
        assert_eq!(all["data"]["usage"]["rows"].as_array().unwrap().len(), 2);
    }
}
