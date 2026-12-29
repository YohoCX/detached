//! Live councils: a run's participants as sessions, its stages in the mode's order, the cap on live
//! sessions with chat turns first, attempts, stalls, sleep, offline and back-off, and its record,
//! whose replay is the run's state.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use detached_core::adapters::Provider;
use detached_core::council::marks;
use detached_core::council::mode::Stage;
use detached_core::council::record::{self, Ending, Event, State};
use detached_core::council::run::{Over, Prepared, Start};
use detached_core::error::Result;
use detached_core::sessions::MAIN;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{App, AppContext, Context, Entity, EntityId, Global, Subscription, Task, WeakEntity};

use crate::activity::{Activity, Level, Notice, ToastAction, ToastSignal};
use crate::blocking;
use crate::calls::{CouncilRef, ScopeId};
use crate::doc::Doc;
use crate::session::Session;
use crate::session::resources::Usage;
use crate::workspace::Workspace;

mod debate;
mod health;
mod mirror;
mod ops;
mod participant;
mod reach;
mod stages;
mod summary;
pub(crate) use mirror::{Patch, Projection};
pub use ops::{accept, change, discard, dispose, merge, preview};
pub(crate) use ops::{append_in, close_in, preview_in, recover_in};
#[cfg(test)]
pub(crate) use participant::last_sentence;
use reach::{Reach, default_reach};
#[cfg(test)]
pub(crate) use reach::{set_reach, set_reach_for};
pub use stages::start;
pub(crate) use stages::start_in;
pub(crate) use summary::summary;
pub use summary::{ended, title, title_of};

const TICK: Duration = Duration::from_secs(5);

pub(crate) struct Councils {
    /// Held here, so a run goes on with no tab open.
    all: Vec<Entity<Council>>,
    mirrors: HashMap<ScopeId, BTreeMap<String, Entity<Council>>>,
    history: HashMap<ScopeId, BTreeMap<String, u64>>,
    reach: Reach,
}

impl Global for Councils {}

pub(crate) fn init(cx: &mut App) {
    let core = crate::core(cx).clone();
    cx.set_global(Councils {
        all: vec![],
        mirrors: HashMap::new(),
        history: HashMap::new(),
        reach: default_reach(core.clone()),
    });
    blocking::run(cx, move || {
        detached_core::council::root::clean_if_free(&detached_core::council::root::root(&core))
    })
    .detach();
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

/// Those of every workspace, here and on hosts.
pub(crate) fn everywhere(cx: &App) -> impl Iterator<Item = &Entity<Council>> {
    let councils = cx.global::<Councils>();
    let mirrors = councils.mirrors.values().flat_map(BTreeMap::values);
    councils.all.iter().chain(mirrors)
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
    pub(super) prompted: bool,
    /// The resume failed: the next attempt starts over with its brief.
    restart: bool,
    /// Its current session has already received its brief.
    briefed: bool,
    /// Why the previous attempt failed, sent on the resumed retry prompt.
    retry_cause: Option<String>,
    reported: bool,
    /// Whether one of its commands was let through in the attempts before; None when it ran none.
    ran: Option<bool>,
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
    /// What its host last told of it.
    mirrored: Option<mirror::Snapshot>,
    views: usize,
    _observe: Option<Subscription>,
    pub repo: String,
    pub task: String,
    pub run: String,
    /// When it was asked for, in Unix milliseconds.
    pub asked: i64,
    pub start: Start,
    /// Subject and effective finder roles from launch preview, before `RunStarted` is emitted.
    pub(crate) preview: Option<record::Subject>,
    pub seats: Vec<String>,
    /// The agent sessions told when it ends.
    pub askers: Vec<String>,
    told_paused: bool,
    pauses: u32,
    /// Lines of the change at its last rounds, when every round of fixes made it bigger.
    grew: Vec<u32>,
    pub phase: Phase,
    /// The mode's stages.
    pub graph: Vec<Stage>,
    /// The run as its record says.
    pub state: State,
    pub live: Vec<Live>,
    /// Since when the network is unreachable, in ms.
    pub offline: Option<i64>,
    offline_paused: bool,
    offline_providers: Vec<&'static Provider>,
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
    /// When it goes on by itself, in ms on the wall clock.
    until: Option<u64>,
    /// The wall clock at the last tick.
    walled: u64,
    probed: Instant,
    queue: Vec<WriteEvent>,
    flushing: bool,
    drained: Option<oneshot::Sender<()>>,
    /// Set by a cancel while it prepares, which also ends a wait for the untrusted root.
    cancelled: Arc<AtomicBool>,
    /// Includes attempts that already closed or were retried.
    exits: Vec<futures::channel::oneshot::Receiver<()>>,
    tasks: Vec<Task<()>>,
    debate: debate::Runtime,
}

impl Council {
    fn new(scope: ScopeId, start: Start, task: String, run: String, cx: &App) -> Self {
        Self {
            scope,
            repo: start.repo.clone(),
            task,
            run,
            asked: record::now(),
            budget: start.budget,
            start,
            preview: None,
            seats: vec![],
            askers: vec![],
            told_paused: false,
            pauses: 0,
            grew: vec![],
            phase: Phase::Preparing,
            graph: vec![],
            state: State::default(),
            live: vec![],
            events: vec![],
            record: None,
            mirror_tokens: 0,
            mirrored: None,
            views: 0,
            _observe: None,
            offline: None,
            offline_paused: false,
            offline_providers: vec![],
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
            debate: debate::Runtime::default(),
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

    pub fn paused_for_owner(&self) -> bool {
        self.state.paused.is_some() && self.until.is_none() && self.offline.is_none()
    }

    /// When a run that waits for a limit goes on by itself, in ms; an older host does not say.
    pub fn resumes_at(&self) -> Option<i64> {
        self.until.filter(|at| *at > 0).map(|at| at as i64)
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
        let paused = match &e {
            Event::Paused { reason } => Some(reason.clone()),
            _ => None,
        };
        let over = matches!(e, Event::RunEnded(_));
        self.record_event(e, None, cx);
        let ending = self.state.ending().filter(|_| over);
        let agent_asked = !self.askers.is_empty() || self.start.ask.is_some();
        let (level, how) = match (paused, ending) {
            (Some(reason), _) => (Level::Warn, format!("paused: {reason}")),
            (_, Some(Ending::Failed)) => (Level::Error, format!("ended. {}", ended(&self.state))),
            (_, Some(_)) if !agent_asked => (Level::Info, format!("ended. {}", ended(&self.state))),
            _ => return,
        };
        // The log is written to a file, and a question is a prompt.
        let over = match &self.start.over {
            Over::Question(_) => &Over::Branch,
            over => over,
        };
        let title = summary::title_parts(&self.start.mode, &self.start.branch, over);
        let text = format!("{title} {how}");
        if agent_asked || matches!(ending, None | Some(Ending::Cancelled)) {
            return Activity::global(cx).update(cx, |a, cx| a.record(level, text, cx));
        }
        let open = ToastAction::Doc {
            scope: self.scope.clone(),
            session: self.start.session.clone().unwrap_or_else(|| MAIN.into()),
            doc: Doc::Council {
                repo: self.repo.clone(),
                task: self.task.clone(),
                round: self.run.clone(),
            },
        };
        // What it found waits on Home, which tells of it.
        let signal = match ending {
            Some(Ending::Failed) => Some(ToastSignal::Fail),
            _ if self.state.findings.is_empty() => Some(ToastSignal::Ready),
            _ => None,
        };
        let notice = Notice {
            level,
            signal,
            title: text,
            action: Some(("Open Council".into(), open)),
            ..Notice::default()
        };
        crate::activity::notify(notice, cx);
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
        let done = blocking::save(cx, move || {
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

    fn stage(&self) -> Stage {
        self.prepared
            .as_ref()
            .and_then(|p| p.mode.graph.get(self.at).copied())
            .unwrap_or(Stage::Gate)
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.live.iter().position(|l| l.name == name)
    }

    #[cfg(test)]
    pub(super) fn clear_record(&mut self) {
        self.record = None;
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
        briefed: false,
        retry_cause: None,
        reported: false,
        ran: None,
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

/// Lets every council but `me` take the room that is free now.
pub(crate) fn poke(cx: &mut App, me: Option<gpui::EntityId>) {
    for p in owners(cx)
        .to_vec()
        .into_iter()
        .filter(|p| Some(p.entity_id()) != me)
    {
        p.update(cx, |p, cx| p.schedule(cx));
    }
}

pub(super) fn write_pointer(file: PathBuf, name: String, text: String, cx: &App) {
    let write = blocking::run(cx, move || {
        detached_core::store::atomic(&file, text.as_bytes())
    });
    crate::spawn(cx, async move |cx| {
        if let Err(e) = write.await {
            cx.update(|cx| {
                let text = format!("Could not save {name}'s transcript pointer: {e}");
                crate::activity::background(text, cx);
            });
        }
    })
    .detach();
}
