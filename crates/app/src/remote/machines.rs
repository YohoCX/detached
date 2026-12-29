//! Every machine Detached works on: how it is reached, its version, who may connect to it.

use std::collections::{HashMap, HashSet};

use detached_core::remote::fingerprint_for;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Machine, Scope, ScopeId};
use kernel::remote::LinkState;
use kernel::remote::devices::{self, Access, Command, Devices, Knock};
use kernel::update;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, row};
use kit::controls::{Button, button};
use kit::patterns::{page, said, setting, settings};

use super::host_update::{HostUpdates, host_updates};
use super::network::manage;
use crate::pages::{self, Page, PageSpec, Place};
use crate::remote::pair::{InviteTarget, open_confirm, own_name};
use crate::remote::{self, HostView};
use crate::util::{self, LOCAL_NAME};
use crate::window::confirm;

struct Waits(fn(&ScopeId, &App) -> usize);

impl Global for Waits {}

/// Counts what waits for the person on the machine of a scope.
pub(crate) fn register_waits(cx: &mut App, count: fn(&ScopeId, &App) -> usize) {
    cx.set_global(Waits(count));
}

/// What is on a machine and what waits there, in a few words.
pub(crate) fn work_on(scope: &ScopeId, answers: bool, cx: &App) -> String {
    let ws = Workspace::get(cx);
    let mut scopes: Vec<_> = ws.scopes_on(scope).collect();
    if !scopes.contains(&scope) {
        scopes.push(scope);
    }
    let mut loaded = false;
    let mut repos = HashSet::new();
    let mut missions = 0;
    for id in &scopes {
        if !ws.loaded_in(id) {
            continue;
        }
        loaded = true;
        for repo in ws.repos_in(id) {
            if repo.worktree_of.is_none() {
                repos.insert(ws.path_key_in(id, &repo.path));
            }
        }
        missions += ws.sessions_in(id).iter().filter(|s| s.visible()).count();
    }
    let waits = cx.try_global::<Waits>().map_or(0, |w| (w.0)(scope, cx));
    let parts: Vec<_> = [
        (missions, "mission", "missions"),
        (waits, "waits for you", "wait for you"),
        (repos.len(), "repository", "repositories"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| kit::fmt::count(n, one, many))
    .collect();
    match (parts.is_empty(), answers, loaded) {
        (true, false, _) => "What is on it shows once it answers".into(),
        (true, true, false) => "Reading what is on it…".into(),
        (true, true, true) => "Nothing on it yet".into(),
        _ => parts.join(", "),
    }
}

pub(super) fn register(cx: &mut App) {
    pages::register(
        cx,
        PageSpec {
            id: pages::MACHINES.into(),
            title: "Machines".into(),
            icon: Icon::Machine,
            place: Place::Menu(30),
            badge: None,
            view,
            whole: false,
            floats: false,
        },
    );
}

fn view(_: &Page, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Machines::new(window, cx)).into()
}

struct Machines {
    updates: HashMap<Machine, Entity<HostUpdates>>,
    fault: Option<String>,
    remotes: Vec<Subscription>,
    _subs: Vec<Subscription>,
}

impl Machines {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = window.window_handle();
        let weak = cx.weak_entity();
        let devices = devices::observe(cx, move |cx| {
            let weak = weak.clone();
            cx.defer(move |cx| {
                _ = handle.update(cx, |_, _, cx| {
                    _ = weak.update(cx, |_, cx| cx.notify());
                });
            });
        });
        // Reads who may connect here for `devices::snapshot`.
        let load = devices::local(cx, Command::List);
        kernel::spawn_entity(cx, async move |this, cx| {
            if let Err(e) = load.await {
                _ = this.update(cx, |this: &mut Self, cx| {
                    this.fault = Some(e.to_string());
                    cx.notify();
                });
            }
        })
        .detach();
        let hosts = remote::Hosts::global(cx);
        let subs = vec![
            devices,
            cx.observe(&hosts, |this, _, cx| this.follow(cx)),
            Workspace::observe(cx, Self::follow),
            Workspace::observe_listings(cx, |_, cx| cx.notify()),
        ];
        let mut page = Self {
            updates: HashMap::new(),
            fault: None,
            remotes: vec![],
            _subs: subs,
        };
        page.follow(cx);
        page
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let hosts = remote::hosts(cx);
        self.remotes = (hosts.iter())
            .map(|h| cx.observe(&h.remote, |this, _, cx| this.follow_updates(cx)))
            .collect();
        self.follow_updates(cx);
    }

    /// A machine tells its version and what is new for it while online or on an older protocol.
    fn follow_updates(&mut self, cx: &mut Context<Self>) {
        let mut entries: Vec<(Scope, bool)> = (remote::hosts(cx).iter())
            .map(|h| (h.remote.read(cx).scope().clone(), can_update(&h.state)))
            .collect();
        if update::serving_host(cx) {
            let ws = Workspace::get(cx);
            if let Some(scope) = ws.scope_in(ws.local_id()).cloned() {
                entries.push((scope, true));
            }
        }
        self.updates.retain(|machine, entity| {
            entries.iter().any(|(scope, reachable)| {
                scope.id().machine == *machine && (*reachable || entity.read(cx).active())
            })
        });
        for (scope, reachable) in entries {
            let machine = scope.id().machine.clone();
            if let Some(entity) = self.updates.get(&machine) {
                entity.update(cx, |host, cx| host.set_scope(scope, reachable, cx));
            } else if reachable {
                self.updates.insert(machine, host_updates(scope, cx));
            }
        }
        cx.notify();
    }

    fn shut_out(&mut self, host: Option<HostView>, endpoint: String, cx: &mut Context<Self>) {
        let done = manage(
            host.as_ref(),
            Command::Revoke {
                endpoint: endpoint.clone(),
            },
            cx,
        );
        let this = cx.weak_entity();
        kernel::spawn(cx, async move |cx| match done.await {
            Ok(_) => cx.update(|cx| {
                if let Some(host) = &host
                    && remote::client_id(cx).as_deref() == Some(&endpoint)
                {
                    remote::forget_saved_host(&host.id, cx);
                }
                _ = this.update(cx, |this, cx| {
                    this.fault = None;
                    cx.notify();
                });
            }),
            Err(e) => crate::tell(&this, cx, e.to_string(), |this, why, cx| {
                this.fault = Some(why.to_owned());
                cx.notify();
                crate::window::in_sight(cx.entity_id(), cx)
            }),
        })
        .detach();
        cx.notify();
    }

    fn machine(
        &self,
        n: usize,
        host: Option<HostView>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = (host.as_ref()).map_or_else(own_name, |h| h.name.clone());
        let scope = match &host {
            Some(host) => host.scope.clone(),
            None => Workspace::get(cx).local_id().clone(),
        };
        let current = Workspace::get(cx).scope().id().machine == scope.machine;
        let (line, tone) = match &host {
            None => (LOCAL_NAME.into(), Tone::Dim),
            Some(host) => (host.link_says(), tone(host)),
        };
        let answers = (host.as_ref()).is_none_or(|h| reach(&h.state) == Reach::Online);
        let row = setting("machine.row", work_on(&scope, answers, cx))
            .says("machine.state", line)
            .tone(tone)
            .when(!current, |r| r.control(open(host.as_ref())))
            .when_some(host.as_ref().and_then(again), |r, button| r.control(button))
            .when(answers, |r| r.control(terminal(host.as_ref())))
            .control(ports(scope.machine.clone()));
        let devices = match &host {
            Some(host) => host.remote.read(cx).devices().cloned(),
            None => devices::snapshot(cx),
        };
        div().id(("machines.machine", n)).test_support().child(
            settings()
                .title(name.clone())
                .child(row)
                .children(self.updates.get(&scope.machine).cloned())
                .children(devices.map(|d| self.visitors(&name, host.as_ref(), d, cx)))
                .when_some(host, |s, host| s.child(forget(&host))),
        )
    }

    fn visitors(
        &self,
        name: &str,
        host: Option<&HostView>,
        devices: Devices,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let me = remote::client_id(cx);
        let now = util::now();
        let writes = host.is_none_or(|h| reach(&h.state) == Reach::Online);
        let wait = devices.pending.iter().enumerate().map(|(n, knock)| {
            let (target, knock) = (target(name, host, cx), knock.clone());
            setting(("machine.waits", n), knock.name.clone())
                .says("state", "Wants in: compare the words")
                .tone(Tone::Waits)
                .control(
                    button("answer", "Compare")
                        .main()
                        .on_click(move |_, window, cx| {
                            open_confirm(target.clone(), Knock::clone(&knock), window, cx);
                        }),
                )
        });
        let may = devices.paired.iter().enumerate().map(|(n, (endpoint, who))| {
            let own = host.is_some() && me.as_deref() == Some(endpoint);
            let seen = seen_line(
                writes,
                devices.online.contains(endpoint),
                devices.last_seen.get(endpoint).copied(),
                now,
            );
            let words = fingerprint_for(endpoint).join(" · ");
            let title = match own {
                true => format!("{who}, this computer"),
                false => who.clone(),
            };
            let asks = match own {
                true => "Shut out this computer?".into(),
                false => format!("Shut out {who}?"),
            };
            let drops = match own {
                true => format!("{name} forgets this computer. To connect again you need a new code from it."),
                false => format!("{who} drops at once. To connect again it needs a new code."),
            };
            let (this, host, endpoint) = (cx.weak_entity(), host.cloned(), endpoint.clone());
            setting(("machine.may", n), title)
                .says("state", format!("{seen}. Its words: {words}"))
                .control(
                    button("shutOut", "Shut out…")
                        .quiet()
                        .disabled(!writes)
                        .on_click(move |_, window, cx| {
                            let (this, host) = (this.clone(), host.clone());
                            let endpoint = endpoint.clone();
                            let go = move |_: &mut Window, cx: &mut App| {
                                let (host, endpoint) = (host.clone(), endpoint.clone());
                                _ = this.update(cx, |this, cx| this.shut_out(host, endpoint, cx));
                            };
                            let (asks, drops) = (asks.clone(), drops.clone());
                            confirm("machine.shutOut", asks, drops, ("Shut out", go))
                                .show(window, cx);
                        }),
                )
        });
        let none = devices.paired.is_empty() && devices.pending.is_empty();
        let off = !devices.enabled;
        settings()
            .children(wait)
            .children(may)
            .when(off, |s| {
                let line = "Other devices cannot connect to it";
                s.child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .child(said("machine.nobody", line, Tone::Dim)),
                        )
                        .child(turn_on(host)),
                )
            })
            .when(none && !off, |s| {
                let line = "Nobody else connects to it yet";
                s.child(said("machine.nobody", line, Tone::Dim))
            })
    }
}

fn forget(host: &HostView) -> impl IntoElement + use<> {
    let (id, name) = (host.id.clone(), host.name.clone());
    setting("machine.forget", format!("Disconnect {name}"))
        .about("Work on it goes on; this computer no longer shows it")
        .control(
            button("forget", "Disconnect…")
                .quiet()
                .on_click(move |_, window, cx| {
                    remote::ask_to_remove(id.clone(), &name, window, cx);
                }),
        )
}

fn target(name: &str, host: Option<&HostView>, cx: &App) -> InviteTarget {
    match host {
        Some(host) => InviteTarget::Remote {
            name: host.name.clone(),
            host_id: host.id.clone(),
            workspace: host.scope.workspace.clone(),
            remote: host.remote.clone(),
        },
        None => InviteTarget::Local {
            name: name.into(),
            host_id: None,
            workspace: Workspace::get(cx).local_id().workspace.clone(),
        },
    }
}

type Act = fn(&mut Window, &mut App);

/// Goes to the machine and does `act` there.
fn there(button: Button, host: Option<&HostView>, act: Act) -> Button {
    let remote = host.map(|h| h.remote.clone());
    button.on_click(move |_, window, cx| remote::go_to_machine(remote.clone(), act, window, cx))
}

fn open(host: Option<&HostView>) -> Button {
    there(button("machine.open", "Open"), host, |window, cx| {
        pages::open(pages::TODAY, window, cx);
    })
}

fn terminal(host: Option<&HostView>) -> Button {
    let button = button("machine.terminal", "Terminal").quiet();
    let act: Act = match host {
        None => |window, cx| {
            window.defer(cx, |window, cx| {
                crate::actions::dispatch(window, cx, "panel.terminalLocal");
            });
        },
        Some(_) => |window, cx| {
            window.defer(cx, |window, cx| {
                crate::actions::dispatch(window, cx, "panel.terminal");
            });
        },
    };
    there(button, host, act)
}

fn ports(machine: Machine) -> Button {
    button("machine.ports", "Ports")
        .quiet()
        .on_click(move |_, window, cx| remote::ports::open_for(machine.clone(), window, cx))
}

fn turn_on(host: Option<&HostView>) -> Button {
    let button = button("machine.letIn", "Turn on…").quiet();
    there(button, host, |_, cx| {
        cx.defer(|cx| crate::settings::open(cx, "remote"));
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    Online,
    Retry,
    Pair,
    Update,
    None,
}

fn can_update(state: &LinkState) -> bool {
    match state {
        LinkState::Online => true,
        LinkState::Incompatible { client, host } => host.protocol < client.protocol,
        _ => false,
    }
}

fn reach(state: &LinkState) -> Reach {
    match state {
        LinkState::Online => Reach::Online,
        LinkState::Connecting
        | LinkState::Reconnecting
        | LinkState::Down
        | LinkState::Refused(Access::Off) => Reach::Retry,
        LinkState::Refused(Access::Revoked | Access::Unknown) => Reach::Pair,
        LinkState::Refused(Access::Gone) => Reach::None,
        LinkState::Incompatible { .. } => Reach::Update,
    }
}

fn seen_line(host_online: bool, device_online: bool, last_seen: Option<i64>, now: i64) -> String {
    if host_online && device_online {
        return "Connected now".into();
    }
    match last_seen {
        Some(at) => format!("Was here {}", util::ago_text(at, now)),
        None => "Has not come yet".into(),
    }
}

fn again(host: &HostView) -> Option<Button> {
    let id = host.id.clone();
    Some(match reach(&host.state) {
        Reach::Online | Reach::None => return None,
        Reach::Pair => button("machine.again", "Connect again")
            .on_click(|_, window, cx| remote::open_connect(window, cx)),
        Reach::Retry => {
            button("machine.again", "Try now").on_click(move |_, _, cx| remote::retry_host(&id, cx))
        }
        Reach::Update => button("machine.again", "Updates")
            .on_click(|_, _, cx| crate::settings::open(cx, "updates")),
    })
}

fn tone(host: &HostView) -> Tone {
    match host.tone() {
        Tone::Good => Tone::Dim,
        tone => tone,
    }
}

impl Render for Machines {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connect = button("machines.connect", "Connect a machine")
            .main()
            .on_click(|_, window, cx| remote::open_connect(window, cx));
        let inside = self.updates.values().map(Entity::entity_id).collect();
        crate::window::shows(cx.entity_id(), inside, cx);
        let hosts = remote::hosts(cx);
        let machines: Vec<_> = std::iter::once(None)
            .chain(hosts.into_iter().map(Some))
            .enumerate()
            .map(|(n, host)| self.machine(n, host, cx))
            .collect();
        page("machines", "Machines")
            .action(connect)
            .children((self.fault.clone()).map(|e| said("machines.fault", e, Tone::Bad)))
            .children(machines)
    }
}

#[cfg(test)]
mod tests {
    use kernel::remote::Version;

    use super::*;

    #[test]
    fn every_link_state_maps_to_its_own_reach_and_offline_host_never_says_connected_now() {
        assert_eq!(reach(&LinkState::Online), Reach::Online);
        assert_eq!(reach(&LinkState::Connecting), Reach::Retry);
        assert_eq!(reach(&LinkState::Reconnecting), Reach::Retry);
        assert_eq!(reach(&LinkState::Down), Reach::Retry);
        assert_eq!(reach(&LinkState::Refused(Access::Off)), Reach::Retry);
        assert_eq!(reach(&LinkState::Refused(Access::Revoked)), Reach::Pair);
        assert_eq!(reach(&LinkState::Refused(Access::Unknown)), Reach::Pair);
        assert_eq!(reach(&LinkState::Refused(Access::Gone)), Reach::None);
        let incompatible = LinkState::Incompatible {
            client: Version::current(),
            host: Version {
                protocol: 0,
                build: "0.10.0".into(),
                plugin_files: false,
                level: 0,
            },
        };
        assert_eq!(reach(&incompatible), Reach::Update);

        assert_eq!(seen_line(true, true, Some(100), 200), "Connected now");
        assert_ne!(seen_line(false, true, Some(100), 200), "Connected now");
        assert!(seen_line(false, true, Some(100), 200).starts_with("Was here "));
        assert_eq!(seen_line(false, true, None, 200), "Has not come yet");
    }
}
