//! The Agents page: each provider's own CLI, found, checked and logged in from a terminal tab, and an
//! ACP provider's adapter, installed from the catalog, updated and rolled back.

use detached_core::adapters::{self, Cli, Config, CouncilStart, LoginStatus, PROVIDERS};
use detached_core::os::KeepAwake;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::agents::{Agents, Edit, Row, State};
use kernel::calls::{Machine, Scope};
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use crate::terminal;
use ui::key_hints::HintClick;
use ui::page::{Tone, button, card, item, labeled, layout, path, primary, toggle};
use ui::{self, text, theme};

pub(super) fn register_tours(
    cx: &mut App,
    prepare_quota: crate::tour::Prepare,
    prepare_enable: crate::tour::Prepare,
) {
    for provider in PROVIDERS {
        let (Some(tour), Some(target)) = (provider.usage_tour, provider.name_anchor) else {
            continue;
        };
        crate::tour::register_guide(
            cx,
            crate::tour::Guide {
                id: tour.id,
                since: tour.since,
                welcome: false,
                order: 60,
                title: tour.title,
                steps: vec![
                    crate::tour::Step {
                        target: "rail.quota",
                        title: tour.title,
                        body: tour.quota_body,
                        chord: None,
                        prepare: Some(prepare_quota),
                    },
                    crate::tour::Step {
                        target,
                        title: tour.enable_title,
                        body: tour.enable_body,
                        chord: None,
                        prepare: Some(prepare_enable),
                    },
                ],
            },
        );
    }
}

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    provider_page(Workspace::get(cx).scope().clone(), None, window, cx)
}

pub(super) fn provider_page(
    scope: Scope,
    target: Option<&'static str>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let agents = Agents::in_scope(cx, scope.id());
    let config: Config = Settings::in_scope(cx, scope.id())
        .and_then(|settings| settings.block(adapters::BLOCK))
        .unwrap_or_default();
    cx.new(|cx| {
        let paths = PROVIDERS.map(|p| {
            let hint = format!("Path to {}, empty for the one on PATH", p.cli);
            let saved = config.cli.get(p.id).cloned().unwrap_or_default();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(saved)
            })
        });
        let settings = Settings::entity_in(cx, scope.id())
            .map(|settings| cx.observe(&settings, |_, _, cx| cx.notify()));
        Page {
            _agents: cx.observe(&agents, |_, _, cx| cx.notify()),
            _settings: settings,
            agents,
            scope,
            target,
            paths,
            custom_open: [false; PROVIDERS.len()],
            loaded: false,
        }
    })
    .into()
}

struct Page {
    scope: Scope,
    target: Option<&'static str>,
    agents: Entity<Agents>,
    paths: [Entity<InputState>; PROVIDERS.len()],
    custom_open: [bool; PROVIDERS.len()],
    loaded: bool,
    _agents: Subscription,
    _settings: Option<Subscription>,
}

fn send(scope: &Scope, edit: Edit, cx: &App) {
    let done = scope.edit_agents(cx, edit);
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
        }
    })
    .detach();
}

impl Page {
    fn run(&self, id: &'static str, install: bool, line: &str, w: &mut Window, cx: &mut App) {
        if Workspace::get(cx).scope().id() != self.scope.id() {
            return;
        }
        if !self.scope.is_connected() {
            kernel::activity::say("Host workspace is disconnected", true, cx);
            return;
        }
        if self.scope.id().is_local() {
            terminal::run(line, w, cx);
        } else {
            terminal::run_host_agent(self.scope.clone(), id.into(), install, w, cx);
        }
        crate::settings::close(cx);
    }
}

/// The adapter's version and the kept one, or what its install is doing.
fn adapter(r: &Row) -> String {
    let name = r.provider.adapter().unwrap_or_default();
    match (&r.state, &r.installed.current) {
        (State::Failed(e), _) => e.clone(),
        (State::Downloading { received, total }, _) => match total {
            Some(t) if *t > 0 => format!("Downloading {name}: {}%", received * 100 / t),
            _ => format!("Downloading {name}: {:.1} MB", *received as f64 / 1e6),
        },
        (State::Verifying, _) => format!("Verifying {name}…"),
        (State::Idle, None) => format!("{name} is not installed."),
        (State::Idle, Some(v)) => match &r.installed.previous {
            Some(p) => format!("{name} {v} · {p} kept for rollback"),
            None => format!("{name} {v}"),
        },
    }
}

impl Page {
    fn provider(
        &self,
        i: usize,
        r: &Row,
        a: &Agents,
        config: &Config,
        switch: AnyElement,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let (p, id) = (r.provider, r.provider.id);
        let on = config.shows(p);
        let has_adapter = config.adapter(p).is_some();
        let el = |what: &str| SharedString::from(format!("agents.{id}.{what}"));
        let offer = a
            .offer(id)
            .filter(|e| r.installed.current.as_ref() != Some(&e.version));
        let adapter_head = item(
            div()
                .child("Adapter")
                .child(
                    labeled(el("adapter"), adapter(r))
                        .text_size(text::small())
                        .text_color(match r.state {
                            State::Failed(_) => t.error,
                            _ => t.muted,
                        }),
                )
                .children(offer.filter(|_| !r.busy()).map(|e| {
                    let name = p.adapter().unwrap_or_default();
                    let text = format!("{name} {} is available.", e.version);
                    labeled(el("offer"), text)
                        .text_size(text::small())
                        .text_color(t.success)
                })),
            None,
            cx,
        );
        let mut adapter_actions = Vec::new();
        if let Some(offer) = offer.filter(|_| !r.busy()) {
            let version = offer.version.clone();
            let label = if r.installed.current.is_some() {
                "Update"
            } else {
                "Install"
            };
            adapter_actions.push(
                primary(el("install"), label, on, cx, move |p, _, cx| {
                    send(&p.scope, Edit::Install(id.into(), version.clone()), cx)
                })
                .into_any_element(),
            );
        }
        if let Some(op) = r.install_op {
            adapter_actions.push(
                button(el("cancel"), "Cancel", true, cx, move |p, _, cx| {
                    send(
                        &p.scope,
                        Edit::Cancel {
                            provider: id.into(),
                            op,
                        },
                        cx,
                    )
                })
                .into_any_element(),
            );
        }
        if r.installed.previous.is_some() && !r.busy() {
            adapter_actions.push(
                button(el("rollback"), "Roll back", on, cx, move |p, _, cx| {
                    send(&p.scope, Edit::Rollback(id.into()), cx)
                })
                .into_any_element(),
            );
        }
        let adapter_row = match adapter_actions.len() {
            0 => adapter_head,
            1 => adapter_head.children(adapter_actions),
            _ => ui::page::item_actions(adapter_head, adapter_actions),
        };
        let verdict = r.verdict(config, a.catalog.as_ref());
        let c = p.cli;
        let (cli, said) = match r.cli.as_ref().map(|c| (&c.path, &c.version)) {
            None if !on => (
                "Not checked while off.".into(),
                "Not checked while off".into(),
            ),
            None => (format!("{c} was not found."), "Not found".to_string()),
            Some((path, None)) => (
                format!("{} printed no version.", path.display()),
                "Printed no version".into(),
            ),
            Some((path, Some(v))) => match &verdict {
                Some(Cli::Old(need)) => {
                    let s = format!("{c} {v} is older than {need}: update {c}.");
                    (s.clone(), s)
                }
                Some(Cli::Blocked) => {
                    let of = if has_adapter { " for this adapter" } else { "" };
                    let s = format!(
                        "{c} {v} is blocked{of}: update {c}. The chat warns; isolated councils refuse it."
                    );
                    (s.clone(), s)
                }
                _ => (format!("{c} {v} at {}", path.display()), String::new()),
            },
        };
        let found = r.cli.as_ref();
        let warn = on && (!matches!(verdict, None | Some(Cli::Ok)) || found.is_none());
        let input = self.paths[i].clone();
        let status = found.map_or(LoginStatus::Unknown, |c| c.login);
        let login = found
            .filter(|_| status != LoginStatus::LoggedIn)
            .map(|c| adapters::login(p, &c.path));
        let state = match (on, found, status) {
            (false, ..) => Some(("Off", Tone::Muted)),
            (_, None, _) => Some(("Not found", Tone::Warn)),
            (_, _, LoginStatus::LoggedIn) => Some(("Logged in", Tone::Good)),
            (_, _, LoginStatus::LoggedOut) => Some(("Not logged in", Tone::Warn)),
            _ => None,
        };
        let version = found
            .and_then(|f| f.version.as_ref())
            .filter(|_| on)
            .map(|v| format!("{c} {v}"));
        let header = div()
            .id(el("header"))
            .test_support()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(ui::space::MD)
            .min_h(theme::settings::ROW_MIN_H)
            .px(ui::space::LG)
            .py(ui::space::SM)
            .when(!on, |d| d.tooltip(ui::tooltip::for_text(cli.clone())))
            .child(
                labeled(el("name"), p.name)
                    .font_weight(FontWeight::SEMIBOLD)
                    .relative()
                    .when_some(p.name_anchor, |d, anchor| d.child(ui::anchor(anchor))),
            )
            .children(version.map(|v| {
                div()
                    .font_family(theme::mono(cx))
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(v)
            }))
            .children(state.map(|(label, tone)| {
                div()
                    .id(el("login-status"))
                    .test_support()
                    .aria_label(label)
                    .child(ui::page::state(label, tone, cx))
            }))
            .child(div().flex_1())
            .child(switch);
        if !on {
            return card(None, None, [header], cx);
        }
        let cli = div()
            .id(el("cli"))
            .test_support()
            .aria_label(cli)
            .text_size(text::small())
            .text_color(if warn { t.warning } else { t.muted })
            .map(|d| match found.filter(|_| said.is_empty()) {
                Some(c) => d.child(path(el("found"), c.path.display().to_string(), cx)),
                None => d.child(said),
            });
        let show_path = self.custom_open[i]
            || config.cli.get(id).is_some_and(|p| !p.trim().is_empty())
            || !input.read(cx).value().trim().is_empty();
        let mut cli_actions = Vec::new();
        if let Some(line) = login {
            cli_actions.push(
                primary(el("login"), "Log in", true, cx, move |p, w, cx| {
                    p.run(id, false, &line, w, cx)
                })
                .into_any_element(),
            );
        }
        if let Some(line) = adapters::installer(p).filter(|_| r.cli.is_none()) {
            cli_actions.push(
                primary(
                    el("installer"),
                    "Run installer",
                    true,
                    cx,
                    move |p, w, cx| p.run(id, true, line, w, cx),
                )
                .into_any_element(),
            );
        }
        if !show_path {
            cli_actions.push(
                button(
                    el("customPath"),
                    "Custom path…",
                    true,
                    cx,
                    move |p, _, cx| {
                        p.custom_open[i] = true;
                        cx.notify();
                    },
                )
                .into_any_element(),
            );
        }
        cli_actions.push(
            button(el("rescan"), "Check again", true, cx, |p, _, cx| {
                send(&p.scope, Edit::Scan, cx)
            })
            .into_any_element(),
        );
        let cli_head = item(div().child("CLI").child(cli), None, cx);
        let cli_row = match cli_actions.len() {
            0..=1 => cli_head.children(cli_actions),
            _ => ui::page::item_actions(cli_head, cli_actions),
        };
        let mut rows = vec![header.into_any_element()];
        if let Some(alt) = p.alt_adapter() {
            let scope = self.scope.clone();
            rows.push(
                item("Backend", None, cx)
                    .child(
                        ui::segmented(
                            el("backend"),
                            &[(false, "Direct"), (true, alt)],
                            config.uses_alt_adapter(p),
                            move |enabled, _, cx| {
                                send(&scope, Edit::AltAdapter(id.into(), enabled), cx)
                            },
                            cx,
                        )
                        .test_support(),
                    )
                    .into_any_element(),
            );
        }
        if has_adapter {
            rows.push(adapter_row.into_any_element());
        }
        rows.push(cli_row.into_any_element());
        if show_path {
            let path_row = item("Custom path", None, cx)
                .child(
                    div()
                        .flex_1()
                        .min_w(theme::settings::custom_path_min())
                        .max_w(theme::settings::custom_path_max())
                        .child(ui::input(&input, cx).id(el("path"))),
                )
                .child(button(el("save"), "Save", true, cx, move |p, _, cx| {
                    let path = input.read(cx).value().to_string();
                    send(&p.scope, Edit::Cli(id.into(), path), cx);
                }));
            rows.push(path_row.into_any_element());
        }
        card(None, None, rows, cx)
    }
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Here, not when Settings opens: finding a CLI runs it.
        if !self.loaded && self.scope.is_connected() {
            self.loaded = true;
            send(&self.scope, Edit::Scan, cx);
        }
        let agents = self.agents.clone();
        let a = agents.read(cx);
        let catalog = match &a.catalog {
            Some(c) => format!("Adapters catalog {}.", c.serial),
            None => "The adapters catalog was not checked yet.".into(),
        };
        let check = if a.checking {
            "Checking…"
        } else {
            "Check for updates"
        };
        let about = "Each provider's own CLI, and the adapter an ACP provider runs through.";
        let mut page = layout("settings.agents", "Agents", about, None, cx);
        if let Machine::Host(host) = &self.scope.id().machine {
            page = page.child(ui::page::tag("settings.agents.host", host.clone(), cx));
        }
        let config: Config = Settings::in_scope(cx, self.scope.id())
            .and_then(|s| s.block(adapters::BLOCK))
            .unwrap_or_default();
        let awake = item(
            "Keep awake",
            Some("Auto keeps the host awake during agent turns and plan loops, including checks and quota waits.".into()),
            cx,
        )
        .child(ui::segmented(
            "agents.keepAwake",
            &[
                (KeepAwake::Auto, "Auto"),
                (KeepAwake::On, "On"),
                (KeepAwake::Off, "Off"),
            ],
            Settings::in_scope(cx, self.scope.id()).map_or(KeepAwake::Auto, KeepAwake::read),
            {
                let scope = self.scope.clone();
                move |mode, _, cx| send(&scope, Edit::KeepAwake(mode), cx)
            },
            cx,
        ));
        if self.target.is_none() {
            page = page.child(card(None, None, [awake], cx));
        }
        let switches: Vec<_> = PROVIDERS
            .iter()
            .map(|&p| {
                let (on, id) = (config.shows(p), format!("agents.{}.enabled", p.id));
                let label = format!("Enable {}", p.name);
                toggle(SharedString::from(id), on, label, window, cx)
                    .on_hint_click(cx.listener(move |page, _, _, cx| {
                        send(&page.scope, Edit::Enabled(p.id.into(), !on), cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let a = agents.read(cx);
        for ((i, r), switch) in a.rows.iter().enumerate().zip(switches) {
            if self.target.is_some_and(|target| r.provider.id != target) {
                continue;
            }
            page = page.child(self.provider(i, r, a, &config, switch, cx));
        }
        let options = [
            (CouncilStart::Ask, "Ask"),
            (CouncilStart::Free, "Without asking"),
            (CouncilStart::Never, "Never"),
        ];
        let scope = self.scope.clone();
        let council = item(
            "Agents start Councils and workers",
            Some("Choose whether Detached asks before an agent launches work".into()),
            cx,
        )
        .child(ui::segmented(
            "agents.council",
            &options,
            config.council,
            move |v, _, cx| send(&scope, Edit::Council(v), cx),
            cx,
        ));
        let catalog = item(
            labeled("agents.catalog", catalog),
            Some("Signed list of adapter releases".into()),
            cx,
        )
        .child(button(
            "agents.check",
            check,
            !a.checking,
            cx,
            |p, _, cx| send(&p.scope, Edit::Check, cx),
        ));
        let error = a
            .error
            .clone()
            .map(|e| ui::page::error("agents.error", e, cx));
        let rows = [catalog.into_any_element()].into_iter().chain(error);
        page.child(card(Some("Council"), None, [council], cx))
            .child(card(Some("Adapters"), None, rows, cx))
    }
}
