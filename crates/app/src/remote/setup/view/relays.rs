use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::super::super::pair::{error_line, sheet_footer};
use super::super::super::relay_display_name;
use super::super::{SetupSheet, SetupStep, fastest_public_ms};
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

impl SetupSheet {
    pub(super) fn render_relays(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement) {
        let t = theme(cx);
        let all_off = !self.relays.public && self.relays.owned.is_empty();
        let body = div()
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(self.relays_status_card(all_off, window, cx))
            .when(!all_off, |d| {
                d.child(
                    ui::button("remote.setup.testNetwork", "Test network…", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Test network")
                        .on_hint_click(cx.listener(|this, _, _, cx| this.test_relays(cx))),
                )
            })
            .child(self.add_own_server_card(cx))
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
        let footer = sheet_footer(
            ui::quiet_button("remote.setup.back", "← Back", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Back")
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this.step = SetupStep::Enable;
                    cx.notify();
                })),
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
        );
        (body, footer)
    }

    fn relays_status_card(
        &self,
        all_off: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let owned_rows: Vec<_> = self
            .relays
            .owned
            .iter()
            .enumerate()
            .map(|(i, relay)| self.owned_relay_row(i, relay.url.as_str(), cx))
            .collect();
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
                            .child(ui::signal_dot(Signal::Neutral, cx))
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
            .child(self.public_relay_row(window, cx))
            .into_any_element()
    }

    fn public_relay_row(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let pub_ms = fastest_public_ms(&self.relays, &self.latencies);
        let pub_meta = if !self.relays.public {
            "off".to_owned()
        } else if let Some(ms) = pub_ms {
            format!("enabled · reachable · {ms} ms")
        } else {
            "enabled · reachability unconfirmed".to_owned()
        };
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
            .child(pub_switch)
            .into_any_element()
    }

    fn owned_relay_row(&self, i: usize, url: &str, cx: &App) -> AnyElement {
        let t = theme(cx);
        let host = relay_display_name(url);
        let meta = match self.latencies.get(url).and_then(|ms| *ms) {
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
            .into_any_element()
    }

    fn add_own_server_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let add_label = if self.relays.owned.is_empty() {
            "Add your own server (optional)"
        } else {
            "Add another own server (optional)"
        };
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
            )
            .into_any_element()
    }
}
