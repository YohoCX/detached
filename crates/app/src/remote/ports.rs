//! Desktop port forwards (`Forwards`), title-bar `⇄ n` pill, Ports screen and ready-process toast.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::pin::pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex as SyncMutex};

use detached_core::error::{Error, Result};
use detached_remote::{EndpointAddr, Forward, PathKind};
use futures::future::{Either, select};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClipboardItem, Context, Empty, Entity, Focusable,
    FontWeight, Global, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::activity::{Activity, Level, Notice, ToastAction, ToastSignal};
use kernel::calls::{Machine, Scope, ScopeId};
use kernel::ports::{self as kports, Owner, Port};
use kernel::proc;
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, Remote};
use kernel::resource::{Interest, Resource};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::overlay::{self, Kind as LayerKind, Layer};
use ui::screen::{self, Row, Screen};
use ui::theme::{mono, segment};
use ui::{self, Signal, radius, space, text, theme};

use super::{Hosts, host_addr, host_for, host_name, is_host_removed, set_host_forwards};
use crate::keymap;
use crate::repos::LOCAL_NAME;

pub const MAX_FORWARDS_PER_HOST: usize = 32;
const SCREEN_ID: &str = "ports";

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

struct Entry {
    local: u16,
    state: ForwardState,
    active: usize,
    last_error: Option<String>,
    addr: Option<Arc<SyncMutex<EndpointAddr>>>,
    forward: Option<Forward>,
    generation: u64,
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
    entries: BTreeMap<(String, u16), Entry>,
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
            .filter(|((id, _), entry)| {
                id == host_id && !matches!(entry.state, ForwardState::Failed(_))
            })
            .map(|((_, remote), entry)| (*remote, entry.local))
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
                self.entries.retain(|(id, _), _| id != &host_id);
                changed = true;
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
                LinkState::Refused(Access::Revoked | Access::Off | Access::Unknown) => {
                    self.entries.retain(|(id, _), _| id != &host_id);
                    changed = true;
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
                Activity::global(cx).update(cx, |activity, cx| {
                    activity.notify(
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
                });
            })
            .ok();
        })
        .detach();
    }

    fn start_inner(
        &mut self,
        host_id: String,
        remote: u16,
        local: u16,
        open_after: bool,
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
            if open_after {
                cx.open_url(&format!("http://localhost:{local}"));
            }
            return;
        }
        let count_for_host = self
            .entries
            .iter()
            .filter(|((id, r), _)| id == &host_id && *r != remote)
            .count();
        if count_for_host >= MAX_FORWARDS_PER_HOST {
            Activity::global(cx).update(cx, |a, cx| {
                a.say(
                    format!("At most {MAX_FORWARDS_PER_HOST} forwards per host."),
                    true,
                    cx,
                );
            });
            return;
        }

        self.next_gen += 1;
        let generation = self.next_gen;
        let requested = if local == 0 { remote } else { local };
        let (addr_slot, bind_task) = if let Some(opener) = self.opener.clone() {
            (None, opener(host_id.clone(), remote, requested, cx))
        } else {
            let Some(addr) = host_addr(&host_id, cx) else {
                Activity::global(cx).update(cx, |a, cx| {
                    a.say("Host connection address is unavailable.", true, cx);
                });
                return;
            };
            let slot = Arc::new(SyncMutex::new(addr));
            let dial_slot = slot.clone();
            let link = super::client(cx);
            let task = cx.spawn(async move |_, _| {
                let link = link.await?;
                link.forward(dial_slot, remote, requested)
                    .await
                    .map_err(|e| Error::Other(e.to_string()))
            });
            (Some(slot), task)
        };

        // Drop any previous listener for this key before binding a replacement.
        self.entries.insert(
            key.clone(),
            Entry {
                local: requested,
                state: ForwardState::Starting,
                active: 0,
                last_error: None,
                addr: addr_slot,
                forward: None,
                generation,
                _watch: None,
            },
        );
        cx.notify();

        kernel::spawn_entity(cx, async move |this, cx| {
            let result = bind_task.await;
            this.update(cx, |this, cx| {
                let Some(entry) = this.entries.get_mut(&key) else {
                    return;
                };
                if entry.generation != generation {
                    return;
                }
                match result {
                    Ok(forward) => {
                        let bound = forward.local;
                        let fell_back = requested != 0 && bound != requested;
                        if fell_back {
                            Activity::global(cx).update(cx, |a, cx| {
                                a.say(
                                    format!(
                                        "Port {requested} was in use; forwarding :{remote} on localhost:{bound}"
                                    ),
                                    false,
                                    cx,
                                );
                            });
                        }
                        let mut active_rx = forward.active.clone();
                        let mut error_rx = forward.last_error.clone();
                        let active = *active_rx.borrow();
                        let online = Self::host_online(&host_id, cx);
                        entry.local = bound;
                        entry.active = active;
                        entry.last_error = None;
                        entry.state = if online {
                            ForwardState::Listening
                        } else {
                            ForwardState::Offline
                        };
                        let watch_key = key.clone();
                        let watch = kernel::spawn_entity(cx, async move |this, cx| {
                            loop {
                                let event = {
                                    let a = pin!(active_rx.changed());
                                    let e = pin!(error_rx.changed());
                                    match select(a, e).await {
                                        Either::Left((Ok(()), _)) => Some(true),
                                        Either::Right((Ok(()), _)) => Some(false),
                                        _ => None,
                                    }
                                };
                                match event {
                                    Some(true) => {
                                        let count = *active_rx.borrow();
                                        let res = this.update(cx, |this, cx| {
                                            if let Some(entry) = this.entries.get_mut(&watch_key)
                                                && entry.generation == generation
                                            {
                                                entry.active = count;
                                                cx.notify();
                                            }
                                        });
                                        if res.is_err() {
                                            break;
                                        }
                                    }
                                    Some(false) => {
                                        let err = error_rx.borrow().clone();
                                        let res = this.update(cx, |this, cx| {
                                            let Some(entry) = this.entries.get_mut(&watch_key)
                                            else {
                                                return;
                                            };
                                            if entry.generation != generation {
                                                return;
                                            }
                                            let changed = entry.last_error != err;
                                            entry.last_error = err.clone();
                                            if changed && let Some(msg) = err {
                                                let text = if entry.state == ForwardState::Offline {
                                                    format!(
                                                        "Forward localhost:{} → :{remote} is offline: {msg}",
                                                        entry.local
                                                    )
                                                } else {
                                                    format!(
                                                        "Forward localhost:{} → :{remote}: {msg}",
                                                        entry.local
                                                    )
                                                };
                                                Activity::global(cx)
                                                    .update(cx, |a, cx| a.say(text, true, cx));
                                            }
                                            cx.notify();
                                        });
                                        if res.is_err() {
                                            break;
                                        }
                                    }
                                    None => break,
                                }
                            }
                        });
                        entry.forward = Some(forward);
                        entry._watch = Some(watch);
                        if persist || fell_back {
                            this.persist_host(&host_id, cx);
                        }
                        if open_after {
                            cx.open_url(&format!("http://localhost:{bound}"));
                        }
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        entry.state = ForwardState::Failed(msg.clone());
                        entry.last_error = Some(msg.clone());
                        Activity::global(cx).update(cx, |a, cx| {
                            a.say(format!("Could not forward :{remote}: {msg}"), true, cx);
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn stop_inner(&mut self, host_id: &str, remote: u16, cx: &mut Context<Self>) {
        if self.entries.remove(&(host_id.to_owned(), remote)).is_some() {
            self.persist_host(host_id, cx);
            cx.notify();
        }
    }

    fn drop_host_inner(&mut self, host_id: &str, cx: &mut Context<Self>) {
        let before = self.entries.len();
        self.entries.retain(|(id, _), _| id != host_id);
        if self.entries.len() != before {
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
    let forwards = Forwards::global(cx);
    forwards.update(cx, |f, cx| {
        f.start_inner(host_id, remote, local, open_after, true, cx);
    });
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
                f.start_inner(host_id.to_owned(), remote, local, false, false, cx);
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

// ---------------------------------------------------------------------------
// Title-bar `⇄ n` pill
// ---------------------------------------------------------------------------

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
        let t = theme(cx);
        let open = is_open(window, cx);
        let chord = keymap::chord_for_in("ports.open", window, cx);
        let label = format!("⇄ {count}");
        let aria = if offline {
            format!("{label} forwarded ports · host offline")
        } else {
            format!("{label} forwarded ports")
        };
        let tip = if chord.is_empty() {
            format!("{aria} — Ports")
        } else {
            format!("{aria} — Ports ({chord})")
        };
        let tip = SharedString::from(tip);
        ui::pressable_shrink("ports.pill")
            .test_support()
            .role(Role::Button)
            .aria_label(aria)
            .aria_description(if offline { "offline" } else { "listening" })
            .h(segment::height())
            .px(space::MD)
            .gap(space::XS)
            .rounded(radius::PILL)
            .border_1()
            .border_color(if offline { t.wait } else { t.line })
            .bg(if open { t.selected_inactive } else { t.card })
            .hover(|s| s.bg(t.card_hover))
            .font_family(mono(cx))
            .text_size(text::label())
            .font_weight(FontWeight::MEDIUM)
            .text_color(if offline { t.wait } else { t.fg })
            .when(!open, |b| {
                b.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_hint_click(|_, window, cx| open_from_pill(window, cx))
            .when(offline, |d| d.child(ui::signal_dot(Signal::Wait, cx)))
            .child(label)
            .into_any_element()
    }
}

fn open_from_pill(window: &mut Window, cx: &mut App) {
    if is_open(window, cx) {
        overlay::close(window, cx);
        return;
    }
    let active = Workspace::get(cx).scope().id().machine.clone();
    let machine = match active {
        Machine::Host(ref id) if host_count(id, cx) > 0 => active,
        _ => first_forwarded_host(cx).map_or(active, Machine::Host),
    };
    screen::toggle(build_screen(machine, cx), window, cx);
}

// ---------------------------------------------------------------------------
// Ports screen
// ---------------------------------------------------------------------------

fn is_open(window: &Window, cx: &App) -> bool {
    overlay::of(window, cx).is_some_and(|o| {
        o.read(cx)
            .active()
            .is_some_and(|id| id == SCREEN_ID || id.starts_with("ports."))
    })
}

pub fn toggle_active(window: &mut Window, cx: &mut App) {
    if is_open(window, cx) {
        overlay::close(window, cx);
        return;
    }
    let machine = Workspace::get(cx).scope().id().machine.clone();
    screen::toggle(build_screen(machine, cx), window, cx);
}

pub fn open_for(machine: Machine, window: &mut Window, cx: &mut App) {
    screen::open(build_screen(machine, cx), window, cx);
}

fn scope_for_machine(machine: &Machine, cx: &App) -> Option<Scope> {
    match machine {
        Machine::Local => Some(Scope::local(
            Workspace::get(cx).local_id().workspace.clone(),
        )),
        Machine::Host(id) => {
            let active = Workspace::get(cx).scope();
            if &active.id().machine == machine {
                return Some(active.clone());
            }
            let target = ScopeId {
                machine: Machine::Host(id.clone()),
                workspace: String::new(),
            };
            host_for(&target, cx).map(|h| h.remote.read(cx).scope().clone())
        }
    }
}

fn machine_title(machine: &Machine, cx: &App) -> String {
    match machine {
        Machine::Local => LOCAL_NAME.into(),
        Machine::Host(id) => host_name(id, cx).into(),
    }
}

struct PortsScreenState {
    machine: Machine,
    resource: Option<Entity<Resource<Vec<Port>>>>,
    _interest: Option<Interest<Vec<Port>>>,
    _subs: [Subscription; 2],
}

impl PortsScreenState {
    fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let resource = scope_for_machine(&machine, cx).map(|scope| kports::listening(cx, scope));
        let interest = resource.as_ref().map(|r| Interest::view(r.clone(), cx));
        let forwards = Forwards::global(cx);
        let hosts = Hosts::global(cx);
        Self {
            machine,
            resource,
            _interest: interest,
            _subs: [
                cx.observe(&forwards, |_, _, cx| cx.notify()),
                cx.observe(&hosts, |_, _, cx| cx.notify()),
            ],
        }
    }

    fn ports(&self, cx: &App) -> Vec<Port> {
        self.resource
            .as_ref()
            .and_then(|r| r.read(cx).value.clone())
            .unwrap_or_default()
    }

    fn host_id(&self) -> Option<&str> {
        match &self.machine {
            Machine::Local => None,
            Machine::Host(id) => Some(id.as_str()),
        }
    }

    fn combined(&self, cx: &App) -> Vec<(u16, Option<Port>, Option<ForwardView>)> {
        let mut by_port: BTreeMap<u16, (Option<Port>, Option<ForwardView>)> = BTreeMap::new();
        for p in self.ports(cx) {
            let port = p.port;
            by_port.entry(port).or_default().0 = Some(p);
        }
        if let Some(host_id) = self.host_id() {
            for fwd in for_host(host_id, cx) {
                let remote = fwd.remote;
                by_port.entry(remote).or_default().1 = Some(fwd);
            }
        }
        let mut items: Vec<(u16, Option<Port>, Option<ForwardView>)> = by_port
            .into_iter()
            .map(|(port, (p, f))| (port, p, f))
            .collect();
        items.sort_by_key(|(port, p, f)| {
            let group = if f.is_some() {
                0u8
            } else {
                match p.as_ref().map(|p| (&p.owner, p.forwardable)) {
                    Some((Owner::Process { .. }, true)) => 1,
                    Some((Owner::Terminal { .. }, true)) => 2,
                    Some((Owner::Other, true)) => 3,
                    _ => 4,
                }
            };
            (group, *port)
        });
        items
    }

    fn rows(&self, filter: SectionFilter, cx: &App) -> Vec<Row> {
        let host_id = self.host_id().map(str::to_owned);
        self.combined(cx)
            .into_iter()
            .filter(|(_, p, f)| match filter {
                SectionFilter::All => true,
                SectionFilter::Forwarded => f.is_some(),
                SectionFilter::Processes => {
                    matches!(p.as_ref().map(|p| &p.owner), Some(Owner::Process { .. }))
                }
                SectionFilter::Terminals => {
                    matches!(p.as_ref().map(|p| &p.owner), Some(Owner::Terminal { .. }))
                }
                SectionFilter::Other => {
                    matches!(p.as_ref().map(|p| &p.owner), Some(Owner::Other))
                }
            })
            .map(|(port, info, fwd)| {
                build_row(host_id.as_deref(), port, info.as_ref(), fwd.as_ref())
            })
            .collect()
    }

    fn lookup(&self, port: u16, cx: &App) -> (Option<Port>, Option<ForwardView>) {
        let info = self.ports(cx).into_iter().find(|p| p.port == port);
        let fwd = self.host_id().and_then(|id| get(id, port, cx));
        (info, fwd)
    }

    fn detail(&self, row: &Row, cx: &App) -> AnyElement {
        let t = theme(cx);
        let Some(port) = parse_row_port(&row.id) else {
            return div().into_any_element();
        };
        let (info, fwd) = self.lookup(port, cx);
        let host_id = self.host_id().map(str::to_owned);
        let heading = match &fwd {
            Some(f) => format!("localhost:{} → :{port}", f.local),
            None => format!(":{port}"),
        };
        let signal = row_signal(info.as_ref(), fwd.as_ref());
        let status = match &fwd {
            Some(f) => forward_status_long(f),
            None => match info.as_ref() {
                Some(p) if host_id.is_some() && !p.forwardable => {
                    format!("Bound to {} only — cannot be forwarded", p.addr)
                }
                Some(p) => match &p.owner {
                    Owner::Process { ready: true, .. } => format!("Ready · {}", p.addr),
                    Owner::Process { ready: false, .. } => format!("Running · {}", p.addr),
                    Owner::Terminal { .. } => format!("Terminal · {}", p.addr),
                    Owner::Other => format!("Listening on {}", p.addr),
                },
                None => "Not listening".into(),
            },
        };
        let owner_line = info
            .as_ref()
            .map(owner_summary)
            .unwrap_or_else(|| "Not currently listening on host".into());
        let relayed = host_id.as_deref().is_some_and(|id| {
            host_for(
                &ScopeId {
                    machine: Machine::Host(id.to_owned()),
                    workspace: String::new(),
                },
                cx,
            )
            .and_then(|h| h.path)
            .is_some_and(|p| p.kind == PathKind::Relayed)
        });

        let mut actions: Vec<AnyElement> = Vec::new();
        match host_id {
            None => {
                let url = local_url(port, info.as_ref());
                let open_url = url.clone();
                actions.push(
                    ui::primary_button("ports.action.open", "Open", cx)
                        .test_support()
                        .h(segment::height())
                        .on_hint_click(move |_, _, cx| {
                            cx.open_url(&open_url);
                        })
                        .into_any_element(),
                );
                actions.push(
                    ui::quiet_button("ports.action.copy", "Copy URL", cx)
                        .test_support()
                        .h(segment::height())
                        .on_hint_click(move |_, _, cx| copy_url(url.clone(), cx))
                        .into_any_element(),
                );
            }
            Some(host_id) => {
                if let Some(f) = &fwd {
                    let local = f.local;
                    if f.state == ForwardState::Listening {
                        actions.push(
                            ui::primary_button("ports.action.open", "Open", cx)
                                .test_support()
                                .h(segment::height())
                                .on_hint_click(move |_, _, cx| {
                                    cx.open_url(&format!("http://localhost:{local}"));
                                })
                                .into_any_element(),
                        );
                    } else if matches!(f.state, ForwardState::Failed(_)) {
                        let retry_host = host_id.clone();
                        actions.push(
                            ui::primary_button("ports.action.retry", "Retry", cx)
                                .test_support()
                                .h(segment::height())
                                .on_hint_click(move |_, _, cx| {
                                    start(retry_host.clone(), port, local, false, cx);
                                })
                                .into_any_element(),
                        );
                    }
                    if matches!(f.state, ForwardState::Listening | ForwardState::Offline) {
                        actions.push(
                            ui::quiet_button("ports.action.copy", "Copy URL", cx)
                                .test_support()
                                .h(segment::height())
                                .on_hint_click(move |_, _, cx| {
                                    copy_url(format!("http://localhost:{local}"), cx)
                                })
                                .into_any_element(),
                        );
                    }
                    let edit_host = host_id.clone();
                    actions.push(
                        ui::quiet_button("ports.action.edit", "Edit local port…", cx)
                            .test_support()
                            .h(segment::height())
                            .on_hint_click(move |_, window, cx| {
                                open_edit_local_port(edit_host.clone(), port, local, window, cx);
                            })
                            .into_any_element(),
                    );
                    let stop_host = host_id;
                    actions.push(
                        ui::quiet_button("ports.action.stop", "Stop", cx)
                            .test_support()
                            .h(segment::height())
                            .on_hint_click(move |_, _, cx| stop(&stop_host, port, cx))
                            .into_any_element(),
                    );
                } else if info.as_ref().is_none_or(|p| p.forwardable) {
                    let fwd_host = host_id.clone();
                    actions.push(
                        ui::primary_button("ports.action.forward", "Forward", cx)
                            .test_support()
                            .h(segment::height())
                            .on_hint_click(move |_, _, cx| {
                                start(fwd_host.clone(), port, port, false, cx);
                            })
                            .into_any_element(),
                    );
                    let edit_host = host_id;
                    actions.push(
                        ui::quiet_button("ports.action.edit", "Forward to port…", cx)
                            .test_support()
                            .h(segment::height())
                            .on_hint_click(move |_, window, cx| {
                                open_edit_local_port(edit_host.clone(), port, port, window, cx);
                            })
                            .into_any_element(),
                    );
                }
            }
        }

        div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::signal_dot(signal, cx))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(heading),
                    ),
            )
            .child(
                div()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(owner_line),
            )
            .child(
                div()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(status),
            )
            .when_some(info.as_ref().and_then(|p| p.pid), |d, pid| {
                let cmd = info
                    .as_ref()
                    .and_then(|p| p.command.as_deref())
                    .unwrap_or("process");
                d.child(
                    div()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(format!("{cmd} · pid {pid}")),
                )
            })
            .when_some(
                fwd.as_ref()
                    .filter(|f| !matches!(f.state, ForwardState::Failed(_)))
                    .and_then(|f| f.last_error.clone()),
                |d, err| d.child(div().text_size(text::small()).text_color(t.fail).child(err)),
            )
            .when(relayed, |d| {
                d.child(
                    div()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child("via relay: slower"),
                )
            })
            .when(!actions.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(space::SM)
                        .children(actions),
                )
            })
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
enum SectionFilter {
    All,
    Forwarded,
    Processes,
    Terminals,
    Other,
}

fn parse_row_port(id: &str) -> Option<u16> {
    id.strip_prefix("port:")?.parse().ok()
}

fn owner_summary(p: &Port) -> String {
    match &p.owner {
        Owner::Process {
            workspace,
            repo,
            name,
            ..
        } => {
            let repo_name = crate::util::folder_name(repo);
            if workspace.is_empty() {
                format!("{name} · {repo_name}")
            } else {
                format!("{name} · {repo_name} · {workspace}")
            }
        }
        Owner::Terminal { title } => format!("terminal · {title}"),
        Owner::Other => p.command.clone().unwrap_or_else(|| "other".into()),
    }
}

fn row_signal(info: Option<&Port>, fwd: Option<&ForwardView>) -> Signal {
    if let Some(f) = fwd {
        return match f.state {
            ForwardState::Listening => Signal::Ready,
            ForwardState::Starting => Signal::Pulse,
            ForwardState::Offline => Signal::Wait,
            ForwardState::Failed(_) => Signal::Fail,
        };
    }
    match info.map(|p| (&p.owner, p.forwardable)) {
        Some((Owner::Process { ready: true, .. }, true)) => Signal::Ready,
        Some((Owner::Process { ready: false, .. }, true)) => Signal::Pulse,
        _ => Signal::Neutral,
    }
}

fn forward_status_short(f: &ForwardView) -> String {
    match &f.state {
        ForwardState::Listening if f.active > 0 => format!("{} active", f.active),
        ForwardState::Listening => "listening".into(),
        ForwardState::Starting => "starting…".into(),
        ForwardState::Offline => "offline".into(),
        ForwardState::Failed(_) => "failed".into(),
    }
}

fn forward_status_long(f: &ForwardView) -> String {
    match &f.state {
        ForwardState::Listening if f.active > 0 => {
            format!("Listening · {} active", f.active)
        }
        ForwardState::Listening => "Listening".into(),
        ForwardState::Starting => "Starting…".into(),
        ForwardState::Offline => "Offline — waiting for host to reconnect".into(),
        ForwardState::Failed(msg) => format!("Failed: {msg}"),
    }
}

fn build_row(
    host_id: Option<&str>,
    port: u16,
    info: Option<&Port>,
    fwd: Option<&ForwardView>,
) -> Row {
    let disabled = host_id.is_some() && fwd.is_none() && info.is_some_and(|p| !p.forwardable);
    let label = match fwd {
        Some(f) => format!("localhost:{} → :{port}", f.local),
        None => format!(":{port}"),
    };
    let detail = if disabled {
        info.map(|p| format!("bound to {} only", p.addr))
            .unwrap_or_default()
    } else {
        info.map(owner_summary)
            .unwrap_or_else(|| "not listening".into())
    };
    let meta = match fwd {
        Some(f) => forward_status_short(f),
        None if disabled => "LAN only".into(),
        None => match info.map(|p| &p.owner) {
            Some(Owner::Process { ready: true, .. }) => "ready".into(),
            Some(Owner::Process { ready: false, .. }) => "running".into(),
            Some(Owner::Terminal { .. }) => "terminal".into(),
            _ => info.map(|p| p.addr.to_string()).unwrap_or_default(),
        },
    };
    let mut search = format!("{port} {detail}");
    if let Some(f) = fwd {
        search.push_str(&format!(" {}", f.local));
    }
    if let Some(cmd) = info.and_then(|p| p.command.as_deref()) {
        search.push(' ');
        search.push_str(cmd);
    }

    let mut row = Row::new(label)
        .id(format!("port:{port}"))
        .detail(detail)
        .meta(meta)
        .search(search)
        .signal(row_signal(info, fwd))
        .disabled(disabled);

    if !disabled {
        match host_id {
            None => {
                let url = local_url(port, info);
                row = row.open(move |_, cx| cx.open_url(&url));
            }
            Some(host_id) => {
                let host_id = host_id.to_owned();
                if let Some(f) = fwd {
                    let local = f.local;
                    match f.state {
                        ForwardState::Listening => {
                            row = row.open(move |_, cx| {
                                cx.open_url(&format!("http://localhost:{local}"))
                            });
                        }
                        ForwardState::Failed(_) => {
                            row = row.open(move |_, cx| {
                                start(host_id.clone(), port, local, false, cx);
                            });
                        }
                        ForwardState::Starting | ForwardState::Offline => {}
                    }
                } else {
                    row = row.open(move |_, cx| {
                        start(host_id.clone(), port, port, false, cx);
                    });
                }
            }
        }
    }
    row
}

fn local_url(port: u16, info: Option<&Port>) -> String {
    match info.filter(|p| !p.forwardable) {
        Some(p) => match p.addr {
            std::net::IpAddr::V4(ip) => format!("http://{ip}:{port}"),
            std::net::IpAddr::V6(ip) => format!("http://[{ip}]:{port}"),
        },
        None => format!("http://localhost:{port}"),
    }
}

fn copy_url(url: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
    Activity::global(cx).update(cx, |a, cx| a.say(format!("Copied {url}"), false, cx));
}

fn build_screen(machine: Machine, cx: &mut App) -> Screen {
    let is_host = matches!(machine, Machine::Host(_));
    let title = format!("Ports — {}", machine_title(&machine, cx));
    let state = cx.new(|cx| PortsScreenState::new(machine.clone(), cx));

    let all_s = state.clone();
    let proc_s = state.clone();
    let term_s = state.clone();
    let other_s = state.clone();
    let detail_s = state.clone();
    let refresh_s = state.clone();
    let header_machine = machine.clone();

    let mut screen = Screen::new(SCREEN_ID, title)
        .action("ports.open")
        .empty("No listening ports.")
        .open_label(if is_host { "Forward / Open" } else { "Open" })
        .header_extra(move |_, _, cx| {
            let Machine::Host(id) = &header_machine else {
                return Empty.into_any_element();
            };
            let host = host_for(
                &ScopeId {
                    machine: Machine::Host(id.clone()),
                    workspace: String::new(),
                },
                cx,
            );
            let relayed = host
                .as_ref()
                .and_then(|h| h.path.as_ref())
                .is_some_and(|p| p.kind == PathKind::Relayed);
            let t = theme(cx);
            if relayed {
                div()
                    .id("ports.relay")
                    .test_support()
                    .px(space::SM)
                    .py(space::XXS)
                    .rounded(radius::ITEM)
                    .border_1()
                    .border_color(t.line)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child("via relay: slower")
                    .into_any_element()
            } else {
                Empty.into_any_element()
            }
        })
        .section("All", move |cx| all_s.read(cx).rows(SectionFilter::All, cx));

    if is_host {
        let fwd_s = state.clone();
        screen = screen.section("Forwarded", move |cx| {
            fwd_s.read(cx).rows(SectionFilter::Forwarded, cx)
        });
    }

    screen = screen
        .section("Processes", move |cx| {
            proc_s.read(cx).rows(SectionFilter::Processes, cx)
        })
        .section("Terminals", move |cx| {
            term_s.read(cx).rows(SectionFilter::Terminals, cx)
        })
        .section("Other", move |cx| {
            other_s.read(cx).rows(SectionFilter::Other, cx)
        })
        .detail(move |row, _, cx| detail_s.read(cx).detail(row, cx));

    let copy_machine = machine.clone();
    let copy_state = state.clone();
    screen = screen.key("c", "Copy URL", move |row, _, cx| {
        let Some(port) = parse_row_port(&row.id) else {
            return;
        };
        match &copy_machine {
            Machine::Local => {
                let (info, _) = copy_state.read(cx).lookup(port, cx);
                copy_url(local_url(port, info.as_ref()), cx);
            }
            Machine::Host(id) => {
                if let Some(f) = get(id, port, cx)
                    && matches!(f.state, ForwardState::Listening | ForwardState::Offline)
                {
                    copy_url(format!("http://localhost:{}", f.local), cx);
                } else {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.say(format!("Forward :{port} first to copy its URL."), false, cx);
                    });
                }
            }
        }
    });

    if let Machine::Host(host_id) = machine {
        let edit_host = host_id.clone();
        let edit_state = state.clone();
        let stop_host = host_id;
        screen = screen
            .key("e", "Edit port", move |row, window, cx| {
                let Some(port) = parse_row_port(&row.id) else {
                    return;
                };
                let (info, fwd) = edit_state.read(cx).lookup(port, cx);
                if fwd.is_none() && info.is_some_and(|p| !p.forwardable) {
                    return;
                }
                let current = fwd.map_or(port, |f| f.local);
                open_edit_local_port(edit_host.clone(), port, current, window, cx);
            })
            .key("x", "Stop", move |row, _, cx| {
                if let Some(port) = parse_row_port(&row.id) {
                    stop(&stop_host, port, cx);
                }
            });
    }

    screen
        .screen_key("r", "Refresh", move |_, cx| {
            let res = refresh_s.read(cx).resource.clone();
            if let Some(res) = res {
                res.update(cx, |r, cx| r.refresh(cx));
            }
        })
        .watch(&state)
}

fn open_edit_local_port(
    host_id: String,
    remote: u16,
    current_local: u16,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let input = cx.new(|cx| InputState::new(window, cx).default_value(current_local.to_string()));
    input.update(cx, |s, cx| {
        s.focus(window, cx);
        s.select_all(window, cx);
    });
    let focus = input.read(cx).focus_handle(cx);
    let submit_input = input.clone();
    let submit_host = host_id.clone();
    let submit = move |window: &mut Window, cx: &mut App| {
        let raw = submit_input.read(cx).value().trim().to_owned();
        let Ok(local) = raw.parse::<u16>() else {
            Activity::global(cx).update(cx, |a, cx| {
                a.say("Enter a port number between 1 and 65535.", true, cx);
            });
            return;
        };
        if local == 0 {
            Activity::global(cx).update(cx, |a, cx| {
                a.say("Enter a port number between 1 and 65535.", true, cx);
            });
            return;
        }
        start(submit_host.clone(), remote, local, false, cx);
        overlay::back(window, cx);
    };
    let enter_submit = submit.clone();
    let enter_win = window.window_handle();
    let sub = cx.subscribe(&input, move |_, e: &InputEvent, cx| {
        if matches!(e, InputEvent::PressEnter { .. }) {
            let _ = enter_win.update(cx, |_, window, cx| enter_submit(window, cx));
        }
    });
    let holder = cx.new(|_| sub);
    let body_input = input.clone();
    let primary_submit = submit.clone();
    let btn_submit = submit;
    let layer = Layer::new(
        "ports.edit",
        format!("Local port for :{remote}"),
        LayerKind::sheet(overlay::size::SHEET),
        move |_, cx| {
            let _keep = &holder;
            div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .px(space::XL)
                .py(space::LG)
                .child(
                    ui::input(&body_input, cx)
                        .id("ports.edit.input")
                        .aria_label("Local port"),
                )
                .into_any_element()
        },
    )
    .focus(focus)
    .primary(primary_submit)
    .footer(move |_, cx| {
        let s = btn_submit.clone();
        div()
            .px(space::XL)
            .py(space::MD)
            .flex()
            .justify_end()
            .gap(space::SM)
            .child(
                ui::quiet_button("ports.edit.cancel", "Cancel", cx)
                    .test_support()
                    .on_hint_click(|_, w, cx| overlay::back(w, cx)),
            )
            .child(
                ui::primary_button("ports.edit.save", "Forward", cx)
                    .test_support()
                    .on_hint_click(move |_, w, cx| s(w, cx)),
            )
            .into_any_element()
    });
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}

#[cfg(test)]
mod tests {
    use super::parse_ready_port;

    #[test]
    fn parses_loopback_and_wildcard_ports_from_ready_lines() {
        assert_eq!(
            parse_ready_port("Local: http://localhost:5173/"),
            Some(5173)
        );
        assert_eq!(
            parse_ready_port("ready at http://127.0.0.1:8080/api"),
            Some(8080)
        );
        assert_eq!(parse_ready_port("listening on 0.0.0.0:3000"), Some(3000));
        assert_eq!(parse_ready_port("serving on [::1]:4000"), Some(4000));
        assert_eq!(parse_ready_port("bound [::]:9090"), Some(9090));
        assert_eq!(parse_ready_port("LOCALHOST:80"), Some(80));
        assert_eq!(parse_ready_port("listening on 192.168.1.5:5432"), None);
        assert_eq!(parse_ready_port("connected to notlocalhost:5173"), None);
        assert_eq!(parse_ready_port("my-localhost:5173"), None);
        assert_eq!(
            parse_ready_port("notlocalhost:5173 and http://localhost:3000"),
            Some(3000)
        );
        assert_eq!(parse_ready_port("localhost:0"), None);
        assert_eq!(parse_ready_port("started ok"), None);
    }
}
