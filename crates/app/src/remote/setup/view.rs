use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    px,
};
use kernel::remote::devices;

use super::super::pair::{
    error_line, fingerprint_pills, format_countdown, invite_qr_card, section_label, short_id,
    truncate_middle,
};
use super::super::{fingerprint_for, relay_display_name};
use super::{
    InstallKind, ServerCheck, SetupInvite, SetupSheet, SetupStep, fastest_public_ms,
    install_command, relay_domain, shell,
};
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, radius, space, text, theme};

impl SetupSheet {
    fn render_dots(&self, cx: &App) -> AnyElement {
        let t = theme(cx);
        let steps: &[SetupStep] = if self.step == SetupStep::OwnServer || self.own_added {
            &[
                SetupStep::Enable,
                SetupStep::Relays,
                SetupStep::OwnServer,
                SetupStep::Invite,
                SetupStep::Done,
            ]
        } else {
            &[
                SetupStep::Enable,
                SetupStep::Relays,
                SetupStep::Invite,
                SetupStep::Done,
            ]
        };
        let active_idx = steps.iter().position(|s| *s == self.step).unwrap_or(0);
        div()
            .flex()
            .items_center()
            .gap(space::XS)
            .children(steps.iter().enumerate().map(|(i, _)| {
                let (w, color) = if i == active_idx {
                    (px(14.), t.fg)
                } else if i < active_idx {
                    (space::SM, t.ready_dot)
                } else {
                    (space::SM, t.line)
                };
                div().h(space::SM).w(w).rounded(radius::PILL).bg(color)
            }))
            .into_any_element()
    }

    pub(super) fn render_header(&self, cx: &App) -> AnyElement {
        let now = cx.background_executor().now();
        let name = &self.host_name;
        let (signal, title, sub): (Option<Signal>, String, String) = match self.step {
            SetupStep::Enable => (
                None,
                if devices::snapshot(cx).is_some_and(|state| state.enabled) {
                    "Remote access is on"
                } else {
                    "Enable remote access"
                }
                .into(),
                format!("Let your other devices connect to {name}"),
            ),
            SetupStep::Relays => {
                if !self.relays.public && self.relays.owned.is_empty() {
                    (
                        None,
                        "Direct links only".into(),
                        "Connections need a reachable direct path.".into(),
                    )
                } else {
                    (
                        None,
                        "Relays configured".into(),
                        "A route is confirmed after a device connects.".into(),
                    )
                }
            }
            SetupStep::OwnServer => (
                None,
                "Add your own server (optional)".into(),
                "Install detached-server and paste its one-time code".into(),
            ),
            SetupStep::Invite => match &self.invite {
                SetupInvite::Ready { deadline, .. } => (
                    None,
                    "Invite your first device".into(),
                    format!(
                        "One-time invitation for {name} · {}",
                        format_countdown(deadline.saturating_duration_since(now))
                    ),
                ),
                SetupInvite::Knocking { deadline, .. } => (
                    Some(Signal::Wait),
                    "Confirm new device".into(),
                    format!(
                        "A device knocked · {}",
                        format_countdown(deadline.saturating_duration_since(now))
                    ),
                ),
                SetupInvite::Expired => (
                    Some(Signal::Fail),
                    "Invite your first device".into(),
                    "Invitation expired — generate a fresh one".into(),
                ),
                _ => (
                    None,
                    "Invite your first device".into(),
                    format!("One-time invitation for {name}"),
                ),
            },
            SetupStep::Done => (
                Some(Signal::Ready),
                "Remote access is on".into(),
                format!("{name} is ready to reach from your other devices"),
            ),
        };
        let t = theme(cx);
        div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .children(signal.map(|s| ui::signal_dot(s, cx)))
                            .child(
                                div()
                                    .id("remote.setup.title")
                                    .test_support()
                                    .aria_label(title.clone())
                                    .truncate()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(title),
                            ),
                    )
                    .child(self.render_dots(cx)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(sub),
            )
            .into_any_element()
    }

    fn relay_summary(&self) -> String {
        let mut parts: Vec<String> = self
            .relays
            .owned
            .iter()
            .map(|r| {
                let host = relay_display_name(r.url.as_str());
                match self.latencies.get(r.url.as_str()).and_then(|ms| *ms) {
                    Some(ms) => format!("{host} ({ms} ms)"),
                    None => host,
                }
            })
            .collect();
        if self.relays.public {
            let label = match fastest_public_ms(&self.relays, &self.latencies) {
                Some(ms) => format!("Public relays (n0 · {ms} ms)"),
                None => "Public relays (n0)".into(),
            };
            parts.push(label);
        }
        if parts.is_empty() {
            "Direct only (no relays)".into()
        } else {
            parts.join(" · ")
        }
    }
}

impl Render for SetupSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (body, footer): (AnyElement, AnyElement) = match self.step {
            SetupStep::Enable => {
                let enabled = devices::snapshot(cx).is_some_and(|state| state.enabled);
                let enable_label = if enabled {
                    "Continue"
                } else {
                    "Enable remote access"
                };
                let fp = self
                    .host_id
                    .as_deref()
                    .map(|id| fingerprint_for(id).join(" · "))
                    .unwrap_or_else(|| "generating key…".into());
                let toggle = ui::page::toggle(
                    "remote.setup.startAtLogin",
                    self.start_at_login,
                    "Start at login",
                    window,
                    cx,
                )
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this.start_at_login = !this.start_at_login;
                    this.login_changed = true;
                    cx.notify();
                }));
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        div()
                            .text_size(text::body())
                            .text_color(t.fg)
                            .child("Enable remote access applies immediately. Closing before that leaves the current access setting in place. Closing during a later step leaves remote access on. Devices can connect after pairing."),
                    )
                    .when(cfg!(target_os = "macos"), |body| body.child(
                        "To run a windowless host at login, turn on Start at login in Settings › Remote."
                    ))
                    .when(!cfg!(target_os = "macos"), |body| body.child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::MD)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(space::XXS)
                                    .child(
                                        div()
                                            .text_size(text::body())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child("Keep running without a window"),
                                    )
                                    .child(
                                        div()
                                            .text_size(text::small())
                                            .text_color(t.muted)
                                            .child("Detached runs as a background service under systemd --user so your other devices stay connected when you close this window."),
                                    ),
                            )
                            .child(
                                ui::card_inset(div(), cx)
                                    .px(space::MD)
                                    .py(space::MD)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(space::XXS)
                                            .child(
                                                div()
                                                    .text_size(text::small())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.fg)
                                                    .child("Start at login"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(text::label())
                                                    .text_color(t.muted)
                                                    .child("Enables detached.service and loginctl enable-linger so the host runs after reboot without a graphical login."),
                                            ),
                                    )
                                    .child(toggle.flex_none()),
                            ),
                    ))
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(space::MD)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(space::XXS)
                                    .child(section_label("This host", cx))
                                    .child(
                                        div()
                                            .text_size(text::small())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(self.host_name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .id("remote.setup.fingerprint")
                                    .test_support()
                                    .aria_label(fp.clone())
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(fp),
                            ),
                    )
                    .when_some(self.error.clone(), |d, err| {
                        d.child(error_line("remote.setup.error", err, cx))
                    })
                    .into_any_element();
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(ui::kbd("Esc", cx))
                            .child("cancel"),
                    )
                    .child(
                        ui::disabled(
                            ui::primary_button("remote.setup.next", enable_label, cx)
                                .role(Role::Button)
                                .aria_label(enable_label)
                                .when(self.busy, |b| b.opacity(0.5))
                                .on_hint_click(
                                    cx.listener(|this, _, _, cx| this.finish_enable(cx)),
                                ),
                            self.busy,
                        )
                        .test_support(),
                    )
                    .into_any_element();
                (body, footer)
            }
            SetupStep::Relays => {
                let pub_ms = fastest_public_ms(&self.relays, &self.latencies);
                let pub_meta = if !self.relays.public {
                    "off".to_owned()
                } else if let Some(ms) = pub_ms {
                    format!("enabled · reachable · {ms} ms")
                } else {
                    "enabled · reachability unconfirmed".to_owned()
                };
                let all_off = !self.relays.public && self.relays.owned.is_empty();
                let pub_switch = ui::page::toggle(
                    "remote.setup.publicSwitch",
                    self.relays.public,
                    "Public relays (n0)",
                    window,
                    cx,
                )
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this.relays.public = !this.relays.public;
                    cx.notify();
                }));
                let owned_rows: Vec<_> = self
                    .relays
                    .owned
                    .iter()
                    .enumerate()
                    .map(|(i, relay)| {
                        let host = relay_display_name(relay.url.as_str());
                        let meta = match self.latencies.get(relay.url.as_str()).and_then(|ms| *ms) {
                            Some(ms) => format!("{host} · configured · reachable · {ms} ms"),
                            None => format!("{host} · configured · reachability unconfirmed"),
                        };
                        ui::card_inset(div(), cx)
                            .id(("remote.setup.relay.owned", i))
                            .test_support()
                            .aria_label(meta.clone())
                            .px(space::MD)
                            .py(space::SM)
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(space::SM)
                            .child(ui::signal_dot(Signal::Neutral, cx))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.fg)
                                    .child(meta),
                            )
                    })
                    .collect();
                let add_label = if self.relays.owned.is_empty() {
                    "Add your own server (optional)"
                } else {
                    "Add another own server (optional)"
                };
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::MD)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(space::SM)
                                            .text_size(text::body())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(ui::signal_dot(
                                                Signal::Neutral,
                                                cx,
                                            ))
                                            .child(if all_off {
                                                "Direct only (no relays)"
                                            } else if self.relays.public {
                                                "Public relays are on"
                                            } else {
                                                "Own relays configured"
                                            }),
                                    )
                                    .child(ui::signal_pill(
                                        "remote.setup.relay.pill",
                                        Signal::Neutral,
                                        if all_off { "Direct only" } else { "Configured" },
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child(if all_off {
                                        "Connections need a reachable direct path."
                                    } else {
                                        "Connections can start through a reachable relay and switch to direct UDP when available."
                                    }),
                            )
                            .children(owned_rows)
                            .child(
                                ui::card_inset(div(), cx)
                                    .id("remote.setup.relay.public")
                                    .test_support()
                                    .aria_label(format!("Public relays (n0) · {pub_meta}"))
                                    .px(space::MD)
                                    .py(space::SM)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_1()
                                            .min_w_0()
                                            .items_center()
                                            .gap(space::SM)
                                            .child(ui::signal_dot(Signal::Neutral, cx))
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .text_size(text::small())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.fg)
                                                    .child("Public relays (n0)"),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .font_family(mono(cx))
                                                    .text_size(text::label())
                                                    .text_color(t.muted)
                                                    .child(format!("· {pub_meta}")),
                                            ),
                                    )
                                    .child(pub_switch),
                            ),
                    )
                    .when(!all_off, |d| {
                        d.child(
                            ui::button("remote.setup.testNetwork", "Test network…", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Test network")
                                .on_hint_click(cx.listener(|this, _, _, cx| this.test_relays(cx))),
                        )
                    })
                    .child(
                        ui::card_button("remote.setup.addOwn", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label(add_label)
                            .w_full()
                            .p(space::LG)
                            .flex_col()
                            .items_start()
                            .gap(space::XS)
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.step = SetupStep::OwnServer;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(
                                        div()
                                            .text_size(text::body())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(add_label),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child("detached-server →"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child("Run detached-server on a VPS near you for faster relayed links or privacy. Adds to the list; public relays can stay as fallback."),
                            ),
                    )
                    .child(
                        div()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child("Detached runs no central service; relays see ciphertext only. You can change relays anytime in Settings › Remote."),
                    )
                    .when_some(self.error.clone(), |d, err| {
                        d.child(error_line("remote.setup.error", err, cx))
                    })
                    .into_any_element();
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        ui::quiet_button("remote.setup.back", "← Back", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Back")
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.step = SetupStep::Enable;
                                cx.notify();
                            })),
                    )
                    .child(
                        ui::disabled(
                            ui::primary_button("remote.setup.next", "Continue", cx)
                                .role(Role::Button)
                                .aria_label("Continue")
                                .when(self.busy, |b| b.opacity(0.5))
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    this.save_relays_and_invite(cx);
                                })),
                            self.busy,
                        )
                        .test_support(),
                    )
                    .into_any_element();
                (body, footer)
            }
            SetupStep::OwnServer => {
                let domain = relay_domain(self.relay_domain.read(cx).value().as_ref());
                let cmd = domain
                    .as_deref()
                    .map(|domain| install_command(self.install_kind, domain));
                let copy_cmd = cmd.clone();
                let ver = env!("CARGO_PKG_VERSION");
                let package = match self.install_kind {
                    InstallKind::Docker => format!(
                        "Download Detached-server-{ver}-docker.tar.gz and import it with docker load -i before running this command."
                    ),
                    InstallKind::Deb => format!(
                        "Download Detached-server-{ver}-linux-amd64.deb and run the command in the download folder."
                    ),
                };
                let copy_label = if self.copied_install_kind == Some(self.install_kind) {
                    "Copied"
                } else {
                    "Copy"
                };
                let next_step = "Point the domain to this server and open TCP 443. The server prints the one-time code you need below.";
                let can_pair = matches!(self.server_check, ServerCheck::Checked { .. });
                let status_el: Option<AnyElement> = match &self.server_check {
                    ServerCheck::Idle => None,
                    ServerCheck::Checking(domain) => Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(ui::signal_dot(Signal::Pulse, cx))
                            .child(format!("Checking {domain}…"))
                            .into_any_element(),
                    ),
                    ServerCheck::Enrolling(domain) => Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(ui::signal_dot(Signal::Pulse, cx))
                            .child(format!("Enrolling host with {domain}…"))
                            .into_any_element(),
                    ),
                    ServerCheck::Checked { domain, probe, .. } => {
                        let fp_label = probe.fingerprint.join(" · ");
                        Some(
                            div()
                                .flex()
                                .flex_col()
                                .gap(space::SM)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(space::SM)
                                        .text_size(text::small())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.fg)
                                        .child(ui::signal_dot(Signal::Ready, cx))
                                        .child(format!("{domain} · {} ms · TLS", probe.latency_ms)),
                                )
                                .child(fingerprint_pills(
                                    "remote.setup.serverFingerprint",
                                    &probe.fingerprint,
                                    &fp_label,
                                    cx,
                                ))
                                .child(div().text_size(text::label()).text_color(t.muted).child(
                                    "Compare these four words with what detached-server printed.",
                                ))
                                .into_any_element(),
                        )
                    }
                    ServerCheck::Failed(err) => {
                        Some(error_line("remote.setup.error", err.clone(), cx))
                    }
                };
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::SM)
                                    .child(section_label("1. Install on your server", cx))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(space::XS)
                                            .child(
                                                ui::button(
                                                    "remote.setup.install.docker",
                                                    "Docker",
                                                    cx,
                                                )
                                                .test_support()
                                                .role(Role::Button)
                                                .aria_label("Docker")
                                                .when(
                                                    self.install_kind == InstallKind::Docker,
                                                    |b| b.border_color(t.selected_ring),
                                                )
                                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                                    this.install_kind = InstallKind::Docker;
                                                    cx.notify();
                                                })),
                                            )
                                            .child(
                                                ui::button("remote.setup.install.deb", ".deb", cx)
                                                    .test_support()
                                                    .role(Role::Button)
                                                    .aria_label(".deb")
                                                    .when(
                                                        self.install_kind == InstallKind::Deb,
                                                        |b| b.border_color(t.selected_ring),
                                                    )
                                                    .on_hint_click(cx.listener(|this, _, _, cx| {
                                                        this.install_kind = InstallKind::Deb;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                ui::disabled(
                                                    ui::quiet_button("remote.setup.install.copy", copy_label, cx)
                                                        .justify_center()
                                                        .min_w(ui::theme::remote::copy_min())
                                                        .role(Role::Button)
                                                        .aria_label(copy_label)
                                                        .when(cmd.is_none(), |b| b.opacity(0.45))
                                                        .when_some(copy_cmd, |b, cmd| {
                                                            b.on_hint_click(cx.listener(move |this, _, _, cx| {
                                                                this.copy_text(cmd.clone(), true, cx);
                                                            }))
                                                        }),
                                                    cmd.is_none(),
                                                )
                                                .test_support()
                                            ),
                                    ),
                            )
                            .child(section_label("Relay domain", cx))
                            .child(ui::input(&self.relay_domain, cx).id("remote.setup.install.domain")
                                .aria_label("Relay domain"))
                            .child(ui::quiet_button("remote.setup.install.releases", "Open release downloads", cx)
                                .on_hint_click(|_, _, cx| cx.open_url(detached_core::update::RELEASES)))
                            .child(div().text_size(text::label()).child(package.clone().test_text(package)))
                            .when_some(cmd, |d, cmd| {
                                d.child(ui::card_inset(div(), cx)
                                    .id("remote.setup.install.cmd")
                                    .test_support()
                                    .aria_label(cmd.clone())
                                    .p(space::MD)
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.fg)
                                    .child(cmd))
                            })
                            .child(
                                div()
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(next_step.test_text(next_step)),
                            ),
                    )
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(section_label("2. Paste one-time code", cx))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::SM)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(mono(cx))
                                            .child(
                                                ui::input(&self.server_input, cx)
                                                    .id("remote.setup.serverCode"),
                                            ),
                                    )
                                    .child(
                                        ui::button("remote.setup.serverCheck", "Check", cx)
                                            .test_support()
                                            .role(Role::Button)
                                            .aria_label("Check")
                                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                                this.check_server(cx);
                                            })),
                                    ),
                            )
                            .children(status_el),
                    )
                    .child(
                        div()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child("Closed to strangers: only this host's paired devices can use this server. This host keeps its allowlist synced automatically."),
                    )
                    .into_any_element();
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        ui::quiet_button("remote.setup.back", "← Back", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Back")
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.step = SetupStep::Relays;
                                cx.notify();
                            })),
                    )
                    .child(
                        ui::disabled(
                            ui::primary_button("remote.setup.pairServer", "Add server", cx)
                                .role(Role::Button)
                                .aria_label("Add server")
                                .when(!can_pair, |b| b.opacity(0.5))
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    this.pair_server(cx);
                                })),
                            !can_pair,
                        )
                        .test_support(),
                    )
                    .into_any_element();
                (body, footer)
            }
            SetupStep::Invite => {
                let body: AnyElement = match &self.invite {
                    SetupInvite::Idle | SetupInvite::Loading => div()
                        .h(px(160.))
                        .flex()
                        .child(ui::loading(cx))
                        .into_any_element(),
                    SetupInvite::Ready {
                        encoded,
                        qr,
                        host_id,
                        ..
                    } => {
                        let fp = fingerprint_for(host_id).join(" · ");
                        let encoded_copy = encoded.clone();
                        let copy_label = if self.invite_copied {
                            "Copied"
                        } else {
                            "Copy code"
                        };
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::LG)
                            .child(
                                div()
                                    .flex()
                                    .gap(space::LG)
                                    .items_stretch()
                                    .child(
                                        ui::card(div(), cx)
                                            .flex_1()
                                            .min_w_0()
                                            .p(space::LG)
                                            .flex()
                                            .flex_col()
                                            .justify_between()
                                            .gap(space::MD)
                                            .child(section_label("Text code (for Mac / Linux)", cx))
                                            .child(
                                                ui::card_inset(div(), cx)
                                                    .id("remote.setup.inviteCode")
                                                    .test_support()
                                                    .aria_label(encoded.clone())
                                                    .p(space::MD)
                                                    .overflow_hidden()
                                                    .font_family(mono(cx))
                                                    .text_size(text::label())
                                                    .text_color(t.fg)
                                                    .child(truncate_middle(encoded, 56)),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(space::SM)
                                                    .child(
                                                        ui::primary_button(
                                                            "remote.setup.copyCode",
                                                            copy_label,
                                                            cx,
                                                        )
                                                        .justify_center()
                                                        .min_w(ui::theme::remote::copy_code_min())
                                                        .test_support()
                                                        .role(Role::Button)
                                                        .aria_label(copy_label)
                                                        .on_hint_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.copy_text(
                                                                    encoded_copy.clone(),
                                                                    false,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        ui::quiet_button(
                                                            "remote.setup.regenerate",
                                                            "Regenerate",
                                                            cx,
                                                        )
                                                        .test_support()
                                                        .role(Role::Button)
                                                        .aria_label("Regenerate")
                                                        .on_hint_click(cx.listener(|this, _, _, cx| {
                                                            this.issue_invite(cx);
                                                        })),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        invite_qr_card("remote.setup.qr", qr.as_ref(), cx),
                                    ),
                            )
                            .child(
                                ui::card(div(), cx)
                                    .p(space::LG)
                                    .flex()
                                    .flex_col()
                                    .gap(space::XS)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(space::MD)
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(space::SM)
                                                    .text_size(text::body())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.fg)
                                                    .child(ui::signal_dot(Signal::Pulse, cx))
                                                    .child("Waiting for a device"),
                                            )
                                            .child(
                                                div()
                                                    .font_family(mono(cx))
                                                    .text_size(text::label())
                                                    .text_color(t.muted)
                                                    .child(fp),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child("Paste the code on your laptop or scan the QR on your phone. Confirm its name and four-word key when it knocks."),
                                    ),
                            )
                            .into_any_element()
                    }
                    SetupInvite::Knocking { knock, working, .. } => {
                        let fp = fingerprint_for(&knock.endpoint);
                        let fp_label = fp.join(" · ");
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::LG)
                            .child(
                                ui::card(div(), cx)
                                    .p(space::LG)
                                    .flex()
                                    .flex_col()
                                    .gap(space::MD)
                                    .child(
                                        div()
                                            .id("remote.setup.knockName")
                                            .test_support()
                                            .aria_label(knock.name.clone())
                                            .text_size(text::title())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(knock.name.clone()),
                                    )
                                    .child(section_label("Device key fingerprint", cx))
                                    .child(fingerprint_pills(
                                        "remote.setup.knockFingerprint",
                                        &fp,
                                        &fp_label,
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child(format!(
                                                "iroh endpoint ed25519 · {}",
                                                short_id(&knock.endpoint)
                                            )),
                                    ),
                            )
                            .child(
                                ui::card(div(), cx)
                                    .p(space::LG)
                                    .text_size(text::small())
                                    .text_color(t.fg)
                                    .child(format!(
                                        "Full equal access: approving grants chats, git, files, Settings, pairing and revoking, and {} terminal tabs.",
                                        self.host_name
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(space::SM)
                                    .child(
                                        ui::disabled(
                                            ui::quiet_button("remote.setup.deny", "Deny", cx)
                                                .role(Role::Button)
                                                .aria_label("Deny")
                                                .when(*working, |b| b.opacity(0.5))
                                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                                    this.decide_knock(false, cx);
                                                })),
                                            *working,
                                        )
                                        .test_support(),
                                    )
                                    .child(
                                        ui::disabled(
                                            ui::primary_button(
                                                "remote.setup.approve",
                                                "Approve device",
                                                cx,
                                            )
                                            .role(Role::Button)
                                            .aria_label("Approve device")
                                            .when(*working, |b| b.opacity(0.5))
                                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                                this.decide_knock(true, cx);
                                            })),
                                            *working,
                                        )
                                        .test_support(),
                                    ),
                            )
                            .into_any_element()
                    }
                    SetupInvite::Expired => ui::card(div(), cx)
                        .p(space::LG)
                        .flex()
                        .flex_col()
                        .gap(space::MD)
                        .child(
                            div()
                                .text_size(text::body())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child("Invitation expired"),
                        )
                        .child(
                            div()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child("Generate a fresh one-time invitation or skip for now."),
                        )
                        .child(
                            div().flex().child(
                                ui::primary_button(
                                    "remote.setup.regenerate",
                                    "Generate new invitation",
                                    cx,
                                )
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Generate new invitation")
                                .on_hint_click(cx.listener(|this, _, _, cx| this.issue_invite(cx))),
                            ),
                        )
                        .into_any_element(),
                    SetupInvite::Error(err) => ui::card(div(), cx)
                        .p(space::LG)
                        .flex()
                        .flex_col()
                        .gap(space::MD)
                        .child(error_line("remote.setup.error", err.clone(), cx))
                        .child(
                            div().flex().child(
                                ui::button("remote.setup.regenerate", "Try again", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Try again")
                                    .on_hint_click(
                                        cx.listener(|this, _, _, cx| this.issue_invite(cx)),
                                    ),
                            ),
                        )
                        .into_any_element(),
                };
                let back_step = if self.own_added {
                    SetupStep::OwnServer
                } else {
                    SetupStep::Relays
                };
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        ui::quiet_button("remote.setup.back", "← Back", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Back")
                            .on_hint_click(cx.listener(move |this, _, _, cx| {
                                this._tick_task = None;
                                this.step = back_step;
                                cx.notify();
                            })),
                    )
                    .child(
                        ui::quiet_button("remote.setup.skip", "Skip for now", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Skip for now")
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this._tick_task = None;
                                this.step = SetupStep::Done;
                                cx.notify();
                            })),
                    )
                    .into_any_element();
                (body, footer)
            }
            SetupStep::Done => {
                let (access_signal, access_label) =
                    match devices::snapshot(cx).map(|state| state.enabled) {
                        Some(true) => (Signal::Ready, "remote on"),
                        Some(false) => (Signal::Neutral, "remote off"),
                        None => (Signal::Neutral, "access status unavailable"),
                    };
                let relay_summary = self.relay_summary();
                let login_summary = match (self.login_saved, &self.login_note) {
                    (Some(true), None) => "On".to_string(),
                    (Some(false), None) => "Off".to_string(),
                    (None, None) => "Status unavailable".to_string(),
                    (_, Some(error)) => format!("Could not confirm change: {error}"),
                };
                let devices_summary = devices::snapshot(cx).map_or_else(
                    || {
                        self.paired_device
                            .clone()
                            .unwrap_or_else(|| "Status unavailable".into())
                    },
                    |devices| match devices.paired.len() {
                        0 => "None yet — invite anytime".into(),
                        1 => format!(
                            "1 device paired · {}",
                            devices.paired.values().next().map_or("", String::as_str)
                        ),
                        n => format!("{n} devices paired"),
                    },
                );
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::MD)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(ui::signal_pill(
                                        "remote.setup.access.pill",
                                        access_signal,
                                        format!("{} · {access_label}", self.host_name),
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child(if cfg!(target_os = "macos") { "launchd" } else { "systemd --user" }),
                                    ),
                            )
                            .child(
                                ui::card_inset(div(), cx)
                                    .p(space::MD)
                                    .flex()
                                    .flex_col()
                                    .gap(space::XS)
                                    .child(summary_row(
                                        "remote.setup.summaryRelays",
                                        "Relays",
                                        relay_summary,
                                        cx,
                                    ))
                                    .child(summary_row(
                                        "remote.setup.summaryLogin",
                                        "Start at login",
                                        login_summary,
                                        cx,
                                    ))
                                    .child(summary_row(
                                        "remote.setup.summaryDevices",
                                        "Paired devices",
                                        devices_summary,
                                        cx,
                                    )),
                            ),
                    )
                    .child(
                        ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(
                                div()
                                    .text_size(text::body())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child("Manage anytime in Settings › Remote"),
                            )
                            .child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child("Add your own servers, toggle public relays, run Test network, or invite devices in Settings › Remote."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::SM)
                                    .child(
                                        ui::quiet_button(
                                            "remote.setup.openSettings",
                                            "Open Settings › Remote →",
                                            cx,
                                        )
                                        .test_support()
                                        .role(Role::Button)
                                        .aria_label("Open Settings › Remote")
                                        .on_hint_click(|_, window, cx| {
                                            shell::close_overlay(window, cx);
                                            crate::settings::open(cx, "remote");
                                        }),
                                    )
                                    .child(
                                        ui::quiet_button(
                                            "remote.setup.openNetCheck",
                                            "Test network →",
                                            cx,
                                        )
                                        .test_support()
                                        .role(Role::Button)
                                        .aria_label("Test network")
                                        .on_hint_click(|_, window, cx| {
                                            crate::settings::open_remote_network_check(window, cx);
                                        }),
                                    ),
                            ),
                    )
                    .into_any_element();
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(ui::kbd("Esc", cx))
                            .child("close"),
                    )
                    .child(
                        ui::primary_button("remote.setup.done", "Done", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Done")
                            .on_hint_click(|_, window, cx| shell::close_overlay(window, cx)),
                    )
                    .into_any_element();
                (body, footer)
            }
        };

        ui::pinned(
            div().p(space::XL).child(body),
            div()
                .px(space::XL)
                .py(space::LG)
                .child(footer)
                .into_any_element(),
            cx,
        )
        .id("remote.setup.sheet")
        .test_support()
    }
}

fn summary_row(id: &'static str, label: &'static str, value: String, cx: &App) -> impl IntoElement {
    let t = theme(cx);
    let tip = SharedString::from(value.clone());
    div()
        .id(id)
        .test_support()
        .aria_label(value.clone())
        .flex()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(space::MD)
        .text_size(text::label())
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(div().flex_none().text_color(t.muted).child(label))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(mono(cx))
                .text_color(t.fg)
                .child(value),
        )
}
