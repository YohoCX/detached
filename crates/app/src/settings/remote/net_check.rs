use std::collections::BTreeMap;

use detached_remote::{PathKind, RelayUrl, Relays};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, Role, StatefulInteractiveElement, Styled, Task, WeakEntity, Window, div,
    prelude::FluentBuilder, px,
};
use kernel::calls::Scope;
use kernel::remote::{LinkState, NetEndpoint};
use kernel::settings::Settings;

use super::add_server::open_add_server_sheet;
use super::remote::pair::{default_device_name, error_line, section_label, sheet_header};
use super::remote::setup::fastest_public_ms;
use super::remote::{
    self, HostView, RELAY_BLOCK, host_for, live_path, live_route, relay_display_name,
};
use super::{RemotePage, shell};
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer};
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

const NET_CHECK_ID: &str = "remote.netCheck";

#[derive(Clone, Copy)]
enum NetCheckProgress {
    Measuring,
    TryingDirect,
}

struct NetCheckSheet {
    scope: Scope,
    host_name: String,
    page: Option<WeakEntity<RemotePage>>,
    progress: Option<NetCheckProgress>,
    local: Option<NetEndpoint>,
    host: Option<NetEndpoint>,
    direct: Option<String>,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl NetCheckSheet {
    fn new(
        scope: Scope,
        host_name: String,
        page: Option<WeakEntity<RemotePage>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut sheet = Self {
            scope,
            host_name,
            page,
            progress: None,
            local: None,
            host: None,
            direct: None,
            error: None,
            _task: None,
        };
        sheet.run(cx);
        sheet
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        if self.progress.is_some() {
            return;
        }
        self.progress = Some(NetCheckProgress::Measuring);
        self.error = None;
        self.direct = None;
        let local_scope = self.scope.id().is_local();
        let local = (!local_scope).then(|| {
            let relays = Settings::in_scope(cx, self.scope.id())
                .and_then(|s| s.block::<Relays>(RELAY_BLOCK))
                .unwrap_or_default();
            remote::check_client_network(relays, cx)
        });
        let host = self.scope.check_network(cx);
        self._task = Some(cx.spawn(async move |this, cx| {
            let (local, host) = futures::join!(
                async {
                    match local {
                        Some(check) => Some(check.await),
                        None => None,
                    }
                },
                host,
            );
            let mut errors = Vec::new();
            if let Some(Err(err)) = &local {
                errors.push(format!("This device: {err}"));
            }
            if let Err(err) = &host {
                errors.push(format!("Host: {err}"));
            }
            let direct = this.update(cx, |this, cx| {
                this.host = host.ok();
                this.local = match local {
                    Some(result) => result.ok(),
                    None => this.host.clone(),
                };
                let host = host_for(this.scope.id(), cx)?;
                if host.state == LinkState::Online
                    && live_path(&host.id, cx)
                        .or(host.path)
                        .is_some_and(|p| p.kind == PathKind::Relayed)
                {
                    this.progress = Some(NetCheckProgress::TryingDirect);
                    cx.notify();
                    return Some(remote::try_direct(&host.id, cx));
                }
                None
            });
            let mut tried = None;
            if let Ok(Some(direct)) = direct {
                match direct.await {
                    Ok(line) => tried = Some(line),
                    Err(err) => errors.push(format!("Direct path: {err}")),
                }
            }
            _ = this.update(cx, |this, cx| {
                this.progress = None;
                this.direct = tried;
                this.error = (!errors.is_empty()).then(|| errors.join("\n"));
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for NetCheckSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let active = host_for(self.scope.id(), cx);
        let relays = Settings::in_scope(cx, self.scope.id())
            .and_then(|s| s.block::<Relays>(RELAY_BLOCK))
            .unwrap_or_default();
        let mut latencies = self
            .local
            .as_ref()
            .map(|net| net.relay_latencies.clone())
            .unwrap_or_default();
        if let Some(host_net) = &self.host {
            for (url, ms) in &host_net.relay_latencies {
                let local = latencies.entry(url.clone()).or_default();
                *local = local.or(*ms);
            }
        }
        let public_route = active.as_ref().and_then(|host| {
            let path = live_path(&host.id, cx).or_else(|| host.path.clone())?;
            let url = live_route(&host.id, cx)?;
            (host.state == LinkState::Online
                && path.kind == PathKind::Relayed
                && !relays.owned.iter().any(|relay| relay.url.as_str() == url))
            .then_some((url, path.latency_ms))
        });
        let (verdict_signal, verdict_title, verdict_detail, suggest_relay) =
            network_verdict(active.as_ref(), self.local.as_ref(), self.host.as_ref(), cx);
        let unavailable = (
            "Unavailable",
            Signal::Neutral,
            "Could not measure NAT or UDP",
        );
        let (local_udp, local_sig, local_nat) =
            self.local.as_ref().map_or(unavailable, nat_summary);
        let (host_udp, host_sig, host_nat) = self.host.as_ref().map_or(unavailable, nat_summary);
        let fastest = fastest_relay_url(&relays, &latencies);
        let mut relay_rows: Vec<AnyElement> = Vec::new();
        for (i, owned) in relays.owned.iter().enumerate() {
            let url_str = owned.url.to_string();
            let host = relay_display_name(&url_str);
            let is_fast = fastest.as_deref() == Some(url_str.as_str());
            let ms = match latencies.get(&url_str).and_then(|m| *m) {
                Some(ms) => format!("{ms} ms"),
                None => "not measured".into(),
            };
            let role = if is_fast {
                "fastest measured"
            } else {
                "configured"
            };
            let text_line = format!("{host} · {ms} · {role}");
            relay_rows.push(
                ui::card_inset(div(), cx)
                    .id(("remote.netCheck.relay", i))
                    .test_support()
                    .aria_label(text_line.clone())
                    .px(space::MD)
                    .py(space::SM)
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::signal_dot(
                        if is_fast {
                            Signal::Ready
                        } else {
                            Signal::Neutral
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child(text_line),
                    )
                    .into_any_element(),
            );
        }
        if relays.public {
            let (text_line, signal) = if let Some((url, rtt)) = public_route {
                let ms = match (latencies.get(&url).copied().flatten(), rtt) {
                    (Some(ms), _) => format!("{ms} ms"),
                    (None, Some(ms)) => format!("{ms} ms link RTT"),
                    (None, None) => "not measured".into(),
                };
                let host = relay_display_name(&url);
                (
                    format!("Public relays (n0) · {host} · {ms} · in use"),
                    Signal::Ready,
                )
            } else if let Some(ms) = fastest_public_ms(&relays, &latencies) {
                let is_fast = fastest
                    .as_ref()
                    .is_some_and(|url| !relays.owned.iter().any(|relay| relay.url.as_str() == url));
                let (role, signal) = if is_fast {
                    ("fastest measured", Signal::Ready)
                } else {
                    ("enabled", Signal::Neutral)
                };
                (format!("Public relays (n0) · {ms} ms · {role}"), signal)
            } else {
                ("Public relays (n0) · not measured".into(), Signal::Neutral)
            };
            relay_rows.push(
                ui::card_inset(div(), cx)
                    .id("remote.netCheck.relay.public")
                    .test_support()
                    .aria_label(text_line.clone())
                    .px(space::MD)
                    .py(space::SM)
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::signal_dot(signal, cx))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child(text_line),
                    )
                    .into_any_element(),
            );
        }
        if relay_rows.is_empty() {
            relay_rows.push(
                div()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child("No relays configured (direct only).")
                    .into_any_element(),
            );
        }

        let body: AnyElement = if let Some(progress) = self.progress {
            let (title, detail) = match progress {
                NetCheckProgress::Measuring => (
                    "Measuring the network…",
                    "Checking UDP, NAT behavior and relay latency.",
                ),
                NetCheckProgress::TryingDirect => (
                    "Trying a direct path…",
                    "Testing direct UDP while the relay carries traffic.",
                ),
            };
            ui::card(div(), cx)
                .id("remote.netCheck.progress")
                .test_support()
                .aria_label(title)
                .p(space::LG)
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(ui::signal_dot(Signal::Pulse, cx))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(detail),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    ui::card(div(), cx)
                        .id("remote.netCheck.verdict")
                        .test_support()
                        .aria_label(format!("{verdict_title} {verdict_detail}"))
                        .p(space::LG)
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::SM)
                                .text_size(text::body())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.fg)
                                .child(ui::signal_dot(verdict_signal, cx))
                                .child(verdict_title),
                        )
                        .child(
                            div()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(verdict_detail),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(space::MD)
                        .child(diag_card(
                            "remote.netCheck.local",
                            "This device",
                            default_device_name(),
                            local_udp,
                            local_sig,
                            local_nat,
                            cx,
                        ))
                        .child(diag_card(
                            "remote.netCheck.host",
                            "Host",
                            self.host_name.clone(),
                            host_udp,
                            host_sig,
                            host_nat,
                            cx,
                        )),
                )
                .child(
                    ui::card(div(), cx)
                        .id("remote.netCheck.relays")
                        .test_support()
                        .p(space::LG)
                        .flex()
                        .flex_col()
                        .gap(space::SM)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(section_label("Relay latencies", cx))
                                .child(
                                    div()
                                        .font_family(mono(cx))
                                        .text_size(text::label())
                                        .text_color(t.muted)
                                        .child("TCP 443 · fastest used"),
                                ),
                        )
                        .children(relay_rows),
                )
                .when_some(self.direct.clone(), |d, line| {
                    d.child(
                        div()
                            .id("remote.netCheck.direct")
                            .test_support()
                            .aria_label(line.clone())
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(line),
                    )
                })
                .when_some(self.error.clone(), |d, err| {
                    d.child(error_line("remote.netCheck.error", err, cx))
                })
                .into_any_element()
        };

        let scope = self.scope.clone();
        let host_name = self.host_name.clone();
        let page = self.page.clone();
        let footer = div()
            .px(space::XL)
            .py(space::LG)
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
                    .child(
                        ui::disabled(
                            ui::quiet_button("remote.netCheck.rerun", "Run again", cx)
                                .role(Role::Button)
                                .aria_label("Run again")
                                .when(self.progress.is_some(), |b| b.opacity(0.5))
                                .on_hint_click(cx.listener(|this, _, _, cx| this.run(cx))),
                            self.progress.is_some(),
                        )
                        .test_support(),
                    )
                    .when(suggest_relay && self.progress.is_none(), |d| {
                        d.child(
                            ui::button("remote.netCheck.addServer", "Add server…", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Add server")
                                .on_hint_click(move |_, w, cx| {
                                    let relays = Settings::in_scope(cx, scope.id())
                                        .and_then(|s| s.block::<Relays>(RELAY_BLOCK))
                                        .unwrap_or_default();
                                    open_add_server_sheet(
                                        scope.clone(),
                                        host_name.clone(),
                                        relays,
                                        page.clone(),
                                        w,
                                        cx,
                                    );
                                }),
                        )
                    }),
            )
            .child(
                ui::primary_button("remote.netCheck.close", "Done", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Done")
                    .on_hint_click(|_, w, cx| shell::close_overlay(w, cx)),
            )
            .into_any_element();
        ui::pinned(div().p(space::XL).child(body), footer, cx)
            .id("remote.netCheck.sheet")
            .test_support()
    }
}

pub(super) fn open_net_check_for(
    scope: Scope,
    host_name: String,
    page: Option<WeakEntity<RemotePage>>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| NetCheckSheet::new(scope, host_name.clone(), page, cx));
    let body = view.clone();
    let subtitle = format!("{} ↔ {host_name}", default_device_name());
    let layer = Layer::new(
        NET_CHECK_ID,
        "Network check",
        Kind::sheet(px(560.)),
        move |_, _| body.clone().into_any_element(),
    )
    .fixed()
    .watch(&view)
    .header(move |_, cx| sheet_header(None, "Network check".into(), subtitle.clone(), None, cx));
    crate::window::show_overlay(layer, window, cx);
}

fn diag_card(
    id: &'static str,
    heading: &'static str,
    name: String,
    udp_label: &'static str,
    udp_signal: Signal,
    nat_text: &'static str,
    cx: &App,
) -> impl IntoElement {
    let t = theme(cx);
    ui::card(div(), cx)
        .id(id)
        .test_support()
        .aria_label(format!("{heading}: {udp_label} · {nat_text}"))
        .flex_1()
        .min_w_0()
        .p(space::LG)
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .child(section_label(heading, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(ui::signal_dot(udp_signal, cx))
                        .child(udp_label),
                ),
        )
        .child(
            div()
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(name),
        )
        .child(
            div()
                .text_size(text::label())
                .text_color(t.muted)
                .child(nat_text),
        )
}

pub(super) fn why_relayed(via: &str, local: &NetEndpoint, host: Option<&NetEndpoint>) -> String {
    let local_udp = local.udp_v4 || local.udp_v6;
    let host_udp = host.map(|h| h.udp_v4 || h.udp_v6);
    if !local_udp {
        return format!(
            "UDP is blocked on this network, so Detached stays on the fastest relay ({via} over TCP 443, encrypted end to end)."
        );
    }
    if host_udp == Some(false) {
        return format!(
            "UDP is blocked on the host's network, so Detached stays on the fastest relay ({via} over TCP 443, encrypted end to end)."
        );
    }
    let local_varies =
        local.mapping_varies_v4 == Some(true) || local.mapping_varies_v6 == Some(true);
    let host_varies = host
        .is_some_and(|h| h.mapping_varies_v4 == Some(true) || h.mapping_varies_v6 == Some(true));
    if local_varies && host_varies {
        return format!(
            "Both networks change the port for every address, so direct punching could not connect. Detached stays on the fastest relay ({via} over TCP 443, encrypted end to end)."
        );
    }
    format!(
        "Direct UDP could not reach the host from this network, so Detached uses the fastest relay ({via} over TCP 443, encrypted end to end)."
    )
}

fn nat_summary(ep: &NetEndpoint) -> (&'static str, Signal, &'static str) {
    let udp = ep.udp_v4 || ep.udp_v6;
    if !udp {
        return (
            "UDP blocked",
            Signal::Wait,
            "Outbound UDP is blocked; TCP 443 is open",
        );
    }
    let varies = match (ep.mapping_varies_v4, ep.mapping_varies_v6) {
        (Some(v4), Some(v6)) => Some(v4 || v6),
        (Some(v), None) | (None, Some(v)) => Some(v),
        (None, None) => None,
    };
    match varies {
        Some(true) => (
            "UDP open",
            Signal::Ready,
            "Changes the port for every address, predictable",
        ),
        Some(false) => (
            "UDP open",
            Signal::Ready,
            "Keeps one port for every address",
        ),
        None => (
            "UDP open",
            Signal::Ready,
            "UDP open; port behavior not measured yet",
        ),
    }
}

fn fastest_relay_url(relays: &Relays, latencies: &BTreeMap<String, Option<u32>>) -> Option<String> {
    latencies
        .iter()
        .filter_map(|(url, ms)| {
            let configured = relays.public || relays.owned.iter().any(|r| r.url.as_str() == url);
            ms.filter(|_| configured).map(|ms| (ms, url))
        })
        .min()
        .map(|(_, url)| url.clone())
}

fn network_verdict(
    active: Option<&HostView>,
    local: Option<&NetEndpoint>,
    host: Option<&NetEndpoint>,
    cx: &App,
) -> (Signal, String, String, bool) {
    if let Some(h) = active
        && h.state == LinkState::Online
        && let Some(path) = live_path(&h.id, cx).or_else(|| h.path.clone())
    {
        match path.kind {
            PathKind::Predicted => {
                let title = match path.latency_ms {
                    Some(ms) => format!("Direct with port prediction works: {ms} ms"),
                    None => "Direct with port prediction works".into(),
                };
                return (
                    Signal::Ready,
                    title,
                    "The current connection uses direct UDP with port prediction.".into(),
                    false,
                );
            }
            PathKind::Direct => {
                let title = match path.latency_ms {
                    Some(ms) => format!("Direct UDP works: {ms} ms"),
                    None => "Direct UDP works".into(),
                };
                return (
                    Signal::Ready,
                    title,
                    "Peer-to-peer UDP connected cleanly between both ends. Traffic is encrypted end to end."
                        .into(),
                    false,
                );
            }
            PathKind::Relayed => {
                let route = live_route(&h.id, cx)
                    .filter(|route| route.parse::<RelayUrl>().is_ok())
                    .map(|url| relay_display_name(&url));
                let via = route.as_deref().unwrap_or("a relay");
                let title = if local.is_some_and(|net| !net.udp_v4 && !net.udp_v6) {
                    format!("UDP is blocked here: using {via}.")
                } else {
                    match path.latency_ms {
                        Some(ms) => format!("Relayed via {via}: {ms} ms"),
                        None => format!("Relayed via {via}"),
                    }
                };
                let reason = local.map_or_else(
                    || "The connection is still using a relay. This device’s network measurement was unavailable.".into(),
                    |net| why_relayed(via, net, host),
                );
                let detail = format!("{reason} Add a relay near you for speed.");
                return (Signal::Neutral, title, detail, true);
            }
        }
    }
    let Some(local) = local else {
        return (
            Signal::Neutral,
            "Network measurement unavailable".into(),
            "Could not measure UDP or relay latency on this device.".into(),
            false,
        );
    };
    let local_udp = local.udp_v4 || local.udp_v6;
    if !local_udp {
        (
            Signal::Neutral,
            "UDP is blocked on this device".into(),
            "This check measured UDP availability. The connection has no observed route.".into(),
            true,
        )
    } else {
        (
            Signal::Ready,
            "UDP is open on this device".into(),
            "Links start on the fastest relay and upgrade to direct UDP automatically.".into(),
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nat_and_relayed_explanations_stay_in_plain_words() {
        let blocked = NetEndpoint::default();
        let (udp, sig, nat) = nat_summary(&blocked);
        assert_eq!(udp, "UDP blocked");
        assert_eq!(sig, Signal::Wait);
        assert!(nat.contains("TCP 443"));
        let reason = why_relayed("tashkent.example.dev", &blocked, None);
        assert!(reason.contains("UDP is blocked on this network"));
        for jargon in ["RFC", "STUN", "cone", "symmetric"] {
            assert!(!reason.contains(jargon), "unexpected jargon: {jargon}");
            assert!(!nat.contains(jargon), "unexpected jargon: {jargon}");
        }

        let varying = NetEndpoint {
            udp_v4: true,
            mapping_varies_v4: Some(true),
            ..NetEndpoint::default()
        };
        let (udp, sig, nat) = nat_summary(&varying);
        assert_eq!(udp, "UDP open");
        assert_eq!(sig, Signal::Ready);
        assert!(nat.contains("changes the port") || nat.contains("Changes the port"));
        let both = why_relayed("tashkent.example.dev", &varying, Some(&varying));
        assert!(both.contains("Both networks change the port"));
    }
}
