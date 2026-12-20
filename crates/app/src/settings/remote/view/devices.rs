use detached_remote::PathKind;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::remote::LinkState;
use kernel::remote::devices::{Devices, Knock};

use super::super::RemotePage;
use super::super::danger::DangerAction;
use super::super::remote::pair::{open_confirm, open_invite_for};
use super::super::remote::{HostView, client_id, fingerprint_for, live_route, relay_display_name};
use ui::page::{button, card, item, labeled, primary};
use ui::{self, Signal, space, text, theme};

struct DeviceRowCtx<'a> {
    active: Option<&'a HostView>,
    devices: &'a Devices,
    my_id: Option<&'a str>,
    now: i64,
    can_write: bool,
}

impl RemotePage {
    pub(super) fn devices_section(
        &self,
        active: Option<&HostView>,
        devices: Option<&Devices>,
        enabled: bool,
        can_write: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let my_id = client_id(cx);
        let now = crate::util::now();
        let paired_count = devices.map_or(0, |d| d.paired.len());
        let mut device_rows: Vec<AnyElement> = Vec::new();
        if let Some(devices) = devices {
            for (i, knock) in devices.pending.iter().enumerate() {
                device_rows.push(pending_device_row(i, knock, can_write, cx));
            }
            let row_ctx = DeviceRowCtx {
                active,
                devices,
                my_id: my_id.as_deref(),
                now,
                can_write,
            };
            for (i, (endpoint, name)) in devices.paired.iter().enumerate() {
                device_rows.push(paired_device_row(i, endpoint, name, &row_ctx, cx));
            }
        }
        if device_rows.is_empty() {
            device_rows.push(
                item(
                    labeled(
                        "settings.remote.devices.empty",
                        "No paired devices yet. Invite a device or run detached-cli pair on the host.",
                    )
                    .text_size(text::small())
                    .text_color(t.muted),
                    None,
                    cx,
                )
                .into_any_element(),
            );
        }
        let devices_header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::XXS)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Paired devices · {paired_count}")),
            )
            .child(primary(
                "settings.remote.invite",
                "Invite device",
                enabled && can_write,
                cx,
                |this, w, cx| {
                    open_invite_for(this.invite_target(cx), w, cx);
                },
            ));
        div()
            .id("settings.remote.devices")
            .test_support()
            .flex()
            .flex_col()
            .child(devices_header)
            .child(card(None, None, device_rows, cx))
            .into_any_element()
    }
}

fn pending_device_row(
    i: usize,
    knock: &Knock,
    can_write: bool,
    cx: &Context<RemotePage>,
) -> AnyElement {
    let fp = fingerprint_for(&knock.endpoint).join(" · ");
    let knock_clone = knock.clone();
    item(
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(space::SM)
            .child(ui::signal_dot(Signal::Wait, cx))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(knock.name.clone()),
            )
            .child(ui::signal_pill(
                ("settings.remote.pending.status", i),
                Signal::Wait,
                "Knocking",
                cx,
            )),
        Some(format!("{fp} · awaiting approval").into()),
        cx,
    )
    .child(primary(
        ("settings.remote.pending.review", i),
        "Review…",
        can_write,
        cx,
        move |this, w, cx| {
            open_confirm(this.invite_target(cx), knock_clone.clone(), w, cx);
        },
    ))
    .into_any_element()
}

fn paired_device_row(
    i: usize,
    endpoint: &str,
    name: &str,
    ctx: &DeviceRowCtx<'_>,
    cx: &Context<RemotePage>,
) -> AnyElement {
    let is_remote = ctx.active.is_some();
    let is_self = is_remote && ctx.my_id == Some(endpoint);
    let is_online = is_self && ctx.active.is_some_and(|h| h.state == LinkState::Online)
        || ctx.devices.online.contains(endpoint);
    let fp = fingerprint_for(endpoint).join(" · ");
    let seen = if is_online {
        "active now".to_owned()
    } else if let Some(ts) = ctx.devices.last_seen.get(endpoint) {
        format!("last seen {}", crate::util::ago_text(*ts, ctx.now))
    } else {
        "paired".to_owned()
    };
    let path_part = if is_self {
        ctx.active.and_then(|h| self_path_meta(h, cx))
    } else {
        None
    };
    let meta = match path_part {
        Some(p) => format!("{fp} · {seen} · {p}"),
        None => format!("{fp} · {seen}"),
    };
    let revoke_ep = endpoint.to_owned();
    let revoke_name = name.to_owned();
    let row_head = div()
        .id(("settings.remote.device", i))
        .test_support()
        .aria_label(format!("{name} · {meta}"))
        .flex()
        .min_w_0()
        .items_center()
        .gap(space::SM)
        .child(ui::signal_dot(
            if is_online {
                Signal::Ready
            } else {
                Signal::Neutral
            },
            cx,
        ))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(name.to_owned()),
        )
        .when(is_self, |d| {
            d.child(
                ui::signal_pill(
                    ("settings.remote.device.thisDevice", i),
                    Signal::Neutral,
                    "This device",
                    cx,
                )
                .test_support()
                .aria_label("This device"),
            )
        });
    let revoke_btn = if is_self {
        ui::page::danger_when(
            ("settings.remote.device.revoke", i),
            "Revoke",
            ctx.can_write,
            cx,
            move |this, w, cx| {
                if this.can_write(cx) {
                    this.open_danger(
                        DangerAction::Revoke {
                            endpoint: revoke_ep.clone(),
                            name: revoke_name.clone(),
                            is_self: true,
                        },
                        w,
                        cx,
                    );
                }
            },
        )
    } else {
        button(
            ("settings.remote.device.revoke", i),
            "Revoke",
            ctx.can_write,
            cx,
            move |this, w, cx| {
                this.open_danger(
                    DangerAction::Revoke {
                        endpoint: revoke_ep.clone(),
                        name: revoke_name.clone(),
                        is_self: false,
                    },
                    w,
                    cx,
                );
            },
        )
    };
    item(row_head, Some(meta.into()), cx)
        .child(revoke_btn)
        .into_any_element()
}

fn self_path_meta(host: &HostView, cx: &App) -> Option<String> {
    if host.state != LinkState::Online {
        return None;
    }
    let path = host.path.as_ref()?;
    match path.kind {
        PathKind::Predicted => Some(match path.latency_ms {
            Some(ms) => format!("direct · predicted · {ms} ms"),
            None => "direct · predicted".into(),
        }),
        PathKind::Direct => Some(match path.latency_ms {
            Some(ms) => format!("direct · {ms} ms"),
            None => "direct".into(),
        }),
        PathKind::Relayed => {
            let via = live_route(&host.id, cx).map(|u| relay_display_name(&u));
            Some(match (via, path.latency_ms) {
                (Some(r), Some(ms)) => format!("relayed via {r} · {ms} ms"),
                (Some(r), None) => format!("relayed via {r}"),
                (None, Some(ms)) => format!("via relay · {ms} ms"),
                (None, None) => "via relay".into(),
            })
        }
    }
}
