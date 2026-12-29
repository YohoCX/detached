use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

use detached_core::error::{Error, Result};
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, select};
use futures::{StreamExt, pin_mut};
use gpui::{App, AsyncApp, Entity, Global, Task};

use crate::activity::Activity;
use crate::agents::Agents;
use crate::calls::{Pipe, ScopeId, closed, encode, pages, transfer_timeout};
use crate::chat;
use crate::council::fixes;
use crate::council::live::Councils;
use crate::inbox::Messages;
use crate::invalidate::{self, WatchSet};
use crate::proc;
use crate::pty::Shells;
use crate::resource::On;
use crate::session::{HistoryRevision, Transcripts, resources::Resources};
use crate::settings::Settings;
use crate::usage::Recorded;
use crate::waiting::Waiting;
use crate::workset::acceptance;
use crate::workspace::{ProjectionChanged, Workspace};

use super::devices::{self, Access};
use super::projection::{Body, Control, Frame, Snapshot};
use super::{Connection, DIAL, Lost, SILENCE, Ticket, Version, Welcome, protocol, within};

const HEARTBEAT: Duration = Duration::from_secs(3);
const GONE_LEVEL: u32 = 3;
pub(super) const MAX_TCP_TUNNELS_PER_PEER: usize = 256;

fn send_refused(pipe: &mut Pipe, ticket: &Ticket, access: Access) {
    let frame = Frame {
        ticket: ticket.clone(),
        seq: 0,
        body: Body::Refused(access),
        invalidations: BTreeSet::new(),
        device_changes: Vec::new(),
    };
    if let Ok(bytes) = encode(&frame) {
        let _ = pipe.tx.try_send(bytes);
    }
}

fn workspace_exists(workspace: &str, cx: &App) -> bool {
    let all = &Settings::get(cx).workspaces;
    if workspace.is_empty() {
        return all.is_empty();
    }
    all.iter().any(|w| w.id == workspace)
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

pub(super) struct Subscription {
    ticket: Ticket,
    subscribers: Subscribers,
}

impl Subscription {
    pub(super) fn new(
        scope: ScopeId,
        peer: Option<String>,
        version: Version,
        cx: &mut App,
    ) -> (Self, Lost) {
        if let Some(peer) = &peer {
            devices::peer_connected(cx, peer);
        }
        let host = cx.default_global::<Host>();
        host.next += 1;
        let ticket = Ticket {
            boot: host.boot.clone(),
            stream: host.next,
        };
        let (connection, stop) = Connection::new(ticket.clone(), version);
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

    pub(super) fn acknowledge_settings(&self, revision: u64, cx: &AsyncApp) {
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

pub(super) fn disconnect(cx: &App) {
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

/// Whether someone older reads what this machine sends.
pub(crate) fn feeds_older(cx: &App) -> bool {
    cx.try_global::<Host>().is_some_and(|host| {
        let subscribers = host.subscribers.borrow();
        let mut versions = subscribers.values().map(|sub| &sub.connection.version);
        versions.any(|version| version.level < 1)
    })
}

/// Rings on whatever a snapshot of `scope` holds; `moved` tells that it was the listing or a status.
fn observe(
    scope: &ScopeId,
    moved: Rc<Cell<bool>>,
    other: Rc<Cell<bool>>,
    pending: Rc<RefCell<BTreeSet<On>>>,
    cx: &mut App,
) -> (mpsc::Receiver<()>, Entity<()>, Vec<gpui::Subscription>) {
    let (tx, dirty) = mpsc::channel(0);
    let tx = Rc::new(RefCell::new(tx));
    let ring = move || _ = tx.borrow_mut().try_send(());
    let on = || {
        let (other, ring) = (other.clone(), ring.clone());
        move || {
            other.set(true);
            ring();
        }
    };
    let (listing, listing_other, id) = (ring.clone(), other.clone(), scope.clone());
    let (settings, agents, ops, devices) = (ring.clone(), on(), on(), on());
    let (councils, waiting, history, recorded) = (on(), on(), on(), on());
    let (resources, runs, fixes, messages) = (on(), on(), on(), on());
    let shells = on();
    let observed = vec![
        cx.subscribe(
            &Workspace::sources(cx),
            move |_, event: &ProjectionChanged, _| {
                let (ProjectionChanged::Listing(at) | ProjectionChanged::Status(at)) = event;
                if at == &id {
                    moved.set(true);
                    if matches!(event, ProjectionChanged::Listing(_)) {
                        listing_other.set(true);
                    }
                    listing();
                }
            },
        ),
        cx.observe(&Settings::global(cx), move |_, _| settings()),
        cx.observe(&Agents::global(cx), move |_, _| agents()),
        cx.observe(&Activity::global(cx), move |_, _| ops()),
        proc::observe_host(cx, on()),
        devices::observe(cx, move |_| devices()),
        chat::observe_host(cx, ring.clone()),
        cx.observe_global::<Councils>(move |_| councils()),
        cx.observe(&Waiting::global(cx), move |_, _| waiting()),
        cx.observe_global::<HistoryRevision>(move |_| history()),
        cx.observe_global::<Recorded>(move |_| recorded()),
        cx.observe(&Resources::global(cx), move |_, _| resources()),
        cx.observe_global::<acceptance::Runs>(move |_| runs()),
        cx.observe_global::<fixes::Fixes>(move |_| fixes()),
        cx.observe(&Messages::global(cx), move |_, _| messages()),
        cx.observe_global::<Shells>(move |_| shells()),
    ];
    let emit = move |on| {
        if pending.borrow_mut().insert(on) {
            ring();
        }
    };
    let watch = invalidate::watch_client(scope.clone(), emit, cx);
    (dirty, watch, observed)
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
    let knows_gone = version.level >= GONE_LEVEL;
    let peer_id = peer.clone();
    let moved = Rc::new(Cell::new(true));
    let other = Rc::new(Cell::new(true));
    let pending = Rc::new(RefCell::new(BTreeSet::<On>::new()));
    let ((sub, lost), (mut dirty, watch_client, _observed)) = cx.update(|cx| {
        let sub = Subscription::new(scope.clone(), peer, version, cx);
        crate::session::resources::watch(cx);
        (
            sub,
            observe(&scope, moved.clone(), other.clone(), pending.clone(), cx),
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
        within(cx, DIAL, async {
            while !cx.update(|cx| {
                crate::settings::refresh(cx);
                Settings::global(cx).read(cx).revision() == Some(crate::core(cx).revision())
            }) {
                dirty.next().await.ok_or_else(closed)?;
            }
            Ok(())
        })
        .await?;
        if knows_gone && !cx.update(|cx| workspace_exists(&scope.workspace, cx)) {
            let reply = Welcome::Refused {
                refused: Access::Gone,
            };
            return within(cx, DIAL, pipe.send(&reply)).await;
        }
        within(cx, DIAL, pipe.send(&welcome)).await?;
        within(cx, DIAL, async {
            Settings::when_ready(cx).await;
            let _ = devices::ready(cx).await;
            while !cx.update(|cx| Workspace::get(cx).loaded_in(&scope)) {
                dirty.next().await.ok_or_else(closed)?;
            }
            Ok(())
        })
        .await?;
        cx.update(|cx| {
            let workspace = Workspace::get(cx);
            if Workspace::all(cx).all(|w| w.local_id() != &scope) {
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
        let capture = |last: Option<&Snapshot>| {
            let (moved, other) = (moved.take(), other.take());
            cx.update(|cx| Snapshot::capture(&scope, &mut transcripts, last, moved, other, cx))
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
                send_refused(&mut pipe, &sub.ticket, access);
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
    mut capture: impl FnMut(Option<&Snapshot>) -> Result<Snapshot>,
    watch: impl Fn(WatchSet),
    cx: &AsyncApp,
) -> Result<()> {
    let mut last = capture(None)?;
    let mut seq = 0;
    let mut body = Body::Snapshot(Box::new(last.clone()));
    let mut device_changes = Vec::new();
    let (peer, workspace, mail, knows_gone) = (sub.subscribers.borrow())
        .get(&sub.ticket.stream)
        .map_or((None, String::new(), false, false), |s| {
            (
                s.peer.clone(),
                s.scope.workspace.clone(),
                s.connection.version.level >= 1,
                s.connection.version.level >= GONE_LEVEL,
            )
        });
    loop {
        let frame = Frame {
            ticket: sub.ticket.clone(),
            seq,
            body,
            invalidations: std::mem::take(&mut *pending.borrow_mut()),
            device_changes,
        };
        last.transcripts.clear();
        let bytes = pages::send(&mut pipe.tx, frame, cx).await?;
        within(cx, transfer_timeout(SILENCE, bytes), async {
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
        let device_revision = last
            .rest
            .devices
            .as_ref()
            .map_or(0, |devices| devices.revision);
        let pulse_at = cx.background_executor().now() + HEARTBEAT;
        let gone = || {
            knows_gone && !workspace.is_empty() && !cx.update(|cx| workspace_exists(&workspace, cx))
        };
        let next = async {
            loop {
                let lagged = dirty.try_recv().is_ok();
                let remaining = pulse_at.saturating_duration_since(cx.background_executor().now());
                let timer = cx.background_executor().timer(remaining);
                if !lagged && matches!(select(dirty.next(), timer).await, Either::Right(_)) {
                    return Ok::<_, Error>(Body::Pulse);
                }
                if gone() {
                    return Ok(Body::Refused(Access::Gone));
                }
                cx.background_executor().timer(crate::blocking::FRAME).await;
                if gone() {
                    return Ok(Body::Refused(Access::Gone));
                }
                let current = capture(Some(&last))?;
                let patch = current.patch(&last, mail);
                if patch.is_empty() {
                    if !pending.borrow().is_empty() || cx.background_executor().now() >= pulse_at {
                        return Ok(Body::Pulse);
                    }
                    continue;
                }
                last = current;
                return Ok(Body::Update(Box::new(patch)));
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
        if let Body::Refused(access) = body {
            send_refused(pipe, &sub.ticket, access);
            return Err(closed());
        }
        device_changes = if matches!(body, Body::Pulse) {
            Vec::new()
        } else {
            cx.update(|cx| devices::changes_after(device_revision, peer.as_deref(), cx))
        };
    }
}
