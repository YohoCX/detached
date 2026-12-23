//! What other verticals and tests call on `remote`.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use detached_core::error::{Error, Result};
use detached_remote::{EndpointAddr, EndpointId, Link, PathKind, RelayUrl, Relays, TransportAddr};
use gpui_kit::{App, AppContext, Entity, Task, Window};
use kernel::calls::{Machine, Pipe, ScopeId};
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, NetEndpoint, Remote};
use kernel::settings::Settings;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;
use kernel::{blocking, core};
use ui::Signal;

pub use detached_core::remote::fingerprint_for;

use super::{
    GlobalHosts, HOSTS_BLOCK, HostRecord, HostSaves, RemoteHooks, SavedHost, SavedHosts, Transport,
    build_view, check_network, endpoint, host_key, host_workspaces, net_endpoint, other, pair,
    pipe, ports, register_inner, transport_path, update_relays,
};

pub const RELAY_BLOCK: &str = "remote_relays";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathInfo {
    pub kind: PathKind,
    pub latency_ms: Option<u32>,
}

impl PathInfo {
    pub fn line(&self) -> String {
        let way = match self.kind {
            PathKind::Relayed => "Through a relay",
            _ => "Direct",
        };
        match self.latency_ms {
            Some(ms) => format!("{way}, {ms} ms"),
            None => way.into(),
        }
    }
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

    /// How the link is, such as `Online · via relay 48 ms`.
    pub fn link_line(&self, now: i64) -> String {
        match &self.state {
            LinkState::Online => match self.path_label() {
                Some(path) => format!("Online · {path}"),
                None => "Online".into(),
            },
            LinkState::Connecting => "Connecting…".into(),
            LinkState::Reconnecting => {
                if self.attempt > 0 {
                    format!("Reconnecting… ({})", self.attempt)
                } else {
                    "Reconnecting…".into()
                }
            }
            LinkState::Down => match self.last_seen_at {
                Some(ts) => format!("Offline · seen {}", crate::util::ago_text(ts, now)),
                None => "Offline".into(),
            },
            LinkState::Refused(Access::Revoked) => "Revoked".into(),
            LinkState::Refused(Access::Off) => "Remote off".into(),
            LinkState::Refused(Access::Unknown) => "Not paired".into(),
            LinkState::Incompatible { .. } => "Version mismatch".into(),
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

#[derive(Default)]
pub struct Hosts {
    pub(super) order: Vec<String>,
    pub(super) entries: HashMap<String, HostRecord>,
    pub(super) browse_cached: HashSet<String>,
    pub(super) removed: HashSet<String>,
    pub(super) client_id: Option<String>,
    pub(super) connect_opener: Option<fn(&mut Window, &mut App)>,
    pub(super) saves: HostSaves,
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
}

pub fn register_host(name: String, remote: Entity<Remote>, cx: &mut App) {
    register_inner(name, remote, None, true, cx);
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
        return detached_core::remote::fingerprint(id.as_bytes());
    }
    detached_core::remote::fingerprint(core(cx).data_dir.to_string_lossy().as_bytes())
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

/// What is on a machine and what waits there, in a few words.
pub(crate) fn work_on(scope: &ScopeId, cx: &App) -> String {
    let ws = Workspace::get(cx);
    let (repos, _) = crate::util::repo_counts(ws.repos_in(scope));
    let missions = ws.sessions_in(scope).len();
    let waits = (Waiting::get(cx).entries())
        .filter(|e| e.scope.as_ref() == Some(scope))
        .count();
    let parts: Vec<_> = [
        (missions, "mission", "missions"),
        (waits, "waits for you", "wait for you"),
        (repos, "repository", "repositories"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| ui::fmt::count(n, one, many))
    .collect();
    match parts.is_empty() {
        true => "Nothing on it yet".into(),
        false => parts.join(", "),
    }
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayProbe {
    pub id: EndpointId,
    pub fingerprint: [String; 4],
    pub latency_ms: u32,
}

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
            detached_core::launchd::set_start_at_login(enabled)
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

pub fn install(service: bool, cx: &mut App) {
    super::install_inner(service, cx);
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

pub fn connect(addr: EndpointAddr, workspace: String, cx: &mut App) -> Entity<Remote> {
    let id = addr.id.to_string();
    let scope = ScopeId {
        machine: Machine::Host(id.clone()),
        workspace: workspace.clone(),
    };
    let app = cx.to_async();
    let life = kernel::Lifetime::of(cx);
    Remote::connect(
        id.clone(),
        workspace,
        move || {
            let (app, life, addr, id, scope) = (
                app.clone(),
                life.clone(),
                addr.clone(),
                id.clone(),
                scope.clone(),
            );
            async move {
                if life.is_closed() {
                    return Err(kernel::app_closed());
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

pub async fn open(link: &Link, addr: EndpointAddr) -> Result<Pipe> {
    link.open(addr).await.map(pipe).map_err(other)
}
