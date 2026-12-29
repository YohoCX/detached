//! The host tools' dispatch: who asks, what they may read and do, and the read tool's two phases.
//! Phase one, on the main thread, holds every Resource the query found not loaded and waits up to
//! 10 s; phase two runs the query again over a new snapshot on the pool.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use detached_core::backend::Kind;
use detached_core::docs::Docs;
use detached_core::error::{Error, Result};
use detached_core::host::Act;
use detached_core::processes::{Agents, Entry};
use detached_core::skills::{Skill, Skills, Source};
use detached_core::types::{MergeRequest, MrFilter, RepoInfo};
use gpui::{App, Task};
use serde_json::Value;

use crate::blocking::{self, FRAME};
use crate::calls::ScopeId;
use crate::forge::{self, Listed};
use crate::repo::Repo;
use crate::resource::Interest;
use crate::session::{self, Item, State};
use crate::skills;
use crate::waiting::Waiting;
use crate::workspace::Workspace;
use exec::{CouncilDisk, CouncilSnap, FindingSnap, Need, ProcSnap, RepoSnap, SessionSnap, Snap};

mod agents;
mod exec;
mod gql;
#[cfg(test)]
pub(crate) mod tests;

const WAIT: Duration = Duration::from_secs(10);
const REPORTS: &[&str] = &["report_finding", "report_verdict", "done"];

/// Who asks: what it reads and which actions it may take.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    /// A review's subject.
    pub subject: Option<Subject>,
    pub can: &'static [&'static str],
    /// A council participant's own corner of its run.
    pub council: Option<Scope>,
    /// The session asking, whose `inbox` and `group` it reads.
    pub session: Option<String>,
    pub workset: Option<(String, String)>,
    /// The repos it works in. None reads the current workspace's.
    pub repos: Option<Vec<RepoInfo>>,
    /// The chat's own repo when single-repo.
    pub repo: Option<String>,
    /// Whether plugin skills reach this session.
    pub plugin_skills: bool,
    /// Whether this identity may reach plugins (never for Council participants or untrusted roles).
    pub plugins: bool,
}

/// What a participant reads of its run: its own findings, and in verify the one it judges.
#[derive(Clone, Debug, PartialEq)]
pub struct Scope {
    pub run: String,
    pub participant: String,
    pub finding: Option<String>,
}

/// A review's subject: its repo, and its MR if it is one.
#[derive(Clone, Debug, PartialEq)]
pub struct Subject {
    pub repo: String,
    pub mr: Option<u64>,
}

impl Identity {
    /// The owner's view: the workspace, and no action.
    pub fn owner() -> Identity {
        Identity {
            subject: None,
            can: &[],
            council: None,
            session: None,
            workset: None,
            repos: None,
            repo: None,
            plugin_skills: true,
            plugins: true,
        }
    }

    /// A participant's: its subject alone, no session and no other MR; it reports.
    pub fn subject(repo: &str, mr: Option<u64>) -> Identity {
        let repo = repo.into();
        Identity {
            subject: Some(Subject { repo, mr }),
            can: REPORTS,
            council: None,
            session: None,
            workset: None,
            repos: None,
            repo: None,
            plugin_skills: false,
            plugins: false,
        }
    }

    /// A council participant's: its subject's repo, its corner of the run, the actions of its stage.
    pub fn participant(repo: &str, scope: Scope, can: &'static [&'static str]) -> Identity {
        Identity {
            council: Some(scope),
            can,
            ..Identity::subject(repo, None)
        }
    }

    /// A session's by its kind: the chat reads as the owner, runs the processes nobody
    /// closed to agents, messages its group, watches and starts a Council.
    pub fn of(kind: Kind, repo: &str) -> Identity {
        match kind {
            Kind::Chat => Identity {
                can: &[
                    "proc", "define", "env", "gate", "send", "watch", "council", "title", "jira",
                    "tracker", "forge",
                ],
                repo: (!repo.is_empty()).then(|| repo.into()),
                ..Identity::owner()
            },
            Kind::Verifier | Kind::Untrusted => Identity::subject(repo, None),
            Kind::Draft => Identity {
                repos: Some(vec![]),
                plugin_skills: false,
                plugins: false,
                ..Identity::owner()
            },
        }
    }

    /// A Fix's agent: a chat's, without a Council of its own.
    pub fn fix() -> Identity {
        Identity {
            can: &["proc", "define", "env", "gate", "send", "watch", "title"],
            ..Identity::owner()
        }
    }

    pub fn allows_plugin_skills(&self) -> bool {
        self.plugin_skills && self.subject.is_none() && self.council.is_none()
    }

    pub(crate) fn scope(&self, cx: &App) -> ScopeId {
        self.workset.as_ref().map_or_else(
            || Workspace::get(cx).local_id().clone(),
            |(workspace, _)| ScopeId::local(workspace.clone()),
        )
    }

    /// The repos it reads: its own, or the current workspace's.
    pub fn repos<'a>(&'a self, cx: &'a App) -> &'a [RepoInfo] {
        self.repos_in(Workspace::get(cx).local_id(), cx)
    }

    /// The repos it reads in `scope`: its own, or `scope`'s repos.
    pub fn repos_in<'a>(&'a self, scope: &ScopeId, cx: &'a App) -> &'a [RepoInfo] {
        self.repos
            .as_deref()
            .unwrap_or_else(|| Workspace::get(cx).repos_in(scope))
    }

    pub(crate) fn resolve_repo(
        &self,
        scope: &ScopeId,
        defaults: Option<&[String]>,
        repo: Option<&str>,
        cx: &App,
    ) -> std::result::Result<RepoInfo, String> {
        let sees = |path: &str| self.subject.as_ref().is_none_or(|s| s.repo == path);
        let all: Vec<&RepoInfo> = self
            .repos_in(scope, cx)
            .iter()
            .filter(|r| sees(&r.path))
            .collect();
        let list = || {
            all.iter()
                .map(|r| r.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let target = match repo {
            Some(r) => r,
            None => {
                if all.is_empty() {
                    return Err("This session has no repos.".into());
                }
                let default = match defaults {
                    Some([sole]) => Some(sole.as_str()),
                    Some(_) => None,
                    None => self
                        .repo
                        .as_deref()
                        .filter(|c| all.iter().any(|r| r.path == *c))
                        .or_else(|| (all.len() == 1).then_some(all[0].path.as_str())),
                };
                match default {
                    Some(r) => r,
                    None => {
                        return Err(format!(
                            "Specify repo: this session has multiple repos. Its repos: {}.",
                            list()
                        ));
                    }
                }
            }
        };
        all.iter()
            .find(|r| Path::new(&r.path) == Path::new(target))
            .map(|r| (*r).clone())
            .ok_or_else(|| match list() {
                l if l.is_empty() => format!("{target} is not a repo of this session."),
                l => format!("{target} is not a repo of this session. Its repos: {l}."),
            })
    }

    pub fn may(&self, act: &Act) -> std::result::Result<(), String> {
        if matches!(act, Act::Council(_)) && self.subject.is_some() {
            return Err("A Council participant cannot start a Council.".into());
        }
        if matches!(act, Act::Jira(_) | Act::Tracker(_)) && self.subject.is_some() {
            return Err(format!("This session cannot {}.", act.name()));
        }
        if matches!(act, Act::Forge(_)) && (self.subject.is_some() || self.council.is_some()) {
            return Err("This session cannot use forge.".into());
        }
        if !self.can.contains(&act.name()) {
            return Err(format!("This session cannot {}.", act.name()));
        }
        let mine = self.council.as_ref().and_then(|p| p.finding.as_deref());
        match (act, mine) {
            (Act::ReportVerdict(v), Some(f)) if v.finding != f => {
                Err(format!("This session judges finding {f} alone."))
            }
            (Act::ReportOutcome(o), _) => o.check(),
            (Act::ReportSynthesis(s), _) => s.check(),
            (Act::ReportRank(r), _) => r.check(),
            (Act::Env(e), _) => e.check(),
            _ => Ok(()),
        }
    }
}

/// Answers `query` as `who` sees the app: `{data, errors?}`, or why it was refused.
pub fn query(cx: &mut App, who: &Identity, query: &str) -> Task<Result<Value>> {
    query_in(cx, who.scope(cx), who, query)
}

pub fn query_in(cx: &mut App, scope: ScopeId, who: &Identity, query: &str) -> Task<Result<Value>> {
    let (who, query) = (who.clone(), query.to_string());
    let loaded = who.session.is_some().then(|| crate::inbox::ready(cx));
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            if let Some(loaded) = loaded {
                loaded.await;
            }
            let q = query.clone();
            let first = cx.update(|cx| {
                let snap = snapshot(cx, &scope, &who, &Held::default());
                blocking::run(cx, move || exec::run(&snap, &q))
            });
            let (mut value, needs, mut read) = first.await.map_err(Error::Other)?;
            if !needs.is_empty() {
                let held = cx.update(|cx| hold(cx, &scope, &who, &needs));
                let until = cx.background_executor().now() + WAIT;
                while !cx.update(|cx| ready(cx, &scope, &held, &needs))
                    && cx.background_executor().now() < until
                {
                    cx.background_executor().timer(FRAME).await;
                }
                let asks = |n: &Need| matches!(n, Need::Server | Need::Mrs(..));
                let asks = needs.iter().any(asks);
                let done = cx.update(|cx| {
                    let mut snap = snapshot(cx, &scope, &who, &held);
                    snap.asks = true;
                    blocking::run_as(cx, asks, move || exec::run(&snap, &query))
                });
                (value, _, read) = done.await.map_err(Error::Other)?;
            }
            if let Some(id) = who.session.as_ref().filter(|_| !read.is_empty()) {
                cx.update(|cx| crate::inbox::mark_read(cx, id.clone(), read))
                    .await?;
            }
            Ok(value)
        },
    )
}

/// What the query waits for: a repo's MRs, the open ones alone or all, its skills, docs and
/// processes.
#[derive(Default)]
struct Held {
    mrs: Vec<(String, bool, Interest<Listed>)>,
    skills: Vec<(Option<String>, Interest<Skills>)>,
    docs: Vec<(String, Interest<Docs>)>,
    processes: Vec<(String, Interest<Vec<Entry>>)>,
}

fn hold(cx: &mut App, scope: &ScopeId, who: &Identity, needs: &[Need]) -> Held {
    let mut held = Held::default();
    let mut statuses = HashSet::new();
    let mut hold_skills = |cx: &mut App, repo: Option<String>| {
        if !held.skills.iter().any(|(r, _)| *r == repo) {
            let route = crate::calls::Scope::local(scope.workspace.clone());
            let i = Interest::new(skills::get(cx, route, repo.clone()), cx);
            held.skills.push((repo, i));
        }
    };
    for n in needs {
        match n {
            Need::Status(repo) if statuses.insert(repo.as_str()) => {
                crate::invalidate::status_in(cx, scope, repo).detach();
            }
            Need::Mrs(repo, open) if !held.mrs.iter().any(|(r, o, _)| r == repo && o == open) => {
                let filter = if *open { MrFilter::Open } else { MrFilter::All };
                let route = crate::calls::Scope::local(scope.workspace.clone());
                let i = Interest::new(forge::mrs(cx, route, repo, filter), cx);
                held.mrs.push((repo.clone(), *open, i));
            }
            Need::Skills(repo) => hold_skills(cx, Some(repo.clone())),
            Need::SessionSkills => {
                let sees = |path: &str| who.subject.as_ref().is_none_or(|s| s.repo == path);
                let repos: Vec<String> = who
                    .repos_in(scope, cx)
                    .iter()
                    .filter(|r| sees(&r.path))
                    .map(|r| r.path.clone())
                    .collect();
                if let Some(repo) = who.repo.as_deref().filter(|r| repos.iter().any(|p| p == r)) {
                    hold_skills(cx, Some(repo.to_string()));
                } else if repos.is_empty() {
                    hold_skills(cx, None);
                } else {
                    for repo in repos {
                        hold_skills(cx, Some(repo));
                    }
                }
            }
            Need::Docs(repo) if !held.docs.iter().any(|(r, _)| r == repo) => {
                let route = crate::calls::Scope::local(scope.workspace.clone());
                let i = Interest::new(crate::docs::get(cx, route, repo), cx);
                held.docs.push((repo.clone(), i));
            }
            Need::Processes(repo) if !held.processes.iter().any(|(r, _)| r == repo) => {
                let i = Interest::new(
                    crate::proc::definitions_in(
                        cx,
                        crate::calls::Scope::local(scope.workspace.clone()),
                        repo,
                    ),
                    cx,
                );
                held.processes.push((repo.clone(), i));
            }
            Need::Agents if scope.is_local() => {
                crate::agents::Agents::global(cx).update(cx, |a, cx| a.ensure_loaded(cx));
            }
            _ => {}
        }
    }
    held
}

/// Whether what the query waits for is in: the held resources and the statuses it found loading.
fn ready(cx: &App, scope: &ScopeId, held: &Held, needs: &[Need]) -> bool {
    let check = |n: &Need| match n {
        Need::Status(r) => Repo::get_in(cx, scope, r).is_none_or(|r| r.status.is_some()),
        Need::Agents => crate::agents::Agents::known(cx, scope).is_none_or(|a| a.loaded()),
        _ => true,
    };
    held.mrs.iter().all(|(_, _, i)| i.loaded(cx).is_some())
        && held.skills.iter().all(|(_, i)| i.loaded(cx).is_some())
        && held.docs.iter().all(|(_, i)| i.loaded(cx).is_some())
        && held.processes.iter().all(|(_, i)| i.loaded(cx).is_some())
        && needs.iter().all(check)
}

fn held_skills(
    cx: &App,
    held: &Held,
    path: Option<&str>,
    allow_plugin_skills: bool,
) -> Option<std::result::Result<Vec<Skill>, String>> {
    let (_, i) = held.skills.iter().find(|(r, _)| r.as_deref() == path)?;
    let r = i.loaded(cx)?;
    Some(match (&r.error, &r.value) {
        (Some(e), _) => Err(e.clone()),
        (None, Some(s)) if allow_plugin_skills => Ok(s.active().cloned().collect()),
        (None, Some(s)) => Ok(s
            .without_plugins()
            .into_iter()
            .filter(|s| s.loads())
            .collect()),
        (None, None) => Err("not loaded".into()),
    })
}

fn repo_snaps(
    cx: &App,
    scope: &ScopeId,
    who: &Identity,
    held: &Held,
    visible: &[RepoInfo],
) -> Vec<RepoSnap> {
    let sees = |path: &str| who.subject.as_ref().is_none_or(|s| s.repo == path);
    let allow_plugin_skills = who.allows_plugin_skills();
    let mrs = |path: &str| {
        held.mrs
            .iter()
            .filter(|(r, ..)| r == path)
            .map(|(_, open, i)| (*open, listed(cx, i, who)))
            .collect()
    };
    let docs = |path: &str| {
        let (_, i) = held.docs.iter().find(|(r, _)| r == path)?;
        let r = i.loaded(cx)?;
        Some(match (&r.error, &r.value) {
            (Some(e), _) => Err(e.clone()),
            (None, Some(d)) => Ok(d.clone()),
            (None, None) => Err("not loaded".into()),
        })
    };
    let processes = |path: &str| {
        let (_, i) = held.processes.iter().find(|(r, _)| r == path)?;
        let r = i.loaded(cx)?;
        Some(match (&r.error, &r.value) {
            (Some(e), _) => Err(e.clone()),
            (None, Some(all)) => Ok(all.iter().filter_map(|e| proc_snap(cx, path, e)).collect()),
            (None, None) => Err("not loaded".into()),
        })
    };
    visible
        .iter()
        .filter(|r| sees(&r.path))
        .map(|info| RepoSnap {
            info: info.clone(),
            status: Repo::get_in(cx, scope, &info.path).and_then(|r| r.status.clone()),
            mrs: mrs(&info.path),
            skills: held_skills(cx, held, Some(&info.path), allow_plugin_skills),
            docs: docs(&info.path),
            processes: processes(&info.path),
        })
        .collect()
}

fn session_snaps(cx: &App, scope: &ScopeId, who: &Identity) -> Vec<SessionSnap> {
    session::all(cx)
        .filter(|_| who.subject.is_none())
        .filter_map(|s| {
            let waiting = Waiting::get(cx).has_ask(s.entity_id());
            let s = s.read(cx);
            if s.workspace() != scope {
                return None;
            }
            if who.workset.is_some() && who.workset != s.who.workset {
                return None;
            }
            let id = s.id.clone()?;
            let asked = || s.items.iter().find_map(Item::asked)?.lines().next();
            let title = crate::chat::entry_title(&id, cx).or_else(asked);
            let title = title.map(|t| t.chars().take(80).collect());
            Some(SessionSnap {
                id,
                provider: s.spec.provider.id.into(),
                model: s.option("model").map(String::from),
                title,
                state: match s.state {
                    State::Idle => "IDLE",
                    State::Ended(_) => "ENDED",
                    _ if waiting => "WAITING",
                    _ => "RUNNING",
                },
                repo: s.spec.repo.clone(),
            })
        })
        .collect()
}

/// What `who` reads now, with the held MRs as they loaded.
fn snapshot(cx: &App, scope: &ScopeId, who: &Identity, held: &Held) -> Snap {
    let allow_plugin_skills = who.allows_plugin_skills();
    let workspace = Workspace::get(cx);
    let visible_repos = who.repos_in(scope, cx);
    let repos = repo_snaps(cx, scope, who, held, visible_repos);
    let m = crate::inbox::Messages::get(cx);
    let me = who.session.as_deref().filter(|_| who.can.contains(&"send"));
    let group = me.and_then(|id| m.group(id).map(|g| (id, g)));
    let catalog = (who.subject.is_none() && (who.repos.is_none() || who.can.contains(&"assemble")))
        .then(|| scope.workspace.clone());
    let workset = who.workset.as_ref().and_then(|(ws, id)| {
        (ws == &scope.workspace && id != detached_core::sessions::MAIN)
            .then(|| {
                workspace
                    .sessions_in(scope)
                    .iter()
                    .find(|set| &set.id == id)
            })
            .flatten()
    });
    let awaiting_repos = workset
        .filter(|_| catalog.is_some())
        .map_or_else(Vec::new, |set| {
            set.members
                .iter()
                .filter(|member| member.state != detached_core::sessions::MemberState::Ready)
                .cloned()
                .collect()
        });
    let named = who
        .workset
        .as_ref()
        .is_some_and(|(_, id)| id != detached_core::sessions::MAIN);
    let session_needs_repos = catalog.is_some() && named && visible_repos.is_empty();
    let has = |path: &str| repos.iter().any(|r| r.info.path == path);
    let current = if *who == Identity::owner() {
        workspace
            .current_in(scope)
            .filter(|c| has(c))
            .map(String::from)
    } else {
        who.repo
            .as_deref()
            .filter(|c| has(c))
            .map(String::from)
            .or_else(|| (repos.len() == 1).then(|| repos[0].info.path.clone()))
    };
    let knowledge: Vec<RepoInfo> = if who.subject.is_none() {
        workspace
            .repos_in(scope)
            .iter()
            .filter(|r| r.read_only && r.worktree_of.is_none())
            .cloned()
            .collect()
    } else {
        vec![]
    };
    let session_skills = if let Some(own) = who
        .repo
        .as_deref()
        .and_then(|c| repos.iter().find(|r| r.info.path == c))
    {
        own.skills.clone()
    } else {
        match repos.as_slice() {
            [] => held_skills(cx, held, None, allow_plugin_skills),
            [sole] => sole.skills.clone(),
            many => merge_skills(many),
        }
    };
    let allow_plugins = who.plugins
        && who.subject.is_none()
        && who.council.is_none()
        && !who.can.contains(&"report_step");
    let plugins_ws =
        allow_plugins.then(|| (!scope.workspace.is_empty()).then(|| scope.workspace.clone()));
    let (councils, council_disk) = councils(cx, who, visible_repos);
    let watcher = who
        .session
        .as_deref()
        .filter(|_| who.can.contains(&"watch"));
    let watches = watcher.map_or_else(Vec::new, |id| {
        m.watches().filter(|w| w.watcher == id).cloned().collect()
    });
    Snap {
        repos,
        knowledge,
        catalog,
        awaiting_repos,
        session_needs_repos,
        current,
        sessions: session_snaps(cx, scope, who),
        inbox: me
            .and_then(|id| m.saved.inboxes.get(id))
            .cloned()
            .unwrap_or_default(),
        group: group.map_or(vec![], |(id, g)| {
            g.members.iter().filter(|x| *x != id).cloned().collect()
        }),
        watches,
        councils,
        council_disk,
        env: None,
        core: Some(crate::core(cx).clone()),
        asks: false,
        workspace: (!scope.workspace.is_empty()).then(|| scope.workspace.clone()),
        allow_plugins: allow_plugin_skills && allow_plugins,
        gate_logs: who.subject.is_none(),
        skills: session_skills,
        agents: agents::snap(cx, scope),
        subject_mr: who.subject.as_ref().map(|s| s.mr),
        plugins_ws,
    }
}

/// Merges active skills across a multi-repo session in `Source` precedence order.
fn merge_skills(repos: &[RepoSnap]) -> Option<std::result::Result<Vec<Skill>, String>> {
    if repos.iter().any(|r| r.skills.is_none()) {
        return None;
    }
    let mut lists = Vec::new();
    let mut first_err = None;
    for r in repos {
        match r.skills.as_ref()? {
            Ok(list) => lists.push(list.as_slice()),
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e.clone());
                }
            }
        }
    }
    if lists.is_empty() {
        return first_err.map(Err);
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for source in [
        Source::Local,
        Source::Shared,
        Source::Project,
        Source::Plugin,
        Source::User,
        Source::Agents,
    ] {
        for list in &lists {
            for s in list.iter().filter(|s| s.source == source) {
                if seen.insert(s.name.as_str()) {
                    out.push(s.clone());
                }
            }
        }
    }
    Some(Ok(out))
}

/// The live councils `who` reads: the owner every one, a participant its own run with its own
/// findings, a verifier the one it judges, an agent session the ones it or its conductor started.
fn councils(
    cx: &App,
    who: &Identity,
    visible_repos: &[RepoInfo],
) -> (Vec<CouncilSnap>, Option<CouncilDisk>) {
    let owner = *who == Identity::owner();
    let scope = who.council.as_ref();
    if !owner && scope.is_none() && (who.subject.is_some() || who.session.is_none()) {
        return (vec![], None);
    }
    let asker = who.session.as_ref().filter(|_| scope.is_none());
    let boss = asker
        .and_then(|id| crate::inbox::dispatch_info(cx, id))
        .map(|d| d.conductor);
    let mut all = vec![];
    for p in crate::council::live::owners(cx) {
        let p = p.read(cx);
        let asked = |a: &String| Some(a) == asker || Some(a) == boss.as_ref();
        if !owner
            && scope.is_none()
            && (!visible_repos.iter().any(|r| r.path == p.repo) || !p.askers.iter().any(asked))
        {
            continue;
        }
        if scope.is_some_and(|s| s.run != p.run) {
            continue;
        }
        all.push(council_snap(
            p.run.clone(),
            p.repo.clone(),
            p.start.mode.clone(),
            &p.state,
            scope,
        ));
    }
    let disk = if owner {
        Some(CouncilDisk::Owner)
    } else {
        asker.map(|id| {
            let mut askers = vec![id.clone()];
            askers.extend(boss);
            CouncilDisk::Askers(askers)
        })
    };
    (all, disk)
}

fn council_snap(
    run: String,
    repo: String,
    mode: String,
    state: &detached_core::council::record::State,
    scope: Option<&Scope>,
) -> CouncilSnap {
    let findings = state
        .findings
        .iter()
        .filter(|f| match scope {
            None => true,
            Some(s) => s
                .finding
                .as_ref()
                .map_or(f.participant == s.participant, |id| f.id == *id),
        })
        .map(|f| FindingSnap {
            id: f.id.clone(),
            severity: serde_json::to_value(f.finding.severity)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default(),
            file: f.finding.file.clone(),
            line: f.finding.line,
            title: f.finding.title.clone(),
            body: f.told(),
            verdict: f
                .verdict
                .as_ref()
                .map(|_| detached_core::council::record::verdict(f)),
        });
    let participants = state
        .participants
        .iter()
        .filter(|x| scope.is_none_or(|s| s.participant == x.name))
        .map(|x| {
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

/// A definition that loads, with its run if it has one; the log only where agents read it.
fn proc_snap(cx: &App, repo: &str, e: &Entry) -> Option<ProcSnap> {
    use crate::proc::State;
    let def = e.def.as_ref().ok()?;
    let run = crate::proc::get(cx, repo, &e.name).map(|p| p.read(cx));
    let (state, exit) = match run.map(|p| &p.state) {
        None | Some(State::Stopped) => ("STOPPED", None),
        Some(State::Starting) => ("STARTING", None),
        Some(State::Running) => ("RUNNING", None),
        Some(State::Exited(code)) => ("EXITED", *code),
        Some(State::Failed(_)) => ("FAILED", None),
    };
    Some(ProcSnap {
        name: e.name.clone(),
        command: def.command.clone(),
        agents: def.agents,
        state,
        exit,
        ready: def.ready.as_ref().map(|_| run.is_some_and(|p| p.ready)),
        log: (def.allows(Agents::Read).map_err(|e| e.to_string()))
            .map(|()| run.map_or(vec![], |p| p.log.iter().cloned().collect())),
    })
}

/// A held MR list as it loaded for this query, cut to `who`'s subject.
fn listed(
    cx: &App,
    i: &Interest<Listed>,
    who: &Identity,
) -> std::result::Result<Vec<MergeRequest>, String> {
    let r = i.loaded(cx).ok_or("not loaded in 10 s")?;
    let mrs = match (&r.error, &r.value) {
        (Some(e), _) => return Err(e.clone()),
        (None, Some(Listed::Mrs(l))) => l.clone(),
        (None, Some(Listed::Setup(s))) => return Err(s.to_string()),
        (None, None) => return Err("not loaded".into()),
    };
    let mine = |m: &MergeRequest| who.subject.as_ref().is_none_or(|s| s.mr == Some(m.number));
    Ok(mrs.into_iter().filter(mine).collect())
}
