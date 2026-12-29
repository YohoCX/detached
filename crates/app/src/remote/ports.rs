//! Ports of other machines forwarded to this one, and the notice about a process that opened one.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex as SyncMutex};

use detached_core::error::{Error, Result};
use detached_remote::{EndpointAddr, Forward};
use futures::FutureExt;
use futures::channel::oneshot;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Empty, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    prelude::FluentBuilder,
};
use kernel::activity::{Level, Notice, ToastAction, ToastSignal};
use kernel::calls::{Machine, Scope, ScopeId};
use kernel::ports::Owner;
use kernel::proc;
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, Remote};
use kit::Tone;
use kit::basis::row;
use kit::controls::{button, dot};

use super::{Hosts, host_addr, host_for, host_name, is_host_removed, set_host_forwards};
use crate::{pages, util};

mod address;
mod line;
mod page;
mod tunnel;

use address::{at_port, own_port};
pub use page::open_for;
pub(super) use page::{open, register};
use tunnel::{Closing, Waiter};

pub const MAX_FORWARDS_PER_HOST: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardState {
    Starting,
    Listening,
    Offline,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardView {
    pub host_id: String,
    pub remote: u16,
    pub local: u16,
    pub state: ForwardState,
    pub active: usize,
    pub last_error: Option<String>,
}

type ForwardOpener = Rc<dyn Fn(String, u16, u16, &App) -> Task<Result<Forward>>>;

pub(super) struct Entry {
    pub(super) local: u16,
    /// The port one chose, or got at first; `local` is another one while it is taken.
    wish: u16,
    pub(super) state: ForwardState,
    pub(super) active: usize,
    pub(super) last_error: Option<String>,
    addr: Option<Arc<SyncMutex<EndpointAddr>>>,
    forward: Option<Forward>,
    binding: Option<Waiter>,
    pub(super) generation: u64,
    _watch: Option<Task<()>>,
}

impl Entry {
    fn view(&self, host_id: &str, remote: u16) -> ForwardView {
        ForwardView {
            host_id: host_id.to_owned(),
            remote,
            local: self.local,
            state: self.state.clone(),
            active: self.active,
            last_error: self.last_error.clone(),
        }
    }

    fn bound(&self) -> bool {
        self.forward.is_some()
            && matches!(self.state, ForwardState::Listening | ForwardState::Offline)
    }
}

pub struct Forwards {
    pub(super) entries: BTreeMap<(String, u16), Entry>,
    pub(super) closing: Closing,
    next_gen: u64,
    opener: Option<ForwardOpener>,
    baselined_scopes: HashSet<ScopeId>,
    seen_ready: HashMap<(ScopeId, String, String), bool>,
    in_flight_ready: HashSet<(ScopeId, String, String)>,
    _subs: [Subscription; 2],
}

struct GlobalForwards(Entity<Forwards>);
impl Global for GlobalForwards {}

impl Forwards {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GlobalForwards>() {
            return g.0.clone();
        }
        let hosts = Hosts::global(cx);
        let entity = cx.new(|cx| {
            let mut this = Self {
                entries: BTreeMap::new(),
                closing: Closing::default(),
                next_gen: 0,
                opener: None,
                baselined_scopes: HashSet::new(),
                seen_ready: HashMap::new(),
                in_flight_ready: HashSet::new(),
                _subs: [
                    cx.observe(&hosts, Self::on_hosts),
                    proc::observe_all(cx, Self::on_procs),
                ],
            };
            this.sync_ready_procs(cx);
            this
        });
        cx.set_global(GlobalForwards(entity.clone()));
        entity
    }

    fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalForwards>().map(|g| g.0.clone())
    }

    fn saved_for(&self, host_id: &str) -> Vec<(u16, u16)> {
        self.entries
            .iter()
            .filter(|((id, _), _)| id == host_id)
            .map(|((_, remote), entry)| (*remote, entry.wish))
            .collect()
    }

    fn persist_host(&self, host_id: &str, cx: &mut Context<Self>) {
        set_host_forwards(host_id, self.saved_for(host_id), cx);
    }

    fn host_online(host_id: &str, cx: &App) -> bool {
        let scope = ScopeId {
            machine: Machine::Host(host_id.to_owned()),
            workspace: String::new(),
        };
        host_for(&scope, cx).is_some_and(|h| h.state == LinkState::Online)
    }

    fn host_refused(host_id: &str, cx: &App) -> bool {
        let scope = ScopeId {
            machine: Machine::Host(host_id.to_owned()),
            workspace: String::new(),
        };
        host_for(&scope, cx).is_some_and(|h| matches!(h.state, LinkState::Refused(_)))
    }

    fn on_hosts(&mut self, _: Entity<Hosts>, cx: &mut Context<Self>) {
        let mut changed = false;
        let host_ids: Vec<String> = self
            .entries
            .keys()
            .map(|(id, _)| id.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        for host_id in host_ids {
            if is_host_removed(&host_id, cx) {
                changed |= self.drop_host_entries(&host_id, cx);
                continue;
            }
            let scope = ScopeId {
                machine: Machine::Host(host_id.clone()),
                workspace: String::new(),
            };
            let Some(host) = host_for(&scope, cx) else {
                continue;
            };
            match &host.state {
                LinkState::Refused(Access::Revoked | Access::Unknown) => {
                    changed |= self.drop_host_entries(&host_id, cx);
                }
                LinkState::Online => {
                    let latest = host_addr(&host_id, cx);
                    for ((id, _), entry) in &mut self.entries {
                        if id != &host_id {
                            continue;
                        }
                        if let (Some(slot), Some(addr)) = (&entry.addr, &latest) {
                            *slot.lock().unwrap_or_else(|e| e.into_inner()) = addr.clone();
                        }
                        if entry.forward.is_some() && entry.state == ForwardState::Offline {
                            entry.state = ForwardState::Listening;
                            changed = true;
                        }
                    }
                }
                LinkState::Connecting
                | LinkState::Reconnecting
                | LinkState::Down
                | LinkState::Refused(Access::Off | Access::Gone)
                | LinkState::Incompatible { .. } => {
                    for ((id, _), entry) in &mut self.entries {
                        if id == &host_id
                            && entry.forward.is_some()
                            && entry.state == ForwardState::Listening
                        {
                            entry.state = ForwardState::Offline;
                            changed = true;
                        }
                    }
                }
            }
        }
        self.sync_ready_procs(cx);
        if changed {
            cx.notify();
        }
    }

    fn on_procs(&mut self, cx: &mut Context<Self>) {
        self.sync_ready_procs(cx);
    }

    fn sync_ready_procs(&mut self, cx: &mut Context<Self>) {
        let remotes = Remote::all(cx);
        let live_scopes: HashSet<ScopeId> = remotes
            .iter()
            .map(|r| r.read(cx).scope().id().clone())
            .collect();
        self.baselined_scopes.retain(|s| live_scopes.contains(s));
        self.seen_ready
            .retain(|(s, _, _), _| live_scopes.contains(s));
        self.in_flight_ready
            .retain(|(s, _, _)| live_scopes.contains(s));

        for remote in remotes {
            let r = remote.read(cx);
            if r.state() != &LinkState::Online {
                continue;
            }
            let scope = r.scope().clone();
            let scope_id = scope.id().clone();
            let Machine::Host(host_id) = scope_id.machine.clone() else {
                continue;
            };
            let procs: Vec<_> = proc::all_in(cx, &scope_id)
                .iter()
                .map(|p| {
                    let p = p.read(cx);
                    (
                        p.repo.clone(),
                        p.name.clone(),
                        p.running() && p.ready,
                        p.ready_line.clone(),
                    )
                })
                .collect();
            let first_time = self.baselined_scopes.insert(scope_id.clone());
            let mut live_keys = HashSet::new();
            for (repo, name, is_ready, ready_line) in procs {
                let key = (scope_id.clone(), repo.clone(), name.clone());
                live_keys.insert(key.clone());
                let was_ready = self.seen_ready.insert(key.clone(), is_ready);
                if !first_time && is_ready && was_ready != Some(true) {
                    self.offer_ready_port(
                        host_id.clone(),
                        scope.clone(),
                        repo,
                        name,
                        ready_line,
                        cx,
                    );
                }
            }
            self.seen_ready.retain(|(s, r, n), _| {
                s != &scope_id || live_keys.contains(&(s.clone(), r.clone(), n.clone()))
            });
        }
    }

    fn offer_ready_port(
        &mut self,
        host_id: String,
        scope: Scope,
        repo: String,
        name: String,
        ready_line: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let key = (scope.id().clone(), repo.clone(), name.clone());
        if !self.in_flight_ready.insert(key.clone()) {
            return;
        }
        let query = scope.ports(cx);
        kernel::spawn_entity(cx, async move |this, cx| {
            let listed = query.await.ok().unwrap_or_default();
            this.update(cx, |this, cx| {
                this.in_flight_ready.remove(&key);
                if !Self::host_online(&host_id, cx) {
                    return;
                }
                let owned = listed.iter().find_map(|p| match &p.owner {
                    Owner::Process {
                        repo: p_repo,
                        name: p_name,
                        ..
                    } if p.forwardable && p_repo == &repo && p_name == &name => Some(p.port),
                    _ => None,
                });
                let port = owned.or_else(|| ready_line.as_deref().and_then(parse_ready_port));
                let Some(port) = port.filter(|&p| p != 0) else {
                    return;
                };
                if this.entries.contains_key(&(host_id.clone(), port)) {
                    return;
                }
                let host = host_name(&host_id, cx).to_owned();
                kernel::activity::notify(
                    Notice {
                        level: Level::Info,
                        signal: Some(ToastSignal::Ready),
                        title: format!("{name} is listening on :{port}"),
                        body: Some(format!("On {host}")),
                        action: Some((
                            "Forward and open".into(),
                            ToastAction::ForwardPort {
                                host: host_id,
                                port,
                                open: true,
                            },
                        )),
                        duration_ms: Some(10_000),
                        ..Default::default()
                    },
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    fn retire(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if let Some(forward) = entry.forward {
            self.closing.track(forward.local, forward.close(), cx);
        } else if let Some(binding) = entry.binding {
            self.closing.track(entry.local, binding, cx);
        }
    }

    fn drop_host_entries(&mut self, host_id: &str, cx: &mut Context<Self>) -> bool {
        let keys: Vec<_> = self
            .entries
            .keys()
            .filter(|(id, _)| id == host_id)
            .cloned()
            .collect();
        for key in &keys {
            if let Some(entry) = self.entries.remove(key) {
                self.retire(entry, cx);
            }
        }
        !keys.is_empty()
    }

    fn start_inner(
        &mut self,
        host_id: String,
        remote: u16,
        local: u16,
        open: Option<String>,
        persist: bool,
        cx: &mut Context<Self>,
    ) {
        if remote == 0 || is_host_removed(&host_id, cx) || Self::host_refused(&host_id, cx) {
            return;
        }
        let key = (host_id.clone(), remote);
        if let Some(existing) = self.entries.get(&key)
            && existing.bound()
            && local != 0
            && existing.local == local
        {
            if let Some(url) = open {
                util::open_link(&at_port(&url, local), cx);
            }
            return;
        }
        let count_for_host = self
            .entries
            .iter()
            .filter(|((id, r), _)| id == &host_id && *r != remote)
            .count();
        if count_for_host >= MAX_FORWARDS_PER_HOST {
            kernel::activity::say(
                format!("At most {MAX_FORWARDS_PER_HOST} forwards per host."),
                true,
                cx,
            );
            return;
        }

        let opener = self.opener.clone();
        let addr_slot = if opener.is_some() {
            None
        } else {
            let Some(addr) = host_addr(&host_id, cx) else {
                kernel::activity::say("Host connection address is unavailable.", true, cx);
                return;
            };
            Some(Arc::new(SyncMutex::new(addr)))
        };

        if let Some(old) = self.entries.remove(&key) {
            self.retire(old, cx);
        }
        self.next_gen += 1;
        let generation = self.next_gen;
        let requested = if local == 0 { remote } else { local };
        let wait = self.closing.wait(requested);
        let (bind_tx, bind_rx) = oneshot::channel::<()>();
        let binding: Waiter = bind_rx.map(|_| ()).boxed_local().shared();
        let dial_slot = addr_slot.clone();
        self.entries.insert(
            key.clone(),
            Entry {
                local: requested,
                wish: requested,
                state: ForwardState::Starting,
                active: 0,
                last_error: None,
                addr: addr_slot,
                forward: None,
                binding: Some(binding),
                generation,
                _watch: None,
            },
        );
        cx.notify();

        kernel::spawn_entity(cx, async move |this, cx| {
            if let Some(wait) = wait {
                wait.await;
            }
            let bind_task = this.update(cx, |this, cx| {
                let alive = this
                    .entries
                    .get(&key)
                    .is_some_and(|e| e.generation == generation);
                if !alive {
                    return None;
                }
                if let Some(opener) = opener {
                    Some(opener(key.0.clone(), remote, requested, cx))
                } else {
                    let slot = dial_slot?;
                    let link = super::client(cx);
                    Some(cx.spawn(async move |_, _| {
                        let link = link.await?;
                        link.forward(slot, remote, requested)
                            .await
                            .map_err(|e| Error::Other(e.to_string()))
                    }))
                }
            });
            let Ok(Some(bind_task)) = bind_task else {
                drop(bind_tx);
                return;
            };
            let result = bind_task.await;
            let stale = this.update(cx, |this, cx| {
                if this
                    .entries
                    .get(&key)
                    .is_none_or(|e| e.generation != generation)
                {
                    return result.ok();
                }
                this.apply_start(&key, local, open, persist, result, cx);
                None
            });
            if let Ok(Some(forward)) = stale {
                forward.close().await;
            }
            drop(bind_tx);
        })
        .detach();
    }

    fn apply_start(
        &mut self,
        key: &(String, u16),
        local: u16,
        open: Option<String>,
        persist: bool,
        result: Result<Forward>,
        cx: &mut Context<Self>,
    ) {
        let (host_id, remote) = (&key.0, key.1);
        let requested = if local == 0 { remote } else { local };
        let Some(entry) = self.entries.get_mut(key) else {
            return;
        };
        entry.binding = None;
        match result {
            Ok(forward) => {
                let bound = forward.local;
                if bound != requested {
                    kernel::activity::say(
                        format!(
                            "Port {requested} could not be used; forwarding :{remote} on localhost:{bound}"
                        ),
                        false,
                        cx,
                    );
                }
                let active = *forward.active.borrow();
                let online = Self::host_online(host_id, cx);
                let generation = entry.generation;
                (entry.local, entry.active) = (bound, active);
                entry.wish = if local == 0 { bound } else { local };
                entry.last_error = None;
                entry.state = if online {
                    ForwardState::Listening
                } else {
                    ForwardState::Offline
                };
                let watch = tunnel::watch(key.clone(), remote, generation, &forward, cx);
                entry.forward = Some(forward);
                entry._watch = Some(watch);
                if persist {
                    self.persist_host(host_id, cx);
                }
                if let Some(url) = open {
                    util::open_link(&at_port(&url, bound), cx);
                }
            }
            Err(err) => {
                let msg = err.to_string();
                entry.state = ForwardState::Failed(msg.clone());
                entry.last_error = Some(msg);
                kernel::activity::say(format!("Could not forward :{remote}: {err}"), true, cx);
            }
        }
        cx.notify();
    }

    fn stop_inner(&mut self, host_id: &str, remote: u16, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.remove(&(host_id.to_owned(), remote)) {
            self.retire(entry, cx);
            self.persist_host(host_id, cx);
            cx.notify();
        }
    }

    fn drop_host_inner(&mut self, host_id: &str, cx: &mut Context<Self>) {
        if self.drop_host_entries(host_id, cx) {
            cx.notify();
        }
    }
}

pub fn set_forward_opener(
    opener: impl Fn(String, u16, u16, &App) -> Task<Result<Forward>> + 'static,
    cx: &mut App,
) {
    let forwards = Forwards::global(cx);
    forwards.update(cx, |f, _| f.opener = Some(Rc::new(opener)));
}

pub fn start(host_id: String, remote: u16, local: u16, open_after: bool, cx: &mut App) {
    if remote == 0 {
        return;
    }
    if is_host_removed(&host_id, cx) {
        return kernel::activity::say("That machine is no longer connected", true, cx);
    }
    if Forwards::host_refused(&host_id, cx) {
        let name = host_name(&host_id, cx);
        return kernel::activity::say(format!("{name} refused the connection"), true, cx);
    }
    let forwards = Forwards::global(cx);
    forwards.update(cx, |f, cx| {
        let open = open_after.then(|| "http://localhost".into());
        f.start_inner(host_id, remote, local, open, true, cx);
    });
}

/// Opens an address of `host` itself, such as `http://localhost:5173/login`, through a forward;
/// false for any other.
pub(super) fn open_own(host: &str, url: &str, cx: &mut App) -> bool {
    let Some(remote) = own_port(url) else {
        return false;
    };
    if !Forwards::host_online(host, cx) {
        let why = format!(
            "{} is not connected, so {url} does not open.",
            host_name(host, cx)
        );
        kernel::activity::say(why, true, cx);
        return true;
    }
    let local = get(host, remote, cx).map_or(remote, |forward| forward.local);
    Forwards::global(cx).update(cx, |f, cx| {
        f.start_inner(host.into(), remote, local, Some(url.into()), true, cx);
    });
    true
}

pub fn stop(host_id: &str, remote: u16, cx: &mut App) {
    let forwards = Forwards::global(cx);
    forwards.update(cx, |f, cx| f.stop_inner(host_id, remote, cx));
}

pub(crate) fn drop_host(host_id: &str, cx: &mut App) {
    if let Some(forwards) = Forwards::try_global(cx) {
        forwards.update(cx, |f, cx| f.drop_host_inner(host_id, cx));
    }
}

pub(crate) fn restore_host(host_id: &str, saved: Vec<(u16, u16)>, cx: &mut App) {
    if saved.is_empty() {
        return;
    }
    let forwards = Forwards::global(cx);
    forwards.update(cx, |f, cx| {
        for (remote, local) in saved.into_iter().take(MAX_FORWARDS_PER_HOST) {
            if !f.entries.contains_key(&(host_id.to_owned(), remote)) {
                f.start_inner(host_id.to_owned(), remote, local, None, false, cx);
            }
        }
    });
}

pub fn total_count(cx: &App) -> usize {
    Forwards::try_global(cx).map_or(0, |f| {
        f.read(cx).entries.values().filter(|e| e.bound()).count()
    })
}

pub fn any_offline(cx: &App) -> bool {
    Forwards::try_global(cx).is_some_and(|f| {
        f.read(cx)
            .entries
            .values()
            .any(|e| e.bound() && e.state == ForwardState::Offline)
    })
}

pub fn host_count(host_id: &str, cx: &App) -> usize {
    Forwards::try_global(cx).map_or(0, |f| {
        f.read(cx)
            .entries
            .iter()
            .filter(|((id, _), e)| id == host_id && e.bound())
            .count()
    })
}

pub fn get(host_id: &str, remote: u16, cx: &App) -> Option<ForwardView> {
    Forwards::try_global(cx)?
        .read(cx)
        .entries
        .get(&(host_id.to_owned(), remote))
        .map(|e| e.view(host_id, remote))
}

pub fn for_host(host_id: &str, cx: &App) -> Vec<ForwardView> {
    Forwards::try_global(cx).map_or_else(Vec::new, |f| {
        f.read(cx)
            .entries
            .iter()
            .filter(|((id, _), _)| id == host_id)
            .map(|((_, remote), e)| e.view(host_id, *remote))
            .collect()
    })
}

fn first_forwarded_host(cx: &App) -> Option<String> {
    Forwards::try_global(cx)?
        .read(cx)
        .entries
        .iter()
        .find(|(_, e)| e.bound())
        .map(|((id, _), _)| id.clone())
}

pub fn parse_ready_port(line: &str) -> Option<u16> {
    const PREFIXES: &[&str] = &["localhost:", "127.0.0.1:", "0.0.0.0:", "[::1]:", "[::]:"];
    let lower = line.to_ascii_lowercase();
    for prefix in PREFIXES {
        let mut offset = 0;
        while let Some(pos) = lower[offset..].find(prefix) {
            let abs = offset + pos;
            let start = abs + prefix.len();
            let boundary_ok = lower[..abs]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '-');
            if boundary_ok {
                let digits: String = lower[start..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(port) = digits.parse::<u16>()
                    && port != 0
                {
                    return Some(port);
                }
            }
            offset = start;
        }
    }
    None
}

/// How many ports are forwarded here, at the menu's foot.
pub(crate) fn pill(_window: &mut Window, cx: &mut App) -> AnyView {
    let forwards = Forwards::global(cx);
    let hosts = Hosts::global(cx);
    cx.new(|cx| ForwardsPill {
        _subs: [
            cx.observe(&forwards, |_, _, cx| cx.notify()),
            cx.observe(&hosts, |_, _, cx| cx.notify()),
        ],
    })
    .into()
}

struct ForwardsPill {
    _subs: [Subscription; 2],
}

impl Render for ForwardsPill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = total_count(cx);
        if count == 0 {
            return Empty.into_any_element();
        }
        let offline = any_offline(cx);
        let words = match offline {
            true => format!("⇄ {count} forwarded, the machine is offline"),
            false => format!("⇄ {count} forwarded"),
        };
        let open = button("open", format!("⇄ {count}"))
            .quiet()
            .picked(pages::is_open(pages::PORTS, window, cx))
            .tip(words.clone())
            .on_click(|_, window, cx| page::open_forwarded(window, cx));
        row()
            .id("ports.pill")
            .test_support()
            .aria_label(words)
            .aria_description(if offline { "offline" } else { "listening" })
            .flex_none()
            .gap_0()
            .when(offline, |d| d.child(dot(Tone::Waits, "Offline")))
            .child(open)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
