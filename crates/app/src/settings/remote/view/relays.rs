use std::collections::BTreeMap;

use detached_remote::{OwnedRelay, PathKind, RelayUrl, Relays};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div,
};
use kernel::remote::LinkState;

use super::super::RemotePage;
use super::super::remote::setup::fastest_public_ms;
use super::super::remote::{HostView, fingerprint_for, live_path, live_route, relay_display_name};
use ui::page::{button, card, item, labeled};
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

struct OwnedRelayCtx<'a> {
    relays: &'a Relays,
    latencies: &'a BTreeMap<String, Option<u32>>,
    live_relay: Option<&'a str>,
    paired_count: usize,
    can_write: bool,
}

impl RemotePage {
    pub(super) fn relays_section(
        &self,
        active: Option<&HostView>,
        paired_count: usize,
        can_write: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let relays = self.relays(cx);
        let latencies = self.merged_latencies(cx);
        let active_relay_count = relays.owned.len() + usize::from(relays.public);
        let live_relay = active.and_then(|host| {
            let path = live_path(&host.id, cx)?;
            if host.state == LinkState::Online && path.kind == PathKind::Relayed {
                live_route(&host.id, cx).filter(|route| route.parse::<RelayUrl>().is_ok())
            } else {
                None
            }
        });
        let row_ctx = OwnedRelayCtx {
            relays: &relays,
            latencies: &latencies,
            live_relay: live_relay.as_deref(),
            paired_count,
            can_write,
        };
        let mut relay_rows: Vec<AnyElement> = relays
            .owned
            .iter()
            .enumerate()
            .map(|(i, owned)| owned_relay_row(i, owned, &row_ctx, cx))
            .collect();

        let pub_ms = fastest_public_ms(&relays, &latencies);
        let public_in_use = relays.public
            && live_relay
                .as_deref()
                .is_some_and(|url| !relays.owned.iter().any(|r| r.url.as_str() == url));
        relay_rows.push(public_relay_row(
            &relays,
            pub_ms,
            public_in_use,
            can_write,
            window,
            cx,
        ));

        let relay_footer = (active_relay_count == 0).then(|| {
            "All relays are off — direct links only (same network or public IP). Turn Public relays on or add a server for anywhere access.".into()
        });
        if self.relay_changed {
            relay_rows.push(
                item(
                    labeled(
                        "settings.remote.relayWarning",
                        "Offline devices keep the previous relay list until they reconnect. If you removed an old server, they may need a direct reconnect or a fresh invitation.",
                    )
                    .text_size(text::small())
                    .text_color(t.warning),
                    None,
                    cx,
                )
                .into_any_element(),
            );
        }
        if let Some(route) = &live_relay {
            relay_rows.insert(
                0,
                item(
                    format!("Current connection via {}", relay_display_name(route)),
                    None,
                    cx,
                )
                .into_any_element(),
            );
        }
        if latencies.is_empty() {
            relay_rows.push(
                item("Relay availability has not been measured", None, cx)
                    .child(button(
                        "settings.remote.relay.checkNetwork",
                        "Test network",
                        true,
                        cx,
                        |this, window, cx| this.open_net_check(window, cx),
                    ))
                    .into_any_element(),
            );
        }
        div()
            .id("settings.remote.relays")
            .test_support()
            .flex()
            .flex_col()
            .child(relays_header(active_relay_count, can_write, cx))
            .child(card(None, relay_footer, relay_rows, cx))
            .into_any_element()
    }
}

fn relays_header(
    active_relay_count: usize,
    can_write: bool,
    cx: &Context<RemotePage>,
) -> AnyElement {
    let t = theme(cx);
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(space::MD)
        .px(space::XXS)
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Relays"))
                .child(
                    div()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(format!("{active_relay_count} configured")),
                ),
        )
        .child(button(
            "settings.remote.addServer",
            "Add server…",
            can_write,
            cx,
            |this, w, cx| this.open_add_server(w, cx),
        ))
        .into_any_element()
}

fn owned_relay_row(
    i: usize,
    owned: &OwnedRelay,
    ctx: &OwnedRelayCtx<'_>,
    cx: &Context<RemotePage>,
) -> AnyElement {
    let url_str = owned.url.to_string();
    let host = relay_display_name(&url_str);
    let fp = fingerprint_for(&owned.id.to_string()).join(" · ");
    let used = ctx.live_relay == Some(url_str.as_str());
    let measured = match ctx.latencies.get(&url_str) {
        Some(Some(ms)) => format!("Reachable · {ms} ms"),
        Some(None) => "Unreachable in the last check".into(),
        None => "Not measured".into(),
    };
    let live = if used { " · Current connection" } else { "" };
    let detail = format!(
        "{fp} · Configured · {measured}{live} · {} device{} allowed",
        ctx.paired_count,
        if ctx.paired_count == 1 { "" } else { "s" }
    );
    let remove_url = owned.url.clone();
    let remove_name = host.clone();
    let host_tip = host.clone();
    let next_relays = Relays {
        public: ctx.relays.public,
        owned: ctx
            .relays
            .owned
            .iter()
            .filter(|r| r.url != remove_url)
            .cloned()
            .collect(),
    };
    item(
        div()
            .id(("settings.remote.relay.owned", i))
            .test_support()
            .aria_label(format!("{host} · {detail}"))
            .tooltip(move |window, cx| Tooltip::new(host_tip.clone()).build(window, cx))
            .flex()
            .min_w_0()
            .items_center()
            .gap(space::SM)
            .child(ui::signal_dot(
                if used { Signal::Ready } else { Signal::Neutral },
                cx,
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(text::small())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(host),
            ),
        Some(detail.into()),
        cx,
    )
    .child(button(
        ("settings.remote.relay.remove", i),
        "Remove",
        ctx.can_write,
        cx,
        move |this, _, cx| {
            this.save_relays(
                next_relays.clone(),
                format!("Removed {remove_name} from relay list"),
                cx,
            );
        },
    ))
    .into_any_element()
}

fn public_relay_row(
    relays: &Relays,
    pub_ms: Option<u32>,
    public_in_use: bool,
    can_write: bool,
    window: &mut Window,
    cx: &mut Context<RemotePage>,
) -> AnyElement {
    let pub_detail = if !relays.public {
        "Off · switch on for public n0 relays".into()
    } else {
        let live = if public_in_use {
            " · Current connection"
        } else {
            ""
        };
        match pub_ms {
            Some(ms) => format!("Enabled · Reachable · {ms} ms{live}"),
            None => format!("Enabled · No reachable public relay measured{live}"),
        }
    };
    let toggled_relays = Relays {
        public: !relays.public,
        owned: relays.owned.clone(),
    };
    let pub_switch = ui::page::toggle_when(
        "settings.remote.relay.publicSwitch",
        relays.public,
        can_write,
        "Public relays (n0)",
        window,
        cx,
        move |this, _, cx| {
            let msg = if toggled_relays.public {
                "Public relays (n0) turned on"
            } else {
                "Public relays (n0) turned off"
            };
            this.save_relays(toggled_relays.clone(), msg.into(), cx);
        },
    );
    item(
        div()
            .id("settings.remote.relay.public")
            .test_support()
            .aria_label(format!("Public relays (n0) · {pub_detail}"))
            .flex()
            .items_center()
            .gap(space::SM)
            .child(ui::signal_dot(
                if public_in_use {
                    Signal::Ready
                } else {
                    Signal::Neutral
                },
                cx,
            ))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Public relays (n0)"),
            ),
        Some(pub_detail.into()),
        cx,
    )
    .child(pub_switch)
    .into_any_element()
}
