//! Who may connect to the machine the window works on, and the relays that help them meet.

mod check;
mod relay;

use std::collections::BTreeMap;

use detached_core::error::{Error, Result};
use detached_remote::{PathKind, Relays};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Subscription,
    Task, Window, prelude::FluentBuilder,
};
use kernel::calls::{Scope, SettingsEdit, WriteOutcome};
use kernel::remote::LinkState;
use kernel::remote::devices::{self, Command, Devices};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{button, toggle};
use kit::patterns::{banner, said, setting, settings, settings_page};

use self::check::Check;
use self::relay::Adding;
use crate::remote::{self, HostView, relay_display_name};
use crate::window::confirm;

pub(super) fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Network::new(window, cx)).into()
}

struct Network {
    scope: Scope,
    /// What the system says; none where it cannot start Detached itself.
    start_at_login: Option<bool>,
    /// Closing the door on those who are connected waits for a yes.
    asks_off: bool,
    /// Removing the last or active relay of another machine waits for a yes.
    asks_relays: Option<Relays>,
    adding: Option<Entity<Adding>>,
    check: Option<Entity<Check>>,
    relay_errors: BTreeMap<String, String>,
    info_online: bool,
    info_task: Option<Task<()>>,
    loaded: bool,
    busy: bool,
    fault: Option<String>,
    /// Counts the changes and the machines left, so an answer knows whether it still belongs here.
    run: u64,
    _scope_subs: Vec<Subscription>,
    _subs: Vec<Subscription>,
}

impl Network {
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
        let hosts = remote::Hosts::global(cx);
        let subs = vec![
            devices,
            Workspace::observe(cx, |this, cx| {
                if this.scope.id() != Workspace::get(cx).scope().id() {
                    this.follow(cx);
                }
            }),
            cx.observe(&hosts, |_, _, cx| cx.notify()),
            cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
        ];
        Self {
            scope: Workspace::get(cx).scope().clone(),
            start_at_login: cx.is_test().then_some(false),
            asks_off: false,
            asks_relays: None,
            adding: None,
            check: None,
            relay_errors: BTreeMap::new(),
            info_online: false,
            info_task: None,
            loaded: false,
            busy: false,
            fault: None,
            run: 0,
            _scope_subs: vec![],
            _subs: subs,
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        self.scope = Workspace::get(cx).scope().clone();
        (
            self.asks_off,
            self.asks_relays,
            self.adding,
            self.check,
            self.fault,
        ) = (false, None, None, None, None);
        self.relay_errors.clear();
        self.info_task = None;
        self.info_online = false;
        self.loaded = false;
        self.busy = false;
        self.run += 1;
        self._scope_subs.clear();
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.loaded = true;
        if let Some(host) = self.host(cx) {
            self.info_online = host.state == LinkState::Online;
            let remote = cx.observe(&host.remote, |this, remote, cx| {
                let online = remote.read(cx).state() == &LinkState::Online;
                if online && !this.info_online {
                    this.load_info(cx);
                }
                this.info_online = online;
                cx.notify();
            });
            self._scope_subs.push(remote);
            if let Some(settings) = Settings::entity_in(cx, self.scope.id()) {
                self._scope_subs.push(cx.observe(&settings, |this, _, cx| {
                    this.load_info(cx);
                    cx.notify();
                }));
            }
            if self.info_online {
                self.load_info(cx);
            }
            return;
        }
        if devices::snapshot(cx).is_none() {
            self.run(devices::local(cx, Command::List), |_, _| {}, cx);
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.start_at_login.is_none() {
            #[cfg(target_os = "linux")]
            let login = kernel::blocking::run(cx, crate::owner::service::starts_at_login);
            #[cfg(target_os = "macos")]
            let login =
                kernel::blocking::run(cx, || detached_core::launchd::starts_at_login().map(Some));
            kernel::spawn_entity(cx, async move |this, cx| {
                let login = login.await;
                _ = this.update(cx, |this, cx| {
                    match login {
                        Ok(on) => this.start_at_login = on,
                        Err(e) if this.scope.id().is_local() => this.fault = Some(e.to_string()),
                        Err(_) => {}
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn load_info(&mut self, cx: &mut Context<Self>) {
        if self.scope.id().is_local() || !self.scope.is_connected() {
            return;
        }
        let scope = self.scope.clone();
        let info = scope.remote_info(cx);
        self.info_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(info) = info.await {
                _ = this.update(cx, |this, cx| {
                    if this.scope.id() == scope.id() {
                        this.relay_errors = info.network.relay_errors;
                        cx.notify();
                    }
                });
            }
        }));
    }

    fn relay_errors(&self, cx: &App) -> BTreeMap<String, String> {
        if self.scope.id().is_local() {
            kernel::remote::host_info(cx).network.relay_errors
        } else {
            self.relay_errors.clone()
        }
    }

    fn host(&self, cx: &App) -> Option<HostView> {
        remote::host_for(self.scope.id(), cx)
    }

    fn devices(&self, cx: &App) -> Option<Devices> {
        match self.host(cx) {
            Some(host) => host.remote.read(cx).devices().cloned(),
            None => devices::snapshot(cx),
        }
    }

    fn relays(&self, cx: &App) -> Relays {
        relays(&self.scope, cx)
    }

    /// Runs one change at a time; a failure stays on the page.
    fn run<T: 'static>(
        &mut self,
        work: Task<Result<T>>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        (self.busy, self.fault) = (true, None);
        self.run += 1;
        let run = self.run;
        kernel::spawn_entity(cx, async move |this, cx| match work.await {
            Ok(_) => {
                _ = this.update(cx, |this, cx| {
                    if this.run == run {
                        this.busy = false;
                        then(this, cx);
                        cx.notify();
                    }
                });
            }
            Err(e) => crate::tell(&this, cx, e.to_string(), |this, why, cx| {
                let here = this.run == run;
                if here {
                    (this.busy, this.fault) = (false, Some(why.to_owned()));
                    cx.notify();
                }
                here && crate::window::in_sight(cx.entity_id(), cx)
            }),
        })
        .detach();
        cx.notify();
    }

    fn let_in(&mut self, on: bool, cx: &mut Context<Self>) {
        self.asks_off = false;
        let work = manage(self.host(cx).as_ref(), Command::SetEnabled(on), cx);
        self.run(work, |_, _| {}, cx);
    }

    fn ask_access(&mut self, on: bool, cx: &mut Context<Self>) {
        let connected = self.devices(cx).is_some_and(|d| !d.online.is_empty());
        if on || !(connected || self.host(cx).is_some()) {
            return self.let_in(on, cx);
        }
        self.asks_off = true;
        cx.notify();
    }

    fn save_relays(&mut self, relays: &Relays, cx: &mut Context<Self>) {
        self.asks_relays = None;
        let work = save_relays(&self.scope, relays, cx);
        self.run(work, |_, _| {}, cx);
    }

    /// Warning when changing relays to `next` could cut off the machine in sight.
    fn relay_cutoff(&self, next: &Relays, cx: &App) -> Option<String> {
        let host = self.host(cx)?;
        let empty = !next.public && next.owned.is_empty();
        let active_gone = || {
            let path = remote::live_path(&host.id, cx).or_else(|| host.path.clone());
            if path.is_none_or(|p| p.kind != PathKind::Relayed) {
                return false;
            }
            let Some(route) = remote::live_route(&host.id, cx) else {
                return false;
            };
            let route = route.trim_end_matches('/');
            let has = |list: &Relays| {
                list.owned
                    .iter()
                    .any(|r| r.url.as_str().trim_end_matches('/') == route)
            };
            match has(&self.relays(cx)) {
                true => !has(next),
                false => !next.public,
            }
        };
        (empty || active_gone()).then(|| {
            let name = &host.name;
            format!(
                "{name} may drop this computer and become unreachable. Only someone at {name} can undo it."
            )
        })
    }

    fn access(&self, name: &str, writes: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let devices = self.devices(cx);
        let on = devices.as_ref().is_some_and(|d| d.enabled);
        let reading = match self.host(cx) {
            None => self.busy,
            Some(host) => {
                self.fault.is_none()
                    && matches!(
                        host.state,
                        LinkState::Online | LinkState::Connecting | LinkState::Reconnecting
                    )
            }
        };
        let line = match devices.as_ref() {
            Some(d) => match (d.enabled, d.paired.len()) {
                (true, 0) => "On. None has connected yet".into(),
                (true, n) => format!("On. {} may connect", computers(n)),
                (false, 0) => "Off. A new one needs a code and the same four words".into(),
                (false, n) => format!("Off. {} could connect before", computers(n)),
            },
            None if reading => "Reading…".into(),
            None => "Could not be read".into(),
        };
        let row = setting("network.access.row", "Let other computers in")
            .says("network.access.state", line)
            .control(
                toggle("network.access", "Let other computers in")
                    .on(on)
                    .disabled(!writes || devices.is_none())
                    .on_change(cx.processor(|this, on, _, cx| this.ask_access(on, cx))),
            );
        let mine = self.host(cx).is_some();
        settings()
            .child(row)
            .when(self.asks_off, |s| {
                let who = match mine {
                    true => format!("{name} drops this computer at once. Only someone at {name} can turn it on again."),
                    false => "Everyone who is connected drops at once.".into(),
                };
                s.child(
                    banner("network.access.confirm", who)
                        .tone(Tone::Waits)
                        .button(button("network.access.keep", "Keep").quiet().on_click(
                            cx.listener(|this, _, _, cx| {
                                this.asks_off = false;
                                cx.notify();
                            }),
                        ))
                        .button(
                            button("network.access.off", "Turn off")
                                .bad()
                                .on_click(cx.listener(|this, _, _, cx| this.let_in(false, cx))),
                        ),
                )
            })
            // Only one who lets others in needs it, or one who turned it on before.
            .when(!mine && (on || self.start_at_login == Some(true)), |s| {
                s.children(self.login(cx))
            })
            .when(on, |s| {
                s.child(
                    setting("network.machines", "Who may connect")
                        .about("Each with its last visit, and the way to shut it out")
                        .control(button("network.machines.open", "Machines").on_click(
                            |_, window, cx| {
                                crate::settings::close(cx);
                                crate::pages::open(crate::pages::MACHINES, window, cx);
                            },
                        )),
                )
            })
    }

    fn login(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let on = self.start_at_login?;
        Some(
            setting("network.login.row", "Start at login")
                .about("Others can connect after a restart too")
                .control(
                    toggle("network.login", "Start at login")
                        .on(on)
                        .disabled(self.busy)
                        .on_change(cx.processor(|this, on, _, cx| {
                            let work = remote::set_start_at_login(on, cx);
                            this.run(work, move |this, _| this.start_at_login = Some(on), cx);
                        })),
                ),
        )
    }

    fn relays_section(&self, writes: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let relays = self.relays(cx);
        let errors = self.relay_errors(cx);
        let rows = relays.owned.iter().enumerate().map(|(n, relay)| {
            let name = relay_display_name(relay.url.as_str());
            let words = remote::fingerprint_for(&relay.id.to_string()).join(" · ");
            let (url, title) = (relay.url.clone(), format!("Remove {name}?"));
            let row = setting(("network.relay", n), name);
            let row = match errors.get(relay.url.as_str()) {
                Some(error) => row
                    .says(("network.relay.state", n), error.clone())
                    .tone(Tone::Bad)
                    .tip(words),
                None => row.about(words),
            };
            row.control(
                button("remove", "Remove")
                    .quiet()
                    .disabled(!writes)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let mut next = this.relays(cx);
                        next.owned.retain(|r| r.url != url);
                        let says = match this.relay_cutoff(&next, cx) {
                            Some(warn) => format!(
                                "To add it again you need a new code from its server. {warn}"
                            ),
                            None => "To add it again you need a new code from its server.".into(),
                        };
                        let this = cx.weak_entity();
                        let go = move |_: &mut Window, cx: &mut App| {
                            _ = this.update(cx, |this, cx| this.save_relays(&next, cx));
                        };
                        confirm("network.sure", title.clone(), says, ("Remove", go))
                            .show(window, cx);
                    })),
            )
        });
        let add = button("network.relay.add", "Add your own")
            .disabled(!writes || self.adding.is_some())
            .on_click(cx.listener(|this, _, window, cx| {
                let adding = relay::adding(this.scope.clone(), window, cx);
                this._scope_subs
                    .push(cx.subscribe(&adding, |this, _, _: &relay::Closed, cx| {
                        this.adding = None;
                        cx.notify();
                    }));
                this.adding = Some(adding);
                cx.notify();
            }));
        settings()
            .title("Relays")
            .about("They pass sealed traffic between two computers that cannot reach each other")
            .action(add)
            .child(
                setting("network.public.row", "Public relays")
                    .about("Free, slower than your own")
                    .control(
                        toggle("network.public", "Public relays")
                            .on(relays.public)
                            .disabled(!writes)
                            .on_change(cx.processor(|this, on, _, cx| {
                                let relays = Relays {
                                    public: on,
                                    ..this.relays(cx)
                                };
                                if this.relay_cutoff(&relays, cx).is_some() {
                                    this.asks_relays = Some(relays);
                                    cx.notify();
                                } else {
                                    this.save_relays(&relays, cx);
                                }
                            })),
                    ),
            )
            .when_some(
                self.asks_relays
                    .as_ref()
                    .filter(|next| **next != relays)
                    .and_then(|next| Some((next.clone(), self.relay_cutoff(next, cx)?))),
                |s, (next, who)| {
                    s.child(
                        banner("network.relays.confirm", who)
                            .tone(Tone::Waits)
                            .button(button("network.relays.keep", "Keep").quiet().on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.asks_relays = None;
                                    cx.notify();
                                }),
                            ))
                            .button(button("network.relays.off", "Turn off").bad().on_click(
                                cx.listener(move |this, _, _, cx| this.save_relays(&next, cx)),
                            )),
                    )
                },
            )
            .children(rows)
            .children(self.adding.clone())
    }

    fn check_section(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let run = button("network.check", "Check now").on_click(cx.listener(|this, _, _, cx| {
            this.load_info(cx);
            this.check = Some(check::check(this.scope.clone(), cx));
            cx.notify();
        }));
        settings()
            .child(
                setting("network.check.row", "Check the network")
                    .about("How this computer reaches others, and how fast the relays answer")
                    .control(run),
            )
            .children(self.check.clone())
    }
}

impl Render for Network {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // load when shown, not when settings opens on another page
        if !self.loaded {
            self.load(cx);
        }
        let host = self.host(cx);
        let name = host
            .as_ref()
            .map_or_else(remote::pair::own_name, |h| h.name.clone());
        let inside = self.adding.iter().map(Entity::entity_id).collect();
        crate::window::shows(cx.entity_id(), inside, cx);
        let online = (host.as_ref()).is_none_or(|h| h.state == LinkState::Online);
        let writes = online && !self.busy;
        let title = match &host {
            Some(host) => format!("Network of {}", host.name),
            None => "Network".into(),
        };
        settings_page("settings.remote", title, [])
            .when(!online, |page| {
                page.child(said(
                    "network.offline",
                    format!("{name} is not connected, so nothing can change here"),
                    Tone::Waits,
                ))
            })
            .children((self.fault.clone()).map(|e| said("network.fault", e, Tone::Bad)))
            .child(self.access(&name, writes, cx))
            .child(self.relays_section(writes, cx))
            .child(self.check_section(cx))
    }
}

fn computers(n: usize) -> String {
    kit::fmt::count(n, "computer", "computers")
}

fn relays(scope: &Scope, cx: &App) -> Relays {
    Settings::in_scope(cx, scope.id())
        .and_then(|s| s.block::<Relays>(remote::RELAY_BLOCK))
        .unwrap_or_default()
}

fn save_relays(scope: &Scope, relays: &Relays, cx: &mut App) -> Task<Result<()>> {
    match serde_json::to_value(relays) {
        Ok(value) => {
            let saved = scope.edit_settings(cx, SettingsEdit::RemoteRelays(value));
            cx.spawn(async move |_| saved.await.map(drop))
        }
        Err(e) => Task::ready(Err(Error::Other(e.to_string()))),
    }
}

/// Asks `host`, or this computer without one, to change who may connect to it.
pub(super) fn manage(host: Option<&HostView>, command: Command, cx: &mut App) -> Task<Result<()>> {
    let Some(host) = host else {
        let done = devices::local(cx, command);
        return cx.spawn(async move |_| done.await.map(drop));
    };
    let done = host.remote.read(cx).manage(command, cx);
    cx.spawn(async move |_| match done.await {
        WriteOutcome::Confirmed(_) => Ok(()),
        WriteOutcome::Refused(e) => Err(e),
        WriteOutcome::Unknown => Err(Error::Other(
            "The connection broke before the answer came".into(),
        )),
    })
}
