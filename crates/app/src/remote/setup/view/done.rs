use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, Role, StatefulInteractiveElement,
    Styled, div,
};
use kernel::remote::devices;

use super::super::super::pair::{esc_hint, sheet_footer};
use super::super::{SetupSheet, shell};
use super::summary_row;
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

impl SetupSheet {
    pub(super) fn render_done(&self, cx: &App) -> (AnyElement, AnyElement) {
        let body = div()
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(self.done_summary_card(cx))
            .child(done_manage_card(cx))
            .into_any_element();
        let footer = sheet_footer(
            esc_hint("close", cx),
            ui::primary_button("remote.setup.done", "Done", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Done")
                .on_hint_click(|_, window, cx| shell::close_overlay(window, cx)),
        );
        (body, footer)
    }

    fn done_summary_card(&self, cx: &App) -> AnyElement {
        let t = theme(cx);
        let (access_signal, access_label) = match devices::snapshot(cx).map(|state| state.enabled) {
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
                            .child(if cfg!(target_os = "macos") {
                                "launchd"
                            } else {
                                "systemd --user"
                            }),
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
            )
            .into_any_element()
    }
}

fn done_manage_card(cx: &App) -> AnyElement {
    let t = theme(cx);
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
                    ui::quiet_button("remote.setup.openSettings", "Open Settings › Remote →", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Open Settings › Remote")
                        .on_hint_click(|_, window, cx| {
                            shell::close_overlay(window, cx);
                            crate::settings::open(cx, "remote");
                        }),
                )
                .child(
                    ui::quiet_button("remote.setup.openNetCheck", "Test network →", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Test network")
                        .on_hint_click(|_, window, cx| {
                            crate::settings::open_remote_network_check(window, cx);
                        }),
                ),
        )
        .into_any_element()
}
