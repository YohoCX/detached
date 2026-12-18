pub mod pair;
pub mod ports;
pub mod setup;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex as SyncMutex};
use std::time::{Duration, Instant};

use detached_core::error::{Error, Result};
use detached_remote::{
    BytePipe, EndpointAddr, EndpointId, Incoming, Link, NetworkReport, OwnedRelay, PathKind,
    RelayUrl, Relays, Roster, SecretKey, TransportAddr, fingerprint,
};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, select};
use futures::lock::Mutex;
use gpui_kit::{App, AppContext, Context, Entity, Global, Subscription, Task, Window};
use kernel::activity::Activity;
use kernel::calls::{self, Machine, Pipe, ScopeId};
use kernel::remote::devices::Access;
use kernel::remote::{HostInfo, LinkState, NetEndpoint, Remote, Version, devices};
use kernel::settings::Settings;
use kernel::waiting::{Kind as WaitKind, Waiting};
use kernel::workspace::Workspace;
use kernel::{blocking, chat as kernel_chat, core, proc};
use serde::{Deserialize, Serialize};

use ui::Signal;

pub const RELAY_BLOCK: &str = "remote_relays";
const HOSTS_BLOCK: &str = "remote_hosts";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SavedHost {
    name: String,
    addr: EndpointAddr,
    workspace: String,
    last_seen_at: Option<i64>,
    #[serde(default)]
    workspaces: Vec<(String, String)>,
    #[serde(default)]
    forwards: Vec<(u16, u16)>,
}

type SavedHosts = BTreeMap<String, SavedHost>;
type HostEdits = BTreeMap<String, Option<SavedHost>>;

#[derive(Default)]
struct HostSaves {
    pending: Arc<SyncMutex<Option<HostEdits>>>,
    done: Option<oneshot::Receiver<()>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathInfo {
    pub kind: PathKind,
    pub latency_ms: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastWork {
    pub title: String,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub struct HostView {
    pub id: String,
    pub name: String,
    pub scope: ScopeId,
    pub remote: Entity<Remote>,
    pub state: LinkState,
    pub attempt: u32,
    pub path: Option<PathInfo>,
    pub last_seen_at: Option<i64>,
    pub last_work: Vec<LastWork>,
    pub revoked_at: Option<i64>,
    pub fingerprint: [String; 4],
    pub browse_cached: bool,
    pub workspaces: Vec<(String, String)>,
}

impl HostView {
    pub fn signal(&self) -> Signal {
        match &self.state {
            LinkState::Online => match self.path.as_ref().map(|p| p.kind) {
                Some(PathKind::Relayed) => Signal::Neutral,
                _ => Signal::Ready,
            },
            LinkState::Connecting => Signal::Pulse,
            LinkState::Reconnecting => Signal::Wait,
            LinkState::Down | LinkState::Refused(_) | LinkState::Incompatible { .. } => {
                Signal::Fail
            }
        }
    }

    pub fn chip_meta(&self) -> String {
        match &self.state {
            LinkState::Online => match &self.path {
                Some(PathInfo {
                    kind: PathKind::Relayed,
                    latency_ms: Some(ms),
                }) => format!("relay · {ms} ms"),
                Some(PathInfo {
                    kind: PathKind::Relayed,
                    latency_ms: None,
                }) => "relay".into(),
                Some(PathInfo {
                    latency_ms: Some(ms),
                    ..
                }) => format!("{ms} ms"),
                _ => "direct".into(),
            },
            LinkState::Connecting => "connecting…".into(),
            LinkState::Reconnecting => "reconnecting…".into(),
            LinkState::Down => "down".into(),
            LinkState::Refused(Access::Revoked) => "revoked".into(),
            LinkState::Refused(Access::Off) => "remote off".into(),
            LinkState::Refused(Access::Unknown) => "not paired".into(),
            LinkState::Incompatible { .. } => "version mismatch".into(),
        }
    }

    pub fn state_tag(&self) -> &'static str {
        match &self.state {
            LinkState::Online => match self.path.as_ref().map(|p| p.kind) {
                Some(PathKind::Relayed) => "relayed",
                _ => "direct",
            },
            LinkState::Connecting => "connecting",
            LinkState::Reconnecting => "reconnecting",
            LinkState::Down => "down",
            LinkState::Refused(Access::Revoked) => "revoked",
            LinkState::Refused(Access::Off) => "off",
            LinkState::Refused(Access::Unknown) => "unknown",
            LinkState::Incompatible { .. } => "incompatible",
        }
    }

    pub fn path_label(&self) -> Option<String> {
        match &self.path {
            Some(PathInfo {
                kind: PathKind::Relayed,
                latency_ms: Some(ms),
            }) => Some(format!("via relay {ms} ms")),
            Some(PathInfo {
                kind: PathKind::Relayed,
                latency_ms: None,
            }) => Some("via relay".into()),
            Some(PathInfo {
                latency_ms: Some(ms),
                ..
            }) => Some(format!("direct {ms} ms")),
            Some(_) => Some("direct".into()),
            None => None,
        }
    }

    pub fn shows_banner(&self) -> bool {
        matches!(self.state, LinkState::Connecting | LinkState::Reconnecting)
            || (self.state == LinkState::Down && self.browse_cached)
    }

    pub fn blocks_workspace(&self) -> bool {
        matches!(
            self.state,
            LinkState::Refused(_) | LinkState::Incompatible { .. }
        ) || (self.state == LinkState::Down && !self.browse_cached)
    }
}

struct HostRecord {
    name: String,
    addr: Option<EndpointAddr>,
    remote: Entity<Remote>,
    last_state: LinkState,
    path_override: Option<PathInfo>,
    route_override: Option<String>,
    last_seen_at: Option<i64>,
    last_work: Vec<LastWork>,
    revoked_at: Option<i64>,
    workspaces: Vec<(String, String)>,
    forwards: Vec<(u16, u16)>,
    _sub: Subscription,
    settings_sub: Option<Subscription>,
}

#[derive(Default)]
pub struct Hosts {
    order: Vec<String>,
    entries: HashMap<String, HostRecord>,
    browse_cached: HashSet<String>,
    removed: HashSet<String>,
    client_id: Option<String>,
    connect_opener: Option<fn(&mut Window, &mut App)>,
    saves: HostSaves,
}

struct GlobalHosts(Entity<Hosts>);

impl Global for GlobalHosts {}

fn host_workspaces(scope: &ScopeId, cx: &App) -> Option<Vec<(String, String)>> {
    Settings::in_scope(cx, scope).map(|s| {
        s.workspaces
            .iter()
            .map(|w| (w.id.clone(), w.name.clone()))
            .collect()
    })
}

impl HostRecord {
    fn saved(&self, cx: &App) -> Option<SavedHost> {
        let addr = self.addr.clone()?;
        Some(SavedHost {
            name: self.name.clone(),
            addr,
            workspace: self.remote.read(cx).scope().id().workspace.clone(),
            last_seen_at: self.last_seen_at,
            workspaces: self.workspaces.clone(),
            forwards: self.forwards.clone(),
        })
    }

    fn refresh_contact(&mut self, cx: &App) {
        let remote = self.remote.read(cx);
        if let Some(seen) = remote.last_seen() {
            let age = cx
                .background_executor()
                .now()
                .saturating_duration_since(seen);
            let seen = crate::util::now().saturating_sub(age.as_secs() as i64);
            self.last_seen_at = self.last_seen_at.max(Some(seen));
        }
        if remote.state() == &LinkState::Online {
            if let Some(ws) = host_workspaces(remote.scope().id(), cx) {
                self.workspaces = ws;
            }
            if let Some(addr) = &mut self.addr {
                update_relays(addr, remote.scope().id(), cx);
                if let Some(path) = transport_path(addr.id, cx)
                    && path.kind == PathKind::Direct
                    && path.route.is_ip()
                    && !addr.addrs.contains(&path.route)
                {
                    addr.addrs.retain(|a| !a.is_ip());
                    addr.addrs.insert(path.route);
                }
            }
        }
    }

    fn observe_settings(&mut self, id: &str, scope: &ScopeId, cx: &mut Context<Hosts>) {
        if self.settings_sub.is_none()
            && let Some(settings) = Settings::entity_in(cx, scope)
        {
            let id = id.to_owned();
            self.settings_sub = Some(cx.observe(&settings, move |hosts, _, cx| {
                hosts.on_settings(&id, cx);
            }));
        }
    }
}

impl Hosts {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GlobalHosts>() {
            return g.0.clone();
        }
        let hosts = cx.new(|_| Self::default());
        cx.set_global(GlobalHosts(hosts.clone()));
        hosts
    }

    fn save(&mut self, id: String, host: Option<SavedHost>, cx: &mut Context<Self>) {
        {
            let mut pending = self.saves.pending.lock().unwrap();
            if let Some(edits) = pending.as_mut() {
                edits.insert(id, host);
                return;
            }
            *pending = Some(BTreeMap::from([(id, host)]));
        }
        let state = core(cx).clone();
        let pending = self.saves.pending.clone();
        let (done, wait) = oneshot::channel();
        self.saves.done = Some(wait);
        let save = blocking::run(cx, move || {
            let mut result = Ok(());
            loop {
                let edits = {
                    let mut pending = pending.lock().unwrap();
                    match pending.as_mut() {
                        Some(edits) if !edits.is_empty() => std::mem::take(edits),
                        _ => {
                            *pending = None;
                            break;
                        }
                    }
                };
                if let Err(error) = state.change_block::<SavedHosts>(HOSTS_BLOCK, |hosts| {
                    for (id, host) in edits {
                        match host {
                            Some(host) => _ = hosts.insert(id, host),
                            None => _ = hosts.remove(&id),
                        }
                    }
                }) {
                    result = Err(error);
                }
            }
            _ = done.send(());
            result
        });
        kernel::spawn(cx, async move |cx| {
            if let Err(error) = save.await {
                cx.update(|cx| {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.say(format!("Could not save paired hosts: {error}"), true, cx);
                    });
                });
            }
        })
        .detach();
    }

    fn on_settings(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(rec) = self
            .entries
            .get_mut(id)
            .filter(|rec| rec.last_state == LinkState::Online)
        else {
            return;
        };
        let previous = rec.saved(cx);
        let prev_ws = rec.workspaces.clone();
        rec.refresh_contact(cx);
        let ws_changed = rec.workspaces != prev_ws;
        let next = rec.saved(cx);
        if next != previous {
            self.save(id.to_owned(), next, cx);
        }
        if ws_changed {
            cx.notify();
        }
    }

    fn checkpoint(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(rec) = self
            .entries
            .get_mut(id)
            .filter(|rec| rec.last_state == LinkState::Online)
        else {
            return;
        };
        let previous = rec.saved(cx);
        if previous.is_none() {
            return;
        }
        rec.refresh_contact(cx);
        let next = rec.saved(cx);
        if next != previous {
            self.save(id.to_owned(), next, cx);
        }
    }

    fn checkpoint_all(&mut self, cx: &mut Context<Self>) {
        for id in self.order.clone() {
            self.checkpoint(&id, cx);
        }
    }

    fn on_remote(&mut self, host_id: &str, remote: Entity<Remote>, cx: &mut Context<Self>) {
        let state = remote.read(cx).state().clone();
        let scope = remote.read(cx).scope().id().clone();
        let Some(rec) = self.entries.get_mut(host_id) else {
            return;
        };
        if rec.remote != remote {
            return;
        }
        let saved = rec.saved(cx);
        let prev = rec.last_state.clone();
        if state == LinkState::Online || prev == LinkState::Online {
            rec.refresh_contact(cx);
        }
        match &state {
            LinkState::Online => {
                rec.observe_settings(host_id, &scope, cx);
                rec.revoked_at = None;
                rec.last_work = collect_work(&scope, cx);
                self.browse_cached.remove(host_id);
            }
            LinkState::Reconnecting | LinkState::Down => {
                if prev == LinkState::Online {
                    let work = collect_work(&scope, cx);
                    if !work.is_empty() {
                        rec.last_work = work;
                    }
                } else if rec.last_work.is_empty() {
                    rec.last_work = collect_work(&scope, cx);
                }
            }
            LinkState::Refused(Access::Revoked) => {
                rec.addr = None;
                rec.settings_sub = None;
                if prev != state {
                    rec.revoked_at = Some(crate::util::now());
                }
                rec.last_work.clear();
                rec.workspaces.clear();
                rec.forwards.clear();
                self.browse_cached.remove(host_id);
            }
            _ => {}
        }
        rec.last_state = state;
        let next = rec.saved(cx);
        if next != saved {
            self.save(host_id.to_owned(), next, cx);
        }
        cx.notify();
    }
}

pub fn register_host(name: String, remote: Entity<Remote>, cx: &mut App) {
    register_inner(name, remote, None, true, cx);
}

fn register_inner(
    name: String,
    remote: Entity<Remote>,
    saved: Option<SavedHost>,
    persist: bool,
    cx: &mut App,
) {
    let Machine::Host(host_id) = remote.read(cx).scope().id().machine.clone() else {
        return;
    };
    let hosts = Hosts::global(cx);
    hosts.update(cx, |hosts, cx| {
        let state = remote.read(cx).state().clone();
        let scope = remote.read(cx).scope().id().clone();
        let prev = hosts.entries.remove(&host_id);
        let addr = saved
            .as_ref()
            .map(|host| host.addr.clone())
            .or_else(|| prev.as_ref().and_then(|rec| rec.addr.clone()));
        let id = host_id.clone();
        let sub = cx.observe(&remote, move |this, remote, cx| {
            this.on_remote(&id, remote, cx);
        });
        let now = crate::util::now();
        let (
            path_override,
            route_override,
            last_seen_at,
            mut last_work,
            mut revoked_at,
            prev_workspaces,
            prev_forwards,
        ) = match prev {
            Some(p) => (
                p.path_override,
                p.route_override,
                p.last_seen_at,
                p.last_work,
                p.revoked_at,
                p.workspaces,
                p.forwards,
            ),
            None => (None, None, None, Vec::new(), None, Vec::new(), Vec::new()),
        };
        let saved_workspaces = saved
            .as_ref()
            .map(|h| h.workspaces.clone())
            .filter(|w| !w.is_empty());
        let workspaces = saved_workspaces.unwrap_or(prev_workspaces);
        let saved_forwards = saved
            .as_ref()
            .map(|h| h.forwards.clone())
            .filter(|f| !f.is_empty());
        let forwards = saved_forwards.unwrap_or(prev_forwards);
        let last_seen_at = last_seen_at.max(saved.and_then(|host| host.last_seen_at));
        if state == LinkState::Online {
            revoked_at = None;
            last_work = collect_work(&scope, cx);
            hosts.browse_cached.remove(&host_id);
        } else if state == LinkState::Refused(Access::Revoked) {
            revoked_at.get_or_insert(now);
            last_work.clear();
            hosts.browse_cached.remove(&host_id);
        }
        hosts.removed.remove(&host_id);
        if !hosts.order.contains(&host_id) {
            hosts.order.push(host_id.clone());
        }
        let mut rec = HostRecord {
            name,
            addr,
            remote,
            last_state: state,
            path_override,
            route_override,
            last_seen_at,
            last_work,
            revoked_at,
            workspaces,
            forwards,
            _sub: sub,
            settings_sub: None,
        };
        if rec.last_state == LinkState::Online {
            rec.refresh_contact(cx);
            rec.observe_settings(&host_id, &scope, cx);
        }
        if persist && let Some(saved) = rec.saved(cx) {
            hosts.save(host_id.clone(), Some(saved), cx);
        }
        hosts.entries.insert(host_id, rec);
        cx.notify();
    });
}

pub fn remember_host(name: String, addr: EndpointAddr, remote: Entity<Remote>, cx: &mut App) {
    let scope = remote.read(cx).scope().id().clone();
    let saved = SavedHost {
        name: name.clone(),
        addr,
        workspace: scope.workspace.clone(),
        last_seen_at: Some(crate::util::now()),
        workspaces: host_workspaces(&scope, cx).unwrap_or_default(),
        forwards: Vec::new(),
    };
    register_inner(name, remote, Some(saved), true, cx);
}

pub(crate) fn host_addr(host_id: &str, cx: &App) -> Option<EndpointAddr> {
    let g = cx.try_global::<GlobalHosts>()?;
    let hosts = g.0.read(cx);
    let rec = hosts.entries.get(host_id)?;
    let mut addr = rec.addr.clone()?;
    update_relays(&mut addr, rec.remote.read(cx).scope().id(), cx);
    Some(addr)
}

pub(crate) fn set_host_forwards(host_id: &str, forwards: Vec<(u16, u16)>, cx: &mut App) {
    let Some(g) = cx.try_global::<GlobalHosts>() else {
        return;
    };
    g.0.clone().update(cx, |hosts, cx| {
        let Some(rec) = hosts.entries.get_mut(host_id) else {
            return;
        };
        if rec.forwards == forwards {
            return;
        }
        let previous = rec.saved(cx);
        rec.forwards = forwards;
        let next = rec.saved(cx);
        if next != previous {
            hosts.save(host_id.to_owned(), next, cx);
        }
    });
}

pub(crate) fn is_host_removed(host_id: &str, cx: &App) -> bool {
    cx.try_global::<GlobalHosts>()
        .is_some_and(|g| g.0.read(cx).removed.contains(host_id))
}

pub fn register(cx: &mut App) -> Vec<crate::actions::Registration> {
    let _ = ports::Forwards::global(cx);
    crate::shell::top_bar(cx, crate::shell::TopBar::Workspace, 1, ports::pill);
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "ports",
            since: "0.9.1",
            welcome: false,
            order: 10,
            title: "Port forwarding",
            steps: vec![crate::tour::Step {
                target: "ports",
                title: "Port forwarding",
                body: "Inspect listening ports on this machine or a paired host, and forward host loopback ports locally.",
                chord: Some(crate::tour::Chord::Action("ports.open")),
                prepare: Some(|window, cx| {
                    crate::settings::close(cx);
                    let machine = Workspace::get(cx).scope().id().machine.clone();
                    ports::open_for(machine, window, cx);
                }),
            }],
        },
    );
    vec![crate::actions::register(
        cx,
        "ports.open",
        "Ports",
        crate::actions::Group::View,
        ports::toggle_active,
    )]
}

pub(crate) fn forget_saved_host(id: &str, cx: &mut App) {
    Hosts::global(cx).update(cx, |hosts, cx| {
        if let Some(rec) = hosts.entries.get_mut(id)
            && rec.addr.take().is_some()
        {
            rec.settings_sub = None;
            hosts.save(id.to_owned(), None, cx);
        }
    });
}

pub fn update_host_remote(remote: Entity<Remote>, cx: &mut App) {
    let Machine::Host(host_id) = remote.read(cx).scope().id().machine.clone() else {
        return;
    };
    let Some(name) = cx
        .try_global::<GlobalHosts>()
        .and_then(|g| g.0.read(cx).entries.get(&host_id).map(|r| r.name.clone()))
    else {
        return;
    };
    register_host(name, remote, cx);
}

pub fn set_host_path(host_id: &str, path: Option<PathInfo>, cx: &mut App) {
    let hosts = Hosts::global(cx);
    hosts.update(cx, |hosts, cx| {
        if let Some(rec) = hosts.entries.get_mut(host_id) {
            rec.path_override = path;
            cx.notify();
        }
    });
}

pub fn set_host_route(host_id: &str, route: Option<String>, cx: &mut App) {
    let hosts = Hosts::global(cx);
    hosts.update(cx, |hosts, cx| {
        if let Some(rec) = hosts.entries.get_mut(host_id) {
            rec.route_override = route;
            cx.notify();
        }
    });
}

pub fn set_client_id(id: impl Into<String>, cx: &mut App) {
    let hosts = Hosts::global(cx);
    hosts.update(cx, |hosts, cx| {
        hosts.client_id = Some(id.into());
        cx.notify();
    });
}

pub fn client_id(cx: &App) -> Option<String> {
    if let Some(id) = cx
        .try_global::<GlobalHosts>()
        .and_then(|g| g.0.read(cx).client_id.clone())
    {
        return Some(id);
    }
    cx.try_global::<Transport>()
        .and_then(|t| t.client.try_lock()?.as_ref().map(|l| l.id().to_string()))
}

pub fn set_connect_opener(opener: fn(&mut Window, &mut App), cx: &mut App) {
    let hosts = Hosts::global(cx);
    hosts.update(cx, |hosts, _| hosts.connect_opener = Some(opener));
}

pub fn set_browse_cached(host_id: &str, on: bool, cx: &mut App) {
    let hosts = Hosts::global(cx);
    hosts.update(cx, |hosts, cx| {
        let changed = if on {
            hosts.browse_cached.insert(host_id.to_owned())
        } else {
            hosts.browse_cached.remove(host_id)
        };
        if changed {
            cx.notify();
        }
    });
}

pub fn fingerprint_for(id: &str) -> [String; 4] {
    match id.parse::<EndpointId>() {
        Ok(endpoint) => fingerprint(endpoint.as_bytes()),
        Err(_) => fingerprint(id.as_bytes()),
    }
}

pub fn client_fingerprint(cx: &App) -> [String; 4] {
    if let Some(id) = cx
        .try_global::<GlobalHosts>()
        .and_then(|g| g.0.read(cx).client_id.as_deref())
    {
        return fingerprint_for(id);
    }
    if let Some(id) = cx
        .try_global::<Transport>()
        .and_then(|t| t.client.try_lock().and_then(|g| g.as_ref().map(Link::id)))
    {
        return fingerprint(id.as_bytes());
    }
    fingerprint(core(cx).data_dir.to_string_lossy().as_bytes())
}

pub fn live_path(host_id: &str, cx: &App) -> Option<PathInfo> {
    if let Some(path) = cx
        .try_global::<GlobalHosts>()
        .and_then(|g| g.0.read(cx).entries.get(host_id)?.path_override.clone())
    {
        return Some(path);
    }
    let path = transport_path(host_id.parse().ok()?, cx)?;
    Some(PathInfo {
        kind: path.kind,
        latency_ms: Some(path.latency.as_millis() as u32),
    })
}

pub fn live_route(host_id: &str, cx: &App) -> Option<String> {
    if let Some(route) = cx
        .try_global::<GlobalHosts>()
        .and_then(|g| g.0.read(cx).entries.get(host_id)?.route_override.clone())
    {
        return Some(route);
    }
    let path = transport_path(host_id.parse().ok()?, cx)?;
    match path.route {
        TransportAddr::Relay(url) => Some(url.to_string()),
        TransportAddr::Ip(addr) => Some(addr.to_string()),
        _ => None,
    }
}

fn transport_path(peer: EndpointId, cx: &App) -> Option<detached_remote::Path> {
    let transport = cx.try_global::<Transport>()?;
    let guard = transport.client.try_lock()?;
    guard.as_ref()?.path(peer)
}

pub fn relay_display_name(url: &str) -> String {
    let display = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .trim_end_matches('/');
    let (host, suffix) =
        display.split_at(display.find([':', '/', '?', '#']).unwrap_or(display.len()));
    format!("{}{suffix}", host.strip_suffix('.').unwrap_or(host))
}

fn build_view(
    host_id: &str,
    name: String,
    remote: Entity<Remote>,
    rec: Option<&HostRecord>,
    cx: &App,
) -> HostView {
    let r = remote.read(cx);
    let scope = r.scope().id().clone();
    let state = r.state().clone();
    let attempt = r.attempt();
    let path = live_path(host_id, cx);
    let last_seen_at = rec.and_then(|rec| rec.last_seen_at);
    let revoked_at = rec.and_then(|rec| rec.revoked_at);
    let browse_cached = state == LinkState::Down
        && cx
            .try_global::<GlobalHosts>()
            .is_some_and(|g| g.0.read(cx).browse_cached.contains(host_id));
    let mut last_work = rec.map(|rec| rec.last_work.clone()).unwrap_or_default();
    if state == LinkState::Down && last_work.is_empty() {
        last_work = collect_work(&scope, cx);
    }
    let workspaces = rec
        .map(|rec| rec.workspaces.clone())
        .filter(|w| !w.is_empty())
        .or_else(|| host_workspaces(&scope, cx))
        .unwrap_or_default();
    HostView {
        id: host_id.to_owned(),
        name,
        scope,
        remote,
        state,
        attempt,
        path,
        last_seen_at,
        last_work,
        revoked_at,
        fingerprint: client_fingerprint(cx),
        browse_cached,
        workspaces,
    }
}

pub fn hosts(cx: &App) -> Vec<HostView> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    if let Some(g) = cx.try_global::<GlobalHosts>() {
        let hosts = g.0.read(cx);
        for id in &hosts.order {
            if let Some(rec) = hosts.entries.get(id) {
                seen.push(id.clone());
                out.push(build_view(
                    id,
                    rec.name.clone(),
                    rec.remote.clone(),
                    Some(rec),
                    cx,
                ));
            }
        }
    }
    let active = Workspace::get(cx).scope().id();
    let removed = cx
        .try_global::<GlobalHosts>()
        .map(|g| g.0.read(cx).removed.clone())
        .unwrap_or_default();
    let mut extra: HashMap<String, Entity<Remote>> = HashMap::new();
    for remote in Remote::all(cx) {
        let scope = remote.read(cx).scope().id();
        let Machine::Host(id) = &scope.machine else {
            continue;
        };
        if seen.contains(id) || removed.contains(id) {
            continue;
        }
        let replace = scope == active || !extra.contains_key(id);
        if replace {
            extra.insert(id.clone(), remote);
        }
    }
    let mut ids: Vec<_> = extra.keys().cloned().collect();
    ids.sort();
    for id in ids {
        if let Some(remote) = extra.remove(&id) {
            out.push(build_view(&id, id.clone(), remote, None, cx));
        }
    }
    out
}

pub fn host_for(scope: &ScopeId, cx: &App) -> Option<HostView> {
    let Machine::Host(host_id) = &scope.machine else {
        return None;
    };
    let rec = cx.try_global::<GlobalHosts>().map(|g| g.0.read(cx));
    let record = rec.as_ref().and_then(|h| h.entries.get(host_id));
    let remote = Remote::get(scope, cx)
        .or_else(|| record.map(|r| r.remote.clone()))
        .or_else(|| {
            Remote::all(cx)
                .into_iter()
                .find(|r| r.read(cx).scope().id().machine == scope.machine)
        })?;
    let name = record
        .map(|r| r.name.clone())
        .unwrap_or_else(|| host_id.clone());
    Some(build_view(host_id, name, remote, record, cx))
}

pub fn active_host(cx: &App) -> Option<HostView> {
    let scope = Workspace::get(cx).scope().id();
    if scope.is_local() {
        return None;
    }
    host_for(scope, cx)
}

pub(crate) fn host_name<'a>(host: &'a str, cx: &'a App) -> &'a str {
    cx.try_global::<GlobalHosts>()
        .and_then(|g| g.0.read(cx).entries.get(host))
        .map_or(host, |record| &record.name)
}

pub fn switch_to_host(remote: Entity<Remote>, cx: &mut App) {
    crate::repos::cancel_selection(cx);
    let scope = remote.read(cx).scope().clone();
    Workspace::global(cx).update(cx, |w, cx| w.open_scope(scope, cx));
}

pub fn switch_to_local(cx: &mut App) {
    crate::repos::cancel_selection(cx);
    let local = Workspace::get(cx).local_id().clone();
    if !local.workspace.is_empty() {
        Workspace::global(cx).update(cx, |w, cx| w.switch_scope(&local, cx));
    } else if let Some(first) = Settings::get(cx).workspaces.first() {
        let id = first.id.clone();
        Workspace::global(cx).update(cx, |w, cx| w.switch(id, cx));
    } else {
        Workspace::global(cx).update(cx, |w, cx| w.switch_scope(&local, cx));
    }
}

pub fn remove_host(host_id: &str, window: &mut Window, cx: &mut App) {
    ports::drop_host(host_id, cx);
    forget_saved_host(host_id, cx);
    let mut scopes = Vec::new();
    let entity = Hosts::global(cx);
    entity.update(cx, |hosts, cx| {
        hosts.order.retain(|id| id != host_id);
        hosts.browse_cached.remove(host_id);
        hosts.removed.insert(host_id.to_owned());
        if let Some(rec) = hosts.entries.remove(host_id) {
            scopes.push(rec.remote.read(cx).scope().id().clone());
        }
        cx.notify();
    });
    for remote in Remote::all(cx) {
        let scope = remote.read(cx).scope().id().clone();
        if matches!(&scope.machine, Machine::Host(id) if id == host_id) && !scopes.contains(&scope)
        {
            scopes.push(scope);
        }
    }
    crate::repos::remove_host_scopes(host_id, cx);
    for scope in &scopes {
        crate::dock::forget_workspace_in(scope, window, cx);
        Workspace::global(cx).update(cx, |w, cx| w.remove_scope(scope, cx));
    }
    let active = Workspace::get(cx).scope().id().clone();
    if matches!(&active.machine, Machine::Host(id) if id == host_id) {
        crate::dock::forget_workspace_in(&active, window, cx);
        Workspace::global(cx).update(cx, |w, cx| w.remove_scope(&active, cx));
    }
}

pub fn open_connect(window: &mut Window, cx: &mut App) {
    if let Some(opener) = cx
        .try_global::<GlobalHosts>()
        .and_then(|g| g.0.read(cx).connect_opener)
    {
        return opener(window, cx);
    }
    pair::open_connect(window, cx);
}

pub fn open_invite(window: &mut Window, cx: &mut App) {
    pair::open_invite(window, cx);
}

pub fn open_setup(window: &mut Window, cx: &mut App) {
    setup::open(window, cx);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayProbe {
    pub id: EndpointId,
    pub fingerprint: [String; 4],
    pub latency_ms: u32,
}

type RelayProbeFn = Rc<dyn Fn(RelayUrl) -> Result<RelayProbe>>;
type StartLoginFn = Rc<dyn Fn(bool) -> Result<()>>;
type NetworkCheckFn = Rc<dyn Fn(&App) -> Task<Result<NetEndpoint>>>;
type DirectCheckFn = Rc<dyn Fn(&str, &App) -> Task<Result<String>>>;

#[derive(Default)]
struct RemoteHooks {
    relay_probe: Option<RelayProbeFn>,
    client_network: Option<NetEndpoint>,
    network_check: Option<NetworkCheckFn>,
    direct_check: Option<DirectCheckFn>,
    start_at_login: Option<StartLoginFn>,
}

impl Global for RemoteHooks {}

pub fn set_relay_probe(probe: impl Fn(RelayUrl) -> Result<RelayProbe> + 'static, cx: &mut App) {
    cx.default_global::<RemoteHooks>().relay_probe = Some(Rc::new(probe));
}

pub fn set_client_network(report: Option<NetEndpoint>, cx: &mut App) {
    cx.default_global::<RemoteHooks>().client_network = report;
}

pub fn set_network_check(
    check: impl Fn(&App) -> Task<Result<NetEndpoint>> + 'static,
    cx: &mut App,
) {
    cx.default_global::<RemoteHooks>().network_check = Some(Rc::new(check));
}

pub fn set_direct_check(
    check: impl Fn(&str, &App) -> Task<Result<String>> + 'static,
    cx: &mut App,
) {
    cx.default_global::<RemoteHooks>().direct_check = Some(Rc::new(check));
}

pub fn set_start_at_login_runner(runner: impl Fn(bool) -> Result<()> + 'static, cx: &mut App) {
    cx.default_global::<RemoteHooks>().start_at_login = Some(Rc::new(runner));
}

pub fn probe_relay(url: RelayUrl, cx: &App) -> Task<Result<RelayProbe>> {
    if let Some(probe) = cx
        .try_global::<RemoteHooks>()
        .and_then(|h| h.relay_probe.clone())
    {
        return Task::ready(probe(url));
    }
    let link = client(cx);
    cx.spawn(async move |_| {
        let link = link.await?;
        let started = Instant::now();
        let ident = link.relay_identity(url).await.map_err(other)?;
        let latency_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        Ok(RelayProbe {
            id: ident.relay,
            fingerprint: ident.fingerprint,
            latency_ms,
        })
    })
}

fn net_endpoint(report: NetworkReport) -> NetEndpoint {
    NetEndpoint {
        udp_v4: report.udp_v4,
        udp_v6: report.udp_v6,
        mapping_varies_v4: report.mapping_varies_v4,
        mapping_varies_v6: report.mapping_varies_v6,
        preferred_relay: report.preferred_relay,
        relay_latencies: report.relay_latencies,
    }
}

pub fn client_network(cx: &App) -> NetEndpoint {
    if let Some(report) = cx
        .try_global::<RemoteHooks>()
        .and_then(|h| h.client_network.clone())
    {
        return report;
    }
    let Some(transport) = cx.try_global::<Transport>() else {
        return NetEndpoint::default();
    };
    if let Some(report) = transport
        .client
        .try_lock()
        .and_then(|g| g.as_ref().map(Link::network_report))
    {
        return net_endpoint(report);
    }
    if let Some(report) = transport
        .host
        .try_lock()
        .and_then(|g| g.as_ref().map(Link::network_report))
    {
        return net_endpoint(report);
    }
    NetEndpoint::default()
}

pub(crate) fn check_client_network(relays: Relays, cx: &App) -> Task<Result<NetEndpoint>> {
    if let Some(check) = cx
        .try_global::<RemoteHooks>()
        .and_then(|h| h.network_check.as_ref())
    {
        return check(cx);
    }
    check_network(client(cx), relays, cx)
}

fn check_network(link: Task<Result<Link>>, relays: Relays, cx: &App) -> Task<Result<NetEndpoint>> {
    cx.spawn(async move |_| {
        let report = link.await?.check_network(relays).await.map_err(other)?;
        Ok(net_endpoint(report))
    })
}

pub(crate) fn try_direct(host_id: &str, cx: &App) -> Task<Result<String>> {
    if let Some(check) = cx
        .try_global::<RemoteHooks>()
        .and_then(|h| h.direct_check.as_ref())
    {
        return check(host_id, cx);
    }
    let link = cx
        .try_global::<Transport>()
        .and_then(|t| t.client.try_lock()?.clone());
    let id = host_id.parse::<EndpointId>().map_err(other);
    cx.spawn(async move |_| {
        let link = link.ok_or_else(|| Error::Other("No live connection to the host".into()))?;
        link.try_direct(id?).await.map_err(other)
    })
}

pub fn set_start_at_login(enabled: bool, cx: &App) -> Task<Result<()>> {
    if let Some(runner) = cx
        .try_global::<RemoteHooks>()
        .and_then(|h| h.start_at_login.clone())
    {
        return Task::ready(runner(enabled));
    }
    #[cfg(target_os = "macos")]
    {
        if cx.is_test() {
            return Task::ready(Err(Error::Other(
                "Missing launch agent test runner.".into(),
            )));
        }
        blocking::run(cx, move || {
            crate::owner::launchd::set_start_at_login(enabled)
        })
    }
    #[cfg(target_os = "linux")]
    {
        blocking::run(cx, move || {
            crate::owner::service::set_start_at_login(enabled)
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (enabled, cx);
        Task::ready(Err(Error::Other(
            "Start at login service is available on macOS and Linux hosts.".into(),
        )))
    }
}

pub fn host_key_id(data: &std::path::Path) -> Result<String> {
    host_key(data).map(|k| k.public().to_string())
}

fn collect_work(scope: &ScopeId, cx: &App) -> Vec<LastWork> {
    let mut out = Vec::new();
    for entry in Waiting::get(cx)
        .entries()
        .filter(|e| e.scope.as_ref() == Some(scope))
    {
        let (title, detail) = match &entry.kind {
            WaitKind::Ask {
                title, question, ..
            } => (
                title.clone(),
                if *question {
                    "question waiting".into()
                } else {
                    "ask waiting".into()
                },
            ),
            WaitKind::Fix { title, .. } => (title.clone(), "fix ready".into()),
        };
        out.push(LastWork { title, detail });
    }
    for chat in kernel_chat::all(scope, cx) {
        let c = chat.read(cx);
        if c.state(cx) != kernel_chat::State::Working {
            continue;
        }
        let title = c.topic(cx).map_or_else(
            || crate::util::folder_name(&c.repo).to_string(),
            crate::util::first_line,
        );
        out.push(LastWork {
            title,
            detail: "running turn".into(),
        });
    }
    let term_titles: Vec<String> = crate::dock::tabs_in(scope, cx)
        .into_iter()
        .filter(|tab| {
            let tab = tab.read(cx);
            !tab.archived()
                && matches!(tab.doc, kernel::doc::Doc::Terminal { id, .. } if crate::terminal::is_hosted(id, cx))
        })
        .map(|tab| tab.read(cx).title(cx).to_string())
        .collect();
    if !term_titles.is_empty() {
        let n = term_titles.len();
        out.push(LastWork {
            title: format!("{n} host terminal tab{}", if n == 1 { "" } else { "s" }),
            detail: term_titles
                .into_iter()
                .take(3)
                .collect::<Vec<_>>()
                .join(", "),
        });
    }
    for p in proc::all_in(cx, scope) {
        let p = p.read(cx);
        if matches!(p.state, proc::State::Running | proc::State::Starting) {
            out.push(LastWork {
                title: p.name.clone(),
                detail: "process running".into(),
            });
        }
    }
    out
}

#[derive(Default)]
struct Transport {
    client: Rc<Mutex<Option<Link>>>,
    host: Rc<Mutex<Option<Link>>>,
}

impl Global for Transport {}

pub fn install(service: bool, cx: &mut App) {
    cx.set_global(Transport::default());
    restore_hosts(cx);
    kernel::remote::serve_info(
        move |cx| {
            let (endpoint_id, network) = cx
                .try_global::<Transport>()
                .and_then(|t| {
                    t.host.try_lock().and_then(|g| {
                        g.as_ref().map(|link| {
                            (
                                Some(link.id().to_string()),
                                net_endpoint(link.network_report()),
                            )
                        })
                    })
                })
                .unwrap_or_default();
            HostInfo {
                endpoint_id,
                version: Version::current().build,
                service_active: service,
                network,
            }
        },
        cx,
    );
    kernel::remote::serve_network_check(
        |cx| {
            let relays = Settings::global(cx)
                .read(cx)
                .block::<Relays>(RELAY_BLOCK)
                .unwrap_or_default();
            let link = cx
                .global::<Transport>()
                .host
                .try_lock()
                .and_then(|g| g.clone());
            let link = link.map_or_else(|| client(cx), |link| Task::ready(Ok(link)));
            check_network(link, relays, cx)
        },
        cx,
    );
    devices::serve_invite_routes(
        |revision, expires_at, cx| {
            let transport = cx.global::<Transport>();
            let guard = transport.host.try_lock()?;
            let link = guard.as_ref()?;
            let relays = Settings::global(cx)
                .read(cx)
                .block::<Relays>(RELAY_BLOCK)
                .unwrap_or_default();
            Some(pair::invite_routes(link, &relays, revision, expires_at))
        },
        cx,
    );
    kernel::remote::serve_relay_enroll(
        |url, id, code, cx| {
            let link = host(cx);
            cx.spawn(async move |_| {
                let url: RelayUrl = url.parse().map_err(other)?;
                let id: EndpointId = id.parse().map_err(other)?;
                let link = link.await?;
                link.enroll(OwnedRelay { url, id }, &code)
                    .await
                    .map_err(other)
            })
        },
        cx,
    );
    let (mut changed, mut changes) = mpsc::channel(1);
    let mut settings_changed = changed.clone();
    let roster = devices::observe(cx, move |_| _ = changed.try_send(()));
    let settings = cx.observe(&Settings::global(cx), move |_, _| {
        _ = settings_changed.try_send(());
    });
    let load = devices::local(cx, devices::Command::List);
    kernel::spawn(cx, async move |cx| {
        let _observers = (roster, settings);
        if let Err(error) = load.await {
            cx.update(|cx| report(&error, cx));
        }
        let mut active: Option<(Relays, Roster)> = None;
        loop {
            let next = cx.update(|cx| {
                let devices = devices::snapshot(cx)?;
                let settings = Settings::global(cx);
                let settings = settings.read(cx);
                let revision = settings.revision()?;
                let relays = settings.block::<Relays>(RELAY_BLOCK).unwrap_or_default();
                let roster = Roster {
                    revision: devices.revision,
                    enabled: devices.enabled,
                    devices: devices
                        .paired
                        .keys()
                        .filter_map(|id| id.parse().ok())
                        .collect(),
                };
                Some((relays, roster, revision))
            });
            if let Some((relays, roster, revision)) = next
                && !active
                    .as_ref()
                    .is_some_and(|(r, d)| r == &relays && d == &roster)
                && (roster.enabled || !relays.owned.is_empty() || active.is_some())
            {
                match cx.update(|cx| host(cx)).await {
                    Ok(link) => {
                        link.sync_roster(relays.owned.clone(), roster.clone());
                        if roster.enabled
                            && active
                                .as_ref()
                                .is_some_and(|(previous, _)| previous != &relays)
                        {
                            let delivery =
                                cx.update(|cx| kernel::remote::wait_for_settings(revision, cx));
                            match select(delivery, changes.next()).await {
                                Either::Left(_) => {}
                                Either::Right((Some(()), _)) => continue,
                                Either::Right((None, _)) => break,
                            }
                        }
                        let routes = if roster.enabled {
                            relays.clone()
                        } else {
                            no_relays()
                        };
                        match link.set_relays(routes).await {
                            Ok(()) => active = Some((relays, roster)),
                            Err(error) => cx.update(|cx| report(&other(error), cx)),
                        }
                    }
                    Err(error) => cx.update(|cx| report(&error, cx)),
                }
            }
            if changes.next().await.is_none() {
                break;
            }
        }
    })
    .detach();
}

pub fn restore_hosts(cx: &mut App) {
    let state = core(cx).clone();
    let saved = blocking::run(cx, move || {
        state.get_settings().block::<SavedHosts>(HOSTS_BLOCK)
    });
    let hosts = Hosts::global(cx);
    let on_quit = hosts.clone();
    cx.on_app_quit(move |cx| {
        let done = on_quit.update(cx, |hosts, cx| {
            hosts.checkpoint_all(cx);
            hosts.saves.done.take()
        });
        async move {
            if let Some(done) = done {
                _ = done.await;
            }
        }
    })
    .detach();
    kernel::spawn(cx, async move |cx| {
        for (id, host) in saved.await.unwrap_or_default() {
            cx.update(|cx| {
                let current = hosts.read(cx);
                if host.addr.id.to_string() != id
                    || current.entries.contains_key(&id)
                    || current.removed.contains(&id)
                {
                    return;
                }
                let forwards = host.forwards.clone();
                let remote = connect(host.addr.clone(), host.workspace.clone(), cx);
                register_inner(host.name.clone(), remote, Some(host), false, cx);
                ports::restore_host(&id, forwards, cx);
            });
        }
        loop {
            cx.background_executor()
                .timer(Duration::from_secs(60))
                .await;
            hosts.update(cx, Hosts::checkpoint_all);
        }
    })
    .detach();
}

pub fn client(cx: &App) -> Task<Result<Link>> {
    endpoint(false, cx)
}

pub fn host(cx: &App) -> Task<Result<Link>> {
    endpoint(true, cx)
}

fn endpoint(serve: bool, cx: &App) -> Task<Result<Link>> {
    let Some(transport) = cx.try_global::<Transport>() else {
        return Task::ready(Err(Error::Other("Remote transport is unavailable".into())));
    };
    let link = if serve {
        transport.host.clone()
    } else {
        transport.client.clone()
    };
    let state = core(cx).clone();
    kernel::spawn_or(
        cx,
        || Err(Error::Other("app closed".into())),
        async move |cx| {
            let mut link = link.lock().await;
            if let Some(link) = &*link {
                return Ok(link.clone());
            }
            let (key, relays) = cx
                .update(|cx| {
                    blocking::run(cx, move || {
                        if serve {
                            return Ok((host_key(&state.data_dir)?, no_relays()));
                        }
                        let slot = format!("remote-endpoint:{}", state.data_dir.display());
                        let key = match state.tokens.get(&slot)? {
                            Some(raw) => serde_json::from_str(&raw)?,
                            None => {
                                let key = SecretKey::generate();
                                state.tokens.set(&slot, &serde_json::to_string(&key)?)?;
                                key
                            }
                        };
                        let relays = detached_core::api::get_settings(&state)
                            .block::<Relays>(RELAY_BLOCK)
                            .unwrap_or_default();
                        Ok::<_, Error>((key, relays))
                    })
                })
                .await?;
            let (started, mut incoming) = Link::bind(key, relays, calls::MAX_FRAME)
                .await
                .map_err(other)?;
            if serve {
                cx.update(|cx| {
                    kernel::spawn(cx, async move |cx| {
                        while let Some(request) = incoming.recv().await {
                            match request {
                                Incoming::Pipe { peer, pipe: bytes } => {
                                    cx.update(|cx| {
                                        calls::serve(cx, pipe(bytes), peer.to_string()).detach();
                                    });
                                }
                                Incoming::Tcp(request) => {
                                    let peer = request.peer().to_string();
                                    let port = request.port();
                                    match cx.update(|cx| kernel::remote::admit_tcp(cx, &peer, port))
                                    {
                                        Ok(mut lost) => {
                                            let mut tunnel = request.accept();
                                            cx.spawn(async move |_| {
                                                _ = select(&mut tunnel, &mut lost).await;
                                            })
                                            .detach();
                                        }
                                        Err(error) => request.refuse(&error.to_string()),
                                    }
                                }
                            }
                        }
                    })
                    .detach();
                });
            }
            if !serve {
                let id = started.id().to_string();
                cx.update(|cx| set_client_id(id, cx));
            }
            *link = Some(started.clone());
            Ok(started)
        },
    )
}

pub fn connect(addr: EndpointAddr, workspace: String, cx: &mut App) -> Entity<Remote> {
    let id = addr.id.to_string();
    let scope = ScopeId {
        machine: Machine::Host(id.clone()),
        workspace: workspace.clone(),
    };
    let app = cx.to_async();
    let closed = kernel::app_closed(cx);
    Remote::connect(
        id.clone(),
        workspace,
        move || {
            let (app, closed, addr, id, scope) = (
                app.clone(),
                closed.clone(),
                addr.clone(),
                id.clone(),
                scope.clone(),
            );
            async move {
                if kernel::is_closed(&closed) {
                    return Err(Error::Other("app closed".into()));
                }
                let addr = app.update(|cx| {
                    let mut addr = cx
                        .try_global::<GlobalHosts>()
                        .and_then(|g| g.0.read(cx).entries.get(&id)?.addr.clone())
                        .unwrap_or(addr);
                    update_relays(&mut addr, &scope, cx);
                    addr
                });
                let link = app.update(|cx| client(cx));
                open(&link.await?, addr).await
            }
        },
        cx,
    )
}

fn update_relays(addr: &mut EndpointAddr, scope: &ScopeId, cx: &App) {
    if let Some(urls) = Settings::in_scope(cx, scope)
        .and_then(|settings| settings.block::<Relays>(RELAY_BLOCK))
        .and_then(|relays| relays.urls().ok())
    {
        addr.addrs.retain(|addr| !addr.is_relay());
        addr.addrs
            .extend(urls.into_iter().map(TransportAddr::Relay));
    }
}

pub async fn open(link: &Link, addr: EndpointAddr) -> Result<Pipe> {
    link.open(addr).await.map(pipe).map_err(other)
}

fn pipe(BytePipe { tx, rx }: BytePipe) -> Pipe {
    Pipe { tx, rx }
}

fn no_relays() -> Relays {
    Relays {
        public: false,
        owned: Vec::new(),
    }
}

fn other(error: impl std::fmt::Display) -> Error {
    Error::Other(error.to_string())
}

fn report(error: &Error, cx: &mut App) {
    Activity::global(cx).update(cx, |activity, cx| {
        activity.say(format!("Remote transport: {error}"), true, cx);
    });
}

fn host_key(data: &std::path::Path) -> Result<SecretKey> {
    use std::fs::{self, File};
    use std::io::{ErrorKind, Read, Write};

    let path = data.join("remote-endpoint.key");
    let read = |mut file: File| {
        let metadata = file.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(Error::Other("Host endpoint key must be private".into()));
            }
        }
        if metadata.len() != 32 {
            return Err(Error::Other("Invalid host endpoint key".into()));
        }
        let mut bytes = [0; 32];
        file.read_exact(&mut bytes)?;
        Ok(SecretKey::from_bytes(&bytes))
    };
    match File::open(&path) {
        Ok(file) => return read(file),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    fs::create_dir_all(data)?;
    let key = SecretKey::generate();
    let mut temp = tempfile::NamedTempFile::new_in(data)?;
    temp.write_all(&key.to_bytes())?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(&path) {
        Ok(_) => {
            detached_core::os::sync_dir(data)?;
            Ok(key)
        }
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => read(File::open(path)?),
        Err(error) => Err(error.error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_hosts_round_trip_in_settings() {
        use detached_core::git::testutil::Sandbox;
        use detached_core::settings::Settings;

        let sb = Sandbox::new();
        let addr = EndpointAddr::new(SecretKey::generate().public())
            .with_relay_url("https://relay.example.dev".parse().unwrap())
            .with_ip_addr("192.0.2.1:4571".parse().unwrap())
            .with_ip_addr("[2001:db8::1]:4571".parse().unwrap());
        let id = addr.id.to_string();
        let host = SavedHost {
            name: "Home".into(),
            workspace: "dev".into(),
            addr: addr.clone(),
            last_seen_at: Some(1_800_000_000),
            workspaces: vec![("dev".into(), "Dev".into()), ("ops".into(), "Ops".into())],
            forwards: vec![(5432, 5433), (5173, 5173)],
        };
        sb.state.set_block("future_settings", "retained").unwrap();
        sb.state
            .change_block::<SavedHosts>(HOSTS_BLOCK, |hosts| {
                hosts.insert(id.clone(), host.clone());
            })
            .unwrap();
        let reloaded = Settings::load(&sb.state.config_dir);
        assert_eq!(
            reloaded.block::<SavedHosts>(HOSTS_BLOCK).unwrap(),
            BTreeMap::from([(id, host)])
        );
        // Old saves without `workspaces` or `forwards` still load with empty defaults.
        let legacy: SavedHost = serde_json::from_value(serde_json::json!({
            "name": "Legacy",
            "addr": addr,
            "workspace": "dev",
            "last_seen_at": null
        }))
        .unwrap();
        assert!(legacy.workspaces.is_empty());
        assert!(legacy.forwards.is_empty());
        assert_eq!(
            reloaded.block::<String>("future_settings").as_deref(),
            Some("retained")
        );
    }

    #[test]
    fn the_host_identity_survives_restart_and_a_damaged_key_is_refused() {
        let data = tempfile::tempdir().unwrap();
        let key = host_key(data.path()).unwrap();
        assert_eq!(host_key(data.path()).unwrap().public(), key.public());
        let path = data.path().join("remote-endpoint.key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(path, b"damaged").unwrap();
        assert!(host_key(data.path()).is_err());
    }

    #[test]
    fn host_state_maps_signals_meta_and_banner_visibility() {
        let key = SecretKey::generate().public();
        assert_eq!(
            fingerprint_for(&key.to_string()),
            detached_remote::RelayIdentity::new(key).fingerprint
        );
        let check = |state: LinkState, path: Option<PathInfo>, browse_cached: bool| {
            let signal = match &state {
                LinkState::Online => match path.as_ref().map(|p| p.kind) {
                    Some(PathKind::Relayed) => Signal::Neutral,
                    _ => Signal::Ready,
                },
                LinkState::Connecting => Signal::Pulse,
                LinkState::Reconnecting => Signal::Wait,
                LinkState::Down | LinkState::Refused(_) | LinkState::Incompatible { .. } => {
                    Signal::Fail
                }
            };
            let banner = matches!(state, LinkState::Connecting | LinkState::Reconnecting)
                || (state == LinkState::Down && browse_cached);
            let blocks = matches!(
                state,
                LinkState::Refused(_) | LinkState::Incompatible { .. }
            ) || (state == LinkState::Down && !browse_cached);
            (signal, banner, blocks)
        };
        assert_eq!(
            check(
                LinkState::Online,
                Some(PathInfo {
                    kind: PathKind::Direct,
                    latency_ms: Some(9)
                }),
                false
            ),
            (Signal::Ready, false, false)
        );
        assert_eq!(
            check(
                LinkState::Online,
                Some(PathInfo {
                    kind: PathKind::Relayed,
                    latency_ms: Some(48)
                }),
                false
            ),
            (Signal::Neutral, false, false)
        );
        assert_eq!(
            check(LinkState::Connecting, None, false),
            (Signal::Pulse, true, false)
        );
        assert_eq!(
            check(LinkState::Reconnecting, None, false),
            (Signal::Wait, true, false)
        );
        assert_eq!(
            check(LinkState::Down, None, false),
            (Signal::Fail, false, true)
        );
        assert_eq!(
            check(LinkState::Down, None, true),
            (Signal::Fail, true, false)
        );
        assert_eq!(
            check(LinkState::Refused(Access::Revoked), None, false),
            (Signal::Fail, false, true)
        );
    }
}
