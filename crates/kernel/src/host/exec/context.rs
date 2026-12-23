use detached_core::council::tree;
use detached_core::docs::{Doc, Kind as DocKind, Section};
use detached_core::env::Env;
use detached_core::playbooks;
use detached_core::skills::{self, Skill};
use detached_core::types::{FileChange, RepoInfo, RepoStatus};
use serde_json::{Value, json};

use super::{
    Args, CouncilSnap, Ctx, FindingSnap, Need, Node, Out, ProcSnap, RepoSnap, SIZE, SessionSnap,
    boolean, int, text, word,
};
use crate::inbox::Message;

pub(super) fn playbook_info_row(info: playbooks::PlaybookInfo) -> Value {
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

pub(super) fn tracker_transition_row(t: &detached_core::tracker::Transition) -> Value {
    json!({
        "id": t.id,
        "name": t.name,
        "toStatus": t.to_status,
        "toCategory": tracker_status_category(t.to_category),
    })
}

pub(super) fn tracker_issue_row(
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
    pub(super) fn repo(self) -> &'a RepoSnap {
        let Node::Repo(r) = self else { unreachable!() };
        r
    }
    pub(super) fn status(self) -> &'a RepoStatus {
        let Node::Status(s, _) = self else {
            unreachable!()
        };
        s
    }
    pub(super) fn file(self) -> &'a FileChange {
        let Node::File(f, _, _) = self else {
            unreachable!()
        };
        f
    }
    pub(super) fn skill(self) -> &'a Skill {
        let Node::Skill(s) = self else { unreachable!() };
        s
    }
    pub(super) fn doc(self) -> (&'a Doc, Option<&'a Section>) {
        let Node::Doc(d, s) = self else {
            unreachable!()
        };
        (d, s)
    }
    pub(super) fn proc(self) -> &'a ProcSnap {
        let Node::Proc(p) = self else { unreachable!() };
        p
    }
    pub(super) fn session(self) -> &'a SessionSnap {
        let Node::Session(s) = self else {
            unreachable!()
        };
        s
    }
    pub(super) fn council(self) -> &'a CouncilSnap {
        let Node::Council(p) = self else {
            unreachable!()
        };
        p
    }
    pub(super) fn participant(self) -> &'a [String; 4] {
        let Node::Participant(p) = self else {
            unreachable!()
        };
        p
    }
    pub(super) fn finding(self) -> &'a FindingSnap {
        let Node::Finding(f) = self else {
            unreachable!()
        };
        f
    }
    pub(super) fn message(self) -> &'a Message {
        let Node::Message(m, ..) = self else {
            unreachable!()
        };
        m
    }
    pub(super) fn row(self) -> &'a Value {
        let Node::Row(v) = self else { unreachable!() };
        v
    }
}

impl<'a> Ctx<'a> {
    pub(super) fn mission(&self) -> Result<Option<&Value>, String> {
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

    pub(super) fn read_revision(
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

    pub(super) fn read_result(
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

    pub(super) fn search(
        &self,
        repo: &std::path::Path,
        args: &Args<'_>,
    ) -> Result<Out<'a>, String> {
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

    pub(super) fn available(&self) -> Result<Option<&[RepoInfo]>, String> {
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

    pub(super) fn next_step(&self) -> Option<&'static str> {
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

    pub(super) fn delivered(&self, m: &Message, end: usize) {
        if !m.read && (end > m.read_bytes || end == m.text.len()) {
            let mut read = self.read.borrow_mut();
            let bytes = read.entry(m.id.clone()).or_default();
            *bytes = (*bytes).max(end);
        }
    }

    pub(super) fn inbox_page(&self, args: &Args<'_>) -> Result<Out<'a>, String> {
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

    pub(super) fn env(&self) -> Result<&Env, String> {
        if let Some(env) = self.snap.env.as_ref() {
            return Ok(env);
        }
        let core = self
            .snap
            .core
            .as_deref()
            .ok_or_else(|| "git is not reachable here".to_string())?;
        Ok(self.env.get_or_init(|| core.env()))
    }

    pub(super) fn path(&self, n: Node<'a>) -> &'a std::path::Path {
        std::path::Path::new(&n.repo().info.path)
    }

    pub(super) fn repo(&self, path: Option<&str>) -> Option<Node<'a>> {
        let r = self
            .snap
            .repos
            .iter()
            .find(|r| Some(r.info.path.as_str()) == path)?;
        Some(Node::Repo(r))
    }

    pub(super) fn status(&self, r: &'a RepoSnap) -> Result<&'a RepoStatus, String> {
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

    pub(super) fn skills(&self, r: &'a RepoSnap, query: Option<&str>) -> Result<Out<'a>, String> {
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

    pub(super) fn session_skills(
        &self,
        query: Option<&str>,
        name: Option<&str>,
    ) -> Result<Out<'a>, String> {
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

    pub(super) fn docs(&self, r: &'a RepoSnap, query: Option<&str>) -> Result<Out<'a>, String> {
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

    pub(super) fn processes(&self, r: &'a RepoSnap) -> Result<Out<'a>, String> {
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

    pub(super) fn limits(&self) -> &detached_core::limits::Snapshot {
        self.limits.get_or_init(|| {
            self.snap
                .core
                .as_deref()
                .and_then(|core| detached_core::limits::Snapshot::load(core).ok())
                .unwrap_or_default()
        })
    }

    pub(super) fn agents(&self) -> Result<Out<'a>, String> {
        let Some(agents) = self.snap.agents.as_deref() else {
            self.needs.borrow_mut().push(Need::Agents);
            return Err("agents did not load in time".into());
        };
        let now = detached_core::os::now_ms();
        let limits = self.limits();
        let rows = agents
            .iter()
            .map(|a| {
                let models: Vec<Value> = a
                    .models
                    .iter()
                    .map(|m| json!({"id": m.id, "label": m.label, "efforts": m.efforts}))
                    .collect();
                let windows: Vec<Value> = if a.limits_supported {
                    limits
                        .current(&a.provider)
                        .iter()
                        .filter(|l| l.used.is_finite() && l.resets.is_none_or(|at| at > now))
                        .map(|l| {
                            let left = ((100.0 - l.used.clamp(0.0, 100.0)) * 10.0).round() / 10.0;
                            let resets = l.resets.map(detached_core::limits::reset_time);
                            json!({"name": l.name, "left": left, "resets": resets, "of": l.of})
                        })
                        .collect()
                } else {
                    vec![]
                };
                json!({
                    "provider": a.provider,
                    "name": a.name,
                    "ready": a.ready,
                    "why": a.why,
                    "models": models,
                    "limits": windows,
                })
            })
            .collect();
        Ok(Out::Rows(rows))
    }

    pub(super) fn error(&self, message: String, path: &[Value]) {
        let e = json!({"message": message, "path": path});
        let mut errors = self.errors.borrow_mut();
        if errors.is_empty() {
            self.charge(r#","errors":[]"#.len());
        }
        self.charge(e.to_string().len() + "null,".len());
        errors.push(e);
    }

    pub(super) fn charge(&self, bytes: usize) {
        self.size.set(self.size.get() + bytes);
    }

    pub(super) fn over(&self) -> bool {
        self.size.get() > SIZE
    }
}

pub(super) fn kind(f: &FileChange) -> &'static str {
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
        "turnsWithoutCost": t.turns_without_cost(),
        "limitShare": shares,
    })
}

pub(super) fn usage_report_row(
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
        GroupBy::Mission => map_rows(&report.by_mission),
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
