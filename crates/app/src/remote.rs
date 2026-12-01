pub mod pair;
pub mod setup;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use detached_core::error::{Error, Result};
use detached_remote::{
    BytePipe, EndpointAddr, EndpointId, Link, NetworkReport, OwnedRelay, PathKind, RelayUrl,
    Relays, Roster, SecretKey, TransportAddr, fingerprint,
};
use futures::StreamExt;
use futures::channel::mpsc;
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

use crate::ui::Signal;

pub const RELAY_BLOCK: &str = "remote_relays";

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

    pub fn switcher_subtitle(&self, workspace_name: Option<&str>, now: i64) -> String {
        let ws = workspace_name.filter(|s| !s.is_empty());
        let with_ws = |s: String| match ws {
            Some(w) => format!("{w} · {s}"),
            None => s,
        };
        match &self.state {
            LinkState::Online => with_ws(self.path_label().unwrap_or_else(|| "direct".into())),
            LinkState::Connecting => "connecting…".into(),
            LinkState::Reconnecting => {
                if self.attempt > 0 {
                    format!("reconnecting… (attempt {})", self.attempt)
                } else {
                    "reconnecting…".into()
                }
            }
            LinkState::Down => match self.last_seen_at {
                Some(ts) => format!("down · last seen {}", crate::util::ago_text(ts, now)),
                None => "down".into(),
            },
            LinkState::Refused(Access::Revoked) => "revoked".into(),
            LinkState::Refused(Access::Off) => "remote off".into(),
            LinkState::Refused(Access::Unknown) => "not paired".into(),
            LinkState::Incompatible { .. } => "version mismatch".into(),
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
    remote: Entity<Remote>,
    last_state: LinkState,
    path_override: Option<PathInfo>,
    route_override: Option<String>,
    last_seen_at: Option<i64>,
    last_work: Vec<LastWork>,
    revoked_at: Option<i64>,
    _sub: Subscription,
}

#[derive(Default)]
pub struct Hosts {
    order: Vec<String>,
    entries: HashMap<String, HostRecord>,
    browse_cached: HashSet<String>,
    removed: HashSet<String>,
    client_id: Option<String>,
    connect_opener: Option<fn(&mut Window, &mut App)>,
}

struct GlobalHosts(Entity<Hosts>);

impl Global for GlobalHosts {}

impl Hosts {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GlobalHosts>() {
            return g.0.clone();
        }
        let hosts = cx.new(|_| Self::default());
        cx.set_global(GlobalHosts(hosts.clone()));
        hosts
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
        let prev = rec.last_state.clone();
        match &state {
            LinkState::Online => {
                rec.last_seen_at = Some(crate::util::now());
                rec.revoked_at = None;
                rec.last_work = collect_work(&scope, cx);
                self.browse_cached.remove(host_id);
            }
            LinkState::Reconnecting | LinkState::Down => {
                if prev == LinkState::Online {
                    rec.last_seen_at.get_or_insert_with(crate::util::now);
                    let work = collect_work(&scope, cx);
                    if !work.is_empty() {
                        rec.last_work = work;
                    }
                } else if rec.last_work.is_empty() {
                    rec.last_work = collect_work(&scope, cx);
                }
            }
            LinkState::Refused(Access::Revoked) => {
                if prev != state {
                    rec.revoked_at = Some(crate::util::now());
                }
                rec.last_work.clear();
                self.browse_cached.remove(host_id);
            }
            _ => {}
        }
        rec.last_state = state;
        cx.notify();
    }
}

pub fn register_host(name: String, remote: Entity<Remote>, cx: &mut App) {
    let Machine::Host(host_id) = remote.read(cx).scope().id().machine.clone() else {
        return;
    };
    let hosts = Hosts::global(cx);
    hosts.update(cx, |hosts, cx| {
        let state = remote.read(cx).state().clone();
        let scope = remote.read(cx).scope().id().clone();
        let prev = hosts.entries.remove(&host_id);
        let id = host_id.clone();
        let sub = cx.observe(&remote, move |this, remote, cx| {
            this.on_remote(&id, remote, cx);
        });
        let now = crate::util::now();
        let (path_override, route_override, mut last_seen_at, mut last_work, mut revoked_at) =
            match prev {
                Some(p) => (
                    p.path_override,
                    p.route_override,
                    p.last_seen_at,
                    p.last_work,
                    p.revoked_at,
                ),
                None => (None, None, None, Vec::new(), None),
            };
        if state == LinkState::Online {
            last_seen_at = Some(now);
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
        hosts.entries.insert(
            host_id,
            HostRecord {
                name,
                remote,
                last_state: state,
                path_override,
                route_override,
                last_seen_at,
                last_work,
                revoked_at,
                _sub: sub,
            },
        );
        cx.notify();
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
    let peer: EndpointId = host_id.parse().ok()?;
    let transport = cx.try_global::<Transport>()?;
    let guard = transport.client.try_lock()?;
    let path = guard.as_ref()?.path(peer)?;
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
    let peer: EndpointId = host_id.parse().ok()?;
    let transport = cx.try_global::<Transport>()?;
    let guard = transport.client.try_lock()?;
    let path = guard.as_ref()?.path(peer)?;
    match path.route {
        TransportAddr::Relay(url) => Some(url.to_string()),
        TransportAddr::Ip(addr) => Some(addr.to_string()),
        _ => None,
    }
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
    let scope = remote.read(cx).scope().clone();
    Workspace::global(cx).update(cx, |w, cx| w.open_scope(scope, cx));
}

pub fn switch_to_local(cx: &mut App) {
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

#[derive(Default)]
struct RemoteHooks {
    relay_probe: Option<RelayProbeFn>,
    client_network: Option<NetEndpoint>,
    start_at_login: Option<StartLoginFn>,
}

impl Global for RemoteHooks {}

pub fn set_relay_probe(probe: impl Fn(RelayUrl) -> Result<RelayProbe> + 'static, cx: &mut App) {
    cx.default_global::<RemoteHooks>().relay_probe = Some(Rc::new(probe));
}

pub fn set_client_network(report: Option<NetEndpoint>, cx: &mut App) {
    cx.default_global::<RemoteHooks>().client_network = report;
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

pub fn set_start_at_login(enabled: bool, cx: &App) -> Task<Result<()>> {
    if let Some(runner) = cx
        .try_global::<RemoteHooks>()
        .and_then(|h| h.start_at_login.clone())
    {
        return Task::ready(runner(enabled));
    }
    #[cfg(target_os = "linux")]
    {
        blocking::run(cx, move || {
            crate::owner::service::set_start_at_login(enabled)
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (enabled, cx);
        Task::ready(Err(Error::Other(
            "Start at login service is available on Linux hosts.".into(),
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
            WaitKind::Doc { .. } => continue,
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

pub fn install(cx: &mut App) {
    cx.set_global(Transport::default());
    kernel::remote::serve_info(
        |cx| {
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
                service_active: kernel::update::serving_host(cx),
                network,
            }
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
    cx.spawn(async move |cx| {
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
    cx.spawn(async move |cx| {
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
            cx.spawn(async move |cx| {
                while let Some(request) = incoming.recv().await {
                    cx.update(|cx| {
                        calls::serve(cx, pipe(request.pipe), request.peer.to_string()).detach();
                    });
                }
            })
            .detach();
        }
        if !serve {
            let id = started.id().to_string();
            cx.update(|cx| set_client_id(id, cx));
        }
        *link = Some(started.clone());
        Ok(started)
    })
}

pub fn connect(addr: EndpointAddr, workspace: String, cx: &mut App) -> Entity<Remote> {
    let id = addr.id.to_string();
    let scope = ScopeId {
        machine: Machine::Host(id.clone()),
        workspace: workspace.clone(),
    };
    let app = cx.to_async();
    Remote::connect(
        id,
        workspace,
        move || {
            let addr = app.update(|cx| {
                let mut addr = addr.clone();
                if let Some(urls) = Settings::in_scope(cx, &scope)
                    .and_then(|settings| settings.block::<Relays>(RELAY_BLOCK))
                    .and_then(|relays| relays.urls().ok())
                {
                    addr.addrs.retain(|addr| !addr.is_relay());
                    addr.addrs
                        .extend(urls.into_iter().map(TransportAddr::Relay));
                }
                addr
            });
            let link = app.update(|cx| client(cx));
            async move { open(&link.await?, addr).await }
        },
        cx,
    )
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
            File::open(data)?.sync_all()?;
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
