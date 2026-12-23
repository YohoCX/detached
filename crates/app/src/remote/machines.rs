//! Every machine Detached works on: how it is reached, its version, who may connect to it.

use std::collections::HashMap;

use detached_core::remote::fingerprint_for;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Machine, ScopeId};
use kernel::remote::LinkState;
use kernel::remote::devices::{self, Access, Command, Devices, Knock};
use kernel::update;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, row};
use kit::controls::{Button, button};
use kit::patterns::{banner, page, said, setting, settings};

use super::host_update::{HostUpdates, host_updates};
use super::network::manage;
use crate::pages::{self, Page, PageSpec, Place};
use crate::remote::pair::{InviteTarget, default_host_name, open_confirm};
use crate::remote::{self, HostView, live_path};
use crate::util;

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

/// What waits for a yes.
#[derive(Clone, PartialEq)]
enum Asks {
    Forget(String),
    /// The machine, none for this one, and who loses it.
    ShutOut(Option<String>, String),
}

struct Machines {
    updates: HashMap<ScopeId, Entity<HostUpdates>>,
    asks: Option<Asks>,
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
            let loaded = load.await;
            _ = this.update(cx, |this: &mut Self, cx| {
                this.fault = loaded.err().map(|e| e.to_string());
                cx.notify();
            });
        })
        .detach();
        let hosts = remote::Hosts::global(cx);
        let subs = vec![
            devices,
            cx.observe(&hosts, |this, _, cx| this.follow(cx)),
            Workspace::observe(cx, Self::follow),
        ];
        let mut page = Self {
            updates: HashMap::new(),
            asks: None,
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

    /// A machine tells its version and what is new for it once it is connected.
    fn follow_updates(&mut self, cx: &mut Context<Self>) {
        let mut scopes: Vec<_> = (remote::hosts(cx).iter())
            .filter(|h| h.state == LinkState::Online)
            .map(|h| h.remote.read(cx).scope().clone())
            .collect();
        if update::serving_host(cx) {
            let ws = Workspace::get(cx);
            scopes.extend(ws.scope_in(ws.local_id()).cloned());
        }
        self.updates
            .retain(|id, _| scopes.iter().any(|s| s.id() == id));
        for scope in scopes {
            if !self.updates.contains_key(scope.id()) {
                let id = scope.id().clone();
                self.updates.insert(id, host_updates(scope, cx));
            }
        }
        cx.notify();
    }

    fn ask(&mut self, asks: Option<Asks>, cx: &mut Context<Self>) {
        self.asks = asks;
        cx.notify();
    }

    fn shut_out(&mut self, host: Option<HostView>, endpoint: String, cx: &mut Context<Self>) {
        self.asks = None;
        let done = manage(
            host.as_ref(),
            Command::Revoke {
                endpoint: endpoint.clone(),
            },
            cx,
        );
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            _ = this.update(cx, |this, cx| {
                this.fault = done.err().map(|e| e.to_string());
                if let Some(host) = &host
                    && this.fault.is_none()
                    && remote::client_id(cx).as_deref() == Some(&endpoint)
                {
                    remote::forget_saved_host(&host.id, cx);
                }
                cx.notify();
            });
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
        let name = (host.as_ref()).map_or_else(default_host_name, |h| h.name.clone());
        let scope = match &host {
            Some(host) => host.scope.clone(),
            None => Workspace::get(cx).local_id().clone(),
        };
        let current = Workspace::get(cx).scope().id().machine == scope.machine;
        let (line, tone) = match &host {
            None => ("This computer".into(), Tone::Dim),
            Some(host) => state(host, cx),
        };
        let row = setting("machine.row", remote::work_on(&scope, cx))
            .says("machine.state", line)
            .tone(tone)
            .when(!current, |r| r.control(open(host.as_ref())))
            .when_some(host.as_ref(), |r, host| {
                r.when(host.state != LinkState::Online, |r| r.control(again(host)))
            })
            .when(
                (host.as_ref()).is_none_or(|h| h.state == LinkState::Online),
                |r| r.control(terminal(host.as_ref())),
            )
            .control(ports(scope.machine.clone()));
        let devices = match &host {
            Some(host) => host.remote.read(cx).devices().cloned(),
            None => devices::snapshot(cx),
        };
        div().id(("machines.machine", n)).test_support().child(
            settings()
                .title(name.clone())
                .child(row)
                .children(self.updates.get(&scope).cloned())
                .children(devices.map(|d| self.visitors(&name, host.as_ref(), d, cx)))
                .when_some(host, |s, host| s.child(self.forget(&host, cx))),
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
        let (id, now) = (host.map(|h| h.id.clone()), util::now());
        let writes = host.is_none_or(|h| h.state == LinkState::Online);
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
            let asks = Asks::ShutOut(id.clone(), endpoint.clone());
            let sure = self.asks.as_ref() == Some(&asks);
            let seen = match devices.last_seen.get(endpoint) {
                _ if devices.online.contains(endpoint) => "Connected now".into(),
                Some(at) => format!("Was here {}", util::ago_text(*at, now)),
                None => "Has not come yet".into(),
            };
            let words = fingerprint_for(endpoint).join(" · ");
            let title = match own {
                true => format!("{who}, this computer"),
                false => who.clone(),
            };
            let drops = match own {
                true => format!("{name} forgets this computer. To connect again you need a new code from it."),
                false => format!("{who} drops at once. To connect again it needs a new code."),
            };
            let (host, endpoint) = (host.cloned(), endpoint.clone());
            setting(("machine.may", n), title)
                .says("state", format!("{seen}. Its words: {words}"))
                .control(
                    button("shutOut", "Shut out")
                        .quiet()
                        .disabled(!writes)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ask(Some(asks.clone()), cx);
                        })),
                )
                .when(sure, |r| {
                    r.under(sure_of(
                        drops,
                        "Shut out",
                        cx.listener(move |this, _, _, cx| {
                            this.shut_out(host.clone(), endpoint.clone(), cx);
                        }),
                        cx,
                    ))
                })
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

    fn forget(&self, host: &HostView, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (id, name) = (host.id.clone(), host.name.clone());
        let asks = Asks::Forget(id.clone());
        let sure = self.asks.as_ref() == Some(&asks);
        setting("machine.forget", format!("Disconnect {name}"))
            .about("Work on it goes on; this computer no longer shows it")
            .control(button("forget", "Disconnect").quiet().on_click(
                cx.listener(move |this, _, _, cx| this.ask(Some(asks.clone()), cx)),
            ))
            .when(sure, |r| {
                r.under(sure_of(
                    format!("Its missions leave the menu. To connect again you need a new code from {name}."),
                    "Disconnect",
                    cx.listener(move |this, _, window, cx| {
                        this.asks = None;
                        remote::remove_host(&id, window, cx);
                        cx.notify();
                    }),
                    cx,
                ))
            })
    }
}

fn sure_of(
    text: String,
    yes: &'static str,
    go: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    cx: &Context<Machines>,
) -> impl IntoElement {
    let keep = cx.listener(|this: &mut Machines, _, _, cx| this.ask(None, cx));
    banner("sure", text)
        .tone(Tone::Waits)
        .button(button("keep", "Keep").quiet().on_click(keep))
        .button(button("yes", yes).bad().on_click(go))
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

fn go_to(host: Option<&HostView>) -> impl Fn(&mut App) + 'static {
    let remote = host.map(|h| h.remote.clone());
    move |cx| match &remote {
        Some(remote) => remote::switch_to_host(remote.clone(), cx),
        None => remote::switch_to_local(cx),
    }
}

fn open(host: Option<&HostView>) -> Button {
    let go = go_to(host);
    button("machine.open", "Open").on_click(move |_, window, cx| {
        go(cx);
        pages::open(pages::TODAY, window, cx);
    })
}

fn terminal(host: Option<&HostView>) -> Button {
    let go = go_to(host);
    button("machine.terminal", "Terminal")
        .quiet()
        .on_click(move |_, window, cx| {
            go(cx);
            window.defer(cx, |window, cx| {
                crate::actions::dispatch(window, cx, "panel.terminal");
            });
        })
}

fn ports(machine: Machine) -> Button {
    button("machine.ports", "Ports")
        .quiet()
        .on_click(move |_, window, cx| remote::ports::open_for(machine.clone(), window, cx))
}

fn turn_on(host: Option<&HostView>) -> Button {
    let go = go_to(host);
    button("machine.letIn", "Turn on…")
        .quiet()
        .on_click(move |_, _, cx| {
            go(cx);
            cx.defer(|cx| crate::settings::open(cx, "remote"));
        })
}

fn again(host: &HostView) -> Button {
    let remote = host.remote.clone();
    let lost = matches!(host.state, LinkState::Refused(_));
    match lost {
        true => button("machine.again", "Connect again")
            .on_click(|_, window, cx| remote::open_connect(window, cx)),
        false => {
            button("machine.again", "Try now").on_click(move |_, _, cx| remote.read(cx).retry())
        }
    }
}

/// How the machine is reached, or why it is not.
fn state(host: &HostView, cx: &App) -> (String, Tone) {
    let line = match &host.state {
        LinkState::Online => {
            return match live_path(&host.id, cx).or_else(|| host.path.clone()) {
                Some(path) => (path.line(), Tone::Dim),
                None => ("Connected".into(), Tone::Dim),
            };
        }
        LinkState::Connecting | LinkState::Reconnecting => {
            return ("Connecting".into(), Tone::Runs);
        }
        LinkState::Down => match host.last_seen_at {
            Some(at) => format!(
                "Does not answer. It was here {}",
                util::ago_text(at, util::now())
            ),
            None => "Does not answer. Check that it is on and online".into(),
        },
        LinkState::Refused(Access::Revoked) => "It has shut this computer out".into(),
        LinkState::Refused(Access::Off) => {
            "It lets nobody in now. Turn that on in its Settings, Network".into()
        }
        LinkState::Refused(Access::Unknown) => "It does not know this computer".into(),
        LinkState::Incompatible { .. } => "It has another version of Detached. Update both".into(),
    };
    (line, Tone::Bad)
}

impl Render for Machines {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connect = button("machines.connect", "Connect a machine")
            .main()
            .on_click(|_, window, cx| remote::open_connect(window, cx));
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
