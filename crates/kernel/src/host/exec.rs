//! The read tool's executor: a query of the subset, checked against the SDL and run over a snapshot.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

use detached_core::council::tree;
use detached_core::docs::{Doc, Section};
use detached_core::env::Env;
use detached_core::playbooks;
use detached_core::processes::{Agents, gate};
use detached_core::secrets;
use detached_core::skills::{self, Skill, Source};
use detached_core::types::{FileChange, MergeRequest, RepoInfo, RepoStatus};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::gql::{Pos, Selection, Value as Gql, parse_query};
use crate::inbox::Message;

mod context;
mod forge;
mod rows;
mod snap;
mod validate;

use context::{kind, playbook_info_row};
use snap::load_disk_councils;
pub use snap::{
    AgentModelSnap, AgentSnap, CouncilDisk, CouncilSnap, FindingSnap, Need, ProcSnap, RepoSnap,
    SessionSnap, Snap,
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
        limits: OnceCell::new(),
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
    limits: OnceCell<detached_core::limits::Snapshot>,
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
    ("Query", "watches", |c, _, _| {
        Ok(Out::Rows(
            c.snap
                .watches
                .iter()
                .map(|w| json!({"id": w.id.to_string(), "repo": w.repo, "target": w.target}))
                .collect(),
        ))
    }),
    ("Watch", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("Watch", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("Watch", "target", |_, n, _| {
        Ok(Out::Value(n.row()["target"].clone()))
    }),
    ("Query", "skills", |c, _, a| {
        c.session_skills(text(a, "query"), text(a, "name"))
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
    ("Repo", "environments", |c, n, _| {
        let core = c.snap.core.as_deref().filter(|_| c.snap.gate_logs);
        let core = core.ok_or("This session cannot read environments.")?;
        let ws = c.snap.workspace.as_deref().unwrap_or_default();
        let all = secrets::listed(core, (ws, n.repo().info.path.as_str()));
        let all = all.map_err(|e| e.to_string())?.into_iter();
        let rows = all.map(|(name, vars)| {
            let vars = vars.into_iter().map(
                |(name, from)| json!({"name": name, "from": format!("{from:?}").to_uppercase()}),
            );
            json!({"name": name, "variables": vars.collect::<Vec<_>>()})
        });
        Ok(Out::Rows(rows.collect()))
    }),
    ("Repo", "gateLog", |c, n, a| {
        if !c.snap.gate_logs {
            return Err("This session cannot read check logs.".into());
        }
        let core = c
            .snap
            .core
            .as_deref()
            .ok_or("The repo's store is unavailable")?;
        let ws = c.snap.workspace.as_deref().unwrap_or_default();
        let id = text(a, "id").unwrap_or_default();
        let offset = u64::try_from(int(a, "offset").unwrap_or_default())
            .map_err(|_| "The log offset must be nonnegative.")?;
        let page = gate::log(core, (ws, c.path(n)), id, offset).map_err(|e| e.to_string())?;
        Ok(Out::Row(
            json!({"text": page.text, "nextOffset": page.next_offset}),
        ))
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
            Agents::Closed => "CLOSED",
            Agents::Read => "READ",
            Agents::Start => "START",
        })
    }),
    ("Process", "state", |_, n, _| val(n.proc().state)),
    ("Process", "exitCode", |_, n, _| val(n.proc().exit)),
    ("Process", "ready", |_, n, _| val(n.proc().ready)),
    ("Process", "log", |_, n, a| {
        let p = n.proc();
        let log = p.log.as_ref().map_err(Clone::clone)?;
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
    let r = RESOLVERS
        .iter()
        .chain(rows::RESOLVERS)
        .find(|(t, f, _)| *t == ty && *f == name)?;
    Some(r.2)
}

#[cfg(test)]
mod tests;
