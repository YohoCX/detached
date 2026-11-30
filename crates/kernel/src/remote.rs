use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::rc::Rc;
use std::time::{Duration, Instant};

use detached_core::error::{Error, Result};
use detached_core::sessions::Workset;
use detached_core::types::{RepoInfo, RepoStatus};
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, LocalBoxFuture, Shared, select};
use futures::{FutureExt, StreamExt, pin_mut};
use gpui::{App, AppContext, AsyncApp, Context, Entity, Global, Task, WeakEntity};
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Op};
use crate::calls::{Pipe, Request, Scope, ScopeId, closed};
use crate::chat::{self, Chats};
use crate::council::fixes;
use crate::council::live::{self as council, Councils};
use crate::inbox::{self, Messages};
use crate::invalidate::{self, Interests, WatchSet};
use crate::resource::{self, Input, On};
use crate::session::HistoryRevision;
use crate::settings::Settings;
use crate::waiting::{self, Waiting};
use crate::workset::acceptance;
use crate::workspace::{ProjectionChanged, Workspace};

const DIAL: Duration = Duration::from_secs(5);
const HEARTBEAT: Duration = Duration::from_secs(3);
const SILENCE: Duration = Duration::from_secs(12);
const DOWN_AFTER: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub protocol: u32,
    pub build: String,
}

impl Version {
    pub fn current() -> Self {
        Self {
            protocol: 10,
            build: env!("CARGO_PKG_VERSION").into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Online,
    Reconnecting,
    Down,
    Incompatible { client: Version, host: Version },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ticket {
    pub(crate) boot: String,
    stream: u64,
}

type Lost = Shared<LocalBoxFuture<'static, ()>>;

#[derive(Clone)]
pub(crate) struct Connection {
    pub(crate) ticket: Ticket,
    pub(crate) lost: Lost,
}

impl Connection {
    fn new(ticket: Ticket) -> (Self, oneshot::Sender<()>) {
        let (keep, lost) = oneshot::channel();
        (
            Self {
                ticket,
                lost: lost.map(|_| ()).boxed_local().shared(),
            },
            keep,
        )
    }
}

pub(crate) type Gate = Rc<RefCell<Option<(Connection, oneshot::Sender<()>)>>>;

#[derive(Default)]
struct Remotes(HashMap<ScopeId, WeakEntity<Remote>>);

impl Global for Remotes {}

pub struct Remote {
    scope: Scope,
    gate: Gate,
    state: LinkState,
    last_seen: Option<Instant>,
    _follow: Task<()>,
}

impl Remote {
    pub fn connect<F>(
        host: String,
        workspace: String,
        open: impl Fn() -> F + 'static,
        cx: &mut App,
    ) -> Entity<Self>
    where
        F: Future<Output = Result<Pipe>> + 'static,
    {
        Self::start(Scope::remote(host, workspace, open), cx)
    }

    pub fn loopback(host: String, workspace: String, server: &App, cx: &mut App) -> Entity<Self> {
        Self::start(Scope::loopback(host, workspace, server), cx)
    }

    pub fn workspace(scope: &Scope, workspace: String, cx: &mut App) -> Entity<Self> {
        Self::start(scope.for_workspace(workspace), cx)
    }

    fn start(scope: Scope, cx: &mut App) -> Entity<Self> {
        let id = scope.id().clone();
        if let Some(existing) = cx
            .default_global::<Remotes>()
            .0
            .get(&id)
            .and_then(WeakEntity::upgrade)
        {
            return existing;
        }
        let gate = Gate::default();
        let scope = scope.with_gate(gate.clone());
        let entity = cx.new(|cx: &mut Context<Self>| {
            let route = scope.clone();
            Self {
                scope,
                gate,
                state: LinkState::Connecting,
                last_seen: None,
                _follow: cx.spawn(async move |this, cx| follow(this, route, cx).await),
            }
        });
        cx.global_mut::<Remotes>().0.insert(id, entity.downgrade());
        entity
    }

    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    pub fn state(&self) -> &LinkState {
        &self.state
    }

    pub fn last_seen(&self) -> Option<Instant> {
        self.last_seen
    }

    fn set_state(&mut self, state: LinkState, cx: &mut Context<Self>) {
        if self.state != state {
            self.state = state;
            cx.notify();
            let scope = self.scope.id().clone();
            cx.defer(move |cx| {
                if Workspace::get(cx).scope_in(&scope).is_some() {
                    Workspace::global(cx).update(cx, |_, cx| cx.notify());
                }
            });
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.gate.borrow_mut().take();
    }
}

async fn follow(this: WeakEntity<Remote>, scope: Scope, cx: &mut AsyncApp) {
    let started = cx.background_executor().now();
    let mut retry = false;
    loop {
        let now = cx.background_executor().now();
        let Ok(down_at) = this.update(cx, |remote, cx| {
            remote.gate.borrow_mut().take();
            let last_seen = remote.last_seen.unwrap_or(started);
            let down_at = last_seen + DOWN_AFTER;
            let state = if now >= down_at {
                LinkState::Down
            } else if remote.last_seen.is_some() {
                LinkState::Reconnecting
            } else {
                LinkState::Connecting
            };
            remote.set_state(state, cx);
            down_at
        }) else {
            return;
        };
        let until_down = down_at.saturating_duration_since(now);
        if retry {
            let delay = if until_down.is_zero() {
                RETRY
            } else {
                RETRY.min(until_down)
            };
            cx.background_executor().timer(delay).await;
            if cx.background_executor().now() >= down_at {
                this.update(cx, |remote, cx| remote.set_state(LinkState::Down, cx))
                    .ok();
            }
        }
        retry = true;
        let remaining = down_at.saturating_duration_since(cx.background_executor().now());
        let deadline = if remaining.is_zero() {
            DIAL
        } else {
            DIAL.min(remaining)
        };
        let client = Version::current();
        let welcome = within(cx, deadline, async {
            let mut pipe = scope.open().await?;
            pipe.send(&Request::Subscribe {
                workspace: scope.id().workspace.clone(),
                version: client.clone(),
            })
            .await?;
            let host: Version = pipe.recv().await?;
            let snapshot = if host == client {
                Ok(pipe.recv::<Frame>().await?)
            } else {
                Err(host)
            };
            Ok((pipe, snapshot))
        })
        .await;
        let Ok((mut pipe, snapshot)) = welcome else {
            continue;
        };
        let (ticket, snapshot) = match snapshot {
            Ok(Frame {
                ticket,
                seq: 0,
                body: snapshot @ Body::Snapshot(_),
                ..
            }) => (ticket, snapshot),
            Ok(_) => continue,
            Err(host) => {
                this.update(cx, |remote, cx| {
                    remote.set_state(LinkState::Incompatible { client, host }, cx);
                })
                .ok();
                return;
            }
        };
        let applied = this.update(cx, |remote, cx| {
            apply(&scope, &ticket, snapshot, true, cx)?;
            *remote.gate.borrow_mut() = Some(Connection::new(ticket.clone()));
            resource::input(cx, Input::Reconnected(&scope));
            remote.last_seen = Some(cx.background_executor().now());
            remote.set_state(LinkState::Online, cx);
            Ok::<_, Error>(())
        });
        match applied {
            Ok(Ok(())) => {}
            Ok(Err(_)) => continue,
            Err(_) => return,
        }
        let _ = receive(&mut pipe, &this, &scope, &ticket, cx).await;
    }
}

async fn receive(
    pipe: &mut Pipe,
    this: &WeakEntity<Remote>,
    scope: &Scope,
    ticket: &Ticket,
    cx: &mut AsyncApp,
) -> Result<()> {
    let (mut tx, mut interests) = mpsc::channel(0);
    let _interests = cx.update(|cx| {
        cx.observe_global::<Interests>(move |_| {
            let _ = tx.try_send(());
        })
    });
    let mut watches = WatchSet::new();
    let mut seq = 0;
    loop {
        within(cx, SILENCE, pipe.send(&seq)).await?;
        let (body, invalidations) = within(cx, SILENCE, async {
            loop {
                let want = cx.update(|cx| invalidate::held_watches(scope.id(), cx));
                if want != watches {
                    pipe.send(&Control::Watch { watches: want.clone() }).await?;
                    watches = want;
                }
                let received = select(Box::pin(pipe.recv()), interests.next()).await;
                let Either::Left((frame, _)) = received else {
                    continue;
                };
                let Frame {
                    ticket: next,
                    seq: n,
                    body,
                    invalidations,
                } = frame?;
                if next != *ticket || n <= seq {
                    continue;
                }
                if n != seq + 1 {
                    return Err(protocol());
                }
                return Ok((body, invalidations));
            }
        })
        .await?;
        seq += 1;
        this.update(cx, |remote, cx| {
            apply(scope, ticket, body, false, cx)?;
            for input in &invalidations {
                if let On::Status(repo) = input {
                    let key = Workspace::get(cx).path_key_in(scope.id(), repo).to_owned();
                    invalidate::bump_status(cx, scope.id(), &key);
                }
                if let On::Refs(repo) = input {
                    invalidate::refs(cx, scope.id(), repo);
                }
            }
            if !invalidations.is_empty() {
                resource::input(cx, Input::Scoped(scope.id(), &invalidations));
            }
            remote.last_seen = Some(cx.background_executor().now());
            Ok::<_, Error>(())
        })
        .map_err(|_| closed())??;
    }
}

pub(crate) async fn within<T>(
    cx: &AsyncApp,
    duration: Duration,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    let timer = cx.background_executor().timer(duration);
    pin_mut!(future);
    match select(timer, future).await {
        Either::Left(_) => Err(Error::Other("host connection timed out".into())),
        Either::Right((result, _)) => result,
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Listing {
    pub(crate) repos: Vec<RepoInfo>,
    pub(crate) aliases: HashMap<String, String>,
    pub(crate) sessions: Vec<Workset>,
}

type Status = std::result::Result<RepoStatus, String>;
pub(crate) type Statuses = HashMap<String, Status>;
type SettingsView = (u64, detached_core::settings::Settings);

#[derive(Clone, Serialize, Deserialize)]
struct Snapshot {
    listing: Listing,
    statuses: Statuses,
    settings: SettingsView,
    ops: Vec<Op>,
    chats: BTreeMap<String, chat::Snapshot>,
    councils: council::Projection,
    waiting: waiting::Snapshot,
    acceptance: acceptance::Snapshot,
    fixes: fixes::Snapshot,
    messages: inbox::View,
    history: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Patch {
    listing: Option<Listing>,
    statuses: HashMap<String, Option<Status>>,
    settings: Option<SettingsView>,
    ops: Option<Vec<Op>>,
    chats: BTreeMap<String, Option<chat::Snapshot>>,
    councils: council::Patch,
    waiting: Option<waiting::Snapshot>,
    acceptance: Option<acceptance::Snapshot>,
    fixes: Option<fixes::Snapshot>,
    messages: Option<inbox::View>,
    history_changed: bool,
}

impl Patch {
    fn is_empty(&self) -> bool {
        self.listing.is_none()
            && self.statuses.is_empty()
            && self.settings.is_none()
            && self.ops.is_none()
            && self.chats.is_empty()
            && self.councils.is_empty()
            && self.waiting.is_none()
            && self.acceptance.is_none()
            && self.fixes.is_none()
            && self.messages.is_none()
            && !self.history_changed
    }
}

impl Snapshot {
    fn capture(scope: &ScopeId, cx: &App) -> Option<Self> {
        let (listing, statuses) = Workspace::get(cx).projection(scope, cx)?;
        let settings = Settings::global(cx).read(cx);
        Some(Self {
            listing,
            statuses,
            settings: (settings.revision()?, (**settings).clone()),
            ops: Activity::global(cx).read(cx).ops_in(scope).cloned().collect(),
            chats: chat::capture(scope, cx),
            councils: council::Projection::capture(scope, cx),
            waiting: waiting::capture(scope, cx),
            acceptance: acceptance::capture(scope, cx),
            fixes: fixes::capture(scope, cx),
            messages: inbox::capture(scope, cx),
            history: cx.try_global::<HistoryRevision>().map_or(0, |h| h.0),
        })
    }

    fn patch(&self, before: &Self) -> Patch {
        let mut statuses: HashMap<_, _> = self
            .statuses
            .iter()
            .filter(|(path, status)| before.statuses.get(*path) != Some(*status))
            .map(|(path, status)| (path.clone(), Some(status.clone())))
            .collect();
        statuses.extend(
            before
                .statuses
                .keys()
                .filter(|path| !self.statuses.contains_key(*path))
                .map(|path| (path.clone(), None)),
        );
        let mut chats: BTreeMap<_, _> = self
            .chats
            .iter()
            .filter(|(id, chat)| before.chats.get(*id) != Some(*chat))
            .map(|(id, chat)| (id.clone(), Some(chat.clone())))
            .collect();
        chats.extend(
            before
                .chats
                .keys()
                .filter(|id| !self.chats.contains_key(*id))
                .map(|id| (id.clone(), None)),
        );
        Patch {
            chats,
            councils: self.councils.patch(&before.councils),
            acceptance: (before.acceptance != self.acceptance).then(|| self.acceptance.clone()),
            fixes: (before.fixes != self.fixes).then(|| self.fixes.clone()),
            messages: (before.messages != self.messages).then(|| self.messages.clone()),
            waiting: (before.waiting != self.waiting).then(|| self.waiting.clone()),
            history_changed: before.history != self.history,
            listing: (before.listing != self.listing).then(|| self.listing.clone()),
            statuses,
            settings: (before.settings.0 != self.settings.0).then(|| self.settings.clone()),
            ops: (before.ops != self.ops).then(|| self.ops.clone()),
        }
    }
}

fn apply(scope: &Scope, ticket: &Ticket, body: Body, opening: bool, cx: &mut App) -> Result<()> {
    let id = scope.id();
    let (mut patch, fresh) = match body {
        Body::Snapshot(snapshot) => (
            Patch {
                listing: Some(snapshot.listing),
                statuses: snapshot
                    .statuses
                    .into_iter()
                    .map(|(path, status)| (path, Some(status)))
                    .collect(),
                settings: Some(snapshot.settings),
                ops: Some(snapshot.ops),
                waiting: Some(snapshot.waiting),
                acceptance: Some(snapshot.acceptance),
                fixes: Some(snapshot.fixes),
                messages: Some(snapshot.messages),
                councils: snapshot.councils.full(),
                history_changed: false,
                chats: snapshot
                    .chats
                    .into_iter()
                    .map(|(id, chat)| (id, Some(chat)))
                    .collect(),
            },
            true,
        ),
        Body::Update(patch) => (patch, false),
        Body::Pulse => return Ok(()),
    };
    if let Some((revision, value)) = patch.settings {
        Settings::project_remote(cx, &id.machine, &ticket.boot, revision, value, opening);
    }
    if patch.listing.is_some() || !patch.statuses.is_empty() {
        Workspace::global(cx).update(cx, |workspace, cx| {
            if fresh && let Some((_, old)) = workspace.projection(id, cx) {
                for path in old.into_keys() {
                    patch.statuses.entry(path).or_insert(None);
                }
            }
            if let Some(listing) = patch.listing {
                workspace.project(
                    scope.clone(),
                    listing.repos,
                    listing.aliases,
                    listing.sessions,
                    cx,
                );
            }
            let mut statuses = HashMap::new();
            for (path, value) in patch.statuses {
                let status = statuses
                    .entry(workspace.path_key_in(id, &path).to_owned())
                    .or_insert(None);
                if value.is_some() {
                    *status = value;
                }
            }
            for (path, status) in statuses {
                if workspace.repo_in(id, &path).is_some() {
                    workspace.project_status_value(id, &path, status, cx);
                }
            }
        });
    }
    chat::project(id, patch.chats, fresh, cx);
    if let Some(messages) = patch.messages {
        inbox::project(id, messages, cx);
    }
    if let Some(acceptance) = patch.acceptance {
        acceptance::project(id, acceptance, cx);
    }
    if let Some(fixes) = patch.fixes {
        fixes::project(id, fixes, cx);
    }
    if let Some(waiting) = patch.waiting {
        waiting::project(id, waiting, cx);
    }
    if patch.history_changed {
        resource::input(cx, Input::Scoped(id, &BTreeSet::from([On::ChatHistory])));
    }
    if !patch.councils.apply(id, fresh, cx) {
        return Err(protocol());
    }
    if let Some(ops) = patch.ops {
        Activity::global(cx).update(cx, |activity, cx| {
            activity.project_ops(id.clone(), ticket.boot.clone(), ops, cx);
        });
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Frame {
    ticket: Ticket,
    seq: u64,
    body: Body,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    invalidations: BTreeSet<On>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Control {
    Ack(u64),
    Watch { watches: WatchSet },
}

#[derive(Serialize, Deserialize)]
enum Body {
    Snapshot(Snapshot),
    Update(Patch),
    Pulse,
}

type Subscribers = Rc<RefCell<HashMap<u64, (ScopeId, Connection)>>>;

struct Host {
    boot: String,
    next: u64,
    subscribers: Subscribers,
}

impl Global for Host {}

impl Default for Host {
    fn default() -> Self {
        Self {
            boot: detached_core::backend::random(),
            next: 0,
            subscribers: Subscribers::default(),
        }
    }
}

struct Subscription {
    ticket: Ticket,
    subscribers: Subscribers,
    _keep: oneshot::Sender<()>,
}

impl Subscription {
    fn new(scope: ScopeId, cx: &mut App) -> Self {
        let host = cx.default_global::<Host>();
        host.next += 1;
        let ticket = Ticket {
            boot: host.boot.clone(),
            stream: host.next,
        };
        let (connection, keep) = Connection::new(ticket.clone());
        host.subscribers
            .borrow_mut()
            .insert(ticket.stream, (scope, connection));
        Self {
            ticket,
            subscribers: host.subscribers.clone(),
            _keep: keep,
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.subscribers.borrow_mut().remove(&self.ticket.stream);
    }
}

pub(crate) fn host_connection(ticket: &Ticket, scope: &ScopeId, cx: &App) -> Option<Connection> {
    let host = cx.try_global::<Host>()?;
    let entries = host.subscribers.borrow();
    let (id, connection) = entries.get(&ticket.stream)?;
    (id == scope && connection.ticket == *ticket).then(|| connection.clone())
}

pub(crate) fn subscribed(cx: &App) -> HashSet<ScopeId> {
    cx.try_global::<Host>().map_or_else(HashSet::new, |host| {
        host.subscribers
            .borrow()
            .values()
            .map(|(scope, _)| scope.clone())
            .collect()
    })
}

pub(crate) async fn subscribe(
    mut pipe: Pipe,
    workspace: String,
    version: Version,
    cx: &AsyncApp,
) -> Result<()> {
    let current = Version::current();
    within(cx, DIAL, pipe.send(&current)).await?;
    if version != current {
        return Ok(());
    }
    let scope = ScopeId::local(workspace);
    let pending = Rc::new(RefCell::new(BTreeSet::<On>::new()));
    let (sub, mut dirty, watch_client, _watch) = cx.update(|cx| {
        let (tx, dirty) = mpsc::channel(0);
        let tx = Rc::new(RefCell::new(tx));
        let changed = {
            let tx = tx.clone();
            let scope = scope.clone();
            cx.subscribe(
                &Workspace::global(cx),
                move |_, event: &ProjectionChanged, _| {
                    let (ProjectionChanged::Listing(id) | ProjectionChanged::Status(id)) = event;
                    if id == &scope {
                        let _ = tx.borrow_mut().try_send(());
                    }
                },
            )
        };
        let settings = {
            let tx = tx.clone();
            cx.observe(&Settings::global(cx), move |_, _| {
                let _ = tx.borrow_mut().try_send(());
            })
        };
        let signal = tx.clone();
        let ops = cx.observe(&Activity::global(cx), move |_, _| {
            let _ = signal.borrow_mut().try_send(());
        });
        let signal = tx.clone();
        let chats = cx.observe_global::<Chats>(move |_| {
            let _ = signal.borrow_mut().try_send(());
        });
        let signal = tx.clone();
        let councils = cx.observe_global::<Councils>(move |_| {
            let _ = signal.borrow_mut().try_send(());
        });
        let signal = tx.clone();
        let waiting = cx.observe(&Waiting::global(cx), move |_, _| {
            let _ = signal.borrow_mut().try_send(());
        });
        let signal = tx.clone();
        let history = cx.observe_global::<HistoryRevision>(move |_| {
            let _ = signal.borrow_mut().try_send(());
        });
        let signal = tx.clone();
        let acceptance = cx.observe_global::<acceptance::Runs>(move |_| {
            let _ = signal.borrow_mut().try_send(());
        });
        let signal = tx.clone();
        let fixes = cx.observe_global::<fixes::Fixes>(move |_| {
            let _ = signal.borrow_mut().try_send(());
        });
        let signal = tx.clone();
        let messages = cx.observe(&Messages::global(cx), move |_, _| {
            let _ = signal.borrow_mut().try_send(());
        });
        let queue = pending.clone();
        let watch_client = invalidate::watch_client(
            scope.clone(),
            move |on| {
                if queue.borrow_mut().insert(on) {
                    let _ = tx.borrow_mut().try_send(());
                }
            },
            cx,
        );
        (
            Subscription::new(scope.clone(), cx),
            dirty,
            watch_client,
            (changed, settings, ops, chats, councils, waiting, history, acceptance, fixes, messages),
        )
    });
    let capture = || cx.update(|cx| Snapshot::capture(&scope, cx)).ok_or_else(protocol);
    let watch = |watches: WatchSet| {
        pending
            .borrow_mut()
            .retain(|on| on.watch().is_some_and(|path| watches.contains(&path)));
        cx.update(|cx| {
            let active = !watches.is_empty();
            invalidate::set_watches(&watch_client, watches, cx);
            if active {
                invalidate::watch(cx);
            }
        });
    };
    let result = async {
        within(cx, DIAL, async {
            while capture().is_err() {
                dirty.next().await.ok_or_else(closed)?;
            }
            Ok(())
        })
        .await?;
        cx.update(|cx| {
            let workspace = Workspace::get(cx);
            if workspace.local_id() != &scope {
                let repos: Vec<_> = workspace
                    .listed_repos_in(&scope)
                    .map(|r| r.path.clone())
                    .collect();
                for repo in repos {
                    invalidate::status_in(cx, &scope, &repo).detach();
                }
            }
            invalidate::watch(cx);
        });
        feed(&mut pipe, &sub.ticket, &mut dirty, &pending, capture, watch, cx).await
    }
    .await;
    cx.update(|_| drop((sub, watch_client)));
    result
}

async fn feed(
    pipe: &mut Pipe,
    ticket: &Ticket,
    dirty: &mut mpsc::Receiver<()>,
    pending: &RefCell<BTreeSet<On>>,
    capture: impl Fn() -> Result<Snapshot>,
    watch: impl Fn(WatchSet),
    cx: &AsyncApp,
) -> Result<()> {
    let mut last = capture()?;
    let mut seq = 0;
    let mut body = Body::Snapshot(last.clone());
    loop {
        let frame = Frame {
            ticket: ticket.clone(),
            seq,
            body,
            invalidations: std::mem::take(&mut *pending.borrow_mut()),
        };
        within(cx, SILENCE, pipe.send(&frame)).await?;
        within(cx, SILENCE, async {
            loop {
                match pipe.recv().await? {
                    Control::Ack(n) if n == seq => return Ok(()),
                    Control::Ack(_) => return Err(protocol()),
                    Control::Watch { watches } => watch(watches),
                }
            }
        })
        .await?;
        seq += 1;
        let pulse_at = cx.background_executor().now() + HEARTBEAT;
        let next = async {
            loop {
                let lagged = dirty.try_recv().is_ok();
                let remaining = pulse_at.saturating_duration_since(cx.background_executor().now());
                let timer = cx.background_executor().timer(remaining);
                if !lagged && matches!(select(dirty.next(), timer).await, Either::Right(_)) {
                    return Ok::<_, Error>(Body::Pulse);
                }
                cx.background_executor().timer(crate::blocking::FRAME).await;
                let current = capture()?;
                let patch = current.patch(&last);
                if patch.is_empty() {
                    if !pending.borrow().is_empty() {
                        return Ok(Body::Pulse);
                    }
                    continue;
                }
                last = current;
                return Ok(if lagged {
                    Body::Snapshot(last.clone())
                } else {
                    Body::Update(patch)
                });
            }
        };
        pin_mut!(next);
        body = loop {
            match select(Box::pin(pipe.recv()), next.as_mut()).await {
                Either::Left((control, _)) => match control? {
                    Control::Watch { watches } => watch(watches),
                    Control::Ack(_) => return Err(protocol()),
                },
                Either::Right((body, _)) => break body?,
            }
        };
    }
}

fn protocol() -> Error {
    Error::Other("invalid host subscription".into())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui::TestAppContext;

    use super::*;
    use crate::calls::{WriteOutcome, serve};

    const REPO: &str = "/host/repo";

    fn mock(cx: &TestAppContext) -> (Entity<Remote>, mpsc::UnboundedReceiver<Pipe>) {
        let (tx, rx) = mpsc::unbounded();
        let remote = cx.update(|cx| {
            Remote::connect(
                "host".into(),
                "workspace".into(),
                move || {
                    let (client, host) = Pipe::pair();
                    tx.unbounded_send(host).unwrap();
                    std::future::ready(Ok(client))
                },
                cx,
            )
        });
        (remote, rx)
    }

    fn snapshot(status: &str, revision: u64, repo: &str) -> Snapshot {
        Snapshot {
            listing: Listing {
                repos: vec![RepoInfo {
                    path: repo.into(),
                    name: "repo".into(),
                    folder: "/host".into(),
                    worktree_of: None,
                }],
                aliases: HashMap::new(),
                sessions: Vec::new(),
            },
            statuses: [(repo.into(), Err(status.into()))].into(),
            settings: (
                revision,
                detached_core::settings::Settings {
                    git_path: Some(status.into()),
                    ..Default::default()
                },
            ),
            ops: Vec::new(),
            chats: BTreeMap::new(),
            councils: council::Projection::default(),
            waiting: waiting::Snapshot::default(),
            acceptance: acceptance::Snapshot::default(),
            fixes: fixes::Snapshot::default(),
            messages: inbox::View::default(),
            history: 0,
        }
    }

    async fn welcome(host: &mut Pipe, ticket: &Ticket, snapshot: Snapshot) {
        assert!(matches!(
            host.recv().await.unwrap(),
            Request::Subscribe { workspace, .. } if workspace == "workspace"
        ));
        host.send(&Version::current()).await.unwrap();
        host.send(&Frame {
            ticket: ticket.clone(),
            seq: 0,
            body: Body::Snapshot(snapshot),
            invalidations: BTreeSet::new(),
        })
        .await
        .unwrap();
        assert_eq!(host.recv::<u64>().await.unwrap(), 0);
    }

    fn ticket(boot: &str, stream: u64) -> Ticket {
        Ticket {
            boot: boot.into(),
            stream,
        }
    }

    fn tick(cx: &TestAppContext, elapsed: Duration) {
        cx.run_until_parked();
        cx.executor().advance_clock(elapsed);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn stale_frames_leave_the_mirror_alone_and_a_gap_takes_a_fresh_snapshot(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let (remote, mut pipes) = mock(cx);
        let foreground = cx.foreground_executor();
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        let first = ticket("boot-a", 1);
        foreground.block_test(welcome(&mut feed, &first, snapshot("initial", 9, REPO)));
        let scope = cx.read(|cx| remote.read(cx).scope().id().clone());
        let repo = cx.update(|cx| {
            Workspace::global(cx).update(cx, |workspace, cx| {
                workspace.switch_scope(&scope, cx);
                workspace.repo(REPO).unwrap().clone()
            })
        });

        let status = |ticket: &Ticket, seq, value: Option<&str>| Frame {
            ticket: ticket.clone(),
            seq,
            body: Body::Update(Patch {
                statuses: [(REPO.to_string(), value.map(|s| Err(s.into())))].into(),
                ..Patch::default()
            }),
            invalidations: BTreeSet::new(),
        };
        foreground.block_test(async {
            feed.send(&status(&ticket("old", 1), 1, Some("old boot")))
                .await
                .unwrap();
            feed.send(&status(&ticket("boot-a", 0), 1, Some("old stream")))
                .await
                .unwrap();
            feed.send(&status(&first, 0, Some("old sequence")))
                .await
                .unwrap();
        });
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(repo.read(cx).status, Some(Err("initial".into()))));
        foreground.block_test(async {
            feed.send(&status(&first, 1, None)).await.unwrap();
            assert_eq!(feed.recv::<u64>().await.unwrap(), 1);
            feed.send(&status(&first, 3, Some("gap"))).await.unwrap();
            assert!(feed.recv::<u64>().await.is_err());
        });
        cx.read(|cx| {
            assert!(repo.read(cx).status.is_none());
            assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting);
        });

        tick(cx, RETRY);
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        foreground.block_test(welcome(
            &mut feed,
            &ticket("boot-b", 1),
            snapshot("fresh", 1, REPO),
        ));
        cx.read(|cx| {
            assert_eq!(remote.read(cx).state(), &LinkState::Online);
            assert_eq!(Workspace::get(cx).repo(REPO), Some(&repo));
            assert_eq!(repo.read(cx).status, Some(Err("fresh".into())));
            assert_eq!(
                Settings::in_scope(cx, &scope).unwrap().git_path.as_deref(),
                Some("fresh")
            );
        });
    }

    #[gpui::test]
    fn a_silent_link_drops_calls_and_keeps_cached_state_until_the_host_is_down(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let (remote, mut pipes) = mock(cx);
        let foreground = cx.foreground_executor();
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        foreground.block_test(welcome(&mut feed, &ticket("boot", 1), snapshot("last", 1, REPO)));
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let seen = cx.read(|cx| remote.read(cx).last_seen());
        let query = cx.read(|cx| scope.status(cx, REPO.into()));
        let mut call = foreground.block_test(pipes.next()).unwrap();
        assert!(matches!(
            foreground.block_test(call.recv()).unwrap(),
            Request::Start {
                ticket: Some(_),
                ..
            }
        ));

        tick(cx, SILENCE);
        assert!(foreground.block_test(query).is_err());
        assert!(foreground.block_test(call.recv::<Request>()).is_err());
        cx.read(|cx| {
            assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting);
            assert_eq!(remote.read(cx).last_seen(), seen);
        });
        tick(cx, DOWN_AFTER - SILENCE);
        cx.read(|cx| {
            assert_eq!(remote.read(cx).state(), &LinkState::Down);
            let repo = Workspace::get(cx).repo_in(scope.id(), REPO).unwrap();
            assert_eq!(repo.read(cx).status, Some(Err("last".into())));
        });
    }

    #[gpui::test]
    fn a_protocol_mismatch_refuses_calls_even_with_the_same_build(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let (remote, mut pipes) = mock(cx);
        let foreground = cx.foreground_executor();
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        let version = Version {
            protocol: 7,
            ..Version::current()
        };
        foreground.block_test(async {
            assert!(matches!(feed.recv().await.unwrap(), Request::Subscribe { .. }));
            feed.send(&version).await.unwrap();
            assert!(feed.recv::<u64>().await.is_err());
        });
        let (query, cancel) = cx.read(|cx| {
            let remote = remote.read(cx);
            assert_eq!(
                remote.state(),
                &LinkState::Incompatible {
                    client: Version::current(),
                    host: version,
                }
            );
            let scope = remote.scope();
            assert!(Workspace::get(cx).scope_in(scope.id()).is_none());
            (
                scope.status(cx, REPO.into()),
                Activity::cancel_host_op(scope, "old", 1, cx),
            )
        });
        assert!(foreground.block_test(query).is_err());
        assert!(matches!(foreground.block_test(cancel), WriteOutcome::Refused(_)));
        assert!(matches!(pipes.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    #[gpui::test]
    fn a_slow_reader_gets_one_fresh_snapshot_after_acknowledging(cx: &mut TestAppContext) {
        let mut host = cx.new_app();
        let sandbox = Sandbox::new();
        sandbox.git(sandbox.dir.path(), &["init", "-q", "repo"]);
        let path = sandbox.path("repo");
        sandbox.commit(&path, "f", "content", "initial");
        let path = path.display().to_string();
        sandbox
            .state
            .add_folder(None, sandbox.dir.path().display().to_string())
            .unwrap();
        host.update(|cx| crate::init(Arc::new(sandbox.state), cx));
        crate::wait_until(&mut host, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });
        let local = host.read(|cx| Workspace::get(cx).local_id().clone());
        let (mut reader, writer) = Pipe::pair();
        let _server = host.update(|cx| serve(cx, writer));
        let foreground = cx.foreground_executor();
        let first = foreground.block_test(async {
            reader.send(&Request::Subscribe {
                workspace: local.workspace.clone(),
                version: Version::current(),
            })
            .await
            .unwrap();
            assert_eq!(reader.recv::<Version>().await.unwrap(), Version::current());
            let Frame {
                ticket,
                seq: 0,
                body: Body::Snapshot(_),
                ..
            } = reader.recv().await.unwrap()
            else {
                panic!("expected first snapshot");
            };
            ticket
        });
        for n in 0..64 {
            host.update(|cx| {
                Workspace::global(cx).update(cx, |workspace, cx| {
                    workspace.project_status(&local, &path, Err(n.to_string()), cx);
                });
            });
        }
        cx.run_until_parked();
        assert!(matches!(reader.rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        foreground.block_test(reader.send(&0u64)).unwrap();
        tick(cx, crate::blocking::FRAME);
        let frame = foreground.block_test(reader.recv()).unwrap();
        assert!(matches!(frame, Frame { ticket, seq: 1, body: Body::Snapshot(snapshot), .. }
            if ticket == first && snapshot.statuses.get(&path) == Some(&Err("63".into()))));
        assert!(matches!(reader.rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
}
