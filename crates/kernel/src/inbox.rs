//! Messages between agent sessions: each session's inbox, the owner's groups, wake and its cap, a
//! group's Stop, and `watch`. A message is data the receiver reads with `detached_read`; the wake
//! prompt carries none of it.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use detached_core::backend;
use detached_core::error::{Error, Result};
use detached_core::host::{SendAct, WatchAct};
use detached_core::inbox::{
    ActiveCouncil, Dispatch, ObservedActivity, ObservedStop, Saved, Store, WorkerOutcome,
    WorkerReport,
};
pub use detached_core::inbox::{Group, Inbox, Message};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{App, AppContext, AsyncApp, Entity, Global, Subscription, Task};
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Notice};
use crate::blocking;
use crate::calls::ScopeId;
use crate::forge;
use crate::host::Identity;
use crate::proc;
use crate::resource::Interest;
use crate::session::plan_loop::{self, StepView};
use crate::session::{self, Session, State};
use crate::workspace::Workspace;

/// The wake prompt.
pub const WAKE: &str = "You have new messages";
/// Ordinary woken turns a group runs without a user turn between.
pub const CAP: u32 = 5;
/// How often a pipeline watch reloads the branch's pipelines.
const POLL: std::time::Duration = std::time::Duration::from_secs(10);
/// Coalesces worker activity disk writes so tool-call titles do not rewrite `messages.json` every step.
const ACTIVITY_DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(10);
/// The sender of what `watch` puts in an inbox.
pub const DETACHED: &str = "detached";

pub const HELD: &str = "New messages wait: this group's woken turns are held after 5 without a \
    message from you, or after a Stop. Your next message lets them go on.";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Wake {
    Retry,
    Message,
    Plugin,
    Watch,
    Report,
}

#[derive(Default)]
struct Budget {
    turns: u32,
    stopped: bool,
}

/// An active `watch` registered by an agent session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Watch {
    pub id: u64,
    pub watcher: String,
    pub repo: String,
    pub target: String,
}

#[derive(Default)]
pub struct Messages {
    local: View,
    mirrors: HashMap<ScopeId, View>,
    mirrored_workers: HashMap<ScopeId, BTreeMap<String, Entity<Session>>>,
    loaded: bool,
    woken: HashMap<String, Budget>,
    next: u64,
    watches: HashMap<u64, Box<dyn Any>>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub saved: Saved,
    pub(crate) plans: Vec<StepView>,
    watches: Vec<Watch>,
    workers: BTreeSet<String>,
    #[serde(default)]
    working: BTreeMap<String, session::Snapshot>,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum MessageAction {
    Join(Option<String>),
    NewGroup,
    Wake(bool),
}

type Edit = Box<dyn FnOnce(&mut Saved) -> Result<bool>>;

struct Arrival {
    to: String,
    id: String,
    why: Wake,
}

enum Req {
    Write(EditReq, oneshot::Sender<Result<()>>),
    Flush,
}

enum Commit {
    Unchanged,
    Saved,
    Deferred,
}

struct EditReq {
    edit: Edit,
    arrival: Option<Arrival>,
    generation: Option<Generation>,
    debounce: bool,
}

struct GlobalMessages {
    entity: Entity<Messages>,
    tx: mpsc::UnboundedSender<Req>,
    _quit: Subscription,
}

impl Global for GlobalMessages {}

pub(crate) fn init(cx: &mut App) {
    let m = cx.new(|_| Messages::default());
    let (tx, rx) = mpsc::unbounded::<Req>();
    let flush_tx = tx.clone();
    let dirty = Rc::new(Cell::new(false));
    let store_ref: Rc<RefCell<Option<Store>>> = Rc::new(RefCell::new(None));
    let (quit_m, quit_dirty, quit_store) = (m.clone(), dirty.clone(), store_ref.clone());
    let _quit = cx.on_app_quit(move |cx| {
        let done = if quit_dirty.replace(false)
            && let Some(store) = quit_store.borrow().clone()
        {
            let saved = quit_m.read(cx).local.saved.clone();
            let (tx, rx) = oneshot::channel();
            blocking::submit(Box::new(move || {
                let _ = store.save(&saved);
                let _ = tx.send(());
            }));
            Some(rx)
        } else {
            None
        };
        async move {
            if let Some(done) = done {
                let _ = done.await;
            }
        }
    });
    cx.set_global(GlobalMessages {
        entity: m.clone(),
        tx,
        _quit,
    });
    let core = crate::core(cx).clone();
    let load = blocking::run(cx, move || {
        let store = Store::open(&core)?;
        let mut saved = store.load()?;
        if saved.prune_read() {
            store.save(&saved)?;
        }
        Ok::<_, Error>((saved, store))
    });
    crate::spawn(cx, async move |cx| {
        let store = match load.await {
            Ok((saved, store)) => {
                *store_ref.borrow_mut() = Some(store.clone());
                cx.update(|cx| {
                    let pending: Vec<_> = saved
                        .wake
                        .iter()
                        .filter(|id| has_report(&saved, id))
                        .cloned()
                        .collect();
                    for (worker, dispatch) in &saved.dispatches {
                        let (worker, dispatch) = (worker.clone(), dispatch.clone());
                        let core = crate::core(cx).clone();
                        crate::spawn(cx, async move |cx| {
                            let conductor = dispatch.conductor.clone();
                            let text = cx.update(|cx| {
                                let worker = worker.clone();
                                blocking::run(cx, move || dispatch.report(
                                    &core, &worker, "The worker was interrupted before it saved a final report; the cause is unknown.", detached_core::os::now(), true,
                                ))
                            }).await;
                            save_report(cx, &worker, &conductor, text, WorkerOutcome::Failed).await;
                            cx.update(|cx| open_conductor(cx, conductor));
                        }).detach();
                    }
                    for (run, active) in &saved.councils {
                        crate::council::live::recover_in(run.clone(), active.clone(), cx);
                    }
                    m.update(cx, |m, cx| {
                        m.local.saved = saved;
                        m.loaded = true;
                        cx.notify();
                    });
                    for id in pending {
                        wake(cx, &id, Wake::Report);
                        open_conductor(cx, id);
                    }
                });
                Ok(store)
            }
            Err(e) => {
                let why = format!("Could not load messages: {e}");
                cx.update(|cx| {
                    m.update(cx, |m, _| m.loaded = true);
                    problem(cx, &why);
                });
                Err(why)
            }
        };
        run_writes(cx, &m, store, rx, flush_tx, dirty).await;
    })
    .detach();
}

async fn run_writes(
    cx: &mut AsyncApp,
    m: &Entity<Messages>,
    store: std::result::Result<Store, String>,
    mut rx: mpsc::UnboundedReceiver<Req>,
    flush_tx: mpsc::UnboundedSender<Req>,
    dirty: Rc<Cell<bool>>,
) {
    let mut flush: Option<Task<()>> = None;
    while let Some(req) = rx.next().await {
        match req {
            Req::Flush => {
                flush = None;
                if !dirty.get() {
                    continue;
                }
                if let Ok(store) = &store {
                    let saved = cx.update(|cx| m.read(cx).local.saved.clone());
                    let store = store.clone();
                    let done = cx.update(|cx| blocking::run(cx, move || store.save(&saved)));
                    match done.await {
                        Ok(()) => dirty.set(false),
                        Err(e) => cx.update(|cx| {
                            problem(cx, &format!("Could not save messages: {e}"));
                        }),
                    }
                }
            }
            Req::Write(req, reply) => {
                let result = match &store {
                    Ok(store) => match commit(cx, m, store, req).await {
                        Ok(Commit::Unchanged) => Ok(()),
                        Ok(Commit::Saved) => {
                            dirty.set(false);
                            flush = None;
                            Ok(())
                        }
                        Ok(Commit::Deferred) => {
                            dirty.set(true);
                            if flush.is_none() {
                                let tx = flush_tx.clone();
                                flush = Some(cx.update(|cx| {
                                    crate::spawn(cx, async move |cx| {
                                        cx.background_executor().timer(ACTIVITY_DEBOUNCE).await;
                                        let _ = tx.unbounded_send(Req::Flush);
                                    })
                                }));
                            }
                            Ok(())
                        }
                        Err(e) => Err(e),
                    },
                    Err(why) => Err(Error::Other(why.clone())),
                };
                let _ = reply.send(result);
            }
        }
    }
}

async fn commit(
    cx: &mut AsyncApp,
    m: &Entity<Messages>,
    store: &Store,
    req: EditReq,
) -> Result<Commit> {
    let EditReq {
        edit,
        arrival,
        generation,
        debounce,
    } = req;
    let mut saved = cx.update(|cx| {
        if generation
            .as_ref()
            .is_some_and(|expected| !expected.matches(cx))
        {
            return Err(Error::Other(
                "The receiving conversation’s runtime changed".into(),
            ));
        }
        Ok(m.read(cx).local.saved.clone())
    })?;
    if !edit(&mut saved)? {
        return Ok(Commit::Unchanged);
    }
    if debounce {
        cx.update(|cx| {
            m.update(cx, |m, cx| {
                m.local.saved = saved;
                cx.notify();
            });
        });
        return Ok(Commit::Deferred);
    }
    let store = store.clone();
    let done = cx.update(|cx| {
        blocking::run(cx, move || {
            store.save(&saved)?;
            Ok::<_, Error>(saved)
        })
    });
    let saved = done.await?;
    cx.update(|cx| {
        m.update(cx, |m, cx| {
            m.local.saved = saved;
            cx.notify();
        });
        if let Some(Arrival { to, id, why }) = arrival
            && generation
                .as_ref()
                .is_none_or(|expected| expected.matches(cx))
        {
            if why == Wake::Report {
                let title = match id.starts_with("council:") {
                    true if id.contains(":paused") => "Council paused",
                    true => "Council result received",
                    false => "Worker report received",
                };
                Activity::global(cx).update(cx, |a, cx| {
                    a.notify(
                        Notice {
                            title: title.into(),
                            ..Notice::default()
                        },
                        cx,
                    );
                });
            }
            let suppressed = why == Wake::Report
                && m.read(cx)
                    .local
                    .inbox(&to)
                    .iter()
                    .find(|message| message.id == id)
                    .is_some_and(report_wake_suppressed);
            if !suppressed {
                wake(cx, &to, why);
            }
        }
    });
    Ok(Commit::Saved)
}

fn write(
    cx: &App,
    edit: impl FnOnce(&mut Saved) -> Result<bool> + 'static,
    arrival: Option<Arrival>,
) -> Task<Result<()>> {
    write_with(cx, edit, arrival, None, false)
}

fn write_checked(
    cx: &App,
    edit: impl FnOnce(&mut Saved) -> Result<bool> + 'static,
    arrival: Option<Arrival>,
    generation: Option<Generation>,
) -> Task<Result<()>> {
    write_with(cx, edit, arrival, generation, false)
}

fn write_debounced(
    cx: &App,
    edit: impl FnOnce(&mut Saved) -> Result<bool> + 'static,
) -> Task<Result<()>> {
    write_with(cx, edit, None, None, true)
}

fn write_with(
    cx: &App,
    edit: impl FnOnce(&mut Saved) -> Result<bool> + 'static,
    arrival: Option<Arrival>,
    generation: Option<Generation>,
    debounce: bool,
) -> Task<Result<()>> {
    let (reply, done) = oneshot::channel();
    let _ = cx.global::<GlobalMessages>().tx.unbounded_send(Req::Write(
        EditReq {
            edit: Box::new(edit),
            arrival,
            generation,
            debounce,
        },
        reply,
    ));
    cx.spawn(async move |_| {
        done.await
            .map_err(|_| Error::Other("The message store closed.".into()))?
    })
}

pub(crate) fn ready(cx: &App) -> Task<()> {
    if Messages::global(cx).read(cx).loaded {
        return Task::ready(());
    }
    let done = write(cx, |_| Ok(false), None);
    cx.spawn(async move |_| _ = done.await)
}

fn save_in_background(cx: &App, done: Task<Result<()>>) {
    crate::spawn(cx, async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| problem(cx, &format!("Could not save messages: {e}")));
        }
    })
    .detach();
}

fn problem(cx: &mut App, why: &str) {
    Activity::global(cx).update(cx, |a, cx| a.say(why, true, cx));
}

impl Messages {
    pub fn global(cx: &App) -> Entity<Messages> {
        cx.global::<GlobalMessages>().entity.clone()
    }

    pub fn get(cx: &App) -> &View {
        &cx.global::<GlobalMessages>().entity.read(cx).local
    }

    pub fn in_scope<'a>(scope: &ScopeId, cx: &'a App) -> Option<&'a View> {
        let messages = cx.global::<GlobalMessages>().entity.read(cx);
        if scope.is_local() {
            Some(&messages.local)
        } else {
            messages.mirrors.get(scope)
        }
    }

    fn circle(&self, id: &str) -> String {
        self.local.group(id).map_or(id.into(), |g| g.name.clone())
    }
}

impl View {
    /// Session `id`'s group.
    pub fn group(&self, id: &str) -> Option<&Group> {
        group(&self.saved, id)
    }

    /// The first "Group n" not taken.
    pub fn fresh_name(&self) -> String {
        fresh_name(&self.saved)
    }

    pub fn inbox(&self, id: &str) -> &[Message] {
        self.saved.inboxes.get(id).map_or(&[], |i| &i.messages)
    }

    pub fn watches(&self) -> impl Iterator<Item = &Watch> {
        self.watches.iter()
    }

    pub(crate) fn has_worker(&self, id: &str, scope: &ScopeId, cx: &App) -> bool {
        let group = self.group(id);
        let includes = |worker: &str| {
            worker == id || group.is_some_and(|g| g.members.iter().any(|m| m == worker))
        };
        if scope.is_local() {
            active_workers(cx).any(|worker| includes(&worker))
        } else {
            self.workers.iter().any(|worker| includes(worker))
        }
    }
}

fn active_workers(cx: &App) -> impl Iterator<Item = String> {
    session::all(cx).filter_map(move |s| {
        let s = s.read(cx);
        (s.is_worker() && s.busy()).then(|| s.id.clone()).flatten()
    })
}

pub fn workers<'a>(scope: &ScopeId, cx: &'a App) -> impl Iterator<Item = Entity<Session>> + 'a {
    let (local, remote) = if scope.is_local() {
        (Some(session::all(cx)), None)
    } else {
        (
            None,
            Messages::global(cx).read(cx).mirrored_workers.get(scope),
        )
    };
    local
        .into_iter()
        .flatten()
        .filter(|s| s.read(cx).is_worker())
        .chain(
            remote
                .into_iter()
                .flat_map(|workers| workers.values().cloned()),
        )
}

pub(crate) fn changed(cx: &mut App) {
    Messages::global(cx).update(cx, |_, cx| cx.notify());
}

pub(crate) fn capture(scope: &ScopeId, transcripts: &mut session::Transcripts, cx: &App) -> View {
    let local = Messages::get(cx);
    let mut ids: HashSet<_> = crate::chat::all(scope, cx)
        .flat_map(|chat| &chat.read(cx).sessions)
        .filter_map(|s| s.read(cx).id.clone())
        .collect();
    let mut plans: Vec<_> = plan_loop::plans(scope, cx).cloned().collect();
    plans.sort_unstable_by(|a, b| a.step.plan.cmp(&b.step.plan));
    ids.extend(plans.iter().map(|p| p.conductor.clone()));
    let worksets = Workspace::get(cx).sessions_in(scope);
    for workset in std::iter::once(detached_core::sessions::MAIN)
        .chain(worksets.iter().map(|set| set.id.as_str()))
    {
        ids.extend(
            crate::chat::placed(&scope.workspace, workset, cx)
                .into_iter()
                .map(|(id, ..)| id)
                .filter(|id| {
                    local
                        .saved
                        .inboxes
                        .get(*id)
                        .is_some_and(|i| i.messages.iter().any(|m| m.report))
                })
                .map(str::to_owned),
        );
    }
    for group in &local.saved.groups {
        if group.members.iter().any(|id| ids.contains(id)) {
            ids.extend(group.members.iter().cloned());
        }
    }
    View {
        plans,
        saved: Saved {
            dispatches: HashMap::new(),
            councils: HashMap::new(),
            groups: local.saved.groups.clone(),
            inboxes: local
                .saved
                .inboxes
                .iter()
                .filter(|(id, _)| ids.contains(*id))
                .map(|(id, inbox)| (id.clone(), inbox.clone()))
                .collect(),
            wake: local.saved.wake.intersection(&ids).cloned().collect(),
        },
        watches: local
            .watches()
            .filter(|w| {
                ids.contains(&w.watcher) || Workspace::get(cx).repo_in(scope, &w.repo).is_some()
            })
            .cloned()
            .collect(),
        workers: active_workers(cx).filter(|id| ids.contains(id)).collect(),
        working: session::all(cx)
            .filter_map(|s| {
                let s = s.read(cx);
                (s.workspace() == scope
                    && s.is_worker()
                    && (!matches!(
                        s.state,
                        State::Ended(session::End::Closed | session::End::Hibernated)
                    ) || s.busy()
                        || s.is_waiting()))
                .then(|| (s.entry_id().into(), transcripts.capture("worker", s, cx)))
            })
            .collect(),
    }
}

pub(crate) fn project(scope: &ScopeId, mut view: View, cx: &mut App) -> Result<()> {
    Messages::global(cx).update(cx, |m, cx| {
        let workers = m.mirrored_workers.entry(scope.clone()).or_default();
        let working = std::mem::take(&mut view.working);
        workers.retain(|id, _| working.contains_key(id));
        for (id, snapshot) in working {
            let worker = snapshot.project(scope, workers.get(&id), cx)?;
            workers.insert(id, worker);
        }
        m.mirrors.insert(scope.clone(), view);
        cx.notify();
        Ok(())
    })
}

fn fresh_name(saved: &Saved) -> String {
    let taken = |n: &usize| saved.groups.iter().any(|g| g.name == format!("Group {n}"));
    format!("Group {}", (1..).find(|n| !taken(n)).unwrap_or(1))
}

fn group<'a>(saved: &'a Saved, id: &str) -> Option<&'a Group> {
    saved
        .groups
        .iter()
        .find(|g| g.members.iter().any(|m| m == id))
}

fn leave(saved: &mut Saved, id: &str) {
    for g in &mut saved.groups {
        g.members.retain(|m| m != id);
    }
    saved.groups.retain(|g| !g.members.is_empty());
}

/// Moves session `id` into group `name`, made if new, or out of its group with None; a group left
/// empty goes.
pub fn join(cx: &mut App, id: &str, name: Option<String>) {
    let done = action(cx, id, MessageAction::Join(name));
    save_in_background(cx, done);
}

pub fn new_group(cx: &mut App, id: &str) {
    let done = action(cx, id, MessageAction::NewGroup);
    save_in_background(cx, done);
}

/// Groups `worker` with `conductor`; `wake` also turns the conductor's wake on.
pub(super) fn join_worker(
    cx: &App,
    conductor: String,
    worker: String,
    wake: bool,
) -> Task<Result<()>> {
    write(
        cx,
        move |saved| {
            group_worker(saved, conductor, worker, wake);
            Ok(true)
        },
        None,
    )
}

pub(crate) fn dispatch(cx: &App, worker: String, dispatch: Dispatch) -> Task<Result<()>> {
    write(
        cx,
        move |saved| {
            if saved.dispatches.contains_key(&worker)
                || saved
                    .inboxes
                    .get(&dispatch.conductor)
                    .is_some_and(|i| i.messages.iter().any(|m| m.report && m.from == worker))
            {
                return Err(Error::Other(
                    "The provider reused an earlier worker conversation.".into(),
                ));
            }
            group_worker(saved, dispatch.conductor.clone(), worker.clone(), true);
            saved.dispatches.insert(worker, dispatch);
            Ok(true)
        },
        None,
    )
}

pub(crate) fn dispatch_info(cx: &App, worker: &str) -> Option<Dispatch> {
    Messages::get(cx).saved.dispatches.get(worker).cloned()
}

pub(crate) fn record_activity(cx: &App, worker: String, title: String) -> Task<Result<()>> {
    let at = detached_core::os::now();
    write_debounced(cx, move |saved| {
        let Some(dispatch) = saved.dispatches.get_mut(&worker) else {
            return Ok(false);
        };
        if dispatch
            .activity
            .as_ref()
            .is_some_and(|activity| activity.title == title)
        {
            return Ok(false);
        }
        dispatch.activity = Some(ObservedActivity { title, at });
        Ok(true)
    })
}

fn group_worker(saved: &mut Saved, conductor: String, worker: String, wake: bool) {
    leave(saved, &worker);
    // The conductor waits for the report, so the report wakes it.
    if wake {
        saved.wake.insert(conductor.clone());
    }
    if let Some(g) = saved
        .groups
        .iter_mut()
        .find(|g| g.members.contains(&conductor))
    {
        g.members.push(worker);
    } else {
        let name = fresh_name(saved);
        saved.groups.push(Group {
            name,
            members: vec![conductor, worker],
        });
    }
}

pub(crate) fn action(cx: &App, id: &str, action: MessageAction) -> Task<Result<()>> {
    let id = id.to_string();
    write(
        cx,
        move |saved| {
            let name = match action {
                MessageAction::Join(name) => name,
                MessageAction::NewGroup => Some(fresh_name(saved)),
                MessageAction::Wake(true) => return Ok(saved.wake.insert(id)),
                MessageAction::Wake(false) => return Ok(saved.wake.remove(&id)),
            };
            if group(saved, &id).map(|g| &g.name) == name.as_ref() {
                return Ok(false);
            }
            leave(saved, &id);
            if let Some(name) = name {
                match saved.groups.iter_mut().find(|g| g.name == name) {
                    Some(g) => g.members.push(id),
                    None => saved.groups.push(Group {
                        name,
                        members: vec![id],
                    }),
                }
            }
            Ok(true)
        },
        None,
    )
}

pub fn set_wake(cx: &mut App, id: &str, on: bool) {
    let done = action(cx, id, MessageAction::Wake(on));
    save_in_background(cx, done);
}

/// `from`'s message to a session of its group.
pub fn send(cx: &App, from: &str, m: &SendAct) -> Task<Result<String>> {
    send_checked(cx, from, m, None)
}

fn send_checked(
    cx: &App,
    from: &str,
    m: &SendAct,
    generation: Option<Generation>,
) -> Task<Result<String>> {
    let to = m.to.clone();
    let done = deliver_checked(
        cx,
        to.clone(),
        Wake::Message,
        Message {
            id: backend::random(),
            from: from.into(),
            text: m.text.clone(),
            reply_to: m.reply_to.clone(),
            read: false,
            read_bytes: 0,
            report: false,
            worker: None,
        },
        generation,
    );
    cx.spawn(async move |_| {
        done.await?;
        Ok(format!("Sent to {to}."))
    })
}

struct Generation {
    conversation: String,
    runtime: String,
}

impl Generation {
    fn matches(&self, cx: &App) -> bool {
        let current = shell_generation(cx, &self.conversation);
        current.as_deref() == Some(self.runtime.as_str())
    }
}

fn shell_generation(cx: &App, id: &str) -> Option<String> {
    session::all(cx).find_map(|s| {
        let s = s.read(cx);
        (s.workspace().is_local()
            && s.id.as_deref() == Some(id)
            && !matches!(s.state, State::Ended(_)))
        .then_some(s.runtime_generation())
        .flatten()
        .map(String::from)
    })
}

#[cfg(unix)]
fn shell_senders(cx: &App, tab: u64) -> Result<Vec<String>> {
    let Some((workspace, cwd)) = crate::pty::Ptys::get(cx).tab_context(tab) else {
        return Err(Error::Other(detached_core::owner::REFUSED.into()));
    };
    let mut ids: Vec<_> = session::all(cx)
        .filter_map(|s| {
            let s = s.read(cx);
            if s.workspace().is_local()
                && s.workspace().workspace == workspace
                && std::path::Path::new(&s.spec.repo) == cwd
                && s.who.can.contains(&"send")
                && s.runtime_generation().is_some()
                && !matches!(s.state, State::Ended(_))
            {
                s.id.clone()
            } else {
                None
            }
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

#[cfg(unix)]
fn shell_sender(cx: &App, tab: u64, from: &str) -> Result<()> {
    if shell_senders(cx, tab)?.iter().any(|id| id == from) {
        return Ok(());
    }
    Err(Error::Other(
        "The sending conversation is not active in this terminal’s checkout".into(),
    ))
}

#[cfg(unix)]
pub fn shell_peers(
    cx: &App,
    tab: u64,
    from: Option<&str>,
) -> Result<Vec<detached_core::owner::PeerGroup>> {
    use detached_core::owner::{Peer, PeerGroup};
    let senders = if let Some(from) = from {
        shell_sender(cx, tab, from)?;
        vec![from.to_string()]
    } else {
        shell_senders(cx, tab)?
    };
    Ok(senders
        .into_iter()
        .map(|from| {
            let peers = group(&Messages::get(cx).saved, &from)
                .into_iter()
                .flat_map(|group| &group.members)
                .filter(|id| **id != from)
                .map(|id| Peer {
                    conversation: id.clone(),
                    generation: shell_generation(cx, id),
                })
                .collect();
            PeerGroup { from, peers }
        })
        .collect())
}

#[cfg(unix)]
pub fn shell_send(
    cx: &App,
    tab: u64,
    request: detached_core::owner::ShellMessage,
) -> Task<Result<String>> {
    if let Err(e) = shell_sender(cx, tab, &request.from) {
        return Task::ready(Err(e));
    }
    if request.text.trim().is_empty() || request.text.len() > 64 * 1024 {
        return Task::ready(Err(Error::Other(
            "A shell message needs 1 to 65536 bytes of text".into(),
        )));
    }
    let generation = request.generation.map(|runtime| Generation {
        conversation: request.to.clone(),
        runtime,
    });
    send_checked(
        cx,
        &request.from,
        &SendAct {
            to: request.to,
            text: request.text,
            reply_to: None,
        },
        generation,
    )
}

/// Keeps a worker's final report in its conductor's inbox before publishing the notice.
pub fn report(cx: &App, from: &str, to: &str, text: String) -> Task<Result<()>> {
    report_as(cx, from, to, format!("report:{from}"), text)
}

pub(crate) async fn save_report(
    cx: &mut AsyncApp,
    worker: &str,
    conductor: &str,
    text: String,
    outcome: WorkerOutcome,
) {
    let mut warned = false;
    loop {
        let saved = cx
            .update(|cx| {
                deliver(
                    cx,
                    conductor.into(),
                    Wake::Report,
                    Message {
                        id: format!("report:{worker}"),
                        from: worker.into(),
                        text: text.clone(),
                        reply_to: None,
                        read: false,
                        read_bytes: 0,
                        report: true,
                        worker: Some(WorkerReport {
                            brief: String::new(),
                            outcome,
                            wake_suppressed: false,
                        }),
                    },
                )
            })
            .await;
        let Err(e) = saved else { return };
        if !warned {
            let why =
                format!("Could not save worker {worker}’s report: {e}. Retrying in one minute.");
            cx.update(|cx| {
                if let Some(s) = live(cx, conductor) {
                    s.update(cx, |s, cx| {
                        s.note(why.clone());
                        cx.notify();
                    });
                }
                problem(cx, &why);
            });
            warned = true;
        }
        cx.background_executor()
            .timer(std::time::Duration::from_secs(60))
            .await;
    }
}

pub(crate) fn report_as(
    cx: &App,
    from: &str,
    to: &str,
    id: String,
    text: String,
) -> Task<Result<()>> {
    deliver(
        cx,
        to.into(),
        Wake::Report,
        Message {
            id,
            from: from.into(),
            text,
            reply_to: None,
            read: false,
            read_bytes: 0,
            report: true,
            worker: None,
        },
    )
}

/// A Council's result or pause notice into the inbox of a session that asked for it.
pub(crate) fn council(cx: &App, to: &str, run: &str, text: String) {
    council_msg(cx, to, format!("council:{run}"), text);
}

pub(crate) fn council_msg(cx: &App, to: &str, id: String, text: String) {
    let done = report_as(cx, DETACHED, to, id, text);
    save_in_background(cx, done);
}

pub(crate) fn deliver_council(cx: &App, to: &str, run: &str, text: String) -> Task<()> {
    let done = report_as(cx, DETACHED, to, format!("council:{run}"), text);
    crate::spawn(cx, async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| problem(cx, &e.to_string()));
        }
    })
}

pub(crate) fn track_council(cx: &App, run: String, active: ActiveCouncil) {
    let done = write(
        cx,
        move |s| {
            if s.councils.get(&run) == Some(&active) {
                return Ok(false);
            }
            s.councils.insert(run, active);
            Ok(true)
        },
        None,
    );
    save_in_background(cx, done);
}

pub(crate) fn untrack_council(cx: &App, run: String) {
    let done = write(cx, move |s| Ok(s.councils.remove(&run).is_some()), None);
    save_in_background(cx, done);
}

pub(crate) fn deliver_plugin(
    cx: &App,
    plugin_id: &str,
    to: String,
    text: String,
) -> Task<Result<()>> {
    deliver(
        cx,
        to,
        Wake::Plugin,
        Message {
            id: backend::random(),
            from: format!("plugin:{plugin_id}"),
            text,
            reply_to: None,
            read: false,
            read_bytes: 0,
            report: false,
            worker: None,
        },
    )
}

fn deliver(cx: &App, to: String, why: Wake, message: Message) -> Task<Result<()>> {
    deliver_checked(cx, to, why, message, None)
}

fn deliver_checked(
    cx: &App,
    to: String,
    why: Wake,
    message: Message,
    generation: Option<Generation>,
) -> Task<Result<()>> {
    let arrival = Some(Arrival {
        to: to.clone(),
        id: message.id.clone(),
        why,
    });
    write_checked(
        cx,
        move |saved| {
            let mut message = message;
            let from = &message.from;
            if why == Wake::Message
                && (from == &to || !group(saved, from).is_some_and(|g| g.members.contains(&to)))
            {
                return Err(Error::Other(format!(
                    "{to} is not another session of this one's group: `group` lists those `send` reaches."
                )));
            }
            if message.report
                && message.id == format!("report:{from}")
                && saved
                    .dispatches
                    .get(from)
                    .is_some_and(|d| d.conductor == to)
                && let Some(dispatch) = saved.dispatches.remove(from)
                && let Some(worker) = &mut message.worker
            {
                worker.brief = dispatch.brief;
                worker.wake_suppressed = dispatch
                    .stop
                    .is_some_and(|stop| stop.initiator == FINISH_WORK);
            }
            let mut untracked = false;
            if message.report
                && let Some(run) = message
                    .id
                    .strip_prefix("council:")
                    .filter(|r| !r.contains(':'))
                && let Some(active) = saved.councils.get_mut(run)
            {
                let before = active.askers.len();
                active.askers.retain(|a| a != &to);
                untracked = active.askers.len() != before || active.askers.is_empty();
                if active.askers.is_empty() {
                    saved.councils.remove(run);
                }
            }
            let inbox = Arc::make_mut(saved.inboxes.entry(to).or_default());
            if message.report
                && let Some(kept) = inbox.messages.iter().find(|m| m.id == message.id)
            {
                return if kept.text == message.text {
                    Ok(untracked)
                } else {
                    Err(Error::Other("This worker's report is already kept.".into()))
                };
            }
            inbox.messages.push(message);
            inbox.prune_read();
            Ok(true)
        },
        arrival,
        generation,
    )
}

fn wake(cx: &mut App, id: &str, why: Wake) {
    if !Messages::get(cx).saved.wake.contains(id) {
        return;
    }
    let latest = || {
        session::all(cx)
            .filter(|s| s.read(cx).id.as_deref() == Some(id))
            .last()
    };
    if let Some(s) = live(cx, id).or_else(latest) {
        s.update(cx, |s, cx| s.wake(why, cx));
    }
}

pub(crate) fn open_conductor(cx: &App, id: String) {
    use crate::chat;
    use detached_core::{adapters, chat_index, sessions};

    let absent = |cx: &App, id: &str| {
        pending_report(cx, id) && !session::all(cx).any(|s| s.read(cx).id.as_deref() == Some(id))
    };
    if !absent(cx, &id) {
        return;
    }
    let core = crate::core(cx).clone();
    let lookup = id.clone();
    let found = blocking::run(cx, move || {
        let mut index = chat_index::index(&core);
        let entry = index.remove(&lookup)?;
        let cwd = entry.cwd?;
        let settings = core.get_settings();
        let config: adapters::Config = settings.block(adapters::BLOCK).unwrap_or_default();
        let provider = adapters::PROVIDERS
            .into_iter()
            .find(|p| Some(p.id) == entry.owner.as_deref() && config.shows(p))?;
        if entry.archived {
            return None;
        }
        let home = entry
            .home
            .filter(|h| h.provider.as_deref().is_none_or(|p| p == provider.id));
        let (ws, set) = if let Some(home) = &home {
            (home.workspace.clone(), home.session.clone())
        } else if let Some((ws, set)) = sessions::chat_owner(&core, &cwd) {
            (ws.to_owned(), set.to_owned())
        } else {
            let mut owners = settings.workspaces.iter().flat_map(|ws| {
                sessions::list(&core, &ws.id)
                    .into_iter()
                    .flat_map(|l| l.sets)
                    .filter(|s| {
                        s.visible() && s.members.iter().any(|m| m.state.usable() && m.path == cwd)
                    })
                    .map(|s| (ws.id.clone(), s.id))
            });
            let owner = owners.next()?;
            if owners.next().is_some() {
                return None;
            }
            owner
        };
        let repos = if set == sessions::MAIN {
            if !settings.workspaces.iter().any(|w| w.id == ws) {
                return None;
            }
            core.list_repos(&ws)
                .into_iter()
                .filter(|r| r.worktree_of.is_none())
                .collect()
        } else {
            if !sessions::get(&core, &ws, &set).ok()?.visible() {
                return None;
            }
            sessions::chat_repos(&core, &ws, &set).ok()?
        };
        let reserved = index
            .values()
            .filter(|e| e.cwd.as_ref() == Some(&cwd))
            .filter_map(|e| e.home.as_ref())
            .filter(|h| h.workspace == ws && h.session == set)
            .filter_map(|h| h.tab)
            .max();
        Some((ws, set, cwd, provider, repos, home, reserved))
    });
    crate::spawn(cx, async move |cx| {
        let Some((ws, set, cwd, provider, repos, home, reserved)) = found.await else {
            return;
        };
        cx.update(|cx| {
            if !absent(cx, &id) {
                return;
            }
            let scope = ScopeId::local(ws.clone());
            let existing = chat::all(&scope, cx)
                .find(|c| c.read(cx).shows(&id, cx))
                .cloned();
            let chat = existing.unwrap_or_else(|| {
                let tab = home.as_ref().and_then(|h| h.tab).filter(|&n| {
                    chat::find(&scope, &set, &cwd, n, cx).is_none_or(|c| c.read(cx).untouched(cx))
                });
                let n = tab.unwrap_or_else(|| {
                    chat::next_number(&scope, &cwd, cx)
                        .max(reserved.map_or(0, |n| n.saturating_add(1)))
                });
                chat::local(ws, set, cwd, n, repos, cx)
            });
            chat.update(cx, |c, cx| c.wake_past(provider, id, home, cx));
        });
    })
    .detach();
}

fn report_wake_suppressed(message: &Message) -> bool {
    message.worker.as_ref().is_some_and(|w| w.wake_suppressed)
}

fn has_report(saved: &Saved, id: &str) -> bool {
    saved.inboxes.get(id).is_some_and(|i| {
        i.messages
            .iter()
            .any(|m| m.report && !m.read && !report_wake_suppressed(m))
    })
}

pub(crate) fn pending_report(cx: &App, id: &str) -> bool {
    let saved = &Messages::get(cx).saved;
    saved.wake.contains(id) && has_report(saved, id)
}

/// Whether `id` has a message it has not read.
pub(crate) fn unread(cx: &App, id: &str) -> bool {
    let inboxes = &Messages::get(cx).saved.inboxes;
    inboxes
        .get(id)
        .is_some_and(|i| i.messages.iter().any(|m| !m.read))
}

/// The open session with conversation `id`.
fn live(cx: &App, id: &str) -> Option<Entity<Session>> {
    session::all(cx).find(|s| {
        let s = s.read(cx);
        s.id.as_deref() == Some(id) && !matches!(s.state, State::Ended(_))
    })
}

/// An explicit Stop holds all wakes. The count holds ordinary wakes only.
pub(crate) fn spend(cx: &mut App, id: &str, why: Wake, mode: backend::Mode) -> bool {
    let capped = counts(why, mode);
    Messages::global(cx).update(cx, |m, _| {
        let key = m.circle(id);
        let budget = m.woken.entry(key).or_default();
        if budget.stopped || (capped && budget.turns >= CAP) {
            return false;
        }
        budget.turns += u32::from(capped);
        true
    })
}

pub(crate) fn counts(why: Wake, mode: backend::Mode) -> bool {
    matches!(why, Wake::Message | Wake::Plugin)
        || (why == Wake::Watch && !matches!(mode, backend::Mode::Auto | backend::Mode::Full))
}

/// Gives back the count of a woken turn that failed before the agent ran.
pub(crate) fn refund(cx: &mut App, id: &str) {
    Messages::global(cx).update(cx, |m, _| {
        let key = m.circle(id);
        if let Some(budget) = m.woken.get_mut(&key) {
            budget.turns = budget.turns.saturating_sub(1);
        }
    });
}

/// A user's turn in `id`: its group may be woken again.
pub(crate) fn user_turn(cx: &mut App, id: &str) {
    Messages::global(cx).update(cx, |m, _| {
        let key = m.circle(id);
        m.woken.remove(&key);
    });
}

pub(crate) fn mark_read(cx: &App, id: String, read: HashMap<String, usize>) -> Task<Result<()>> {
    write(
        cx,
        move |saved| {
            let mut changed = false;
            if let Some(inbox) = saved.inboxes.get_mut(&id) {
                let inbox = Arc::make_mut(inbox);
                for m in &mut inbox.messages {
                    if let Some(&end) = read.get(&m.id)
                        && !m.read
                        && (end > m.read_bytes || end == m.text.len())
                    {
                        m.read_bytes = end;
                        m.read = end == m.text.len();
                        changed = true;
                    }
                }
                changed |= inbox.prune_read();
            }
            Ok(changed)
        },
        None,
    )
}

pub(crate) fn forget(cx: &mut App, id: String) -> Task<Result<()>> {
    Messages::global(cx).update(cx, |m, cx| {
        m.local.watches.retain(|w| {
            if w.watcher != id {
                return true;
            }
            m.watches.remove(&w.id);
            false
        });
        cx.notify();
    });
    write(
        cx,
        move |saved| {
            let grouped = group(saved, &id).is_some();
            leave(saved, &id);
            let woke = saved.wake.remove(&id);
            let had_inbox = saved.inboxes.remove(&id).is_some();
            let dispatched = saved.dispatches.remove(&id).is_some();
            Ok(grouped || woke || had_inbox || dispatched)
        },
        None,
    )
}

/// The owner's Stop on `s`: every running turn of its group ends, and none is woken before a user
/// turn.
pub fn stop_preview(cx: &App, session: &Session) -> Vec<String> {
    let Some(id) = session.id.as_deref() else {
        return vec![];
    };
    let members = Messages::in_scope(session.workspace(), cx)
        .and_then(|messages| messages.group(id))
        .map(|group| group.members.clone())
        .unwrap_or_default();
    let included = |worker: &str| worker == id || members.iter().any(|member| member == worker);
    let mut rows: Vec<_> = workers(session.workspace(), cx)
        .filter_map(|agent| {
            let agent = agent.read(cx);
            let worker = agent.id.as_deref()?;
            (agent.workspace() == session.workspace()
                && agent.is_worker()
                && included(worker)
                && !matches!(agent.state, State::Ended(_)))
            .then(|| format!("Worker {worker} · {}", agent.spec.repo))
        })
        .collect();
    rows.extend(
        session::plan_loop::plans(session.workspace(), cx)
            .filter(|plan| {
                included(&plan.conductor) || plan.step.worker.as_deref().is_some_and(included)
            })
            .map(|plan| {
                format!(
                    "Plan step {} · {} · {} · {:?}",
                    plan.step.index + 1,
                    plan.step.item,
                    plan.repo,
                    plan.state
                )
            }),
    );
    rows.sort();
    rows.dedup();
    rows
}

const FINISH_WORK: &str = "Finish work";

pub(crate) fn stop_for_finish(cx: &mut App, entity: &Entity<Session>) {
    let id = entity.read(cx).id.clone();
    if let Some(id) = id {
        let at = detached_core::os::now();
        write(
            cx,
            {
                let id = id.clone();
                move |saved| {
                    let Some(dispatch) = saved.dispatches.get_mut(&id) else {
                        return Ok(false);
                    };
                    if dispatch.stop.is_some() {
                        return Ok(false);
                    }
                    dispatch.stop = Some(ObservedStop {
                        initiator: FINISH_WORK.into(),
                        at,
                    });
                    Ok(true)
                }
            },
            None,
        )
        .detach();
        for worker in session::plan_loop::stop(cx, &[id]) {
            if worker != *entity {
                worker.update(cx, |run, cx| run.cancel_and_end(cx));
            }
        }
    }
    entity.update(cx, |run, cx| run.cancel_and_end(cx));
}

pub fn stop(cx: &mut App, s: &Entity<Session>) {
    let mut all = vec![s.clone()];
    if let Some(id) = s.read(cx).id.clone() {
        let mates = Messages::global(cx).update(cx, |m, _| {
            let key = m.circle(&id);
            m.woken.entry(key).or_default().stopped = true;
            m.local.group(&id).map_or(vec![], |g| g.members.clone())
        });
        all.extend(session::all(cx).filter(|mate| {
            let run = mate.read(cx);
            mate != s
                && run.id.as_ref().is_some_and(|id| mates.contains(id))
                && (!matches!(run.state, State::Ended(_)) || run.busy())
        }));
        let mut stopped = mates;
        stopped.push(id);
        for worker in session::plan_loop::stop(cx, &stopped) {
            if !all.contains(&worker) {
                all.push(worker);
            }
        }
    }
    let stopped: Vec<_> = all
        .iter()
        .filter_map(|worker| worker.read(cx).id.clone())
        .collect();
    let initiator = s
        .read(cx)
        .id
        .clone()
        .unwrap_or_else(|| s.read(cx).entry_id().to_string());
    let at = detached_core::os::now();
    write(
        cx,
        move |saved| {
            let mut changed = false;
            for worker in stopped {
                if let Some(dispatch) = saved.dispatches.get_mut(&worker)
                    && dispatch.stop.is_none()
                {
                    dispatch.stop = Some(ObservedStop {
                        initiator: initiator.clone(),
                        at,
                    });
                    changed = true;
                }
            }
            Ok(changed)
        },
        None,
    )
    .detach();
    for s in all {
        s.update(cx, |s, cx| {
            if s.can_stop_tasks() && !s.is_worker() {
                s.cancel(cx);
            } else {
                if s.state == State::Starting {
                    s.cancel(cx);
                }
                s.cancel_and_end(cx);
            }
        });
    }
}

/// `watcher`'s `watch`: one message into its inbox once the process is ready or the pipeline
/// ended.
pub fn watch(cx: &mut App, watcher: &str, who: &Identity, w: &WatchAct) -> Result<String> {
    let scope = who.scope(cx);
    watch_in(cx, watcher, &scope, who, None, &mut w.clone())
}

pub(crate) fn watch_in(
    cx: &mut App,
    watcher: &str,
    scope: &ScopeId,
    who: &Identity,
    defaults: Option<&[String]>,
    w: &mut WatchAct,
) -> Result<String> {
    let found = who
        .resolve_repo(scope, defaults, w.repo.as_deref(), cx)
        .map_err(Error::Other)?;
    w.repo = Some(found.path.clone());
    let (repo_path, repo) = (found.path, found.name);
    if let Some(name) = &w.process {
        let p = proc::get(cx, &repo_path, name).filter(|p| p.read(cx).running());
        let p = p.ok_or_else(|| Error::Other(format!("{name} does not run in {repo}.")))?;
        let said = format!("The process {name} in {repo}");
        let run = p.clone();
        let target = format!("process: {name}");
        on_change(
            cx,
            watcher,
            &repo_path,
            target,
            &p,
            (),
            move |cx: &App| match &run.read(cx).state {
                _ if run.read(cx).ready => Some(format!("{said} is ready.")),
                proc::State::Exited(code) => {
                    let code = code.map_or("a signal".into(), |c| format!("code {c}"));
                    Some(format!("{said} exited with {code} before it was ready."))
                }
                proc::State::Failed(e) => Some(format!("{said} did not start: {e}")),
                _ => None,
            },
        );
        return Ok(format!(
            "Watching {name} in {repo}: one message once it is ready."
        ));
    }
    let given = (w.pipeline.as_ref())
        .map(|p| {
            p.parse::<u64>()
                .map_err(|_| Error::Other(format!("No pipeline {p}.")))
        })
        .transpose()?;
    let which = given.map_or("its next pipeline to end".into(), |p| {
        format!("pipeline {p}")
    });
    let target = given.map_or_else(|| "pipeline".into(), |p| format!("pipeline #{p}"));
    let said = format!("Watching {which} in {repo}: one message once it ends.");
    let r = forge::pipelines(
        cx,
        crate::calls::Scope::local(scope.workspace.clone()),
        &repo_path,
        None,
        false,
    );
    let held = Rc::new(Interest::new(r.clone(), cx));
    // A new pipeline appears only on a reload, which nothing else asks for while none runs.
    let reload = held.clone();
    let poll = crate::spawn(cx, async move |cx| {
        loop {
            cx.background_executor().timer(POLL).await;
            cx.update(|cx| reload.refresh(cx));
        }
    });
    let start = Cell::new(None);
    let last_load = Cell::new(None);
    let failures = Cell::new(0);
    let check = move |cx: &App| {
        let r = held.loaded(cx)?;
        if last_load.replace(r.at) == r.at {
            return None;
        }
        if let Some(e) = &r.error {
            failures.set(failures.get() + 1);
            return (failures.get() >= 3).then(|| format!("{repo}'s pipelines did not load: {e}"));
        }
        failures.set(0);
        let list = r.value.as_ref()?;
        let p = if let Some(id) = given {
            list.iter()
                .find(|p| p.id == id && !forge::active(&p.status))
        } else {
            let from = start.get().unwrap_or_else(|| {
                let newest = list.iter().max_by_key(|p| p.id);
                newest.map_or(0, |p| p.id + u64::from(!forge::active(&p.status)))
            });
            start.set(Some(from));
            list.iter()
                .filter(|p| p.id >= from && !forge::active(&p.status))
                .max_by_key(|p| p.id)
        }?;
        let status = format!("{:?}", p.status).to_lowercase();
        let (id, on) = (p.id, &p.ref_);
        Some(format!("Pipeline {id} on {on} in {repo}: {status}."))
    };
    on_change(cx, watcher, &repo_path, target, &r, poll, check);
    Ok(said)
}

/// Delivers what `check` says, now or at a later change of `e`, once.
fn on_change<T: 'static>(
    cx: &mut App,
    watcher: &str,
    repo: &str,
    target: String,
    e: &Entity<T>,
    keep: impl Any,
    check: impl Fn(&App) -> Option<String> + 'static,
) {
    set_wake(cx, watcher, true);
    let (to, fired) = (watcher.to_string(), Rc::new(Cell::new(false)));
    let n = Messages::global(cx).update(cx, |m, _| {
        m.next += 1;
        m.next
    });
    let watch = Watch {
        id: n,
        watcher: watcher.into(),
        repo: repo.into(),
        target,
    };
    let fire = Rc::new(move |cx: &mut App| {
        let Some(text) = check(cx).filter(|_| !fired.get()) else {
            return;
        };
        fired.set(true);
        let done = deliver(
            cx,
            to.clone(),
            Wake::Watch,
            Message {
                id: backend::random(),
                from: DETACHED.into(),
                text,
                reply_to: None,
                read: false,
                read_bytes: 0,
                report: false,
                worker: None,
            },
        );
        save_in_background(cx, done);
        cx.defer(move |cx| {
            Messages::global(cx).update(cx, |m, cx| {
                m.watches.remove(&n);
                m.local.watches.retain(|w| w.id != n);
                cx.notify();
            })
        });
    });
    let on = fire.clone();
    let sub = cx.observe(e, move |_, cx| on(cx));
    Messages::global(cx).update(cx, |m, cx| {
        m.watches.insert(n, Box::new((sub, keep)));
        m.local.watches.push(watch);
        cx.notify();
    });
    fire(cx);
}

#[cfg(test)]
mod tests;
