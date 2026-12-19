pub mod devices;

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
use crate::agents::{self, Agents};
use crate::calls::{
    Machine, Pipe, Request, Scope, ScopeId, WriteOutcome, closed, decode, encode, pages,
};
use crate::chat::{self, Chats};
use crate::council::fixes;
use crate::council::live::{self as council, Councils};
use crate::inbox::{self, Messages};
use crate::invalidate::{self, Interests, WatchSet};
use crate::proc::{self, RunView};
use crate::resource::{self, Input, On};
use crate::session::{ChatDeltas, HistoryRevision, Transcripts, resources::Resources};
use crate::settings::Settings;
use crate::waiting::{self, Waiting};
use crate::workset::acceptance;
use crate::workspace::{ProjectionChanged, Workspace};

use devices::{Access, Command, Devices};

const DIAL: Duration = Duration::from_secs(5);
const HEARTBEAT: Duration = Duration::from_secs(3);
const SILENCE: Duration = Duration::from_secs(12);
const DOWN_AFTER: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
const MAX_TCP_TUNNELS_PER_PEER: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub protocol: u32,
    pub build: String,
}

impl Version {
    pub fn current() -> Self {
        Self {
            protocol: 18,
            build: env!("CARGO_PKG_VERSION").into(),
        }
    }

    /// Builds that speak the same protocol link; the build is only shown.
    pub fn compatible(&self) -> bool {
        self.protocol == Self::current().protocol
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetEndpoint {
    pub udp_v4: bool,
    pub udp_v6: bool,
    pub mapping_varies_v4: Option<bool>,
    pub mapping_varies_v6: Option<bool>,
    pub preferred_relay: Option<String>,
    pub relay_latencies: BTreeMap<String, Option<u32>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    pub endpoint_id: Option<String>,
    pub version: String,
    pub service_active: bool,
    pub network: NetEndpoint,
}

type InfoFn = Rc<dyn Fn(&App) -> HostInfo>;
type CheckFn = Rc<dyn Fn(&App) -> Task<Result<NetEndpoint>>>;
type EnrollFn = Rc<dyn Fn(String, String, String, &mut App) -> Task<Result<()>>>;

struct InfoProvider(InfoFn);
impl Global for InfoProvider {}

struct CheckProvider(CheckFn);
impl Global for CheckProvider {}

struct EnrollProvider(EnrollFn);
impl Global for EnrollProvider {}

pub fn serve_info(provider: impl Fn(&App) -> HostInfo + 'static, cx: &mut App) {
    cx.set_global(InfoProvider(Rc::new(provider)));
}

pub fn serve_network_check(
    provider: impl Fn(&App) -> Task<Result<NetEndpoint>> + 'static,
    cx: &mut App,
) {
    cx.set_global(CheckProvider(Rc::new(provider)));
}

pub(crate) fn check_network(cx: &App) -> Task<Result<NetEndpoint>> {
    match cx.try_global::<CheckProvider>() {
        Some(provider) => (provider.0)(cx),
        None => Task::ready(Err(Error::Other(
            "Network measurement is unavailable on this host".into(),
        ))),
    }
}

pub fn serve_relay_enroll(
    handler: impl Fn(String, String, String, &mut App) -> Task<Result<()>> + 'static,
    cx: &mut App,
) {
    cx.set_global(EnrollProvider(Rc::new(handler)));
}

pub(crate) fn host_info(cx: &App) -> HostInfo {
    if let Some(provider) = cx.try_global::<InfoProvider>() {
        return (provider.0)(cx);
    }
    HostInfo {
        version: Version::current().build,
        service_active: crate::update::serving_host(cx),
        ..HostInfo::default()
    }
}

pub(crate) fn enroll_relay(
    cx: &mut App,
    url: String,
    id: String,
    code: String,
) -> Task<Result<()>> {
    let Some(handler) = cx.try_global::<EnrollProvider>().map(|p| p.0.clone()) else {
        return Task::ready(Err(Error::Other(
            "Relay enrollment is unavailable on this host".into(),
        )));
    };
    handler(url, id, code, cx)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Online,
    Reconnecting,
    Down,
    Refused(Access),
    Incompatible { client: Version, host: Version },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ticket {
    pub(crate) boot: String,
    stream: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Welcome {
    Version(Version),
    Refused { refused: Access },
}

type Lost = Shared<LocalBoxFuture<'static, Option<Access>>>;

#[derive(Clone)]
pub(crate) struct Connection {
    pub(crate) ticket: Ticket,
    pub(crate) lost: Lost,
}

impl Connection {
    fn new(ticket: Ticket) -> (Self, oneshot::Sender<Access>) {
        let (keep, lost) = oneshot::channel();
        (
            Self {
                ticket,
                lost: lost.map(std::result::Result::ok).boxed_local().shared(),
            },
            keep,
        )
    }
}

pub(crate) type Gate = Rc<RefCell<Option<(Connection, oneshot::Sender<Access>)>>>;

#[derive(Default)]
struct Remotes(HashMap<ScopeId, WeakEntity<Remote>>);

impl Global for Remotes {}

pub struct Remote {
    scope: Scope,
    gate: Gate,
    state: LinkState,
    last_seen: Option<Instant>,
    attempt: u32,
    devices: Option<Devices>,
    snapshot_gen: u64,
    retry: mpsc::Sender<()>,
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

    pub fn get(id: &ScopeId, cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<Remotes>()?
            .0
            .get(id)
            .and_then(WeakEntity::upgrade)
    }

    pub fn all(cx: &App) -> Vec<Entity<Self>> {
        cx.try_global::<Remotes>()
            .map(|remotes| remotes.0.values().filter_map(WeakEntity::upgrade).collect())
            .unwrap_or_default()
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
        let (retry, retries) = mpsc::channel(1);
        let entity = cx.new(|cx: &mut Context<Self>| {
            let route = scope.clone();
            Self {
                scope,
                gate,
                state: LinkState::Connecting,
                last_seen: None,
                attempt: 0,
                devices: None,
                snapshot_gen: 0,
                retry,
                _follow: crate::spawn_entity(cx, async move |this, cx| {
                    follow(this, route, retries, cx).await
                }),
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

    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    pub fn retry(&self) {
        let _ = self.retry.clone().try_send(());
    }

    pub fn devices(&self) -> Option<&Devices> {
        self.devices.as_ref()
    }

    pub fn snapshot_gen(&self) -> u64 {
        self.snapshot_gen
    }

    pub fn manage(&self, command: Command, cx: &App) -> Task<WriteOutcome<devices::Reply>> {
        if self.gate.borrow().is_none() {
            return Task::ready(WriteOutcome::Refused(closed()));
        }
        let scope = self.scope.clone();
        crate::spawn_or(
            cx,
            || WriteOutcome::Unknown,
            async move |cx| {
                let mut pipe = match within(cx, DIAL, scope.open()).await {
                    Ok(pipe) => pipe,
                    Err(error) => return WriteOutcome::Refused(error),
                };
                let request = Request::Devices {
                    version: Version::current(),
                    command,
                };
                let reply = within(cx, SILENCE, async {
                    pipe.send(&request).await?;
                    pipe.recv::<std::result::Result<devices::Reply, String>>()
                        .await
                })
                .await;
                match reply {
                    Ok(Ok(reply)) => WriteOutcome::Confirmed(reply),
                    Ok(Err(error)) => WriteOutcome::Refused(Error::Other(error)),
                    Err(_) => WriteOutcome::Unknown,
                }
            },
        )
    }

    fn set_devices(&mut self, devices: Option<Devices>, cx: &mut Context<Self>) {
        if self.devices != devices {
            self.devices = devices;
            cx.notify();
        }
    }

    fn refused(&mut self, access: Access, cx: &mut Context<Self>) {
        if let Some((_, stop)) = self.gate.borrow_mut().take() {
            let _ = stop.send(access);
        }
        self.set_devices(None, cx);
        let state = LinkState::Refused(access);
        if access == Access::Revoked && self.state != state {
            let id = self.scope.id();
            Workspace::global(cx).update(cx, |workspace, cx| workspace.clear_projection(id, cx));
            Settings::clear_remote(cx, &id.machine);
            Agents::clear(id, cx);
            Activity::global(cx).update(cx, |activity, cx| activity.clear_host_ops(id, cx));
            proc::project(id, Vec::new(), cx);
            let _ = chat::project(id, BTreeMap::new(), true, cx);
            council::Patch::default().apply(id, true, cx);
            let _ = fixes::project(id, Vec::new(), cx);
            acceptance::project(id, BTreeMap::new(), cx);
            let _ = inbox::project(id, inbox::View::default(), cx);
            waiting::clear_scope(id, cx);
            resource::input(cx, Input::Revoked(id));
        }
        self.set_state(state, cx);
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

async fn follow(
    this: WeakEntity<Remote>,
    scope: Scope,
    mut retries: mpsc::Receiver<()>,
    cx: &mut AsyncApp,
) {
    let started = cx.background_executor().now();
    let mut down_base = None;
    let mut retry = false;
    let mut backoff = RETRY;
    loop {
        let now = cx.background_executor().now();
        let Ok(mut down_at) = this.update(cx, |remote, cx| {
            remote.gate.borrow_mut().take();
            let last_seen = down_base.or(remote.last_seen).unwrap_or(started);
            let down_at = last_seen + DOWN_AFTER;
            if !matches!(remote.state, LinkState::Refused(_)) {
                let state = if now >= down_at {
                    LinkState::Down
                } else if remote.last_seen.is_some() {
                    LinkState::Reconnecting
                } else {
                    LinkState::Connecting
                };
                if retry && matches!(state, LinkState::Reconnecting | LinkState::Connecting) {
                    remote.attempt = remote.attempt.saturating_add(1);
                    cx.notify();
                }
                remote.set_state(state, cx);
            }
            down_at
        }) else {
            return;
        };
        let until_down = down_at.saturating_duration_since(now);
        if retry {
            let delay = if until_down.is_zero() {
                let delay = backoff;
                backoff = (backoff * 2).min(RETRY_MAX);
                delay
            } else {
                backoff = RETRY;
                RETRY.min(until_down)
            };
            let timer = cx.background_executor().timer(delay);
            let wake = retries.next();
            pin_mut!(timer, wake);
            let manual = match select(timer, wake).await {
                Either::Left(_) => false,
                Either::Right((Some(()), _)) => true,
                Either::Right((None, _)) => return,
            };
            if manual {
                let now = cx.background_executor().now();
                down_base = Some(now);
                down_at = now + DOWN_AFTER;
                backoff = RETRY;
                if this
                    .update(cx, |remote, cx| {
                        if !matches!(remote.state, LinkState::Refused(Access::Revoked)) {
                            let state = if remote.last_seen.is_some() {
                                LinkState::Reconnecting
                            } else {
                                LinkState::Connecting
                            };
                            remote.attempt = remote.attempt.saturating_add(1);
                            cx.notify();
                            remote.set_state(state, cx);
                        }
                    })
                    .is_err()
                {
                    return;
                }
            } else if cx.background_executor().now() >= down_at {
                this.update(cx, |remote, cx| {
                    if !matches!(remote.state, LinkState::Refused(_)) {
                        remote.set_state(LinkState::Down, cx);
                    }
                })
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
            let welcome: Welcome = pipe.recv().await?;
            let snapshot = match &welcome {
                Welcome::Version(host) if host.compatible() => {
                    Some(pipe.rx.next().await.ok_or_else(closed)?)
                }
                _ => None,
            };
            Ok((pipe, welcome, snapshot))
        })
        .await;
        let Ok((mut pipe, welcome, snapshot)) = welcome else {
            continue;
        };
        let snapshot = match snapshot {
            Some(first) => match pages::read::<Frame>(first, &mut pipe.rx, cx).await {
                Ok(frame) => Some(frame),
                Err(_) => continue,
            },
            None => None,
        };
        let (ticket, snapshot) = match (welcome, snapshot) {
            (
                _,
                Some(Frame {
                    ticket,
                    seq: 0,
                    body: snapshot @ Body::Snapshot(_),
                    ..
                }),
            ) => (ticket, snapshot),
            (
                _,
                Some(Frame {
                    body: Body::Refused(access),
                    ..
                }),
            )
            | (Welcome::Refused { refused: access }, _) => {
                if this
                    .update(cx, |remote, cx| remote.refused(access, cx))
                    .is_err()
                {
                    return;
                }
                continue;
            }
            (Welcome::Version(host), None) => {
                drop(pipe);
                if this
                    .update(cx, |remote, cx| {
                        remote.set_state(LinkState::Incompatible { client, host }, cx);
                    })
                    .is_err()
                {
                    return;
                }
                if retries.next().await.is_none() {
                    return;
                }
                down_base = Some(cx.background_executor().now());
                retry = false;
                backoff = RETRY;
                continue;
            }
            _ => continue,
        };
        down_base = None;
        backoff = RETRY;
        let applied = this.update(cx, |remote, cx| {
            let devices = apply(&scope, &ticket, snapshot, true, cx)?;
            remote.snapshot_gen = remote.snapshot_gen.saturating_add(1);
            remote.set_devices(devices, cx);
            *remote.gate.borrow_mut() = Some(Connection::new(ticket.clone()));
            resource::input(cx, Input::Reconnected(&scope));
            remote.attempt = 0;
            remote.last_seen = Some(cx.background_executor().now());
            remote.set_state(LinkState::Online, cx);
            Ok::<_, Error>(())
        });
        match applied {
            Ok(Ok(())) => {}
            Ok(Err(_)) => continue,
            Err(_) => return,
        }
        if let Ok(access) = receive(&mut pipe, &this, &scope, &ticket, cx).await
            && this
                .update(cx, |remote, cx| remote.refused(access, cx))
                .is_err()
        {
            return;
        }
    }
}

async fn receive(
    pipe: &mut Pipe,
    this: &WeakEntity<Remote>,
    scope: &Scope,
    ticket: &Ticket,
    cx: &mut AsyncApp,
) -> Result<Access> {
    let (mut tx, mut interests) = mpsc::channel(0);
    let _interests = cx.update(|cx| {
        cx.observe_global::<Interests>(move |_| {
            let _ = tx.try_send(());
        })
    });
    let mut watches = WatchSet::new();
    let mut seq = 0;
    loop {
        if let Err(error) = within(cx, SILENCE, pipe.send(&seq)).await {
            while let Ok(frame) = pipe.rx.try_recv() {
                if let Ok(Frame {
                    ticket: next,
                    body: Body::Refused(access),
                    ..
                }) = decode(&frame)
                    && next == *ticket
                {
                    return Ok(access);
                }
            }
            return Err(error);
        }
        let frame = loop {
            let first = within(cx, SILENCE, async {
                loop {
                    let want = cx.update(|cx| invalidate::held_watches(scope.id(), cx));
                    if want != watches {
                        pipe.send(&Control::Watch {
                            watches: want.clone(),
                        })
                        .await?;
                        watches = want;
                    }
                    if let Either::Left((frame, _)) = select(pipe.rx.next(), interests.next()).await
                    {
                        return frame.ok_or_else(closed);
                    }
                }
            })
            .await?;
            let frame: Frame = pages::read(first, &mut pipe.rx, cx).await?;
            if frame.ticket != *ticket {
                continue;
            }
            if matches!(frame.body, Body::Refused(_)) {
                break frame;
            }
            if frame.seq <= seq {
                continue;
            }
            if frame.seq != seq + 1 {
                return Err(protocol());
            }
            break frame;
        };
        let Frame {
            body,
            invalidations,
            device_changes,
            ..
        } = frame;
        if let Body::Refused(access) = body {
            return Ok(access);
        }
        seq += 1;
        this.update(cx, |remote, cx| {
            if let Some(devices) = apply(scope, ticket, body, false, cx)? {
                remote.set_devices(Some(devices), cx);
            }
            if let Machine::Host(host) = &scope.id().machine {
                for change in device_changes {
                    devices::announce_remote(host, &ticket.boot, change, cx);
                }
            }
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

pub struct Pairing {
    pub knock: devices::Knock,
    pipe: Pipe,
}

impl Pairing {
    pub async fn wait(mut self) -> Result<()> {
        self.pipe
            .recv::<std::result::Result<(), String>>()
            .await?
            .map_err(Error::Other)
    }
}

pub async fn knock(mut pipe: Pipe, code: String, name: String, cx: &AsyncApp) -> Result<Pairing> {
    within(cx, DIAL, async {
        pipe.send(&Request::Knock {
            version: Version::current(),
            code,
            name,
        })
        .await?;
        let knock = pipe
            .recv::<std::result::Result<devices::Knock, String>>()
            .await?
            .map_err(Error::Other)?;
        Ok(Pairing { knock, pipe })
    })
    .await
}

pub(crate) async fn serve_knock(
    mut pipe: Pipe,
    peer: Option<String>,
    version: Version,
    code: String,
    name: String,
    cx: &AsyncApp,
) -> Result<()> {
    let result = match peer {
        Some(endpoint) if version.compatible() => {
            cx.update(|cx| devices::knock(cx, endpoint, code, name))
                .await
        }
        _ => Err(protocol()),
    };
    let (knock, resolution) = match result {
        Ok(pairing) => pairing,
        Err(error) => {
            return within(
                cx,
                DIAL,
                pipe.send(&Err::<devices::Knock, _>(error.to_string())),
            )
            .await;
        }
    };
    let knock_id = knock.id.clone();
    let result = async {
        within(cx, DIAL, pipe.send(&Ok::<_, String>(knock))).await?;
        match select(resolution, pipe.rx.next()).await {
            Either::Left((result, _)) => {
                within(cx, DIAL, pipe.send(&result.map_err(|_| closed())?)).await
            }
            Either::Right(_) => Err(closed()),
        }
    }
    .await;
    if result.is_err() {
        devices::withdraw_knock(&knock_id, cx).await;
    }
    result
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
    agents: agents::Projection,
    ops: Vec<Op>,
    processes: Vec<RunView>,
    devices: Option<Devices>,
    chats: BTreeMap<String, chat::Snapshot>,
    transcripts: ChatDeltas,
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
    agents: Option<agents::Projection>,
    ops: Option<Vec<Op>>,
    processes: Option<Vec<RunView>>,
    devices: Option<Devices>,
    chats: BTreeMap<String, Option<chat::Snapshot>>,
    transcripts: ChatDeltas,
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
            && self.agents.is_none()
            && self.ops.is_none()
            && self.processes.is_none()
            && self.devices.is_none()
            && self.chats.is_empty()
            && self.transcripts.is_empty()
            && self.councils.is_empty()
            && self.waiting.is_none()
            && self.acceptance.is_none()
            && self.fixes.is_none()
            && self.messages.is_none()
            && !self.history_changed
    }
}

impl Snapshot {
    fn capture(scope: &ScopeId, transcripts: &mut Transcripts, cx: &App) -> Option<Self> {
        let (listing, statuses) = Workspace::get(cx).projection(scope, cx)?;
        let settings = Settings::global(cx).read(cx);
        let snapshot = Self {
            listing,
            statuses,
            settings: (settings.revision()?, (**settings).clone()),
            agents: agents::Projection::capture(cx),
            ops: Activity::global(cx)
                .read(cx)
                .ops_in(scope)
                .cloned()
                .collect(),
            processes: proc::capture(scope, cx),
            devices: devices::snapshot(cx),
            chats: chat::capture(scope, transcripts, cx),
            transcripts: std::mem::take(&mut transcripts.chats),
            councils: council::Projection::capture(scope, cx),
            waiting: waiting::capture(scope, transcripts, cx),
            acceptance: acceptance::capture(scope, cx),
            fixes: fixes::capture(scope, transcripts, cx),
            messages: inbox::capture(scope, transcripts, cx),
            history: cx.try_global::<HistoryRevision>().map_or(0, |h| h.0),
        };
        transcripts.retain_seen();
        Some(snapshot)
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
            transcripts: self.transcripts.clone(),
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
            agents: (before.agents != self.agents).then(|| self.agents.clone()),
            ops: (before.ops != self.ops).then(|| self.ops.clone()),
            processes: (before.processes != self.processes).then(|| self.processes.clone()),
            devices: self
                .devices
                .as_ref()
                .filter(|_| before.devices != self.devices)
                .cloned(),
        }
    }
}

fn apply(
    scope: &Scope,
    ticket: &Ticket,
    body: Body,
    opening: bool,
    cx: &mut App,
) -> Result<Option<Devices>> {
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
                agents: Some(snapshot.agents),
                ops: Some(snapshot.ops),
                processes: Some(snapshot.processes),
                devices: snapshot.devices,
                waiting: Some(snapshot.waiting),
                acceptance: Some(snapshot.acceptance),
                fixes: Some(snapshot.fixes),
                messages: Some(snapshot.messages),
                councils: snapshot.councils.full(),
                history_changed: false,
                transcripts: snapshot.transcripts,
                chats: snapshot
                    .chats
                    .into_iter()
                    .map(|(id, chat)| (id, Some(chat)))
                    .collect(),
            },
            true,
        ),
        Body::Update(patch) => (patch, false),
        Body::Pulse | Body::Refused(_) => return Ok(None),
    };
    if let Some((revision, value)) = patch.settings {
        Settings::project_remote(cx, &id.machine, &ticket.boot, revision, value, opening);
    }
    if let Some(agents) = patch.agents {
        agents.apply(id, cx);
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
    chat::project(id, patch.chats, fresh, cx)?;
    chat::project_items(id, patch.transcripts, cx)?;
    if let Some(messages) = patch.messages {
        inbox::project(id, messages, cx)?;
    }
    if let Some(acceptance) = patch.acceptance {
        acceptance::project(id, acceptance, cx);
    }
    if let Some(fixes) = patch.fixes {
        fixes::project(id, fixes, cx)?;
    }
    if let Some(waiting) = patch.waiting {
        waiting::project(id, waiting, cx)?;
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
    if let Some(processes) = patch.processes {
        proc::project(id, processes, cx);
    }
    Ok(patch.devices)
}

#[derive(Serialize, Deserialize)]
struct Frame {
    ticket: Ticket,
    seq: u64,
    body: Body,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    invalidations: BTreeSet<On>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    device_changes: Vec<devices::Change>,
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
    Refused(Access),
}

struct Subscriber {
    scope: ScopeId,
    peer: Option<String>,
    connection: Connection,
    stop: oneshot::Sender<Access>,
    settings_revision: Option<u64>,
}

type Subscribers = Rc<RefCell<HashMap<u64, Subscriber>>>;
type Tunnels = Rc<RefCell<HashMap<String, HashMap<u64, oneshot::Sender<()>>>>>;

struct Host {
    boot: String,
    next: u64,
    subscribers: Subscribers,
    tunnels: Tunnels,
}

impl Global for Host {}

impl Default for Host {
    fn default() -> Self {
        Self {
            boot: detached_core::backend::random(),
            next: 0,
            subscribers: Subscribers::default(),
            tunnels: Tunnels::default(),
        }
    }
}

/// Resolves when the peer loses access; dropping releases the per-peer tunnel slot.
pub struct TcpAdmission {
    id: u64,
    peer: String,
    tunnels: Tunnels,
    lost: oneshot::Receiver<()>,
}

impl Future for TcpAdmission {
    type Output = ();

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        std::pin::Pin::new(&mut self.lost).poll(cx).map(|_| ())
    }
}

impl Drop for TcpAdmission {
    fn drop(&mut self) {
        let mut tunnels = self.tunnels.borrow_mut();
        if let Some(entries) = tunnels.get_mut(&self.peer) {
            entries.remove(&self.id);
            if entries.is_empty() {
                tunnels.remove(&self.peer);
            }
        }
    }
}

pub fn admit_tcp(cx: &mut App, peer: &str, port: u16) -> Result<TcpAdmission> {
    devices::access(cx, peer)?;
    if port == 0 || detached_core::os::ports::is_own(port) {
        return Err(Error::Other("Port is excluded".into()));
    }
    let host = cx.default_global::<Host>();
    let mut tunnels = host.tunnels.borrow_mut();
    let entries = tunnels.entry(peer.to_owned()).or_default();
    if entries.len() >= MAX_TCP_TUNNELS_PER_PEER {
        return Err(Error::Other("Too many active port tunnels".into()));
    }
    host.next += 1;
    let id = host.next;
    let (stop, lost) = oneshot::channel();
    entries.insert(id, stop);
    Ok(TcpAdmission {
        id,
        peer: peer.to_owned(),
        tunnels: host.tunnels.clone(),
        lost,
    })
}

struct Subscription {
    ticket: Ticket,
    subscribers: Subscribers,
}

impl Subscription {
    fn new(scope: ScopeId, peer: Option<String>, cx: &mut App) -> (Self, Lost) {
        if let Some(peer) = &peer {
            devices::peer_connected(cx, peer);
        }
        let host = cx.default_global::<Host>();
        host.next += 1;
        let ticket = Ticket {
            boot: host.boot.clone(),
            stream: host.next,
        };
        let (connection, stop) = Connection::new(ticket.clone());
        let lost = connection.lost.clone();
        host.subscribers.borrow_mut().insert(
            ticket.stream,
            Subscriber {
                scope,
                peer,
                connection,
                stop,
                settings_revision: None,
            },
        );
        (
            Self {
                ticket,
                subscribers: host.subscribers.clone(),
            },
            lost,
        )
    }

    fn acknowledge_settings(&self, revision: u64, cx: &AsyncApp) {
        let changed = self
            .subscribers
            .borrow_mut()
            .get_mut(&self.ticket.stream)
            .is_some_and(|sub| sub.settings_revision.replace(revision) != Some(revision));
        if changed {
            cx.update(|cx| _ = cx.global_mut::<Host>());
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.subscribers.borrow_mut().remove(&self.ticket.stream);
    }
}

pub fn wait_for_settings(revision: u64, cx: &mut App) -> Task<()> {
    let (mut notify, mut changed) = mpsc::channel(0);
    let observation = cx.observe_global::<Host>(move |_| _ = notify.try_send(()));
    crate::spawn(cx, async move |cx| {
        let _observation = observation;
        let _ = within(cx, SILENCE, async {
            loop {
                let delivered = cx.update(|cx| {
                    cx.try_global::<Host>().is_none_or(|host| {
                        host.subscribers.borrow().values().all(|sub| {
                            sub.peer.is_none() || sub.settings_revision >= Some(revision)
                        })
                    })
                });
                if delivered || changed.next().await.is_none() {
                    return Ok(());
                }
            }
        })
        .await;
    })
}

pub(crate) fn host_connection(
    ticket: &Ticket,
    scope: &ScopeId,
    peer: Option<&str>,
    cx: &App,
) -> Option<Connection> {
    let host = cx.try_global::<Host>()?;
    let entries = host.subscribers.borrow();
    let sub = entries.get(&ticket.stream)?;
    (sub.scope == *scope && sub.connection.ticket == *ticket && sub.peer.as_deref() == peer)
        .then(|| sub.connection.clone())
}

fn disconnect(cx: &App) {
    let Some(host) = cx.try_global::<Host>() else {
        return;
    };
    let mut subscribers = host.subscribers.borrow_mut();
    let refused: Vec<_> = subscribers
        .iter()
        .filter_map(|(id, sub)| Some((*id, devices::access(cx, sub.peer.as_deref()?).err()?)))
        .collect();
    for (id, access) in refused {
        if let Some(sub) = subscribers.remove(&id) {
            let _ = sub.stop.send(access);
        }
    }
    let mut tunnels = host.tunnels.borrow_mut();
    let dropped: Vec<String> = tunnels
        .keys()
        .filter(|peer| devices::access(cx, peer).is_err())
        .cloned()
        .collect();
    for peer in dropped {
        if let Some(entries) = tunnels.remove(&peer) {
            for (_, stop) in entries {
                let _ = stop.send(());
            }
        }
    }
}

pub(crate) fn subscribed(cx: &App) -> HashSet<ScopeId> {
    cx.try_global::<Host>().map_or_else(HashSet::new, |host| {
        host.subscribers
            .borrow()
            .values()
            .map(|sub| sub.scope.clone())
            .collect()
    })
}

pub(crate) async fn subscribe(
    mut pipe: Pipe,
    workspace: String,
    version: Version,
    peer: Option<String>,
    cx: &AsyncApp,
) -> Result<()> {
    let welcome = Welcome::Version(Version::current());
    if !version.compatible() {
        return within(cx, DIAL, pipe.send(&welcome)).await;
    }
    let scope = ScopeId::local(workspace);
    let peer_id = peer.clone();
    let pending = Rc::new(RefCell::new(BTreeSet::<On>::new()));
    let ((sub, lost), mut dirty, watch_client, _watch) = cx.update(|cx| {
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
        let agents = cx.observe(&Agents::global(cx), move |_, _| {
            let _ = signal.borrow_mut().try_send(());
        });
        let signal = tx.clone();
        let ops = cx.observe(&Activity::global(cx), move |_, _| {
            let _ = signal.borrow_mut().try_send(());
        });
        let signal = tx.clone();
        let processes = proc::observe_host(cx, move || {
            let _ = signal.borrow_mut().try_send(());
        });
        let signal = tx.clone();
        let devices = devices::observe(cx, move |_| {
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
        let resources = cx.observe(&Resources::global(cx), move |_, _| {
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
            Subscription::new(scope.clone(), peer, cx),
            dirty,
            watch_client,
            (
                changed, settings, agents, ops, processes, devices, chats, councils, waiting,
                history, acceptance, fixes, messages, resources,
            ),
        )
    });

    let watch = |watches: WatchSet| {
        pending
            .borrow_mut()
            .retain(|on| on.watch().is_none_or(|path| watches.contains(&path)));
        cx.update(|cx| {
            let active = !watches.is_empty();
            invalidate::set_watches(&watch_client, watches, cx);
            if active {
                invalidate::watch(cx);
            }
        });
    };
    let run = async {
        within(cx, DIAL, pipe.send(&welcome)).await?;
        within(cx, DIAL, async {
            while !cx.update(|cx| Workspace::get(cx).loaded_in(&scope) && Settings::ready(cx)) {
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
        let mut transcripts = Transcripts::default();
        let capture = || {
            cx.update(|cx| Snapshot::capture(&scope, &mut transcripts, cx))
                .ok_or_else(protocol)
        };
        feed(&mut pipe, &sub, &mut dirty, &pending, capture, watch, cx).await
    };
    let result = match select(lost, Box::pin(run)).await {
        Either::Left((access, _)) => Err(access),
        Either::Right((result, _)) => Ok(result),
    };
    let result = match result {
        Ok(result) => result,
        Err(access) => {
            if let Some(access) = access {
                let frame = Frame {
                    ticket: sub.ticket.clone(),
                    seq: 0,
                    body: Body::Refused(access),
                    invalidations: BTreeSet::new(),
                    device_changes: Vec::new(),
                };
                if let Ok(bytes) = encode(&frame) {
                    let _ = pipe.tx.try_send(bytes);
                }
            }
            Err(closed())
        }
    };
    cx.update(|cx| {
        drop((sub, watch_client));
        if let Some(peer) = &peer_id {
            devices::peer_disconnected(cx, peer);
        }
        _ = cx.global_mut::<Host>();
    });
    result
}

async fn feed(
    pipe: &mut Pipe,
    sub: &Subscription,
    dirty: &mut mpsc::Receiver<()>,
    pending: &RefCell<BTreeSet<On>>,
    mut capture: impl FnMut() -> Result<Snapshot>,
    watch: impl Fn(WatchSet),
    cx: &AsyncApp,
) -> Result<()> {
    let mut last = capture()?;
    let mut seq = 0;
    let mut body = Body::Snapshot(last.clone());
    let mut device_changes = Vec::new();
    let peer = sub
        .subscribers
        .borrow()
        .get(&sub.ticket.stream)
        .and_then(|s| s.peer.clone());
    loop {
        let frame = Frame {
            ticket: sub.ticket.clone(),
            seq,
            body,
            invalidations: std::mem::take(&mut *pending.borrow_mut()),
            device_changes,
        };
        last.transcripts.clear();
        pages::send(&mut pipe.tx, &frame, cx).await?;
        drop(frame);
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
        sub.acknowledge_settings(last.settings.0, cx);
        seq += 1;
        let device_revision = last.devices.as_ref().map_or(0, |devices| devices.revision);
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
                return Ok(if lagged && patch.transcripts.is_empty() {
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
        device_changes = if matches!(body, Body::Pulse) {
            Vec::new()
        } else {
            cx.update(|cx| devices::changes_after(device_revision, peer.as_deref(), cx))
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
    use crate::calls::serve_local;

    const REPO: &str = "/host/repo";

    #[gpui::test]
    fn relay_changes_wait_for_the_settings_acknowledgement(cx: &mut TestAppContext) {
        let (sub, wait) = cx.update(|cx| {
            let scope = ScopeId::local("workspace".into());
            let (sub, _) = Subscription::new(scope, Some("peer".into()), cx);
            (sub, wait_for_settings(2, cx))
        });
        cx.run_until_parked();
        assert!(!wait.is_ready());
        let app = cx.update(|cx| cx.to_async());
        sub.acknowledge_settings(1, &app);
        cx.run_until_parked();
        assert!(!wait.is_ready());
        sub.acknowledge_settings(2, &app);
        cx.foreground_executor().block_test(wait);
    }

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
                    read_only: false,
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
            agents: agents::Projection::default(),
            ops: Vec::new(),
            processes: Vec::new(),
            devices: None,
            chats: BTreeMap::new(),
            transcripts: BTreeMap::new(),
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
        host.send(&Welcome::Version(Version::current()))
            .await
            .unwrap();
        host.send(&Frame {
            ticket: ticket.clone(),
            seq: 0,
            body: Body::Snapshot(snapshot),
            invalidations: BTreeSet::new(),
            device_changes: Vec::new(),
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
    fn stale_frames_leave_the_mirror_alone_and_a_gap_takes_a_fresh_snapshot(
        cx: &mut TestAppContext,
    ) {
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
            device_changes: Vec::new(),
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
    fn a_silent_link_drops_calls_and_keeps_cached_state_until_the_host_is_down(
        cx: &mut TestAppContext,
    ) {
        let _client = crate::boot(cx);
        let (remote, mut pipes) = mock(cx);
        let foreground = cx.foreground_executor();
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        foreground.block_test(welcome(
            &mut feed,
            &ticket("boot", 1),
            snapshot("last", 1, REPO),
        ));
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
    fn dropping_the_host_closes_its_active_subscription(cx: &mut TestAppContext) {
        let mut host = cx.new_app();
        let _dir = crate::boot(&mut host);
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let (mut reader, writer) = Pipe::pair();
        let server = host.read(|cx| serve_local(cx, writer));
        let foreground = cx.foreground_executor();
        foreground.block_test(async {
            reader
                .send(&Request::Subscribe {
                    workspace,
                    version: Version::current(),
                })
                .await
                .unwrap();
            assert_eq!(
                reader.recv::<Welcome>().await.unwrap(),
                Welcome::Version(Version::current())
            );
            assert!(matches!(
                reader.recv::<Frame>().await.unwrap().body,
                Body::Snapshot(_)
            ));
        });
        drop(host);
        assert!(foreground.block_test(server).is_err());
        assert!(foreground.block_test(reader.recv::<Frame>()).is_err());
    }

    #[gpui::test]
    fn a_different_build_on_the_same_protocol_links_both_ways(cx: &mut TestAppContext) {
        let other = Version {
            build: "0.0.0-other".into(),
            ..Version::current()
        };
        let _client = crate::boot(cx);
        let (remote, mut pipes) = mock(cx);
        let foreground = cx.foreground_executor().clone();
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        foreground.block_test(async {
            assert!(matches!(
                feed.recv().await.unwrap(),
                Request::Subscribe { .. }
            ));
            feed.send(&Welcome::Version(other.clone())).await.unwrap();
            feed.send(&Frame {
                ticket: ticket("boot", 1),
                seq: 0,
                body: Body::Snapshot(snapshot("initial", 1, REPO)),
                invalidations: BTreeSet::new(),
                device_changes: Vec::new(),
            })
            .await
            .unwrap();
            assert_eq!(feed.recv::<u64>().await.unwrap(), 0);
        });
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);

        let mut host = cx.new_app();
        let _dir = crate::boot(&mut host);
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let (mut reader, writer) = Pipe::pair();
        let _server = host.read(|cx| serve_local(cx, writer));
        foreground.block_test(async {
            reader
                .send(&Request::Subscribe {
                    workspace,
                    version: other,
                })
                .await
                .unwrap();
            assert_eq!(
                reader.recv::<Welcome>().await.unwrap(),
                Welcome::Version(Version::current())
            );
            assert!(matches!(
                reader.recv::<Frame>().await.unwrap().body,
                Body::Snapshot(_)
            ));
        });
    }

    #[gpui::test]
    fn a_protocol_mismatch_refuses_calls_even_with_the_same_build(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let (remote, mut pipes) = mock(cx);
        let foreground = cx.foreground_executor();
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        let version = Version {
            protocol: Version::current().protocol - 1,
            ..Version::current()
        };
        foreground.block_test(async {
            assert!(matches!(
                feed.recv().await.unwrap(),
                Request::Subscribe { .. }
            ));
            feed.send(&Welcome::Version(version.clone())).await.unwrap();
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
        assert!(matches!(
            foreground.block_test(cancel),
            WriteOutcome::Refused(_)
        ));
        assert!(matches!(pipes.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    fn device_pipe(
        host: &TestAppContext,
        endpoint: &str,
    ) -> impl Fn() -> std::future::Ready<Result<Pipe>> + Clone + use<> {
        let (tx, mut rx) = mpsc::unbounded();
        let endpoint = endpoint.to_owned();
        host.update(|cx| {
            crate::spawn(cx, async move |cx| {
                while let Some(pipe) = rx.next().await {
                    let endpoint = endpoint.clone();
                    cx.update(|cx| crate::calls::serve(cx, pipe, endpoint))
                        .detach();
                }
            })
            .detach();
        });
        move || {
            let (client, host) = Pipe::pair();
            std::future::ready(
                tx.unbounded_send(host)
                    .map(|_| client)
                    .map_err(|_| closed()),
            )
        }
    }

    fn manage(host: &TestAppContext, command: Command) -> Result<devices::Reply> {
        let task = host.update(|cx| devices::local(cx, command));
        host.foreground_executor().block_test(task)
    }

    fn invite(host: &TestAppContext) -> String {
        let devices::Reply::Invite(invite) = manage(host, Command::Invite).unwrap() else {
            panic!("expected invitation");
        };
        invite.code
    }

    fn join(
        cx: &TestAppContext,
        open: &impl Fn() -> std::future::Ready<Result<Pipe>>,
        code: String,
    ) -> Result<Pairing> {
        let pipe = cx.foreground_executor().block_test(open())?;
        let task =
            cx.update(|cx| cx.spawn(async move |cx| knock(pipe, code, "Laptop".into(), cx).await));
        cx.foreground_executor().block_test(task)
    }

    async fn subscribe_from(mut pipe: Pipe, workspace: &str) -> (Pipe, Welcome) {
        pipe.send(&Request::Subscribe {
            workspace: workspace.into(),
            version: Version::current(),
        })
        .await
        .unwrap();
        let welcome = pipe.recv().await.unwrap();
        (pipe, welcome)
    }

    async fn refused_call(mut pipe: Pipe, workspace: &str, ticket: Option<Ticket>, reason: &str) {
        pipe.send(&Request::Start {
            id: 1,
            workspace: workspace.into(),
            version: Version::current(),
            ticket,
            call: Box::new(crate::calls::Call::Status { repo: REPO.into() }),
            cancelled: false,
        })
        .await
        .unwrap();
        let response: serde_json::Value = pipe.recv().await.unwrap();
        assert!(
            response["reply"]["refused"]
                .as_str()
                .unwrap()
                .contains(reason)
        );
    }

    #[gpui::test]
    fn devices_pair_once_and_the_host_cuts_revoked_and_disabled_links(cx: &mut TestAppContext) {
        let mut host = cx.new_app();
        let _host = crate::boot(&mut host);
        let _client = crate::boot(cx);
        let local = host.read(|cx| Workspace::get(cx).local_id().clone());
        let owner = device_pipe(&host, "owner");
        let joiner = device_pipe(&host, "joiner");
        let stranger = device_pipe(&host, "stranger");
        let foreground = cx.foreground_executor().clone();

        let welcome = |open: &dyn Fn() -> std::future::Ready<Result<Pipe>>| {
            let pipe = foreground.block_test(open()).unwrap();
            foreground
                .block_test(subscribe_from(pipe, &local.workspace))
                .1
        };
        assert_eq!(
            welcome(&owner),
            Welcome::Refused {
                refused: Access::Off
            }
        );
        manage(&host, Command::SetEnabled(true)).unwrap();
        assert_eq!(
            welcome(&owner),
            Welcome::Refused {
                refused: Access::Unknown
            }
        );
        let call = foreground.block_test(stranger()).unwrap();
        foreground.block_test(refused_call(call, &local.workspace, None, "unknown"));

        let code = invite(&host);
        let pairing = join(cx, &owner, code.clone()).unwrap();
        assert_eq!(pairing.knock.endpoint, "owner");
        assert!(join(cx, &stranger, code.clone()).is_err());
        assert_eq!(
            welcome(&owner),
            Welcome::Refused {
                refused: Access::Unknown
            }
        );
        manage(
            &host,
            Command::Approve {
                knock: pairing.knock.id.clone(),
            },
        )
        .unwrap();
        foreground.block_test(pairing.wait()).unwrap();
        assert!(join(cx, &stranger, code).is_err());

        let remote =
            cx.update(|cx| Remote::connect("home".into(), local.workspace.clone(), owner, cx));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let manage_remotely = |app: &TestAppContext, command| {
            foreground.block_test(app.read(|cx| remote.read(cx).manage(command, cx)))
        };
        let WriteOutcome::Confirmed(devices::Reply::Invite(invitation)) =
            manage_remotely(cx, Command::Invite)
        else {
            panic!("paired client could not invite");
        };
        let pairing = join(cx, &joiner, invitation.code).unwrap();
        tick(cx, crate::blocking::FRAME);
        cx.read(|cx| {
            let devices = remote.read(cx).devices().unwrap();
            assert_eq!(
                devices.pending.as_slice(),
                std::slice::from_ref(&pairing.knock)
            );
        });
        assert!(matches!(
            manage_remotely(
                cx,
                Command::Approve {
                    knock: pairing.knock.id.clone()
                }
            ),
            WriteOutcome::Confirmed(devices::Reply::Done)
        ));
        foreground.block_test(pairing.wait()).unwrap();
        tick(cx, crate::blocking::FRAME);
        cx.read(|cx| {
            assert!(
                remote
                    .read(cx)
                    .devices()
                    .unwrap()
                    .paired
                    .contains_key("joiner")
            )
        });

        let chat_id = host.update(|cx| {
            let chat = chat::local(
                local.workspace.clone(),
                detached_core::sessions::MAIN.into(),
                REPO.into(),
                0,
                vec![],
                cx,
            );
            chat.read(cx).id().to_owned()
        });
        let viewer = cx.update(|cx| {
            Remote::connect("viewer".into(), local.workspace.clone(), joiner.clone(), cx)
        });
        crate::wait_until(cx, |cx| viewer.read(cx).state() == &LinkState::Online);
        let viewed = cx.read(|cx| viewer.read(cx).scope().id().clone());
        assert!(cx.read(|cx| Settings::in_scope(cx, &viewed).is_some()));
        assert!(cx.read(|cx| chat::by_id(&viewed, &chat_id, cx).is_some()));
        crate::wait_until(cx, |cx| {
            chat::by_id(remote.read(cx).scope().id(), &chat_id, cx).is_some()
        });

        let pipe = foreground.block_test(joiner()).unwrap();
        let (mut stalled, welcome) = foreground.block_test(subscribe_from(pipe, &local.workspace));
        assert_eq!(welcome, Welcome::Version(Version::current()));
        let first: Frame = foreground.block_test(stalled.recv()).unwrap();
        let joined_ticket = first.ticket;
        let connection = host
            .read(|cx| host_connection(&joined_ticket, &local, Some("joiner"), cx))
            .unwrap();
        for endpoint in ["stranger", "owner"] {
            assert!(
                host.read(|cx| host_connection(&joined_ticket, &local, Some(endpoint), cx))
                    .is_none()
            );
        }
        let owner_ticket = cx.read(|cx| remote.read(cx).scope().stamp().flatten().unwrap());
        let stolen = foreground.block_test(joiner()).unwrap();
        foreground.block_test(refused_call(
            stolen,
            &local.workspace,
            Some(owner_ticket.clone()),
            "subscription",
        ));

        assert!(matches!(
            manage_remotely(
                cx,
                Command::Revoke {
                    endpoint: "joiner".into()
                }
            ),
            WriteOutcome::Confirmed(devices::Reply::Done)
        ));
        assert_eq!(
            foreground.block_test(connection.lost),
            Some(Access::Revoked)
        );
        let last: Frame = foreground.block_test(stalled.recv()).unwrap();
        assert!(matches!(last.body, Body::Refused(Access::Revoked)));
        assert!(foreground.block_test(stalled.recv::<Frame>()).is_err());
        assert!(
            host.read(|cx| host_connection(&joined_ticket, &local, Some("joiner"), cx))
                .is_none()
        );
        let pipe = foreground.block_test(joiner()).unwrap();
        let (mut stale_relay, welcome) =
            foreground.block_test(subscribe_from(pipe, &local.workspace));
        assert_eq!(
            welcome,
            Welcome::Refused {
                refused: Access::Revoked
            }
        );
        assert!(foreground.block_test(stale_relay.recv::<Frame>()).is_err());
        let stale = foreground.block_test(joiner()).unwrap();
        foreground.block_test(refused_call(
            stale,
            &local.workspace,
            Some(joined_ticket),
            "revoked",
        ));
        tick(cx, crate::blocking::FRAME);
        cx.read(|cx| {
            assert_eq!(
                viewer.read(cx).state(),
                &LinkState::Refused(Access::Revoked)
            );
            assert!(Settings::in_scope(cx, &viewed).is_none());
            assert!(Workspace::get(cx).projection(&viewed, cx).is_none());
            assert!(Activity::global(cx).read(cx).host_ops(&viewed).is_none());
            assert!(chat::by_id(&viewed, &chat_id, cx).is_none());
            assert!(chat::by_id(remote.read(cx).scope().id(), &chat_id, cx).is_some());
        });
        cx.read(|cx| {
            assert!(
                !remote
                    .read(cx)
                    .devices()
                    .unwrap()
                    .paired
                    .contains_key("joiner")
            )
        });

        let connection = host
            .read(|cx| host_connection(&owner_ticket, &local, Some("owner"), cx))
            .unwrap();
        assert!(matches!(
            manage_remotely(cx, Command::SetEnabled(false)),
            WriteOutcome::Confirmed(devices::Reply::Done)
        ));
        assert_eq!(foreground.block_test(connection.lost), Some(Access::Off));
        cx.run_until_parked();
        cx.read(|cx| {
            let remote = remote.read(cx);
            assert_eq!(remote.state(), &LinkState::Refused(Access::Off));
            assert!(remote.scope().stamp().is_none());
        });

        let core = host.read(|cx| crate::core(cx).clone());
        let mut restarted = cx.new_app();
        restarted.update(|cx| crate::init(core, cx));
        crate::wait_until(&mut restarted, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });
        let devices::Reply::List(devices) = manage(&restarted, Command::List).unwrap() else {
            panic!("expected device roster");
        };
        assert!(!devices.enabled);
        assert!(devices.paired.contains_key("owner"));
        assert_eq!(
            restarted.read(|cx| devices::access(cx, "joiner")),
            Err(Access::Revoked)
        );
    }

    #[gpui::test]
    fn expired_and_denied_knocks_cannot_be_approved(cx: &mut TestAppContext) {
        let _host = crate::boot(cx);
        let open = device_pipe(cx, "laptop");
        let foreground = cx.foreground_executor();
        manage(cx, Command::SetEnabled(true)).unwrap();
        let unused = invite(cx);
        let pending = join(cx, &open, invite(cx)).unwrap();
        let old = pending.knock.id.clone();
        tick(cx, Duration::from_secs(300));
        assert!(join(cx, &open, unused).is_err());
        assert!(foreground.block_test(pending.wait()).is_err());
        assert!(manage(cx, Command::Approve { knock: old.clone() }).is_err());

        let code = invite(cx);
        let pending = join(cx, &open, code.clone()).unwrap();
        let denied = pending.knock.id.clone();
        manage(
            cx,
            Command::Deny {
                knock: denied.clone(),
            },
        )
        .unwrap();
        assert!(foreground.block_test(pending.wait()).is_err());
        assert!(join(cx, &open, code).is_err());
        let fresh = join(cx, &open, invite(cx)).unwrap();
        assert!(manage(cx, Command::Approve { knock: denied }).is_err());
        assert!(manage(cx, Command::Approve { knock: old }).is_err());
        manage(
            cx,
            Command::Approve {
                knock: fresh.knock.id.clone(),
            },
        )
        .unwrap();
        foreground.block_test(fresh.wait()).unwrap();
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
        let _server = host.update(|cx| serve_local(cx, writer));
        let foreground = cx.foreground_executor();
        let first = foreground.block_test(async {
            reader
                .send(&Request::Subscribe {
                    workspace: local.workspace.clone(),
                    version: Version::current(),
                })
                .await
                .unwrap();
            assert_eq!(
                reader.recv::<Welcome>().await.unwrap(),
                Welcome::Version(Version::current())
            );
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
        assert!(matches!(
            reader.rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        foreground.block_test(reader.send(&0u64)).unwrap();
        tick(cx, crate::blocking::FRAME);
        let frame = foreground.block_test(reader.recv()).unwrap();
        assert!(
            matches!(frame, Frame { ticket, seq: 1, body: Body::Snapshot(snapshot), .. }
            if ticket == first && snapshot.statuses.get(&path) == Some(&Err("63".into())))
        );
        assert!(matches!(
            reader.rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }

    #[gpui::test]
    fn retry_wakes_a_down_remote_and_resets_attempts_on_reconnect(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let (remote, mut pipes) = mock(cx);
        let scope = cx.read(|cx| remote.read(cx).scope().id().clone());
        cx.read(|cx| {
            assert_eq!(Remote::get(&scope, cx), Some(remote.clone()));
            assert!(Remote::all(cx).contains(&remote));
        });
        let foreground = cx.foreground_executor();
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        foreground.block_test(welcome(
            &mut feed,
            &ticket("boot", 1),
            snapshot("v1", 1, REPO),
        ));
        cx.read(|cx| assert_eq!(remote.read(cx).attempt(), 0));

        tick(cx, SILENCE);
        tick(cx, DOWN_AFTER - SILENCE);
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Down));

        while pipes.try_recv().is_ok() {}
        cx.read(|cx| remote.read(cx).retry());
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting);
            assert!(remote.read(cx).attempt() >= 1);
        });
        let mut fresh = foreground.block_test(pipes.next()).unwrap();
        foreground.block_test(welcome(
            &mut fresh,
            &ticket("boot", 2),
            snapshot("v2", 2, REPO),
        ));
        cx.read(|cx| {
            assert_eq!(remote.read(cx).state(), &LinkState::Online);
            assert_eq!(remote.read(cx).attempt(), 0);
        });
    }

    #[gpui::test]
    fn admit_tcp_checks_access_own_ports_cap_and_revoke_fires_lost(cx: &mut TestAppContext) {
        let _host = crate::boot(cx);
        let foreground = cx.foreground_executor();
        let pair = |endpoint: &str| {
            let open = device_pipe(cx, endpoint);
            let code = invite(cx);
            let pairing = join(cx, &open, code).unwrap();
            manage(
                cx,
                Command::Approve {
                    knock: pairing.knock.id.clone(),
                },
            )
            .unwrap();
            foreground.block_test(pairing.wait()).unwrap();
        };

        assert!(cx.update(|cx| admit_tcp(cx, "owner", 8080)).is_err());
        manage(cx, Command::SetEnabled(true)).unwrap();
        assert!(cx.update(|cx| admit_tcp(cx, "stranger", 8080)).is_err());

        pair("owner");
        pair("joiner");

        assert!(cx.update(|cx| admit_tcp(cx, "joiner", 0)).is_err());
        {
            let _own = detached_core::os::ports::register_own(43210);
            assert!(cx.update(|cx| admit_tcp(cx, "joiner", 43210)).is_err());
        }
        assert!(cx.update(|cx| admit_tcp(cx, "joiner", 43210)).is_ok());

        let mut capped: Vec<_> = (0..MAX_TCP_TUNNELS_PER_PEER)
            .map(|_| cx.update(|cx| admit_tcp(cx, "joiner", 8080)).unwrap())
            .collect();
        assert!(cx.update(|cx| admit_tcp(cx, "joiner", 8080)).is_err());
        capped.pop();
        let extra = cx.update(|cx| admit_tcp(cx, "joiner", 8080)).unwrap();
        drop(extra);
        drop(capped);

        let lost_a = cx.update(|cx| admit_tcp(cx, "joiner", 8080)).unwrap();
        let lost_b = cx.update(|cx| admit_tcp(cx, "joiner", 8081)).unwrap();
        let mut owner_lost = cx.update(|cx| admit_tcp(cx, "owner", 8080)).unwrap();

        manage(
            cx,
            Command::Revoke {
                endpoint: "joiner".into(),
            },
        )
        .unwrap();
        foreground.block_test(lost_a);
        foreground.block_test(lost_b);
        assert!(cx.update(|cx| admit_tcp(cx, "joiner", 8080)).is_err());
        assert!((&mut owner_lost).now_or_never().is_none());

        manage(cx, Command::SetEnabled(false)).unwrap();
        foreground.block_test(owner_lost);
        assert!(cx.update(|cx| admit_tcp(cx, "owner", 8080)).is_err());
    }

    #[gpui::test]
    fn dropping_app_during_manage_resolves_to_unknown(cx: &mut TestAppContext) {
        let mut host = cx.new_app();
        let _host_dir = crate::boot(&mut host);
        let mut client = cx.new_app();
        let _client_dir = crate::boot(&mut client);
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let (tx, mut pipes) = mpsc::unbounded();
        let remote = client.update(|cx| {
            Remote::connect(
                "host".into(),
                workspace,
                move || {
                    let (c, h) = Pipe::pair();
                    tx.unbounded_send(h).unwrap();
                    std::future::ready(Ok(c))
                },
                cx,
            )
        });
        let foreground = cx.foreground_executor();
        let pipe = foreground.block_test(pipes.next()).unwrap();
        let _feed = host.update(|cx| crate::calls::serve_local(cx, pipe));
        client.run_until_parked();
        let task = client.read(|cx| remote.read(cx).manage(Command::Invite, cx));
        client.run_until_parked();
        drop(remote);
        drop(client);
        assert!(matches!(foreground.block_test(task), WriteOutcome::Unknown));
    }

    #[gpui::test]
    fn down_host_backs_off_dials_and_resets_on_retry_and_online(cx: &mut TestAppContext) {
        use std::cell::Cell;

        let _client = crate::boot(cx);
        let dials = Rc::new(Cell::new(0usize));
        let online = Rc::new(Cell::new(false));
        let (tx, mut pipes) = mpsc::unbounded();
        let remote = {
            let dials = dials.clone();
            let online = online.clone();
            cx.update(|cx| {
                Remote::connect(
                    "home".into(),
                    "workspace".into(),
                    move || {
                        dials.set(dials.get() + 1);
                        if online.get() {
                            let (c, h) = Pipe::pair();
                            tx.unbounded_send(h).unwrap();
                            std::future::ready(Ok(c))
                        } else {
                            std::future::ready(Err(Error::Other("offline".into())))
                        }
                    },
                    cx,
                )
            })
        };

        // Reach Down after DOWN_AFTER of 1s retries.
        for _ in 0..30 {
            tick(cx, RETRY);
        }
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Down));

        // While Down: 1s, 2s, 4s, 8s, 16s, 30s, 30s.
        let eps = Duration::from_millis(10);
        for secs in [1, 2, 4, 8, 16, 30, 30] {
            dials.set(0);
            tick(cx, Duration::from_secs(secs) - eps);
            assert_eq!(dials.get(), 0, "dialed early during {secs}s backoff");
            tick(cx, eps);
            assert_eq!(dials.get(), 1, "expected dial at {secs}s backoff");
        }

        // Manual Retry wakes immediately and resets backoff back to 1s.
        dials.set(0);
        tick(cx, RETRY);
        assert_eq!(dials.get(), 0);
        cx.read(|cx| remote.read(cx).retry());
        cx.run_until_parked();
        assert_eq!(dials.get(), 1);
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Connecting));

        for _ in 0..30 {
            tick(cx, RETRY);
        }
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Down));
        for secs in [1, 2] {
            dials.set(0);
            tick(cx, Duration::from_secs(secs) - eps);
            assert_eq!(dials.get(), 0, "after retry: dialed early at {secs}s");
            tick(cx, eps);
            assert_eq!(dials.get(), 1, "after retry: expected dial at {secs}s");
        }

        // Coming Online resets backoff back to 1s on the next outage.
        online.set(true);
        tick(cx, Duration::from_secs(4));
        let foreground = cx.foreground_executor();
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        foreground.block_test(welcome(
            &mut feed,
            &ticket("boot", 1),
            snapshot("up", 1, REPO),
        ));
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Online));

        online.set(false);
        drop(feed);
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting));
        for _ in 0..30 {
            tick(cx, RETRY);
        }
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Down));
        dials.set(0);
        tick(cx, RETRY - eps);
        assert_eq!(dials.get(), 0);
        tick(cx, eps);
        assert_eq!(dials.get(), 1);
    }
}
