use detached_remote::PathKind;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::remote::{LinkState, NetEndpoint, Version};

use super::super::RemotePage;
use super::super::net_check::why_relayed;
use super::super::remote::pair::{section_label, short_id};
use super::super::remote::{
    HostView, PathInfo, client_network, fingerprint_for, live_path, live_route, relay_display_name,
};
use ui::key_hints::HintClick;
use ui::page::{button, card, item};
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

struct HostSummary {
    host_id: Option<String>,
    host_version: String,
    fp_text: String,
    short_key: String,
    path_signal: Signal,
    path_text: String,
    why_text: String,
}

impl RemotePage {
    pub(super) fn host_grid(
        &self,
        active: Option<&HostView>,
        enabled: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let host_id = self.host_id(cx);
        let host_version = self
            .info
            .as_ref()
            .map(|i| i.version.clone())
            .filter(|v| !v.is_empty())
            .or_else(|| self.update_status.as_ref().map(|(_, s)| s.version.clone()))
            .unwrap_or_else(|| Version::current().build);
        let fp_text = host_id
            .as_deref()
            .map(|id| fingerprint_for(id).join(" · "))
            .unwrap_or_else(|| "key unavailable".into());
        let short_key = host_id
            .as_deref()
            .map(short_id)
            .unwrap_or_else(|| "pending".into());
        let local_net = client_network(cx);
        let host_net = self.info.as_ref().map(|i| &i.network);
        let (path_signal, path_text, why_text) = describe_path(active, &local_net, host_net, cx);
        let summary = HostSummary {
            host_id,
            host_version,
            fp_text,
            short_key,
            path_signal,
            path_text,
            why_text,
        };
        if !enabled && active.is_none() {
            self.compact_host_card(summary, cx)
        } else {
            self.split_host_grid(summary, cx)
        }
    }

    fn compact_host_card(&self, summary: HostSummary, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let fp_tip = summary.fp_text.clone();
        let id_row = item(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(space::SM)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.host_name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(format!("v{}", summary.host_version)),
                )
                .child(
                    div()
                        .id("settings.remote.hostFingerprint")
                        .test_support()
                        .aria_label(summary.fp_text.clone())
                        .tooltip(move |window, cx| Tooltip::new(fp_tip.clone()).build(window, cx))
                        .min_w_0()
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(summary.fp_text),
                ),
            None,
            cx,
        )
        .id("settings.remote.identity")
        .test_support()
        .child(self.copy_key_button(summary.host_id, cx));

        let conn_row = div()
            .id("settings.remote.connection")
            .test_support()
            .flex()
            .flex_col()
            .child(
                item(
                    div()
                        .id("settings.remote.path")
                        .test_support()
                        .aria_label(summary.path_text.clone())
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(space::SM)
                        .text_size(text::small())
                        .text_color(t.fg)
                        .child(ui::signal_dot(summary.path_signal, cx))
                        .child(div().min_w_0().truncate().child(summary.path_text)),
                    None,
                    cx,
                )
                .child(self.why_toggle_button(cx))
                .child(test_network_button(cx)),
            )
            .when(self.why_open, |d| {
                d.child(
                    div().px(space::LG).pb(space::SM).child(
                        ui::card_inset(div(), cx)
                            .id("settings.remote.whyBox")
                            .test_support()
                            .aria_label(summary.why_text.clone())
                            .p(space::MD)
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(summary.why_text),
                    ),
                )
            });

        card(
            None,
            None,
            [id_row.into_any_element(), conn_row.into_any_element()],
            cx,
        )
        .into_any_element()
    }

    fn split_host_grid(&self, summary: HostSummary, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .min_w_0()
            .gap(space::MD)
            .items_stretch()
            .child(self.identity_card(
                summary.host_id,
                &summary.host_version,
                summary.fp_text,
                &summary.short_key,
                cx,
            ))
            .child(self.connection_card(
                summary.path_signal,
                summary.path_text,
                summary.why_text,
                cx,
            ))
            .into_any_element()
    }

    fn identity_card(
        &self,
        host_id: Option<String>,
        host_version: &str,
        fp_text: String,
        short_key: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let fp_tip = fp_text.clone();
        ui::card(div(), cx)
            .id("settings.remote.identity")
            .test_support()
            .flex_1()
            .min_w_0()
            .p(space::MD)
            .flex()
            .flex_col()
            .gap(space::SM)
            .child(section_label("Host identity", cx))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text::body())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(self.host_name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!("v{host_version}")),
                    ),
            )
            .child(
                ui::card_inset(div(), cx)
                    .px(space::MD)
                    .py(space::XS)
                    .flex()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .child(
                        div()
                            .id("settings.remote.hostFingerprint")
                            .test_support()
                            .aria_label(fp_text.clone())
                            .tooltip(move |window, cx| {
                                Tooltip::new(fp_tip.clone()).build(window, cx)
                            })
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(fp_text),
                    )
                    .child(self.copy_key_button(host_id, cx)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(format!("iroh endpoint ed25519 · {short_key}")),
            )
            .into_any_element()
    }

    fn connection_card(
        &self,
        path_signal: Signal,
        path_text: String,
        why_text: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        ui::card(div(), cx)
            .id("settings.remote.connection")
            .test_support()
            .flex_1()
            .min_w_0()
            .p(space::MD)
            .flex()
            .flex_col()
            .gap(space::SM)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .child(section_label("Connection now", cx))
                    .child(test_network_button(cx)),
            )
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .child(
                        div()
                            .id("settings.remote.path")
                            .test_support()
                            .aria_label(path_text.clone())
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::body())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(ui::signal_dot(path_signal, cx))
                            .child(div().flex_1().min_w_0().truncate().child(path_text)),
                    )
                    .child(self.why_toggle_button(cx)),
            )
            .when(self.why_open, |d| {
                d.child(
                    ui::card_inset(div(), cx)
                        .id("settings.remote.whyBox")
                        .test_support()
                        .aria_label(why_text.clone())
                        .p(space::MD)
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(why_text),
                )
            })
            .into_any_element()
    }

    fn copy_key_button(&self, host_id: Option<String>, cx: &Context<Self>) -> AnyElement {
        let copy_label = if self.key_copied {
            "Copied"
        } else {
            "Copy key"
        };
        let no_key = host_id.is_none();
        ui::disabled(
            ui::quiet_button("settings.remote.copyKey", copy_label, cx)
                .justify_center()
                .min_w(ui::theme::remote::copy_key_min())
                .role(Role::Button)
                .aria_label(copy_label)
                .when(no_key, |b| b.opacity(0.5))
                .on_hint_click(cx.listener(move |this, _, _, cx| {
                    if let Some(key) = &host_id {
                        this.copy_host_key(key.clone(), cx);
                    }
                })),
            no_key,
        )
        .test_support()
        .into_any_element()
    }

    fn why_toggle_button(&self, cx: &Context<Self>) -> AnyElement {
        let why_label = if self.why_open { "Hide" } else { "Why?" };
        ui::quiet_button("settings.remote.whyToggle", why_label, cx)
            .justify_center()
            .min_w(ui::theme::remote::why_min())
            .test_support()
            .role(Role::Button)
            .aria_label(why_label)
            .on_hint_click(cx.listener(|this, _, _, cx| {
                this.why_open = !this.why_open;
                cx.notify();
            }))
            .into_any_element()
    }
}

fn test_network_button(cx: &Context<RemotePage>) -> AnyElement {
    button(
        "settings.remote.testNetwork",
        "Test network…",
        true,
        cx,
        |this, w, cx| this.open_net_check(w, cx),
    )
    .into_any_element()
}

fn describe_path(
    active: Option<&HostView>,
    local_net: &NetEndpoint,
    host_net: Option<&NetEndpoint>,
    cx: &App,
) -> (Signal, String, String) {
    let Some(host) = active else {
        return (
            Signal::Ready,
            "Local socket · <1 ms".into(),
            "Connected directly on this machine over the local owner socket.".into(),
        );
    };
    if host.state != LinkState::Online {
        return (
            host.signal(),
            host.chip_meta(),
            "Waiting for an active link to measure direct or relayed path.".into(),
        );
    }
    let path = live_path(&host.id, cx).or_else(|| host.path.clone());
    let route = live_route(&host.id, cx).map(|u| relay_display_name(&u));
    match path {
        Some(PathInfo {
            kind: PathKind::Predicted,
            latency_ms,
        }) => {
            let label = match latency_ms {
                Some(ms) => format!("Direct · predicted port · {ms} ms"),
                None => "Direct · predicted port".into(),
            };
            let why = "This network changes the port for each address in a predictable pattern. The link started on a relay and upgraded to direct UDP in the background.";
            (Signal::Ready, label, why.into())
        }
        Some(PathInfo {
            kind: PathKind::Direct,
            latency_ms,
        }) => {
            let label = match latency_ms {
                Some(ms) => format!("Direct UDP · {ms} ms"),
                None => "Direct UDP".into(),
            };
            let why = "Direct peer-to-peer UDP connected cleanly between this device and the host. Traffic is encrypted end to end.";
            (Signal::Ready, label, why.into())
        }
        Some(PathInfo {
            kind: PathKind::Relayed,
            latency_ms,
        }) => {
            let via = route.as_deref().unwrap_or("relay");
            let label = match latency_ms {
                Some(ms) => format!("Relayed via {via} · {ms} ms"),
                None => format!("Relayed via {via}"),
            };
            let why = why_relayed(via, local_net, host_net);
            (Signal::Neutral, label, why)
        }
        None => (
            Signal::Ready,
            "Connected".into(),
            "Connected to the host. Run Test network to inspect NAT behavior and relay latencies."
                .into(),
        ),
    }
}
