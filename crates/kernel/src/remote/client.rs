use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::time::{Duration, Instant};

use detached_core::error::{Error, Result};
use futures::channel::mpsc;
use futures::future::{Either, select};
use futures::{StreamExt, pin_mut};
use gpui::{App, AppContext, AsyncApp, Context, Entity, Global, Task, WeakEntity};

use crate::activity::Activity;
use crate::agents::Agents;
use crate::calls::{Machine, Pipe, Request, Scope, ScopeId, WriteOutcome, closed, decode, pages};
use crate::chat;
use crate::council::fixes;
use crate::council::live as council;
use crate::inbox;
use crate::invalidate::{self, Interests, WatchSet};
use crate::proc;
use crate::pty;
use crate::resource::{self, Input, On};
use crate::settings::Settings;
use crate::waiting;
use crate::workset::acceptance;
use crate::workspace::Workspace;

use super::devices::{self, Access, Command, Devices};
use super::projection::{Body, Control, Frame, apply};
use super::story::Story;
use super::{
    Connection, DIAL, Gate, LinkState, SILENCE, Ticket, Version, Welcome, protocol, within,
};

pub(super) const DOWN_AFTER: Duration = Duration::from_secs(30);
pub(super) const RETRY: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
const INCOMPATIBLE_RETRY: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
struct Remotes(HashMap<ScopeId, WeakEntity<Remote>>);

impl Global for Remotes {}

pub struct Remote {
    scope: Scope,
    gate: Gate,
    state: LinkState,
    last_seen: Option<Instant>,
    last_error: Option<String>,
    attempt: u32,
    devices: Option<Devices>,
    repaired: usize,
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
                last_error: None,
                attempt: 0,
                devices: None,
                repaired: 0,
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

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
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

    /// How many times a device it knew was paired with it anew.
    pub fn repaired(&self) -> usize {
        self.repaired
    }

    pub fn snapshot_gen(&self) -> u64 {
        self.snapshot_gen
    }

    pub fn manage(&self, command: Command, cx: &App) -> Task<WriteOutcome<devices::Reply>> {
        if self.gate.borrow().is_none() {
            return Task::ready(WriteOutcome::Refused(self.scope.away()));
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

    fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        if self.last_error != error {
            self.last_error = error;
            cx.notify();
        }
    }

    fn resuming(&mut self, cx: &mut Context<Self>) {
        let state = if self.last_seen.is_some() {
            LinkState::Reconnecting
        } else {
            LinkState::Connecting
        };
        self.attempt = self.attempt.saturating_add(1);
        cx.notify();
        self.set_state(state, cx);
    }

    fn refused(&mut self, access: Access, cx: &mut Context<Self>) {
        if let Some((_, stop)) = self.gate.borrow_mut().take() {
            let _ = stop.send(access);
        }
        self.last_error = None;
        self.set_devices(None, cx);
        let state = LinkState::Refused(access);
        if self.state != state {
            if access == Access::Revoked {
                Settings::clear_remote(cx, &self.scope.id().machine);
                Self::forget(self.scope.id(), cx);
            } else if access == Access::Gone {
                Self::forget(self.scope.id(), cx);
            }
        }
        self.set_state(state, cx);
    }

    /// Drops what is mirrored from a workspace.
    pub fn forget(id: &ScopeId, cx: &mut App) {
        Workspace::global(cx).update(cx, |workspace, cx| workspace.clear_projection(id, cx));
        Agents::clear(id, cx);
        Activity::global(cx).update(cx, |activity, cx| activity.clear_host_ops(id, cx));
        proc::project(id, Vec::new(), cx);
        let _ = chat::project(id, BTreeMap::new(), true, cx);
        council::Patch::default().apply(id, true, cx);
        let _ = fixes::project(id, Vec::new(), cx);
        acceptance::project(id, BTreeMap::new(), cx);
        let _ = inbox::project(id, inbox::View::default(), cx);
        pty::clear_scope(id, cx);
        waiting::clear_scope(id, cx);
        resource::input(cx, Input::Revoked(id));
    }

    fn set_state(&mut self, state: LinkState, cx: &mut Context<Self>) {
        if self.state != state {
            if state == LinkState::Online {
                let away = self.scope.away().to_string();
                Activity::global(cx).update(cx, |a, cx| a.no_longer(&away, cx));
            } else if let Some(devices) = &mut self.devices {
                devices.online.clear();
            }
            self.state = state;
            cx.notify();
            let scope = self.scope.id().clone();
            cx.defer(move |cx| Workspace::redraw(cx, |w| w.scope_in(&scope).is_some()));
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
    let (mut down_base, mut retry, mut backoff) = (None, false, RETRY);
    let mut story = Story::new(scope.clone(), started);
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
                (down_base, down_at, backoff) = (Some(now), now + DOWN_AFTER, RETRY);
                if this.update(cx, Remote::resuming).is_err() {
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
        let greeted = greet(&scope, &client, deadline, cx).await;
        let (mut pipe, welcome, snapshot) = match greeted {
            Ok(greeted) => greeted,
            Err(error) => {
                record_error(&this, &mut story, &error, cx);
                continue;
            }
        };
        let (version, ticket, snapshot) = match (welcome, snapshot) {
            (
                Welcome::Version(host),
                Some(Frame {
                    ticket,
                    seq: 0,
                    body: snapshot @ Body::Snapshot(_),
                    ..
                }),
            ) => (host, ticket, snapshot),
            (
                _,
                Some(Frame {
                    body: Body::Refused(access),
                    ..
                }),
            )
            | (Welcome::Refused { refused: access }, _) => {
                match on_refused(access, pipe, &this, &mut story, &mut retries, cx).await {
                    None => return,
                    Some(Some(at)) => (down_base, retry, backoff) = (Some(at), false, RETRY),
                    Some(None) => {}
                }
                continue;
            }
            (Welcome::Version(host), None) => {
                drop(pipe);
                story.failed(
                    &Error::Other("its Detached is of another version".into()),
                    cx,
                );
                while retries.try_recv().is_ok() {}
                if this
                    .update(cx, |remote, cx| {
                        remote.last_error = None;
                        remote.set_state(LinkState::Incompatible { client, host }, cx);
                    })
                    .is_err()
                {
                    return;
                }
                if !wait_retry(INCOMPATIBLE_RETRY, &mut retries, cx).await {
                    return;
                }
                (down_base, retry, backoff) = (Some(cx.background_executor().now()), false, RETRY);
                continue;
            }
            _ => {
                record_error(&this, &mut story, &protocol(), cx);
                continue;
            }
        };
        (down_base, backoff) = (None, RETRY);
        let applied = this.update(cx, |remote, cx| {
            let devices = apply(&scope, &ticket, snapshot, true, cx)?;
            remote.snapshot_gen = remote.snapshot_gen.saturating_add(1);
            remote.set_devices(devices, cx);
            *remote.gate.borrow_mut() = Some(Connection::new(ticket.clone(), version));
            resource::input(cx, Input::Reconnected(&scope));
            remote.attempt = 0;
            remote.last_error = None;
            remote.last_seen = Some(cx.background_executor().now());
            remote.set_state(LinkState::Online, cx);
            Ok::<_, Error>(())
        });
        match applied {
            Ok(Ok(())) => story.connected(cx),
            Ok(Err(error)) => {
                record_error(&this, &mut story, &error, cx);
                continue;
            }
            Err(_) => return,
        }
        match receive(&mut pipe, &this, &scope, &ticket, cx).await {
            Ok(access) => {
                match on_refused(access, pipe, &this, &mut story, &mut retries, cx).await {
                    None => return,
                    Some(Some(at)) => (down_base, retry, backoff) = (Some(at), false, RETRY),
                    Some(None) => {}
                }
            }
            Err(error) => record_error(&this, &mut story, &error, cx),
        }
    }
}

fn record_error(this: &WeakEntity<Remote>, story: &mut Story, error: &Error, cx: &mut AsyncApp) {
    story.failed(error, cx);
    let msg = error.to_string();
    let _ = this.update(cx, |remote, cx| remote.set_error(Some(msg), cx));
}

/// Waits for `delay` or a manual retry; returns false when the remote is dropped.
async fn wait_retry(delay: Duration, retries: &mut mpsc::Receiver<()>, cx: &AsyncApp) -> bool {
    let timer = cx.background_executor().timer(delay);
    let wake = retries.next();
    pin_mut!(timer, wake);
    !matches!(select(timer, wake).await, Either::Right((None, _)))
}

/// Applies `access` and parks until manual retry for terminal refusals.
async fn on_refused(
    access: Access,
    pipe: Pipe,
    this: &WeakEntity<Remote>,
    story: &mut Story,
    retries: &mut mpsc::Receiver<()>,
    cx: &mut AsyncApp,
) -> Option<Option<Instant>> {
    drop(pipe);
    story.failed(&access.into(), cx);
    let park = matches!(access, Access::Revoked | Access::Gone);
    if park {
        while retries.try_recv().is_ok() {}
    }
    this.update(cx, |r, cx| r.refused(access, cx)).ok()?;
    if park {
        retries.next().await?;
        this.update(cx, Remote::resuming).ok()?;
        return Some(Some(cx.background_executor().now()));
    }
    Some(None)
}

/// Asks for the workspace: the host's answer, and the first frame where the two understand each other.
async fn greet(
    scope: &Scope,
    client: &Version,
    deadline: Duration,
    cx: &mut AsyncApp,
) -> Result<(Pipe, Welcome, Option<Frame>)> {
    let (mut pipe, welcome) = within(cx, deadline, async {
        let mut pipe = scope.open().await?;
        pipe.send(&Request::Subscribe {
            workspace: scope.id().workspace.clone(),
            version: client.clone(),
        })
        .await?;
        let welcome: Welcome = pipe.recv().await?;
        Ok((pipe, welcome))
    })
    .await?;
    let first = match &welcome {
        Welcome::Version(host) if host.compatible() => {
            let first = within(cx, SILENCE, async {
                pipe.rx.next().await.ok_or_else(closed)
            })
            .await?;
            Some(pages::read(first, &mut pipe.rx, cx).await?)
        }
        _ => None,
    };
    Ok((pipe, welcome, first))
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
            let repaired = device_changes.iter().filter(|c| c.repaired).count();
            if repaired > 0 {
                remote.repaired += repaired;
                cx.notify();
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
