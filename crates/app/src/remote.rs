mod api;
mod nat;
pub mod pair;
pub mod ports;
pub mod setup;

pub use api::*;

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex as SyncMutex};

use detached_core::error::{Error, Result};
use detached_remote::{
    BytePipe, EndpointAddr, EndpointId, Incoming, Link, NetworkReport, OwnedRelay, PathKind,
    RelayUrl, Relays, Roster, SecretKey, TransportAddr,
};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, select};
use futures::lock::Mutex;
use gpui_kit::{App, Context, Entity, Global, Subscription, Task};
use kernel::calls::{self, Machine, Pipe, ScopeId};
use kernel::remote::devices::Access;
use kernel::remote::{HostInfo, LinkState, NetEndpoint, Remote, Version, devices};
use kernel::settings::Settings;
use kernel::waiting::{Kind as WaitKind, Waiting};
use kernel::workspace::Workspace;
use kernel::{blocking, chat as kernel_chat, core, proc};
use serde::{Deserialize, Serialize};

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
    fn save(&mut self, id: String, host: Option<SavedHost>, cx: &mut Context<Self>) {
        {
            let mut pending = self.saves.pending.lock().unwrap_or_else(|e| e.into_inner());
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
                    let mut pending = pending.lock().unwrap_or_else(|e| e.into_inner());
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
                    kernel::activity::say(format!("Could not save paired hosts: {error}"), true, cx)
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

fn transport_path(peer: EndpointId, cx: &App) -> Option<detached_remote::Path> {
    let transport = cx.try_global::<Transport>()?;
    let guard = transport.client.try_lock()?;
    guard.as_ref()?.path(peer)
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

fn check_network(link: Task<Result<Link>>, relays: Relays, cx: &App) -> Task<Result<NetEndpoint>> {
    cx.spawn(async move |_| {
        let report = link.await?.check_network(relays).await.map_err(other)?;
        Ok(net_endpoint(report))
    })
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

fn install_inner(service: bool, cx: &mut App) {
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
        || Err(kernel::app_closed()),
        async move |cx| {
            let mut link = link.lock().await;
            if let Some(link) = &*link {
                return Ok(link.clone());
            }
            let (key, relays, saved_nat) = cx
                .update(|cx| {
                    blocking::run(cx, move || {
                        if serve {
                            return Ok((host_key(&state.data_dir)?, no_relays(), BTreeMap::new()));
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
                        let settings = state.get_settings();
                        let relays = settings.block::<Relays>(RELAY_BLOCK).unwrap_or_default();
                        Ok::<_, Error>((key, relays, nat::load(&state)))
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
                cx.update(|cx| nat::attach(&started, saved_nat, cx));
                cx.update(|cx| set_client_id(started.id().to_string(), cx));
            }
            *link = Some(started.clone());
            Ok(started)
        },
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
    kernel::activity::say(format!("Remote transport: {error}"), true, cx);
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
    use ui::Signal;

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
