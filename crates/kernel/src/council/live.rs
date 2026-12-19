//! Live councils: a run's participants as sessions, its stages in the mode's order, the cap on live
//! sessions with chat turns first, attempts, stalls, sleep, offline and back-off, and its record,
//! whose replay is the run's state.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use detached_core::adapters::CODEX;
use detached_core::backend::{self, Cause, Kind, Probe, Sandbox, Spec, Tool};
use detached_core::council::brief;
use detached_core::council::marks;
use detached_core::council::mode::{self, Stage};
use detached_core::council::record::{self, Disposition, End, Event, Found, Gate, Idea, Of, State};
use detached_core::council::run::{self, Over, Prepared, Start};
use detached_core::council::{track, tree};
use detached_core::error::{Error, Result};
use detached_core::host::{Act, Judged, Severity};
use detached_core::run_record::TurnRecord;
use detached_core::sessions::{MAIN, Workset};
use detached_core::state::AppState;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{App, AppContext, Context, Entity, EntityId, Global, Subscription, Task, WeakEntity};

use crate::blocking;
use crate::calls::{CouncilRef, ScopeId};
use crate::host::{Identity, Scope};
use crate::session::resources::Usage;
use crate::session::{self, Answer, Item, Seat, Session};
use crate::workspace::Workspace;

mod mirror;
pub(crate) use mirror::{Patch, Projection};

const TICK: Duration = Duration::from_secs(5);
const REPROBE: Duration = Duration::from_secs(30);
const ATTEMPTS: u32 = 3;
/// Back-off after a rate limit with no reset time, then the owner is asked.
const BACKOFF: [u64; 3] = [5 * 60, 15 * 60, 30 * 60];
const CONTINUE: &str = "You were interrupted. Go on where you left off: report what you have not \
    reported yet through the tools, then call `done`.";

pub(crate) struct Councils {
    /// Held here, so a run goes on with no tab open.
    all: Vec<Entity<Council>>,
    mirrors: HashMap<ScopeId, BTreeMap<String, Entity<Council>>>,
    history: HashMap<ScopeId, BTreeMap<String, u64>>,
    reach: Arc<dyn Fn() -> bool + Send + Sync>,
    wall: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl Global for Councils {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Councils {
        all: vec![],
        mirrors: HashMap::new(),
        history: HashMap::new(),
        reach: Arc::new(reachable),
        wall: Arc::new(record::now),
    });
    let core = crate::core(cx).clone();
    blocking::run(cx, move || {
        detached_core::council::root::clean_if_free(&detached_core::council::root::root(&core))
    })
    .detach();
}

/// Whether Anthropic's API answers a connection: the host's own probe, never the agent's word.
fn reachable() -> bool {
    use std::net::ToSocketAddrs;
    let addr = ("api.anthropic.com", 443)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next());
    addr.is_some_and(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_secs(5)).is_ok())
}

#[cfg(test)]
pub(crate) fn set_reach(cx: &mut App, reach: impl Fn() -> bool + Send + Sync + 'static) {
    cx.global_mut::<Councils>().reach = Arc::new(reach);
}

#[cfg(test)]
pub(crate) fn set_wall(cx: &mut App, wall: impl Fn() -> i64 + Send + Sync + 'static) {
    cx.global_mut::<Councils>().wall = Arc::new(wall);
}

#[cfg(test)]
pub(crate) fn clear_owners(cx: &mut App) {
    cx.global_mut::<Councils>().all.clear();
}

pub(crate) fn owners(cx: &App) -> &[Entity<Council>] {
    &cx.global::<Councils>().all
}

pub fn all(cx: &App) -> Vec<Entity<Council>> {
    all_in(Workspace::get(cx).scope().id(), cx)
}

pub fn all_in(scope: &ScopeId, cx: &App) -> Vec<Entity<Council>> {
    let councils = cx.global::<Councils>();
    if scope.is_local() {
        return councils
            .all
            .iter()
            .filter(|run| run.read(cx).scope() == scope)
            .cloned()
            .collect();
    }
    councils
        .mirrors
        .get(scope)
        .into_iter()
        .flat_map(|runs| runs.values().cloned())
        .collect()
}

pub fn observe_runs<V: 'static>(cx: &mut Context<V>) -> Subscription {
    cx.observe_global::<Councils>(|_, cx| cx.notify())
}

pub fn observe_all<V: 'static>(
    cx: &mut Context<V>,
    mut on_change: impl FnMut(&mut V, &mut Context<V>) + 'static,
) -> Subscription {
    cx.observe_global::<Councils>(move |this, cx| on_change(this, cx))
}

fn has_active(cx: &App) -> bool {
    all(cx)
        .iter()
        .any(|p| matches!(p.read(cx).phase, Phase::Preparing | Phase::Running))
}

/// Keeps a view drawn every 1 s while a run is live, notifying once more when the last one ends
/// and scheduling no timer while idle.
pub fn ticking<V: 'static>(cx: &mut Context<V>) -> Task<()> {
    let (tx, mut rx) = mpsc::unbounded();
    let wake = tx.clone();
    let keep = (
        cx.observe_global::<Councils>(move |_, _| _ = wake.unbounded_send(())),
        cx.observe(&Workspace::global(cx), move |_, _, _| {
            _ = tx.unbounded_send(())
        }),
    );
    crate::spawn_entity(cx, async move |this, cx| {
        let _keep = keep;
        let mut had = false;
        loop {
            while rx.try_recv().is_ok() {}
            if !had && !cx.update(|cx| has_active(cx)) {
                if rx.next().await.is_none() {
                    return;
                }
                continue;
            }
            cx.background_executor().timer(Duration::from_secs(1)).await;
            had = cx.update(|cx| has_active(cx));
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                return;
            }
        }
    })
}

/// Keeps a finished run in `Councils::all` while a view shows it.
pub fn hold(council: &Entity<Council>, cx: &mut App) -> Entity<()> {
    let key = cx.new(|_| ());
    let weak = council.downgrade();
    council.update(cx, |p, _| p.views += 1);
    cx.observe_release(&key, move |_, cx| {
        if let Some(p) = weak.upgrade() {
            p.update(cx, |p, _| p.views = p.views.saturating_sub(1));
            prune(cx);
        }
    })
    .detach();
    key
}

fn prune(cx: &mut App) {
    prune_to(20, cx);
}

/// Ended runs nobody shows beyond the newest `keep` leave memory; their records stay on disk.
pub(super) fn prune_to(keep: usize, cx: &mut App) {
    let Some(councils) = cx.try_global::<Councils>() else {
        return;
    };
    let idle: Vec<EntityId> = councils
        .all
        .iter()
        .filter(|p| {
            let p = p.read(cx);
            p.views == 0 && matches!(p.phase, Phase::Ended | Phase::Failed(_))
        })
        .map(|p| p.entity_id())
        .collect();
    if let Some(old) = idle.len().checked_sub(keep).filter(|n| *n > 0) {
        let old = &idle[..old];
        cx.global_mut::<Councils>()
            .all
            .retain(|p| !old.contains(&p.entity_id()));
    }
}

pub fn find(cx: &App, repo: &str, task: &str, run: &str) -> Option<Entity<Council>> {
    find_in(Workspace::get(cx).scope().id(), cx, repo, task, run)
}

pub fn find_in(
    scope: &ScopeId,
    cx: &App,
    repo: &str,
    task: &str,
    run: &str,
) -> Option<Entity<Council>> {
    all_in(scope, cx).into_iter().find(|p| {
        let p = p.read(cx);
        p.repo == repo && p.task == task && p.run == run
    })
}

pub(super) fn history_changed(cx: &mut App, scope: &ScopeId, repo: &str) {
    *cx.global_mut::<Councils>()
        .history
        .entry(scope.clone())
        .or_default()
        .entry(repo.to_owned())
        .or_default() += 1;
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    Preparing,
    Running,
    Ending,
    Ended,
    /// It could not start.
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Status {
    Queued,
    Running,
    /// Its attempt failed; the next one waits for its turn.
    Retrying,
    Done,
    Degraded,
}

/// A participant as it runs.
pub struct Live {
    pub name: String,
    pub role: String,
    pub stage: Stage,
    pub model: String,
    effort: String,
    cwd: PathBuf,
    brief: String,
    /// The finding a verifier judges, and the earlier ones it sees beside it.
    pub finding: Option<String>,
    earlier: Vec<String>,
    pub session: Option<Entity<Session>>,
    mirrored_activity: Option<(String, Option<Usage>)>,
    /// The agent's session id, which a retry resumes.
    sid: Option<String>,
    pub attempt: u32,
    pub status: Status,
    /// Its last sign of life, on the executor's clock.
    pub last: Instant,
    pulse: (usize, usize),
    /// Items of the current session read.
    read: usize,
    prompted: bool,
    /// The resume failed: the next attempt starts over with its brief.
    restart: bool,
    /// This attempt's session resumed an earlier one and already has the brief.
    resumed: bool,
    reported: bool,
    raised: usize,
    counted: u64,
    recorded: Option<String>,
    _watch: Option<Subscription>,
}

impl Live {
    pub fn activity<'a>(&'a self, cx: &'a App) -> Option<(&'a str, Option<Usage>)> {
        if let Some(s) = &self.session {
            let s = s.read(cx);
            return s.is_working().then(|| (s.entry_id(), s.resources(cx)));
        }
        self.mirrored_activity
            .as_ref()
            .map(|(entry, sample)| (entry.as_str(), *sample))
    }
}

type Recorded = (i64, Event);

struct WriteEvent {
    record: Recorded,
    ack: Option<oneshot::Sender<Result<()>>>,
}

pub struct Council {
    scope: ScopeId,
    events: Vec<Recorded>,
    record: Option<record::Record>,
    mirror_tokens: u64,
    views: usize,
    _observe: Option<Subscription>,
    pub repo: String,
    pub task: String,
    pub run: String,
    pub start: Start,
    /// Subject and effective finder roles from launch preview, before `RunStarted` is emitted.
    pub(crate) preview: Option<record::Subject>,
    pub(crate) seats: Vec<String>,
    /// The agent sessions told when it ends.
    pub askers: Vec<String>,
    told_paused: bool,
    pauses: u32,
    pub phase: Phase,
    /// The mode's stages.
    pub graph: Vec<Stage>,
    /// The run as its record says.
    pub state: State,
    pub live: Vec<Live>,
    /// Since when the network is unreachable, in ms.
    pub offline: Option<i64>,
    prepared: Option<Arc<Prepared>>,
    /// Trusted verifiers run in the sandbox.
    sandboxed: bool,
    at: usize,
    /// The pinned tree's state before verify, and how many verify rounds were dropped.
    before: Option<String>,
    drops: u32,
    /// Quote checks still out.
    checking: usize,
    budget: Option<u64>,
    backoffs: usize,
    until: Option<(Instant, i64)>,
    /// The wall clock at the last tick.
    walled: i64,
    probed: Instant,
    queue: Vec<WriteEvent>,
    flushing: bool,
    drained: Option<oneshot::Sender<()>>,
    /// Set by a cancel while it prepares, which also ends a wait for the untrusted root.
    cancelled: Arc<AtomicBool>,
    /// Includes attempts that already closed or were retried.
    exits: Vec<futures::channel::oneshot::Receiver<()>>,
    tasks: Vec<Task<()>>,
}

/// "Review `feature/x`", "Triage !7".
pub fn title(s: &Start) -> String {
    title_parts(&s.mode, &s.branch, &s.over)
}

fn title_of(mode: &str, s: &record::Subject) -> String {
    let over = match &s.of {
        Of::Branch => Over::Branch,
        Of::Mr { number, .. } => Over::Mr(*number),
        Of::Issue { number, .. } => Over::Issue(*number),
        Of::Document { path } => Over::Document(path.clone()),
        Of::Question { text } => Over::Question(text.clone()),
    };
    title_parts(mode, &s.branch, &over)
}

fn title_parts(mode: &str, branch: &str, over: &Over) -> String {
    let mut mode = mode.replace('-', " ");
    if let Some(c) = mode.get_mut(..1) {
        c.make_ascii_uppercase();
    }
    let what = match over {
        Over::Branch => format!("`{branch}`"),
        Over::Mr(n) => format!("!{n}"),
        Over::Issue(n) => format!("#{n}"),
        Over::Document(path) => format!("`{path}`"),
        Over::Question(q) => match q.chars().count() > 40 {
            true => format!("“{}…”", q.chars().take(40).collect::<String>().trim_end()),
            false => format!("“{q}”"),
        },
    };
    format!("{mode} {what}")
}

pub fn start(s: Start, cx: &mut App) -> Entity<Council> {
    start_in(Workspace::get(cx).local_id().clone(), s, cx)
}

fn session_for_repo(w: &Workspace, scope: &ScopeId, repo: &str) -> Option<String> {
    let key = w.path_key_in(scope, repo);
    let sessions = w.sessions_in(scope);
    let active = w.session_id_in(scope);
    let has_key = |set: &Workset| {
        set.visible()
            && set
                .members
                .iter()
                .any(|m| w.path_key_in(scope, &m.path) == key)
    };
    let is_main = || {
        w.repos_in(scope)
            .iter()
            .any(|r| r.worktree_of.is_none() && w.path_key_in(scope, &r.path) == key)
    };
    if active == MAIN {
        is_main().then(|| MAIN.to_owned()).or_else(|| {
            sessions
                .iter()
                .find(|set| has_key(set))
                .map(|set| set.id.clone())
        })
    } else {
        sessions
            .iter()
            .find(|set| set.id == active && has_key(set))
            .or_else(|| sessions.iter().find(|set| has_key(set)))
            .map(|set| set.id.clone())
            .or_else(|| is_main().then(|| MAIN.to_owned()))
    }
}

pub(crate) fn start_in(scope: ScopeId, mut s: Start, cx: &mut App) -> Entity<Council> {
    if s.session.is_none()
        && let Some(w) = Workspace::try_get(cx)
    {
        s.session = session_for_repo(w, &scope, &s.repo);
    }
    let run = run::id(&s.mode);
    let task = run::task_of(&s);
    let p = cx.new(|cx| {
        let mut p = Council::new(scope, s.clone(), task.clone(), run.clone(), cx);
        let core = crate::core(cx).clone();
        p.walled = (cx.global::<Councils>().wall)();
        let cancel = p.cancelled.clone();
        let prepared = blocking::run(cx, move || {
            let c = core.clone();
            let probe = Arc::new(move || backend::direct().probe(&c, None));
            run::prepare(&core, &s, &task, &run, probe, &cancel)
        });
        p.task(cx, async move |this, cx| {
            let prepared = prepared.await;
            this.update(cx, |p, cx| p.begin(prepared, cx)).ok();
        });
        p.task(cx, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if !this.update(cx, |p, cx| p.tick(cx)).unwrap_or(false) {
                    return;
                }
            }
        });
        p
    });
    let watch = cx.observe(&p, |_, cx| {
        cx.global_mut::<Councils>();
    });
    p.update(cx, |p, _| p._observe = Some(watch));
    cx.global_mut::<Councils>().all.push(p.clone());
    p
}

impl Council {
    fn new(scope: ScopeId, start: Start, task: String, run: String, cx: &App) -> Self {
        Self {
            scope,
            repo: start.repo.clone(),
            task,
            run,
            budget: start.budget,
            start,
            preview: None,
            seats: vec![],
            askers: vec![],
            told_paused: false,
            pauses: 0,
            phase: Phase::Preparing,
            graph: vec![],
            state: State::default(),
            live: vec![],
            events: vec![],
            record: None,
            mirror_tokens: 0,
            views: 0,
            _observe: None,
            offline: None,
            prepared: None,
            sandboxed: false,
            at: 0,
            before: None,
            drops: 0,
            checking: 0,
            backoffs: 0,
            until: None,
            walled: 0,
            probed: Self::now(cx),
            queue: vec![],
            flushing: false,
            drained: None,
            cancelled: Arc::default(),
            exits: vec![],
            tasks: vec![],
        }
    }

    pub fn id(&self) -> CouncilRef {
        CouncilRef {
            repo: self.repo.clone(),
            task: self.task.clone(),
            run: self.run.clone(),
        }
    }

    pub fn events(&self) -> &[(i64, Event)] {
        &self.events
    }

    pub fn scope(&self) -> &ScopeId {
        &self.scope
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub(crate) fn paused_for_owner(&self) -> bool {
        self.state.paused.is_some() && self.until.is_none() && self.offline.is_none()
    }

    pub(crate) fn add_asker(&mut self, session: String, cx: &mut Context<Self>) {
        if !self.askers.contains(&session) {
            self.askers.push(session.clone());
            self.emit(Event::Asker { session }, cx);
            if self.scope.is_local() && !matches!(self.phase, Phase::Ended | Phase::Failed(_)) {
                crate::inbox::track_council(
                    cx,
                    self.run.clone(),
                    detached_core::inbox::ActiveCouncil {
                        workspace: self.scope.workspace.clone(),
                        repo: self.repo.clone(),
                        task: self.task.clone(),
                        title: self.title(),
                        askers: self.askers.clone(),
                    },
                );
            }
        }
    }

    fn task(
        &mut self,
        cx: &mut Context<Self>,
        f: impl AsyncFnOnce(WeakEntity<Self>, &mut gpui::AsyncApp) + 'static,
    ) {
        self.tasks.retain(|t| !t.is_ready());
        self.tasks.push(crate::spawn_entity(cx, f));
    }

    pub fn title(&self) -> String {
        title(&self.start)
    }

    fn now(cx: &App) -> Instant {
        cx.background_executor().now()
    }

    fn emit(&mut self, e: Event, cx: &mut Context<Self>) {
        let said = match &e {
            Event::RunStarted(_) => Some(format!("{} started", self.title())),
            Event::Paused { reason } => Some(format!("{} paused: {reason}", self.title())),
            Event::RunEnded(end) => Some(format!("{} ended: {}", self.title(), ended(end))),
            _ => None,
        };
        if let Some(text) = said {
            let level = match &e {
                Event::RunEnded(End::Failed { .. }) => crate::activity::Level::Error,
                _ => crate::activity::Level::Info,
            };
            crate::activity::Activity::global(cx).update(cx, |a, cx| a.record(level, text, cx));
        }
        self.record_event(e, None, cx);
    }

    fn record_event(
        &mut self,
        e: Event,
        ack: Option<oneshot::Sender<Result<()>>>,
        cx: &mut Context<Self>,
    ) {
        let at = record::now();
        self.state.apply(at, &e);
        self.events.push((at, e.clone()));
        self.queue.push(WriteEvent {
            record: (at, e),
            ack,
        });
        self.flush(cx);
        cx.notify();
    }

    fn flush(&mut self, cx: &mut Context<Self>) {
        let Some(record) = self
            .record
            .clone()
            .filter(|_| !self.flushing && !self.queue.is_empty())
        else {
            return;
        };
        let batch = std::mem::take(&mut self.queue);
        let offset = self.events.len() - batch.len();
        self.flushing = true;
        let done = blocking::run(cx, move || {
            let mut listed = false;
            let mut notes = Vec::new();
            let mut receipts = Vec::new();
            for (
                i,
                WriteEvent {
                    record: (at, event),
                    ack,
                },
            ) in batch.into_iter().enumerate()
            {
                let written = record.append(at, &event);
                match ack {
                    Some(ack) => {
                        listed |= written.is_ok();
                        receipts.push((offset + i, ack, written));
                    }
                    None => {
                        listed |= matches!(
                            event,
                            Event::RunStarted(_) | Event::Stage { .. } | Event::RunEnded(_)
                        );
                        if let Err(e) = written {
                            notes.push(format!("The record could not be written: {e}"));
                        }
                    }
                }
            }
            (listed, notes, receipts)
        });
        self.task(cx, async move |this, cx| {
            let (listed, notes, receipts) = done.await;
            this.update(cx, |p, cx| {
                p.flushing = false;
                let mut rollback = false;
                for (i, _, result) in receipts.iter().rev() {
                    if result.is_err() {
                        p.events.remove(*i);
                        rollback = true;
                    }
                }
                if rollback {
                    let notes = std::mem::take(&mut p.state.notes);
                    p.state = State::replay(&p.events);
                    p.state.notes = notes;
                    cx.notify();
                }
                if !notes.is_empty() {
                    p.state.notes.extend(notes);
                    cx.notify();
                }
                if listed {
                    super::refresh_in(cx, &p.scope, &p.repo);
                }
                for (_, ack, result) in receipts {
                    let _ = ack.send(result);
                }
                p.flush(cx);
                if !p.flushing
                    && p.queue.is_empty()
                    && let Some(tx) = p.drained.take()
                {
                    let _ = tx.send(());
                }
            })
            .ok();
        });
    }

    fn begin(&mut self, prepared: Result<Prepared>, cx: &mut Context<Self>) {
        let cancelled = self.cancelled.load(Ordering::SeqCst);
        let p = match prepared {
            Ok(p) => Arc::new(p),
            Err(e) => {
                self.phase = Phase::Failed(match cancelled {
                    true => "Cancelled before it started".into(),
                    false => e.to_string(),
                });
                self.tell(cx);
                return cx.notify();
            }
        };
        (self.sandboxed, self.phase) = (p.sandboxed, Phase::Running);
        self.graph = p.mode.graph.clone();
        self.seats = p.mode.roster.iter().map(|s| s.role.clone()).collect();
        self.prepared = Some(p.clone());
        let mut limits = p.limits.clone();
        limits.extend(threat_lines(&p));
        let started = record::Started {
            subject: p.subject.clone(),
            mode: p.mode.name.clone(),
            trusted: p.trust.trusted,
            seats: p.mode.roster.clone(),
            prompts: p
                .finders
                .iter()
                .map(|f| (f.name.clone(), brief::hash(&p.brief(f))))
                .collect(),
            cli: None,
            schema: record::SCHEMA,
            limits,
            priors: p.priors.clone(),
            untrusted: self.start.untrusted,
            budget: self.start.budget,
            codex: self.start.codex,
            ask: self.start.ask.clone(),
            depth: self.start.depth,
            lenses: self.start.lenses.clone(),
            session: self.start.session.clone(),
        };
        self.record = Some(p.record.clone());
        self.emit(Event::RunStarted(Box::new(started)), cx);
        // Cancelled while it prepared: its trees go at once.
        if cancelled {
            return self.end(End::Cancelled, cx);
        }
        self.emit(Event::Stage { stage: Stage::Find }, cx);
        let now = Self::now(cx);
        for f in &p.finders {
            let brief = p.brief(f);
            self.live.push(live(
                &f.name,
                &f.role.name,
                Stage::Find,
                &f.seat.model(),
                &f.seat.effort,
                f.cwd.clone(),
                brief,
                (None, vec![]),
                now,
            ));
        }
        self.schedule(cx);
    }

    /// Starts queued participants while the cap has room, and moves on once a stage is over.
    pub(crate) fn schedule(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Running || self.state.paused.is_some() || self.offline.is_some() {
            return;
        }
        // Checked before anyone else starts: a finished turn may have spent the budget.
        if let Some(b) = self.budget.filter(|b| self.tokens(cx) >= *b) {
            self.budget = None;
            let reason = format!("The budget of {b} tokens is reached: resume to go on");
            return self.pause(reason, cx);
        }
        let mine = self.live.iter().filter(|l| l.session.is_some()).count();
        let mut room = room(cx, cx.entity_id(), mine);
        let queued: Vec<String> = (self.live.iter())
            .filter(|l| l.status == Status::Queued && l.session.is_none())
            .map(|l| l.name.clone())
            .collect();
        for name in queued {
            if room == 0 {
                break;
            }
            self.open(&name, cx);
            room -= 1;
        }
        let stage = self.stage();
        let over =
            |l: &Live| l.stage != stage || matches!(l.status, Status::Done | Status::Degraded);
        if self.checking == 0 && self.live.iter().all(over) {
            self.advance(cx);
        }
    }

    fn stage(&self) -> Stage {
        self.prepared
            .as_ref()
            .and_then(|p| p.mode.graph.get(self.at).copied())
            .unwrap_or(Stage::Gate)
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.live.iter().position(|l| l.name == name)
    }

    fn open(&mut self, name: &str, cx: &mut Context<Self>) {
        let (Some(i), Some(p)) = (self.find(name), self.prepared.clone()) else {
            return;
        };
        let trusted = p.trust.trusted;
        let l = &self.live[i];
        let kind = match (trusted, l.stage) {
            (false, _) => Kind::Untrusted,
            (true, Stage::Find) => Kind::Chat,
            (true, _) => Kind::Verifier,
        };
        let (provider, model) = mode::provider(&l.model);
        let mut spec = Spec::new(provider, &l.cwd.display().to_string(), kind);
        (spec.model, spec.effort) = (model.map(String::from), Some(l.effort.clone()));
        spec.mode = match trusted {
            true => detached_core::backend::Mode::Full.as_str(),
            false => detached_core::backend::Mode::Ask.as_str(),
        }
        .into();
        spec.sandbox = match kind {
            // Codex's profile is the shared tree's project layer, the same for each of its
            // participants: it denies every temp dir, its own Codex home in its own among them.
            Kind::Untrusted if provider.id == CODEX.id => Some(Sandbox {
                deny_read: p
                    .deny
                    .iter()
                    .cloned()
                    .chain(p.dir.as_ref().map(|d| d.join("tmp")))
                    .collect(),
                deny_write: vec![],
                tmp: p.dir.as_ref().map(|d| d.join("tmp").join(&l.name)),
            }),
            Kind::Untrusted => {
                let tmp = p.dir.as_ref().map(|d| d.join("tmp"));
                let peers = (self.live.iter())
                    .filter(|o| o.name != l.name)
                    .filter_map(|o| Some(tmp.as_ref()?.join(&o.name)));
                Some(Sandbox {
                    deny_read: p.deny.iter().cloned().chain(peers).collect(),
                    deny_write: vec![],
                    tmp: tmp.map(|t| t.join(&l.name)),
                })
            }
            Kind::Verifier if self.sandboxed => Some(Sandbox {
                deny_write: vec![p.pinned.clone(), p.common.clone()],
                ..Sandbox::default()
            }),
            _ => None,
        };
        let can: &'static [&'static str] = match l.stage {
            Stage::Find if p.mode.ideas() => &["report_idea", "done"],
            Stage::Find => &["report_finding", "done"],
            Stage::Merge | Stage::Cluster => &["report_group", "done"],
            Stage::Synthesize if p.mode.debate() => &["report_synthesis", "done"],
            Stage::Synthesize => &["report_outcome", "done"],
            Stage::Rebut => &["done"],
            Stage::Rank => &["report_rank", "done"],
            Stage::Verify | Stage::Gate => &["report_verdict", "done"],
        };
        let scope = Scope {
            run: self.run.clone(),
            participant: l.name.clone(),
            finding: l.finding.clone(),
        };
        let seat = Seat {
            who: Identity::participant(&self.repo, scope, can),
            accept: (kind == Kind::Chat).then(|| self.repo.clone()),
        };
        let past = l.sid.clone().filter(|_| !l.restart);
        let resumed = past.is_some();
        let started = Event::ParticipantStarted {
            participant: l.name.clone(),
            role: l.role.clone(),
            lenses: vec![],
            stage: l.stage,
            model: l.model.clone(),
            actual: None,
            attempt: l.attempt,
            session: past.clone(),
        };
        let (guard, exit) = futures::channel::oneshot::channel();
        spec.exit_guard = Some(Arc::new(guard));
        self.exits.push(exit);
        let s = Session::open_council(spec, past, seat, &self.scope, cx);
        let watched = name.to_string();
        let watch = cx.observe(&s, move |p, s, cx| p.watch(&watched, s, cx));
        let now = Self::now(cx);
        let l = &mut self.live[i];
        (l.session, l._watch, l.status, l.last) = (Some(s), Some(watch), Status::Running, now);
        (l.read, l.prompted, l.counted, l.pulse) = (0, false, 0, (0, 0));
        l.resumed = resumed;
        l.recorded = None;
        l.reported = false;
        self.emit(started, cx);
    }

    /// What the participant's session did since it was last read.
    fn watch(&mut self, name: &str, s: Entity<Session>, cx: &mut Context<Self>) {
        let Some(i) = self
            .find(name)
            .filter(|i| self.live[*i].session.as_ref() == Some(&s))
        else {
            return;
        };
        let read = self.live[i].read;
        let (state, id, record, failure, items, pulse, text) = {
            let s = s.read(cx);
            let new: Vec<Item> = s.items.iter().skip(read).cloned().collect();
            let text = s.items.iter().rev().find_map(|i| match i {
                Item::Text(t) => Some(t.clone()),
                _ => None,
            });
            let pulse = (s.items.len(), s.items.last().map_or(0, size));
            (
                s.state.clone(),
                s.id.clone(),
                s.last_run().cloned(),
                s.failure.clone(),
                new,
                pulse,
                text,
            )
        };
        cx.notify();
        let now = Self::now(cx);
        let l = &mut self.live[i];
        l.read += items.len();
        if pulse != l.pulse {
            (l.pulse, l.last) = (pulse, now);
        }
        if l.sid.is_none()
            && let Some(id) = id.clone()
        {
            l.sid = Some(id.clone());
            self.pointer(name, &id, cx);
        }
        let mut ended = false;
        for item in items {
            match item {
                Item::Act(a) => self.act(name, a, cx),
                Item::Ask {
                    id,
                    tool,
                    answer: Answer::Waiting,
                    ..
                } => {
                    let _ = s.update(cx, |s, cx| s.answer(&id, Answer::Rejected, cx));
                    let title = tool.title.unwrap_or_default();
                    let text = format!("Denied a permission request: {title}");
                    self.emit(
                        Event::Activity {
                            participant: name.into(),
                            text,
                        },
                        cx,
                    );
                }
                Item::Tool(t) => {
                    let title = t.title.clone().unwrap_or_default();
                    self.emit(
                        Event::ToolCall {
                            participant: name.into(),
                            title,
                        },
                        cx,
                    );
                    let text = last_sentence(text.as_deref().unwrap_or_default());
                    if !text.is_empty()
                        && self
                            .state
                            .participants
                            .iter()
                            .any(|p| p.name == name && p.activity != text)
                    {
                        self.emit(
                            Event::Activity {
                                participant: name.into(),
                                text,
                            },
                            cx,
                        );
                    }
                }
                Item::End { .. } => ended = true,
                _ => {}
            }
        }
        let Some(i) = self.find(name) else { return };
        if self.live[i].status != Status::Running {
            return;
        }
        self.record_turn(i, record, cx);
        if ended {
            return self.turn_ended(name, failure, cx);
        }
        match state {
            session::State::Idle if !self.live[i].prompted && self.state.paused.is_none() => {
                let so_far = self.reported_so_far(name);
                let l = &mut self.live[i];
                (l.prompted, l.last) = (true, now);
                let text = match (l.resumed, l.restart) {
                    (true, _) => CONTINUE.to_string(),
                    (_, true) => format!("{}\n\n{so_far}", l.brief),
                    _ => l.brief.clone(),
                };
                s.update(cx, |s, cx| s.prompt(text, cx));
            }
            session::State::Ended(end) => {
                let cause = match end {
                    session::End::Crashed(e) => e,
                    session::End::Trust => "Its tree's agent settings changed.".into(),
                    session::End::Failed(e) => {
                        // A resume that cannot start starts over with the brief.
                        if self.live[i].sid.is_some() && !self.live[i].restart {
                            self.live[i].restart = true;
                        }
                        e
                    }
                    session::End::Closed | session::End::Hibernated => "Its session closed.".into(),
                };
                self.fail(name, cause, cx);
            }
            _ => {}
        }
    }

    /// The findings and ideas a restarted participant reported before, so it does not report them
    /// again.
    fn reported_so_far(&self, name: &str) -> String {
        let findings = (self.state.findings.iter())
            .filter(|f| f.participant == name)
            .map(|f| {
                format!(
                    "- {}:{} {}",
                    f.finding.file, f.finding.line, f.finding.title
                )
            });
        let ideas = (self.state.ideas.iter())
            .filter(|i| i.participant == name)
            .map(|i| format!("- {}", i.idea.title));
        let mine: Vec<String> = findings.chain(ideas).collect();
        match mine.is_empty() {
            true => String::new(),
            false => format!(
                "You reported these before you were interrupted; do not report them again:\n{}",
                mine.join("\n")
            ),
        }
    }

    fn turn_ended(
        &mut self,
        name: &str,
        failure: Option<backend::Failure>,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.find(name) else { return };
        if self.live[i].reported
            && let Some(what) = self.missing(i)
        {
            return self.fail(name, format!("It called `done` without {what}."), cx);
        }
        if self.live[i].reported {
            self.backoffs = 0;
            self.live[i].status = Status::Done;
            self.close(i, cx);
            return self.schedule(cx);
        }
        self.live[i].prompted = false;
        match failure {
            Some(backend::Failure {
                cause: Some(Cause::RateLimited { resets }),
                ..
            }) => self.back_off(Some(resets), cx),
            Some(f) if f.cause == Some(Cause::OutOfExtraUsage) => {
                self.until = None;
                self.pause(session::OUT_OF_EXTRA_USAGE.into(), cx);
            }
            Some(f) if limited(&f.text) => self.back_off(None, cx),
            Some(f) => self.fail(name, format!("The turn failed: {}", f.text), cx),
            None => self.fail(name, session::NO_DONE.into(), cx),
        }
    }

    /// What the participant's stage needed from it before `done` and did not get.
    fn missing(&self, i: usize) -> Option<&'static str> {
        let l = &self.live[i];
        let debate = self.prepared.as_ref().is_some_and(|p| p.mode.debate());
        let judged = (l.finding.as_ref())
            .is_none_or(|f| self.state.found(f).is_some_and(|f| f.verdict.is_some()));
        let noted = (self.state.participants.iter())
            .any(|p| p.name == l.name && p.note.as_ref().is_some_and(|n| !n.trim().is_empty()));
        let unranked = || (self.state.clusters().iter()).any(|(c, _)| c.rank.is_none());
        match l.stage {
            _ if !judged => Some("a verdict"),
            Stage::Synthesize if debate && self.state.synthesis.is_none() => Some("a synthesis"),
            Stage::Synthesize if !debate && self.state.outcome.is_none() => Some("an outcome"),
            Stage::Rebut if !noted => Some("a rebuttal"),
            Stage::Rank if unranked() => Some("ranking every idea"),
            _ => None,
        }
    }

    fn act(&mut self, name: &str, act: Act, cx: &mut Context<Self>) {
        let Some(i) = self.find(name) else { return };
        match act {
            Act::Done(d) => {
                self.live[i].reported = true;
                let e = Event::Reported {
                    participant: name.into(),
                    nothing_found: d.nothing_found,
                    note: d.note,
                };
                self.emit(e, cx);
            }
            Act::ReportFinding(f) => {
                let Some(p) = self.prepared.clone() else {
                    return;
                };
                self.live[i].raised += 1;
                let id = format!("{name}-{}", self.live[i].raised);
                self.checking += 1;
                let (core, name) = (crate::core(cx).clone(), name.to_string());
                let check = blocking::run(cx, move || {
                    let s = &p.subject;
                    let repo = std::path::Path::new(&s.repo);
                    let checked = brief::quote(
                        &core.env(),
                        repo,
                        &s.head_sha,
                        &f.file,
                        f.line,
                        f.end_line,
                        &f.quote,
                    );
                    (f, checked.err())
                });
                self.task(cx, async move |this, cx| {
                    let (finding, unverified) = check.await;
                    this.update(cx, |p, cx| {
                        p.checking -= 1;
                        p.emit(
                            Event::Finding {
                                participant: name,
                                id,
                                finding,
                                unverified,
                            },
                            cx,
                        );
                        p.schedule(cx);
                    })
                    .ok();
                });
            }
            Act::ReportVerdict(verdict) => {
                let (model, earlier) = (self.live[i].model.clone(), self.live[i].earlier.clone());
                self.emit(
                    Event::Verdict {
                        participant: name.into(),
                        model,
                        verdict,
                        earlier,
                    },
                    cx,
                );
            }
            Act::ReportGroup(g) => self.emit(
                Event::Group {
                    participant: name.into(),
                    ids: g.ids,
                },
                cx,
            ),
            Act::ReportOutcome(outcome) => self.emit(
                Event::Outcome {
                    participant: name.into(),
                    outcome,
                },
                cx,
            ),
            Act::ReportSynthesis(synthesis) => self.emit(
                Event::Synthesis {
                    participant: name.into(),
                    synthesis,
                },
                cx,
            ),
            Act::ReportIdea(idea) => {
                self.live[i].raised += 1;
                let id = format!("{name}-{}", self.live[i].raised);
                let participant = name.into();
                self.emit(
                    Event::Idea {
                        participant,
                        id,
                        idea,
                    },
                    cx,
                );
            }
            Act::ReportRank(rank) => self.emit(
                Event::Rank {
                    participant: name.into(),
                    rank,
                },
                cx,
            ),
            Act::Proc(_)
            | Act::Define(_)
            | Act::Gate(_)
            | Act::Send(_)
            | Act::Watch(_)
            | Act::Council(_)
            | Act::Mission(_)
            | Act::Finish(_)
            | Act::FinishSession(_)
            | Act::Assemble(_)
            | Act::Work(_)
            | Act::Loop(_)
            | Act::ResumeLoop(_)
            | Act::StopLoop(_)
            | Act::ReportStep(_)
            | Act::Track(_)
            | Act::Name(_)
            | Act::Title(_)
            | Act::Jira(_)
            | Act::Tracker(_)
            | Act::Forge(_) => {}
        }
    }

    #[cfg(test)]
    pub(super) fn clear_record(&mut self) {
        self.record = None;
    }

    /// Writes where the participant's transcript is.
    fn pointer(&mut self, name: &str, id: &str, cx: &mut Context<Self>) {
        let Some(p) = self.prepared.clone() else {
            return;
        };
        let (file, text) = (
            p.record.dir.join("transcripts").join(name),
            format!("{id}\n"),
        );
        write_pointer(file, name.to_string(), text, cx);
    }

    fn record_turn(&mut self, i: usize, record: Option<TurnRecord>, cx: &mut Context<Self>) {
        let l = &mut self.live[i];
        let Some(record) = record.filter(|r| l.recorded.as_ref() != Some(&r.id)) else {
            return;
        };
        l.counted = l.counted.saturating_add(record.metrics.total_tokens());
        l.recorded = Some(record.id.clone());
        let event = Event::TurnFinished {
            participant: l.name.clone(),
            attempt: l.attempt,
            record,
        };
        self.emit(event, cx);
    }

    fn close(&mut self, i: usize, cx: &mut Context<Self>) {
        let l = &mut self.live[i];
        l._watch = None;
        if let Some(s) = l.session.take() {
            let record = s.update(cx, |s, cx| {
                s.end(cx);
                s.last_run().cloned()
            });
            self.record_turn(i, record, cx);
        }
    }

    /// A failed attempt: retried unless the network is down, degraded after the third.
    fn fail(&mut self, name: &str, cause: String, cx: &mut Context<Self>) {
        let Some(i) = self.find(name) else { return };
        if self.live[i].status != Status::Running {
            return;
        }
        self.close(i, cx);
        self.live[i].status = Status::Retrying;
        cx.notify();
        if self.sandboxed && cause.contains("sandbox") {
            self.reprobe(cx);
        }
        let reach = cx.global::<Councils>().reach.clone();
        let up = blocking::run(cx, move || reach());
        let name = name.to_string();
        self.task(cx, async move |this, cx| {
            let up = up.await;
            this.update(cx, |p, cx| p.failed(&name, cause, up, cx)).ok();
        });
    }

    fn failed(&mut self, name: &str, cause: String, up: bool, cx: &mut Context<Self>) {
        let Some(i) = self.find(name) else { return };
        if !up {
            self.live[i].status = Status::Queued;
            cx.notify();
            if self.offline.is_none() {
                self.offline = Some(record::now());
                self.probed = Self::now(cx);
                self.emit(
                    Event::Paused {
                        reason: offline_since(record::now()),
                    },
                    cx,
                );
            }
            return;
        }
        let l = &mut self.live[i];
        if l.attempt >= ATTEMPTS {
            l.status = Status::Degraded;
            self.emit(
                Event::Degraded {
                    participant: name.into(),
                    cause,
                },
                cx,
            );
        } else {
            (l.attempt, l.status) = (l.attempt + 1, Status::Queued);
            let attempt = l.attempt;
            self.emit(
                Event::Attempt {
                    participant: name.into(),
                    attempt,
                    cause,
                },
                cx,
            );
        }
        self.schedule(cx);
    }

    /// Runs the probe again after a sandboxed session failed on its sandbox: verifiers fall back to
    /// the state check, an untrusted run cannot go on.
    fn reprobe(&mut self, cx: &mut Context<Self>) {
        let core = crate::core(cx).clone();
        let probe = blocking::run(cx, move || backend::direct().reprobe(&core, None));
        self.task(cx, async move |this, cx| {
            let probe = probe.await;
            this.update(cx, |p, cx| match probe {
                Ok(Probe::Passed) => {}
                _ if p.prepared.as_ref().is_some_and(|p| p.trust.trusted) => {
                    p.sandboxed = false;
                    p.state.notes.push(
                        "The sandbox failed: verifiers go on without it, under the state check"
                            .into(),
                    );
                    cx.notify();
                }
                _ => p.end(
                    End::Failed {
                        reason: "The sandbox failed, so the untrusted run stopped".into(),
                    },
                    cx,
                ),
            })
            .ok();
        });
    }

    fn pause(&mut self, reason: String, cx: &mut Context<Self>) {
        if self.state.paused.as_deref() != Some(reason.as_str()) {
            self.emit(
                Event::Paused {
                    reason: reason.clone(),
                },
                cx,
            );
        }
        if self.until.is_none() && self.offline.is_none() && !self.told_paused {
            self.told_paused = true;
            self.pauses += 1;
            let text = format!(
                "Council {} ({}) paused: {reason}. The owner must resume it in Council.",
                self.run,
                self.title()
            );
            let id = format!("council:{}:paused:{}", self.run, self.pauses);
            for to in &self.askers {
                crate::inbox::council_msg(cx, to, id.clone(), text.clone());
            }
        }
    }

    /// Goes on after a pause: idle participants get their prompt again.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if !self.scope.is_local()
            || self.phase != Phase::Running
            || self.state.paused.is_none()
            || self.offline.is_some()
        {
            return;
        }
        self.until = None;
        self.told_paused = false;
        self.emit(Event::Resumed, cx);
        let now = Self::now(cx);
        for l in &mut self.live {
            if l.status == Status::Running && !l.prompted {
                l.last = now;
            }
        }
        let idle: Vec<(String, Entity<Session>)> = (self.live.iter())
            .filter(|l| l.status == Status::Running)
            .filter_map(|l| Some((l.name.clone(), l.session.clone()?)))
            .collect();
        for (name, s) in idle {
            self.watch(&name, s, cx);
        }
        self.schedule(cx);
    }

    fn back_off(&mut self, resets: Option<u64>, cx: &mut Context<Self>) {
        if self.state.paused.is_some() && self.until.is_none() {
            return;
        }
        let now = Self::now(cx);
        let wall = (cx.global::<Councils>().wall)();
        if let Some((mono, at)) = resets
            .and_then(|at| i64::try_from(at).ok())
            .and_then(|at| at.checked_sub(wall).filter(|&ms| ms > 0).map(|ms| (ms, at)))
            .and_then(|(ms, at)| Some((now.checked_add(Duration::from_millis(ms as u64))?, at)))
        {
            self.until = Some(
                self.until
                    .map_or((mono, at), |(m, w)| (m.max(mono), w.max(at))),
            );
            return self.pause("Rate limited: waiting for the reset".into(), cx);
        }
        // Concurrent 429s share the active back-off window instead of stepping it multiple times.
        if self.until.is_some() {
            return;
        }
        let Some(secs) = BACKOFF.get(self.backoffs) else {
            self.until = None;
            return self.pause(
                "Rate limited after three back-offs: resume when you want it to go on".into(),
                cx,
            );
        };
        self.backoffs += 1;
        let mono = now + Duration::from_secs(*secs);
        let at = wall.saturating_add(i64::try_from(secs.saturating_mul(1000)).unwrap_or(i64::MAX));
        self.until = Some((mono, at));
        self.pause(
            format!("Rate limited: backing off {} minutes", secs / 60),
            cx,
        );
    }

    /// Retries a degraded participant while its stage runs.
    pub fn retry(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.scope.is_local() {
            return;
        }
        let stage = self.stage();
        if let Some(l) = self
            .live
            .iter_mut()
            .find(|l| l.name == name && l.status == Status::Degraded && l.stage == stage)
        {
            (l.status, l.attempt) = (Status::Queued, 1);
            cx.notify();
            self.schedule(cx);
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        if matches!(self.phase, Phase::Ended | Phase::Failed(_)) {
            return false;
        }
        let now = Self::now(cx);
        let limits = limits(cx);
        let (stall, tool) = (
            Duration::from_secs(limits.stall),
            Duration::from_secs(limits.tool),
        );
        // A wall-clock gap longer than a stall is a sleep: the clocks start again.
        let wall = (cx.global::<Councils>().wall)();
        let gap = i64::try_from(stall.saturating_add(TICK).as_millis()).unwrap_or(i64::MAX);
        if wall.saturating_sub(self.walled) > gap {
            self.live.iter_mut().for_each(|l| l.last = now);
            cx.notify();
        }
        self.walled = wall;
        if self.offline.is_some() && now.saturating_duration_since(self.probed) >= REPROBE {
            self.probed = now;
            let reach = cx.global::<Councils>().reach.clone();
            let up = blocking::run(cx, move || reach());
            self.task(cx, async move |this, cx| {
                if up.await {
                    this.update(cx, |p, cx| {
                        if p.offline.take().is_some() {
                            p.resume(cx);
                        }
                    })
                    .ok();
                }
            });
        }
        if self
            .until
            .is_some_and(|(mono, at)| now >= mono || wall >= at)
        {
            self.resume(cx);
        }
        let paused = self.state.paused.is_some();
        let stalled: Vec<(String, Duration)> = (self.live.iter())
            .filter(|l| l.status == Status::Running && !paused)
            .filter_map(|l| {
                let s = l.session.as_ref()?.read(cx);
                let waiting = match s.state {
                    session::State::Running => l.prompted,
                    session::State::Starting => true,
                    session::State::Idle => !l.prompted,
                    session::State::Ended(_) => false,
                };
                let limit = if l.prompted && in_tool(&s.items) {
                    tool
                } else {
                    stall
                };
                let quiet = now.saturating_duration_since(l.last);
                (waiting && quiet > limit).then(|| (l.name.clone(), quiet))
            })
            .collect();
        for (name, quiet) in stalled {
            self.fail(
                &name,
                format!("Stalled: no update for {}", clock(quiet)),
                cx,
            );
        }
        self.schedule(cx);
        true
    }

    /// Tokens so far, the running sessions' included.
    pub fn tokens(&self, cx: &App) -> u64 {
        if !self.scope.is_local() {
            return self.mirror_tokens;
        }
        let live = self.live.iter().filter_map(|l| {
            Some(
                l.session
                    .as_ref()?
                    .read(cx)
                    .tokens
                    .saturating_sub(l.counted),
            )
        });
        self.state.tokens() + live.sum::<u64>()
    }

    /// The next stage of the mode, or the run's end.
    fn advance(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.prepared.clone() else {
            return;
        };
        let stage = self.stage();
        if stage == Stage::Verify && p.trust.trusted && self.before.is_some() {
            return self.check_tree(cx);
        }
        self.at += 1;
        let Some(next) = p.mode.graph.get(self.at).copied() else {
            return self.end(End::Done { gate: None }, cx);
        };
        self.emit(Event::Stage { stage: next }, cx);
        match next {
            Stage::Find => {}
            Stage::Merge => {
                let heads: Vec<&Found> = self.state.heads().collect();
                if heads.len() < 2 {
                    return self.schedule(cx);
                }
                let brief = brief::merge(&p.merge, &p.data["ask"], &heads);
                let model = p.mode.merge.clone().unwrap_or_else(|| "sonnet".into());
                self.add(
                    &p,
                    "merge",
                    "merge",
                    next,
                    &model,
                    brief,
                    (None, vec![]),
                    cx,
                );
            }
            Stage::Verify => self.verify(&p, cx),
            Stage::Rebut => {
                // Each finder, whether it reported, and its output: its case and findings.
                let sides: Vec<_> = (p.finders.iter())
                    .map(|f| {
                        let p = self.state.participants.iter().find(|p| p.name == f.name);
                        let done = p.is_some_and(|p| p.status == record::Status::Done);
                        let mine = self
                            .state
                            .findings
                            .iter()
                            .filter(|x| x.participant == f.name);
                        let case = p.and_then(|p| p.note.clone());
                        (
                            f,
                            done,
                            (f.name.clone(), case, mine.collect::<Vec<&Found>>()),
                        )
                    })
                    .collect();
                let add: Vec<_> = (sides.iter())
                    .filter(|(_, done, _)| *done)
                    .map(|(f, ..)| {
                        let others: Vec<_> = (sides.iter())
                            .filter(|(o, ..)| o.name != f.name)
                            .map(|(.., out)| out.clone())
                            .collect();
                        let brief = brief::rebut(&p.rebuttal, &f.role, &p.data, &others);
                        let name = format!("{}{}", record::REBUT, f.name);
                        (name, f.role.name.clone(), f.seat.model(), brief)
                    })
                    .collect();
                for (name, role, model, brief) in add {
                    self.add(&p, &name, &role, next, &model, brief, (None, vec![]), cx);
                }
                self.schedule(cx);
            }
            Stage::Cluster => {
                let all: Vec<&Idea> = self.state.ideas.iter().collect();
                if all.len() >= 2 {
                    let brief = brief::cluster(&p.cluster, &p.data, &all);
                    let model = p.mode.cluster.clone().unwrap_or_else(|| "sonnet".into());
                    let role = p.cluster.name.clone();
                    self.add(
                        &p,
                        "cluster",
                        &role,
                        next,
                        &model,
                        brief,
                        (None, vec![]),
                        cx,
                    );
                }
                self.schedule(cx);
            }
            Stage::Rank => {
                let clusters = self.state.clusters();
                if !clusters.is_empty() {
                    let brief = brief::rank(&p.ranker, &p.data, &clusters);
                    let model = p.mode.rank.clone().unwrap_or_else(|| "opus".into());
                    let role = p.ranker.name.clone();
                    self.add(&p, "rank", &role, next, &model, brief, (None, vec![]), cx);
                }
                self.schedule(cx);
            }
            Stage::Synthesize => {
                let found: Vec<&Found> = self.state.heads().collect();
                let (cases, rebuttals) = (self.state.cases(), self.state.rebuttals());
                let brief = brief::synthesize(&p.synthesizer, &p.data, &found, &cases, &rebuttals);
                let model = p.mode.synthesizer.clone().unwrap_or_else(|| "opus".into());
                let role = p.synthesizer.name.clone();
                self.add(
                    &p,
                    "synthesize",
                    &role,
                    next,
                    &model,
                    brief,
                    (None, vec![]),
                    cx,
                );
                self.schedule(cx);
            }
            Stage::Gate => {
                let gate = self.state.gate(&p.mode.block);
                self.end(End::Done { gate: Some(gate) }, cx);
            }
        }
    }

    /// One verifier per standing finding whose quote holds, on a model other than its sources'.
    fn verify(&mut self, p: &Arc<Prepared>, cx: &mut Context<Self>) {
        // A trusted run's pinned tree is read before its first verifier starts.
        if p.trust.trusted && self.before.is_none() {
            let (core, pinned, prep) = (crate::core(cx).clone(), p.pinned.clone(), p.clone());
            let before = blocking::run(cx, move || tree::state(&core.env(), &pinned));
            self.checking += 1;
            self.task(cx, async move |this, cx| {
                let before = before.await;
                this.update(cx, |p, cx| {
                    p.checking -= 1;
                    match before {
                        Ok(b) => {
                            p.before = Some(b);
                            p.verify(&prep, cx);
                        }
                        Err(e) => {
                            let reason = format!("The pinned tree cannot be read: {e}");
                            p.end(End::Failed { reason }, cx);
                        }
                    }
                })
                .ok();
            });
            return;
        }
        let (mut add, mut notes) = (vec![], vec![]);
        for f in self.state.heads().filter(|f| f.unverified.is_none()) {
            let sources = self.state.sources(&f.id);
            let (model, note) = record::verifier(&p.mode.verifiers, &sources);
            notes.extend(note);
            let near = track::beside(&p.priors, &f.finding);
            let earlier: Vec<_> = near.iter().map(|e| &e.finding).collect();
            let brief = brief::verify(&p.verifier, &p.data, f, &earlier);
            let ids = (
                Some(f.id.clone()),
                near.iter().map(|e| e.key.clone()).collect(),
            );
            add.push((format!("verify-{}", f.id), model, brief, ids));
        }
        for n in notes {
            if !self.state.notes.iter().any(|x| x == n) {
                self.state.notes.push(n.into());
            }
        }
        for (name, model, brief, ids) in add {
            self.add(p, &name, "verifier", Stage::Verify, &model, brief, ids, cx);
        }
        self.schedule(cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        p: &Arc<Prepared>,
        name: &str,
        role: &str,
        stage: Stage,
        model: &str,
        brief: String,
        ids: (Option<String>, Vec<String>),
        cx: &mut Context<Self>,
    ) {
        let (p2, n, text) = (p.clone(), name.to_string(), brief.clone());
        blocking::run(cx, move || {
            _ = p2.tmp(&n);
            _ = run::brief_file(&p2, &n, &text);
        })
        .detach();
        let now = Self::now(cx);
        self.live.push(live(
            name,
            role,
            stage,
            model,
            self.start.depth.effort(),
            p.pinned.clone(),
            brief,
            ids,
            now,
        ));
    }

    /// Verify's state check on a trusted run: a changed pinned tree drops the stage's verdicts, and
    /// the stage runs once more on a rebuilt tree; a second change fails it.
    fn check_tree(&mut self, cx: &mut Context<Self>) {
        let (Some(p), Some(before)) = (self.prepared.clone(), self.before.take()) else {
            return;
        };
        let (core, run) = (crate::core(cx).clone(), self.run.clone());
        // Held until the check is in, so no tick moves the run on meanwhile.
        self.checking += 1;
        let checked = blocking::run(cx, move || {
            let now = tree::state(&core.env(), &p.pinned)?;
            if now == before {
                return Ok(false);
            }
            run::repin(&core, &p, &run)?;
            Ok::<_, Error>(true)
        });
        self.task(cx, async move |this, cx| {
            let changed = checked.await;
            this.update(cx, |p, cx| {
                p.checking -= 1;
                p.checked(changed, cx)
            })
            .ok();
        });
    }

    /// The state check's answer: on, once more on a rebuilt tree, or "verify failed".
    fn checked(&mut self, changed: Result<bool>, cx: &mut Context<Self>) {
        if self.phase != Phase::Running {
            return;
        }
        match changed {
            Ok(false) => self.advance(cx),
            Ok(true) if self.drops == 0 => {
                self.drops += 1;
                let reason = "A verifier changed the pinned tree, so this stage's verdicts are \
                    dropped and it runs again";
                self.emit(
                    Event::Dropped {
                        reason: reason.into(),
                    },
                    cx,
                );
                self.live.retain(|l| l.stage != Stage::Verify);
                if let Some(prep) = self.prepared.clone() {
                    self.verify(&prep, cx);
                }
            }
            Ok(true) => {
                let reason = "verify failed: a verifier changed the pinned tree again".into();
                self.end(End::Failed { reason }, cx)
            }
            Err(e) => self.end(
                End::Failed {
                    reason: e.to_string(),
                },
                cx,
            ),
        }
    }

    /// Cancels each participant, closes its session and ends the run with what it had.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.scope.is_local() {
            return;
        }
        if self.phase == Phase::Preparing {
            self.cancelled.store(true, Ordering::SeqCst);
            return cx.notify();
        }
        self.end(End::Cancelled, cx);
    }

    fn end(&mut self, end: End, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Running) {
            return;
        }
        self.phase = Phase::Ending;
        cx.notify();
        for i in 0..self.live.len() {
            self.close(i, cx);
        }
        let Some(p) = self.prepared.clone() else {
            return;
        };
        let (core, run) = (crate::core(cx).clone(), self.run.clone());
        let exits = std::mem::take(&mut self.exits);
        self.task(cx, async move |this, cx| {
            for exit in exits {
                let _ = exit.await;
            }
            let kept = cx
                .update(|cx| blocking::run(cx, move || run::teardown(&core, &p, &run)))
                .await;
            let drained = this
                .update(cx, |p, cx| {
                    for k in kept {
                        p.emit(k, cx);
                    }
                    p.emit(Event::RunEnded(end), cx);
                    p.wait_flushed()
                })
                .ok()
                .flatten();
            if let Some(drained) = drained {
                let _ = drained.await;
            }
            this.update(cx, |p, cx| {
                p.phase = Phase::Ended;
                p.tell(cx);
                if p.scope.is_local() {
                    crate::hooks::council_finished(
                        &p.scope.workspace,
                        &p.repo,
                        &p.run,
                        &p.title(),
                        &p.state,
                        cx,
                    );
                }
                // Dropped last, after the record's writes: it holds the untrusted root's lock.
                p.prepared = None;
                cx.notify();
            })
            .ok();
            // Outside the update: the others' scheduling reads this council.
            cx.update(|cx| {
                prune(cx);
                poke(cx, this.entity_id());
            });
        });
    }

    /// The run's summary, into each asker's inbox.
    fn tell(&self, cx: &mut Context<Self>) {
        let failed = match &self.phase {
            Phase::Failed(why) => Some(why.as_str()),
            _ => None,
        };
        let text = summary(&self.run, &self.title(), &self.state, failed, true);
        for to in &self.askers {
            crate::inbox::council(cx, to, &self.run, text.clone());
        }
    }

    fn wait_flushed(&mut self) -> Option<oneshot::Receiver<()>> {
        if !self.flushing && (self.record.is_none() || self.queue.is_empty()) {
            return None;
        }
        let (tx, rx) = oneshot::channel();
        self.drained = Some(tx);
        Some(rx)
    }
}

#[allow(clippy::too_many_arguments)]
fn live(
    name: &str,
    role: &str,
    stage: Stage,
    model: &str,
    effort: &str,
    cwd: PathBuf,
    brief: String,
    (finding, earlier): (Option<String>, Vec<String>),
    now: Instant,
) -> Live {
    Live {
        name: name.into(),
        role: role.into(),
        stage,
        model: model.into(),
        effort: effort.into(),
        cwd,
        brief,
        finding,
        earlier,
        session: None,
        mirrored_activity: None,
        sid: None,
        attempt: 1,
        status: Status::Queued,
        last: now,
        pulse: (0, 0),
        read: 0,
        prompted: false,
        restart: false,
        resumed: false,
        reported: false,
        raised: 0,
        counted: 0,
        recorded: None,
        _watch: None,
    }
}

/// Council's settings as the snapshot has them.
pub fn limits(cx: &App) -> marks::Council {
    crate::settings::Settings::get(cx)
        .block(marks::BLOCK)
        .unwrap_or_default()
}

/// Room under the cap: live participants of every council, `mine` of the one asking, and running
/// chat and Fix turns count.
fn room(cx: &App, me: gpui::EntityId, mine: usize) -> usize {
    let cap = limits(cx).cap;
    let others = owners(cx).iter().filter(|p| p.entity_id() != me);
    let councils: usize = mine
        + others
            .map(|p| {
                p.read(cx)
                    .live
                    .iter()
                    .filter(|l| l.session.is_some())
                    .count()
            })
            .sum::<usize>();
    let chats = session::all(cx).filter(|s| {
        let s = s.read(cx);
        s.seat.as_ref().is_none_or(|s| s.who.council.is_none())
            && s.state == session::State::Running
    });
    cap.saturating_sub(councils + chats.count())
}

/// Lets every other council take the room a finished participant left.
fn poke(cx: &mut App, me: gpui::EntityId) {
    for p in owners(cx)
        .to_vec()
        .into_iter()
        .filter(|p| p.entity_id() != me)
    {
        p.update(cx, |p, cx| p.schedule(cx));
    }
}

/// A tool call is still out in the running turn.
fn in_tool(items: &[Item]) -> bool {
    let turn = items
        .iter()
        .rposition(|i| matches!(i, Item::User(_)))
        .unwrap_or(0);
    items[turn..].iter().any(|i| matches!(i, Item::Tool(Tool { status, .. }) if status.as_deref().is_none_or(|s| s == "pending" || s == "in_progress")))
}

/// How big an item is, so a growing text counts as a sign of life.
fn size(i: &Item) -> usize {
    match i {
        Item::Text(t) | Item::Thought(t) => t.len(),
        Item::Tool(t) => t.status.as_deref().map_or(1, str::len) + 1,
        _ => 1,
    }
}

pub(crate) fn last_sentence(text: &str) -> String {
    let t = text.trim();
    let end = t.char_indices().last().map_or(0, |(i, _)| i);
    let cut = t[..end].rfind(['.', '!', '?', '\n']).map_or(0, |i| i + 1);
    t[cut..].trim().chars().take(160).collect()
}

/// A failure that reads as a rate limit.
fn limited(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("rate limit") || t.contains("rate_limit") || t.contains("429")
}

fn offline_since(ms: i64) -> String {
    let t = detached_core::os::local(ms / 1000);
    format!(
        "network unreachable since {:02}:{:02}, paused",
        t.tm_hour, t.tm_min
    )
}

fn clock(d: Duration) -> String {
    format!("{}:{:02}", d.as_secs() / 60, d.as_secs() % 60)
}

/// Threat-model lines that do not hold for this run.
fn threat_lines(p: &Prepared) -> Vec<String> {
    let mut lines = match (p.trust.trusted, cfg!(windows)) {
        (true, _) => vec![format!(
            "Trusted ({}): participants run unsandboxed in orchestrator mode",
            p.trust.why
        )],
        (false, true) => vec!["Windows without WSL: lines 2–4 and 12 do not hold".into()],
        (false, false) => vec![],
    };
    if matches!(p.subject.of, Of::Mr { .. } | Of::Issue { .. }) {
        lines.push(
            "Line 5 is a mitigation: the thread is quoted as data below the instructions, and no \
             model is proven to ignore orders in it"
                .into(),
        );
    }
    lines
}

/// Merges a kept finder branch into the local subject branch, fast-forward only, and records it.
pub fn merge(
    repo: &str,
    task: &str,
    run: &str,
    subject: &str,
    branch: &str,
    cx: &mut App,
) -> Task<Result<()>> {
    branch_done(repo, task, run, branch, Some(subject.to_string()), cx)
}

/// Deletes a kept finder branch and its worktree, and records it.
pub fn discard(repo: &str, task: &str, run: &str, branch: &str, cx: &mut App) -> Task<Result<()>> {
    branch_done(repo, task, run, branch, None, cx)
}

fn branch_done(
    repo: &str,
    task: &str,
    run: &str,
    branch: &str,
    into: Option<String>,
    cx: &mut App,
) -> Task<Result<()>> {
    let branch = branch.to_string();
    let done = append([repo, task, run], cx, move |core, path| {
        match &into {
            Some(subject) => tree::merge(core, path, subject, &branch)?,
            None => tree::discard(core, path, &branch)?,
        }
        let merged = into.is_some();
        Ok(Event::BranchDone { branch, merged })
    });
    let repo = repo.to_string();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            done.await?;
            cx.update(|cx| crate::invalidate::status(cx, &repo).detach());
            Ok(())
        },
    )
}

/// Records the owner's disposition of a run's finding; a dismissal needs a reason.
pub fn dispose(
    [repo, task, run, finding]: [&str; 4],
    disposition: Disposition,
    reason: Option<String>,
    cx: &mut App,
) -> Task<Result<()>> {
    let e = track::dispose(finding, disposition, reason);
    append([repo, task, run], cx, move |_, _| e)
}

/// Runs `op` off the main thread and appends the event it returns to the run's record and to its
/// live council's state.
pub(super) fn append(
    [repo, task, run]: [&str; 3],
    cx: &mut App,
    op: impl FnOnce(&AppState, &Path) -> Result<Event> + Send + 'static,
) -> Task<Result<()>> {
    let scope = Workspace::get(cx).local_id().clone();
    append_in(&scope, [repo, task, run], cx, op)
}

pub(crate) fn append_in(
    scope: &ScopeId,
    [repo, task, run]: [&str; 3],
    cx: &mut App,
    op: impl FnOnce(&AppState, &Path) -> Result<Event> + Send + 'static,
) -> Task<Result<()>> {
    let local = owners(cx)
        .iter()
        .find(|p| {
            let p = p.read(cx);
            p.repo == repo && p.task == task && p.run == run
        })
        .cloned();
    if local.as_ref().is_some_and(|p| p.read(cx).record.is_none()) {
        return Task::ready(Err(Error::Other("Council record is unavailable".into())));
    }
    let core = crate::core(cx).clone();
    let (repo, task, run) = (repo.to_string(), task.to_string(), run.to_string());
    let scope = scope.clone();
    let standalone = local.is_none();
    let done = blocking::run(cx, {
        let (repo, run) = (repo.clone(), run.clone());
        move || {
            let path = Path::new(&repo);
            let e = op(&core, path)?;
            if standalone {
                let dir = run::dir(&core, path, &task, &run)?;
                let lock = core.locks.get(&dir);
                let _guard = lock.lock().unwrap();
                record::Record { dir }.append(record::now(), &e)?;
            }
            Ok::<_, Error>(e)
        }
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let e = done.await?;
            if let Some(p) = local {
                let (ack, result) = oneshot::channel();
                p.update(cx, |p, cx| p.record_event(e, Some(ack), cx));
                result.await.map_err(|e| Error::Other(e.to_string()))??;
            } else {
                cx.update(|cx| super::refresh_in(cx, &scope, &repo));
            }
            Ok(())
        },
    )
}

/// Closes a run its app left mid-way: its trusted trees go, and the record ends as interrupted.
pub fn close_interrupted(repo: &str, task: &str, run: &str, cx: &mut App) -> Task<Result<()>> {
    let scope = Workspace::get(cx).local_id().clone();
    close_in(scope, repo, task, run, cx)
}

fn close_locked(
    core: &AppState,
    path: &Path,
    dir: &Path,
    run: &str,
    mut state: State,
) -> Result<State> {
    let r = record::Record {
        dir: dir.to_path_buf(),
    };
    let root = tree::trusted_root(core, run);
    for f in std::fs::read_dir(root.join("finders"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = f.file_name().to_string_lossy().into_owned();
        let branch = format!("{}/{run}/{name}", tree::PREFIX);
        let sha = state
            .started
            .as_ref()
            .map(|s| s.subject.head_sha.clone())
            .unwrap_or_default();
        if let Ok(left) = tree::finish(core, path, &f.path(), &branch, &sha)
            && left != tree::Left::Nothing
        {
            r.append(
                record::now(),
                &Event::Kept {
                    participant: name,
                    branch,
                    dirty: left == tree::Left::Dirty,
                },
            )?;
        }
    }
    _ = tree::remove(core, path, &root.join("pinned"));
    tree::prune(core, run);
    run::unpin(core, path, run);
    let at = record::now();
    r.append(at, &Event::RunEnded(End::Interrupted))?;
    state.apply(at, &Event::RunEnded(End::Interrupted));
    Ok(state)
}

pub(crate) fn close_in(
    scope: ScopeId,
    repo: &str,
    task: &str,
    run: &str,
    cx: &mut App,
) -> Task<Result<()>> {
    if owners(cx).iter().any(|p| p.read(cx).run == run) {
        return Task::ready(Err(Error::Other("Council has a live owner".into())));
    }
    let core = crate::core(cx).clone();
    let (repo, task, run) = (repo.to_string(), task.to_string(), run.to_string());
    let done = blocking::run(cx, {
        let (repo, run) = (repo.clone(), run.clone());
        move || {
            let path = Path::new(&repo);
            let dir = run::dir(&core, path, &task, &run)?;
            let lock = core.locks.get(&dir);
            let _guard = lock.lock().unwrap();
            let state = State::replay(&record::read(&dir)?);
            if state.started.is_none() || state.ended.is_some() {
                return Err(Error::Other("Council is no longer interrupted".into()));
            }
            close_locked(&core, path, &dir, &run, state)
        }
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let state = done.await?;
            if !state.askers.is_empty() {
                let title = state
                    .started
                    .as_ref()
                    .map(|x| title_of(&x.mode, &x.subject))
                    .unwrap_or_else(|| run.clone());
                let text = summary(&run, &title, &state, None, false);
                for to in state.askers {
                    let sent =
                        cx.update(|cx| crate::inbox::deliver_council(cx, &to, &run, text.clone()));
                    sent.await;
                    cx.update(|cx| crate::inbox::open_conductor(cx, to));
                }
            }
            cx.update(|cx| {
                crate::inbox::untrack_council(cx, run);
                super::refresh_in(cx, &scope, &repo);
            });
            Ok(())
        },
    )
}

/// Startup recovery for an agent-started run kept in `messages.json`: closes an interrupted run,
/// delivers any missing final summary to its askers and wakes or opens each conductor.
pub(crate) fn recover_in(run: String, active: detached_core::inbox::ActiveCouncil, cx: &mut App) {
    let scope = ScopeId::local(active.workspace.clone());
    let core = crate::core(cx).clone();
    let (repo, task, id) = (active.repo.clone(), active.task.clone(), run.clone());
    let loaded = blocking::run(cx, move || {
        let path = Path::new(&repo);
        let dir = run::dir(&core, path, &task, &id).ok()?;
        let lock = core.locks.get(&dir);
        let _guard = lock.lock().unwrap();
        let state = record::read(&dir)
            .ok()
            .map(|e| State::replay(&e))
            .filter(|s| s.started.is_some());
        let Some(state) = state else {
            tree::prune(&core, &id);
            run::unpin(&core, path, &id);
            return None;
        };
        if state.ended.is_some() {
            return Some(state);
        }
        close_locked(&core, path, &dir, &id, state).ok()
    });
    crate::spawn(cx, async move |cx| {
        let (state, closed) = match loaded.await {
            Some(s) => (s, true),
            None => (
                State {
                    ended: Some(End::Interrupted),
                    ..Default::default()
                },
                false,
            ),
        };
        let title = state
            .started
            .as_ref()
            .map(|x| title_of(&x.mode, &x.subject))
            .or_else(|| (!active.title.is_empty()).then(|| active.title.clone()))
            .unwrap_or_else(|| run.clone());
        let mut askers = state.askers.clone();
        for a in active.askers {
            if !askers.contains(&a) {
                askers.push(a);
            }
        }
        let text = summary(&run, &title, &state, None, false);
        let msg_id = format!("council:{run}");
        for to in askers {
            let has = cx.update(|cx| {
                crate::inbox::Messages::get(cx)
                    .inbox(&to)
                    .iter()
                    .any(|m| m.id == msg_id)
            });
            if !has {
                let sent =
                    cx.update(|cx| crate::inbox::deliver_council(cx, &to, &run, text.clone()));
                sent.await;
                cx.update(|cx| crate::inbox::open_conductor(cx, to));
            }
        }
        cx.update(|cx| {
            crate::inbox::untrack_council(cx, run);
            if closed {
                super::refresh_in(cx, &scope, &active.repo);
            }
        });
    })
    .detach();
}

/// What the start dialog shows for `s`; an MR's, whose fetch can take a while, as an op.
pub fn preview(s: Start, cx: &mut App) -> Task<Result<run::Preview>> {
    let scope = Workspace::get(cx).local_id().clone();
    preview_in(scope, s, cx)
}

pub(crate) fn preview_in(scope: ScopeId, s: Start, cx: &mut App) -> Task<Result<run::Preview>> {
    let Over::Mr(n) = s.over else {
        let core = crate::core(cx).clone();
        return blocking::run(cx, move || run::preview(&core, &s, &Default::default()));
    };
    let (repo, label) = (s.repo.clone(), format!("Check !{n}"));
    let op = move |core: &AppState, id, _: &(dyn Fn(&str) + Sync)| {
        core.op(id, |c| run::preview(core, &s, c))
    };
    let a = crate::activity::Activity::global(cx);
    a.update(cx, |a, cx| a.run_op_in(scope, &repo, &label, op, cx))
}

/// Accepts the trust files the preview showed.
pub fn accept(pv: run::Preview, cx: &App) -> Task<Result<()>> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || run::accept(&core, &pv))
}

/// Changes Council's trust marks and limits.
pub fn change(cx: &App, f: impl FnOnce(&mut marks::Council) + Send + 'static) -> Task<Result<()>> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || marks::change(&core, f))
}

/// What an asker reads when a run ends, or ended: its outcome, verdicts by severity and the top
/// confirmed findings, within about 2 KB. `failed` says why it could not start; `live` is whether
/// `councils(run:)` can still read its details.
pub(crate) fn summary(
    run: &str,
    title: &str,
    s: &State,
    failed: Option<&str>,
    live: bool,
) -> String {
    let degraded = (s.participants.iter()).any(|p| p.status == record::Status::Degraded);
    let outcome = match (failed, &s.ended) {
        (Some(why), _) => format!("stopped: {why}"),
        (_, Some(End::Done { gate: None })) if degraded => "degraded".into(),
        (_, Some(End::Done { gate: None })) => "done".into(),
        (_, Some(end @ End::Done { gate: Some(g) })) => {
            let how = match degraded || *g == Gate::Incomplete {
                true => "degraded",
                false => "done",
            };
            format!("{how}: {}", ended(end))
        }
        (_, Some(end)) => format!("stopped: {}", ended(end)),
        (_, None) => "stopped".into(),
    };
    let mut text = format!("Council {run} ({title}): {outcome}.\n");
    let details = match live {
        true => format!("Details: councils(run: \"{run}\")"),
        false => "This summary is the whole result.".into(),
    };
    if failed.is_some() {
        return text + &details;
    }
    let mode = s.started.as_ref().map_or("", |x| x.mode.as_str());
    if mode == "brainstorm" || !s.ideas.is_empty() {
        let clusters = s.clusters();
        text.push_str(&format!("ideas: {}\n", clusters.len()));
        let lines: Vec<String> = (clusters.into_iter())
            .map(|(lead, rest)| {
                let more = match rest.is_empty() {
                    true => String::new(),
                    false => format!(" (+{} similar)", rest.len()),
                };
                let rank = match &lead.rank {
                    Some(r) => format!(
                        "value {}/5, cost {}/5 — {}",
                        r.value,
                        r.cost,
                        cut(&r.reason, 180)
                    ),
                    None => "unranked".into(),
                };
                format!("- {}{more} ({rank})\n", cut(&lead.idea.title, 120))
            })
            .collect();
        push_lines(&mut text, lines, &details);
        return text + &details;
    }
    if s.synthesis.is_some() || mode == "dialectic" {
        if let Some(sy) = &s.synthesis {
            text.push_str(&format!("recommends: {}\n", cut(&sy.recommendation, 400)));
            text.push_str(&format!("why: {}\n", cut(&sy.why, 1000)));
        }
        return text + &details;
    }
    if s.outcome.is_some() || mode == "triage" {
        if let Some(o) = &s.outcome {
            text.push_str(&format!("recommends: {}\n", word(o.recommend)));
            if let Some((_, why)) = o.answers().iter().find(|(a, _)| *a == o.recommend) {
                text.push_str(&format!("why: {}\n", cut(why, 1000)));
            }
        }
        return text + &details;
    }
    let heads: Vec<&Found> = s.heads().collect();
    let judged = |of: &[Judged]| {
        let is = |f: &&Found| {
            f.unverified.is_none()
                && (f.verdict.as_ref()).is_some_and(|(v, _)| of.contains(&v.verdict))
        };
        heads.iter().copied().filter(is).collect::<Vec<_>>()
    };
    let mut counted = 0;
    let verdicts: [(&str, &[Judged]); 4] = [
        ("confirmed", &[Judged::Confirmed]),
        ("refined", &[Judged::Refined]),
        ("pre_existing", &[Judged::PreExisting]),
        ("rejected", &[Judged::Rejected, Judged::Immaterial]),
    ];
    for (name, of) in verdicts {
        let these = judged(of);
        counted += these.len();
        let by: Vec<String> = [Severity::Critical, Severity::Major, Severity::Minor]
            .into_iter()
            .filter_map(|v| {
                let n = these.iter().filter(|f| f.finding.severity == v).count();
                (n > 0).then(|| format!("{n} {}", word(v)))
            })
            .collect();
        let by = match by.is_empty() {
            true => String::new(),
            false => format!(" ({})", by.join(", ")),
        };
        text.push_str(&format!("{name}: {}{by}\n", these.len()));
    }
    if heads.len() > counted {
        text.push_str(&format!("unverified: {}\n", heads.len() - counted));
    }
    let mut top = judged(&[Judged::Confirmed, Judged::Refined]);
    top.sort_by_key(|f| f.finding.severity as u8);
    let lines: Vec<String> = (top.into_iter())
        .map(|f| {
            let at = &f.finding;
            format!(
                "{} {}:{} {}\n",
                word(at.severity),
                at.file,
                at.line,
                cut(&at.title, 160)
            )
        })
        .collect();
    push_lines(&mut text, lines, &details);
    text + &details
}

/// Appends `lines` within `LIMIT`, leaving room for `details` and `"… and N more\n"` if cut.
fn push_lines(text: &mut String, lines: Vec<String>, details: &str) {
    let total = lines.len();
    for (i, line) in lines.into_iter().enumerate() {
        let left = total - i;
        let tail = if left > 1 {
            format!("… and {} more\n", left - 1)
        } else {
            String::new()
        };
        if text.len() + line.len() + tail.len() + details.len() > LIMIT {
            text.push_str(&format!("… and {left} more\n"));
            break;
        }
        text.push_str(&line);
    }
}

/// About how long a run's summary may be.
const LIMIT: usize = 2048;

/// A snake_case enum's name.
fn word(v: impl serde::Serialize) -> String {
    let v = serde_json::to_value(v).unwrap_or_default();
    v.as_str().unwrap_or_default().into()
}

/// `t` to `n` chars, with an ellipsis when cut.
fn cut(t: &str, n: usize) -> String {
    match t.chars().count() > n {
        true => format!("{}…", t.chars().take(n).collect::<String>()),
        false => t.into(),
    }
}

/// How a run ended, in words.
pub fn ended(end: &End) -> String {
    match end {
        End::Done { gate: None } => "done".into(),
        End::Done {
            gate: Some(Gate::Ship),
        } => "ship".into(),
        End::Done {
            gate: Some(Gate::Block),
        } => "do not ship".into(),
        End::Done {
            gate: Some(Gate::Incomplete),
        } => "incomplete: not every participant reported".into(),
        End::Cancelled => "cancelled".into(),
        End::Failed { reason } => format!("failed: {reason}"),
        End::Interrupted => "interrupted".into(),
    }
}

pub(super) fn write_pointer(file: PathBuf, name: String, text: String, cx: &App) {
    let write = blocking::run(cx, move || {
        detached_core::store::atomic(&file, text.as_bytes())
    });
    crate::spawn(cx, async move |cx| {
        if let Err(e) = write.await {
            cx.update(|cx| {
                crate::activity::Activity::global(cx).update(cx, |a, cx| {
                    a.say(
                        format!("Could not save {name}'s transcript pointer: {e}"),
                        true,
                        cx,
                    )
                });
            });
        }
    })
    .detach();
}
