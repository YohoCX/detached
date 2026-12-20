use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

use super::super::super::pair::{error_line, fingerprint_pills, section_label, sheet_footer};
use super::super::{
    InstallKind, ServerCheck, SetupSheet, SetupStep, install_command, relay_domain,
};
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

impl SetupSheet {
    pub(super) fn render_own_server(&self, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let t = theme(cx);
        let can_pair = matches!(self.server_check, ServerCheck::Checked { .. });
        let body = div()
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(self.own_server_install_card(cx))
            .child(self.own_server_code_card(cx))
            .child(
                div()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child("Closed to strangers: only this host's paired devices can use this server. This host keeps its allowlist synced automatically."),
            )
            .into_any_element();
        let footer = sheet_footer(
            ui::quiet_button("remote.setup.back", "← Back", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Back")
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this.step = SetupStep::Relays;
                    cx.notify();
                })),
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
        );
        (body, footer)
    }

    fn own_server_install_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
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
                            .child(self.install_kind_button(
                                "remote.setup.install.docker",
                                "Docker",
                                InstallKind::Docker,
                                cx,
                            ))
                            .child(self.install_kind_button(
                                "remote.setup.install.deb",
                                ".deb",
                                InstallKind::Deb,
                                cx,
                            ))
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
                                .test_support(),
                            ),
                    ),
            )
            .child(section_label("Relay domain", cx))
            .child(
                ui::input(&self.relay_domain, cx)
                    .id("remote.setup.install.domain")
                    .aria_label("Relay domain"),
            )
            .child(
                ui::quiet_button(
                    "remote.setup.install.releases",
                    "Open release downloads",
                    cx,
                )
                .on_hint_click(|_, _, cx| {
                    crate::util::open_link(detached_core::update::RELEASES, cx);
                }),
            )
            .child(
                div()
                    .text_size(text::label())
                    .child(package.clone().test_text(package)),
            )
            .when_some(cmd, |d, cmd| {
                d.child(
                    ui::card_inset(div(), cx)
                        .id("remote.setup.install.cmd")
                        .test_support()
                        .aria_label(cmd.clone())
                        .p(space::MD)
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.fg)
                        .child(cmd),
                )
            })
            .child(
                div()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(next_step.test_text(next_step)),
            )
            .into_any_element()
    }

    fn install_kind_button(
        &self,
        id: &'static str,
        label: &'static str,
        kind: InstallKind,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        ui::button(id, label, cx)
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .when(self.install_kind == kind, |b| {
                b.border_color(t.selected_ring)
            })
            .on_hint_click(cx.listener(move |this, _, _, cx| {
                this.install_kind = kind;
                cx.notify();
            }))
            .into_any_element()
    }

    fn own_server_code_card(&self, cx: &mut Context<Self>) -> AnyElement {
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
                            .child(ui::input(&self.server_input, cx).id("remote.setup.serverCode")),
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
            .children(self.server_check_status(cx))
            .into_any_element()
    }

    fn server_check_status(&self, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        match &self.server_check {
            ServerCheck::Idle => None,
            ServerCheck::Checking(domain) => Some(pulse_status(format!("Checking {domain}…"), cx)),
            ServerCheck::Enrolling(domain) => {
                Some(pulse_status(format!("Enrolling host with {domain}…"), cx))
            }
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
                        .child(
                            div().text_size(text::label()).text_color(t.muted).child(
                                "Compare these four words with what detached-server printed.",
                            ),
                        )
                        .into_any_element(),
                )
            }
            ServerCheck::Failed(err) => Some(error_line("remote.setup.error", err.clone(), cx)),
        }
    }
}

fn pulse_status(msg: String, cx: &App) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(space::SM)
        .text_size(text::small())
        .text_color(theme(cx).muted)
        .child(ui::signal_dot(Signal::Pulse, cx))
        .child(msg)
        .into_any_element()
}
