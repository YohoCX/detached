use detached_remote::{PathKind, RelayUrl, Relays};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    Role, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, NetEndpoint, Version};
use kernel::update::{self, HostAction};

use super::RemotePage;
use super::danger::DangerAction;
use super::net_check::why_relayed;
use super::remote::pair::{
    default_device_name, open_confirm, open_invite_for, section_label, short_id, this_device_label,
};
use super::remote::setup::fastest_public_ms;
use super::remote::{
    self, HostView, PathInfo, client_id, client_network, fingerprint_for, live_path, live_route,
    relay_display_name,
};
use ui::key_hints::HintClick;
use ui::page::{button, card, item, labeled, layout, primary};
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

impl Render for RemotePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let active = self.active_host(cx);
        let is_remote = active.is_some();
        let devices = self.devices(cx);
        let enabled = devices.as_ref().map(|d| d.enabled).unwrap_or_else(|| {
            active
                .as_ref()
                .is_some_and(|h| h.state == LinkState::Online)
        });
        let relays = self.relays(cx);
        let latencies = self.merged_latencies(cx);
        let can_write = self.can_write(cx);
        let host_id = self.host_id(cx);
        let host_version = self
            .info
            .as_ref()
            .map(|i| i.version.clone())
            .filter(|v| !v.is_empty())
            .or_else(|| self.update_status.as_ref().map(|(_, s)| s.version.clone()))
            .unwrap_or_else(|| Version::current().build);

        let header_action: Option<AnyElement> = if let Some(host) = &active {
            let meta = host.chip_meta();
            let chip_text = format!("{} · {meta}", host.name);
            Some(
                ui::signal_pill(
                    "settings.remote.scopeChip",
                    host.signal(),
                    chip_text.clone(),
                    cx,
                )
                .test_support()
                .aria_label(chip_text)
                .into_any_element(),
            )
        } else {
            Some(
                primary(
                    "settings.remote.setup",
                    if enabled {
                        "Review remote setup…"
                    } else {
                        "Set up remote…"
                    },
                    true,
                    cx,
                    |_, w, cx| {
                        remote::open_setup(w, cx);
                    },
                )
                .into_any_element(),
            )
        };

        let about = if is_remote {
            format!(
                "Editing {} from {}. Every paired client has full equal access.",
                self.host_name,
                default_device_name()
            )
        } else {
            "Reach this computer from your other devices while agents and secrets stay here.".into()
        };

        // 1. Access status & toggle card
        let (access_signal, access_label) = match active.as_ref().map(|h| &h.state) {
            Some(LinkState::Online) => (Signal::Ready, "On"),
            Some(LinkState::Connecting) => (Signal::Pulse, "Connecting…"),
            Some(LinkState::Reconnecting) => (Signal::Wait, "Reconnecting…"),
            Some(LinkState::Down) => (Signal::Fail, "Down"),
            Some(LinkState::Refused(Access::Revoked)) => (Signal::Fail, "Revoked"),
            Some(LinkState::Refused(Access::Off)) => (Signal::Neutral, "Off"),
            Some(LinkState::Refused(Access::Unknown)) => (Signal::Fail, "Not paired"),
            Some(LinkState::Incompatible { .. }) => (Signal::Fail, "Version mismatch"),
            None if enabled => (Signal::Ready, "On"),
            None => (Signal::Neutral, "Off"),
        };
        let remote_switch = ui::page::toggle_when(
            "settings.remote.toggle",
            enabled,
            can_write,
            "Remote access",
            window,
            cx,
            move |this, window, cx| {
                if !this.can_write(cx) {
                    return;
                }
                if enabled {
                    this.open_danger(DangerAction::TurnOff, window, cx);
                } else if this.scope.id().is_local() {
                    this.set_enabled_local(true, cx);
                }
            },
        );
        let mut access_rows: Vec<AnyElement> = vec![
            item(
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
                            .child(format!("Remote access on {}", self.host_name)),
                    )
                    .child(
                        ui::signal_pill("settings.remote.status", access_signal, access_label, cx)
                            .test_support()
                            .aria_label(access_label),
                    ),
                Some(
                    if cfg!(target_os = "linux") {
                        "Windowless host process under `systemd --user`."
                    } else {
                        "Paired devices connect while Detached runs here."
                    }
                    .into(),
                ),
                cx,
            )
            .child(remote_switch)
            .into_any_element(),
        ];
        if self.scope.id().is_local()
            && let Some(enabled) = self.start_at_login
        {
            let login_switch = ui::page::toggle_when(
                "settings.remote.startAtLogin",
                enabled,
                !self.busy,
                "Start at login",
                window,
                cx,
                |this, _, cx| this.toggle_start_at_login(cx),
            );
            access_rows.push(
                item(
                    "Start at login",
                    Some(
                        if cfg!(target_os = "macos") {
                            "Launch a windowless host at your next Mac login. To start it now, quit Detached and run detached-cli host start."
                        } else {
                            "Also enables linger (`loginctl enable-linger`) so Detached runs after reboot without a graphical login."
                        }.into(),
                    ),
                    cx,
                )
                .child(login_switch)
                .into_any_element(),
            );
        }
        let access_card = card(None, None, access_rows, cx);

        // 2. Host identity + Connection now (side by side)
        let fp_text = host_id
            .as_deref()
            .map(|id| fingerprint_for(id).join(" · "))
            .unwrap_or_else(|| "key unavailable".into());
        let short_key = host_id
            .as_deref()
            .map(short_id)
            .unwrap_or_else(|| "pending".into());
        let copy_label = if self.key_copied {
            "Copied"
        } else {
            "Copy key"
        };
        let copy_key_id = host_id.clone();
        let fp_tip = fp_text.clone();
        let local_net = client_network(cx);
        let host_net = self.info.as_ref().map(|i| &i.network);
        let (path_signal, path_text, why_text) =
            describe_path(active.as_ref(), &local_net, host_net, cx);
        let why_label = if self.why_open { "Hide" } else { "Why?" };
        let host_grid = if !enabled && !is_remote {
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
                            .child(format!("v{host_version}")),
                    )
                    .child(
                        div()
                            .id("settings.remote.hostFingerprint")
                            .test_support()
                            .aria_label(fp_text.clone())
                            .tooltip(move |window, cx| {
                                Tooltip::new(fp_tip.clone()).build(window, cx)
                            })
                            .min_w_0()
                            .truncate()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(fp_text),
                    ),
                None,
                cx,
            )
            .id("settings.remote.identity")
            .test_support()
            .child({
                let no_key = copy_key_id.is_none();
                ui::disabled(
                    ui::quiet_button("settings.remote.copyKey", copy_label, cx)
                        .justify_center()
                        .min_w(ui::theme::remote::copy_key_min())
                        .role(Role::Button)
                        .aria_label(copy_label)
                        .when(no_key, |b| b.opacity(0.5))
                        .on_hint_click(cx.listener(move |this, _, _, cx| {
                            if let Some(key) = &copy_key_id {
                                this.copy_host_key(key.clone(), cx);
                            }
                        })),
                    no_key,
                )
                .test_support()
            });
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
                            .aria_label(path_text.clone())
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .text_color(t.fg)
                            .child(ui::signal_dot(path_signal, cx))
                            .child(div().min_w_0().truncate().child(path_text)),
                        None,
                        cx,
                    )
                    .child(
                        ui::quiet_button("settings.remote.whyToggle", why_label, cx)
                            .justify_center()
                            .min_w(ui::theme::remote::why_min())
                            .test_support()
                            .role(Role::Button)
                            .aria_label(why_label)
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.why_open = !this.why_open;
                                cx.notify();
                            })),
                    )
                    .child(button(
                        "settings.remote.testNetwork",
                        "Test network…",
                        true,
                        cx,
                        |this, w, cx| this.open_net_check(w, cx),
                    )),
                )
                .when(self.why_open, |d| {
                    d.child(
                        div().px(space::LG).pb(space::SM).child(
                            ui::card_inset(div(), cx)
                                .id("settings.remote.whyBox")
                                .test_support()
                                .aria_label(why_text.clone())
                                .p(space::MD)
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(why_text),
                        ),
                    )
                });
            card(
                None,
                None,
                [id_row.into_any_element(), conn_row.into_any_element()],
                cx,
            )
        } else {
            let identity_box = ui::card(div(), cx)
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
                        .child({
                            let no_key = copy_key_id.is_none();
                            ui::disabled(
                                ui::quiet_button("settings.remote.copyKey", copy_label, cx)
                                    .justify_center()
                                    .min_w(ui::theme::remote::copy_key_min())
                                    .role(Role::Button)
                                    .aria_label(copy_label)
                                    .when(no_key, |b| b.opacity(0.5))
                                    .on_hint_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(key) = &copy_key_id {
                                            this.copy_host_key(key.clone(), cx);
                                        }
                                    })),
                                no_key,
                            )
                            .test_support()
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(format!("iroh endpoint ed25519 · {short_key}")),
                );

            let connection_box = ui::card(div(), cx)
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
                        .child(button(
                            "settings.remote.testNetwork",
                            "Test network…",
                            true,
                            cx,
                            |this, w, cx| this.open_net_check(w, cx),
                        )),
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
                        .child(
                            ui::quiet_button("settings.remote.whyToggle", why_label, cx)
                                .justify_center()
                                .min_w(ui::theme::remote::why_min())
                                .test_support()
                                .role(Role::Button)
                                .aria_label(why_label)
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    this.why_open = !this.why_open;
                                    cx.notify();
                                })),
                        ),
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
                });

            div()
                .flex()
                .min_w_0()
                .gap(space::MD)
                .items_stretch()
                .child(identity_box)
                .child(connection_box)
        };

        // 3. Relays list card
        let active_relay_count = relays.owned.len() + usize::from(relays.public);
        let live_relay = active.as_ref().and_then(|host| {
            let path = live_path(&host.id, cx)?;
            if host.state == LinkState::Online && path.kind == PathKind::Relayed {
                live_route(&host.id, cx).filter(|route| route.parse::<RelayUrl>().is_ok())
            } else {
                None
            }
        });
        let paired_count = devices.as_ref().map_or(0, |d| d.paired.len());
        let mut relay_rows: Vec<AnyElement> = Vec::new();
        for (i, owned) in relays.owned.iter().enumerate() {
            let url_str = owned.url.to_string();
            let host = relay_display_name(&url_str);
            let fp = fingerprint_for(&owned.id.to_string()).join(" · ");
            let used = live_relay.as_deref() == Some(url_str.as_str());
            let measured = match latencies.get(&url_str) {
                Some(Some(ms)) => format!("Reachable · {ms} ms"),
                Some(None) => "Unreachable in the last check".into(),
                None => "Not measured".into(),
            };
            let live = if used { " · Current connection" } else { "" };
            let detail = format!(
                "{fp} · Configured · {measured}{live} · {paired_count} device{} allowed",
                if paired_count == 1 { "" } else { "s" }
            );
            let remove_url = owned.url.clone();
            let remove_name = host.clone();
            let host_tip = host.clone();
            let next_relays = Relays {
                public: relays.public,
                owned: relays
                    .owned
                    .iter()
                    .filter(|r| r.url != remove_url)
                    .cloned()
                    .collect(),
            };
            relay_rows.push(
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
                    can_write,
                    cx,
                    move |this, _, cx| {
                        this.save_relays(
                            next_relays.clone(),
                            format!("Removed {remove_name} from relay list"),
                            cx,
                        );
                    },
                ))
                .into_any_element(),
            );
        }

        let pub_ms = fastest_public_ms(&relays, &latencies);
        let public_in_use = relays.public
            && live_relay
                .as_deref()
                .is_some_and(|url| !relays.owned.iter().any(|r| r.url.as_str() == url));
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
        relay_rows.push(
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
            .into_any_element(),
        );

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
        let relay_header = div()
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
            ));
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
        let relays_section = div()
            .id("settings.remote.relays")
            .test_support()
            .flex()
            .flex_col()
            .child(relay_header)
            .child(card(None, relay_footer, relay_rows, cx));

        // 4. Paired devices section
        let my_id = client_id(cx);
        let now = crate::util::now();
        let mut device_rows: Vec<AnyElement> = Vec::new();
        if let Some(devices) = &devices {
            for (i, knock) in devices.pending.iter().enumerate() {
                let fp = fingerprint_for(&knock.endpoint).join(" · ");
                let knock_clone = knock.clone();
                device_rows.push(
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
                    .into_any_element(),
                );
            }
            for (i, (endpoint, name)) in devices.paired.iter().enumerate() {
                let is_self = is_remote && my_id.as_deref() == Some(endpoint.as_str());
                let is_online = is_self
                    && active
                        .as_ref()
                        .is_some_and(|h| h.state == LinkState::Online)
                    || devices.online.contains(endpoint);
                let fp = fingerprint_for(endpoint).join(" · ");
                let seen = if is_online {
                    "active now".to_owned()
                } else if let Some(ts) = devices.last_seen.get(endpoint) {
                    format!("last seen {}", crate::util::ago_text(*ts, now))
                } else {
                    "paired".to_owned()
                };
                let path_part = if is_self {
                    active.as_ref().and_then(|h| self_path_meta(h, cx))
                } else {
                    None
                };
                let meta = match path_part {
                    Some(p) => format!("{fp} · {seen} · {p}"),
                    None => format!("{fp} · {seen}"),
                };
                let revoke_ep = endpoint.clone();
                let revoke_name = name.clone();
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
                            .child(name.clone()),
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
                        can_write,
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
                        can_write,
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
                device_rows.push(
                    item(row_head, Some(meta.into()), cx)
                        .child(revoke_btn)
                        .into_any_element(),
                );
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
        let devices_section = div()
            .id("settings.remote.devices")
            .test_support()
            .flex()
            .flex_col()
            .child(devices_header)
            .child(card(None, None, device_rows, cx));

        // 5. Recovery on host TTY (collapsed behind a disclosure row)
        let tty_head = ui::pressable("settings.remote.tty")
            .test_support()
            .role(Role::Button)
            .aria_expanded(self.tty_open)
            .aria_label("Recovery on host TTY")
            .flex()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .min_h(ui::theme::settings::ROW_MIN_H)
            .px(space::LG)
            .py(space::SM)
            .on_hint_click(cx.listener(|this, _, _, cx| {
                this.tty_open = !this.tty_open;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::tree::chevron(self.tty_open))
                    .child(section_label("Recovery on host TTY", cx)),
            )
            .child(
                div()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child("Works without any paired device"),
            );
        let tty_card = ui::card(div(), cx)
            .flex()
            .flex_col()
            .child(tty_head)
            .when(self.tty_open, |d| {
                d.child(
                    div().px(space::LG).pb(space::MD).child(
                        ui::card_inset(div(), cx)
                            .id("settings.remote.tty.commands")
                            .test_support()
                            .aria_label("detached-cli devices · detached-cli pair · detached-cli revoke <device> · detached-cli remote on")
                            .px(space::MD)
                            .py(space::SM)
                            .flex()
                            .flex_wrap()
                            .gap(space::MD)
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child("detached-cli devices")
                            .child(div().text_color(t.muted).child("·"))
                            .child("detached-cli pair")
                            .child(div().text_color(t.muted).child("·"))
                            .child("detached-cli revoke <device>")
                            .child(div().text_color(t.muted).child("·"))
                            .child("detached-cli remote on"),
                    ),
                )
            });

        // 6. Host actions (Update, Restart, Turn remote off)
        let host_service = is_remote || update::serving_host(cx);
        let mut action_rows: Vec<AnyElement> = Vec::new();
        if host_service {
            let status = self.update_status.as_ref().map(|(_, s)| s);
            let offer = status
                .and_then(|s| s.offer.as_ref().ok()?.as_ref())
                .cloned();
            let update_detail = match (status, self.update_busy) {
                (_, true) => "Checking signed release feed…".into(),
                (Some(s), false) => match &s.offer {
                    Ok(Some(v)) => format!(
                        "Installs Detached {v} on {} and restarts detached.service under systemd.",
                        self.host_name
                    ),
                    Ok(None) => format!("{} is up to date (v{}).", self.host_name, s.version),
                    Err(e) => e.clone(),
                },
                (None, false) => format!(
                    "Installs updates on {} and restarts detached.service under systemd.",
                    self.host_name
                ),
            };
            let update_target = self.update_status.as_ref().map(|(t, _)| t.clone());
            let mut update_row = item(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Update host"))
                    .when_some(offer.clone(), |d, v| {
                        d.child(ui::signal_pill(
                            "settings.remote.update.pill",
                            Signal::Ready,
                            format!("{v} available"),
                            cx,
                        ))
                    }),
                Some(update_detail.clone().into()),
                cx,
            )
            .id("settings.remote.updateStatus")
            .test_support()
            .aria_description(update_detail);
            if let (Some(target), Some(version)) = (update_target.clone(), offer) {
                update_row = update_row.child(button(
                    "settings.remote.update",
                    "Update host…",
                    can_write && !self.update_busy,
                    cx,
                    move |this, w, cx| {
                        this.open_danger(
                            DangerAction::Host {
                                target: target.clone(),
                                action: HostAction::Install {
                                    version: version.clone(),
                                },
                            },
                            w,
                            cx,
                        );
                    },
                ));
            }
            update_row = update_row.child(button(
                "settings.remote.checkUpdate",
                "Check",
                can_write && !self.update_busy,
                cx,
                |this, _, cx| this.check_update(cx),
            ));
            action_rows.push(update_row.into_any_element());

            let restart_detail = if is_remote {
                format!(
                    "Restarts `detached.service` on {}. Cuts {} off until systemd brings it back.",
                    self.host_name,
                    this_device_label()
                )
            } else {
                "Restarts `detached.service` and closes active turns and host terminal tabs.".into()
            };
            action_rows.push(
                item(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Restart host"),
                    Some(restart_detail.into()),
                    cx,
                )
                .child(button(
                    "settings.remote.restart",
                    "Restart host…",
                    can_write && update_target.is_some(),
                    cx,
                    move |this, w, cx| {
                        if let Some(target) = &update_target {
                            this.open_danger(
                                DangerAction::Host {
                                    target: target.clone(),
                                    action: HostAction::Restart,
                                },
                                w,
                                cx,
                            );
                        }
                    },
                ))
                .into_any_element(),
            );
        }
        if enabled {
            let off_detail = if is_remote {
                format!(
                    "Stops remote listeners on {}. Cuts {} off until re-enabled at home.",
                    self.host_name,
                    this_device_label()
                )
            } else {
                "Stops remote listeners on this host and disconnects paired devices.".into()
            };
            action_rows.push(
                item(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Turn remote off"),
                    Some(off_detail.into()),
                    cx,
                )
                .child(ui::page::danger_when(
                    "settings.remote.off",
                    "Turn remote off…",
                    can_write,
                    cx,
                    |this, w, cx| {
                        if this.can_write(cx) {
                            this.open_danger(DangerAction::TurnOff, w, cx);
                        }
                    },
                ))
                .into_any_element(),
            );
        }
        let actions_card = (!action_rows.is_empty()).then(|| {
            div()
                .id("settings.remote.actions")
                .test_support()
                .child(card(Some("Host actions"), None, action_rows, cx))
        });

        let feedback_el = self.feedback.as_ref().map(|(msg, is_err)| {
            labeled("settings.remote.feedback", msg.clone())
                .text_size(text::small())
                .text_color(if *is_err { t.error } else { t.muted })
        });

        layout("settings.remote", "Remote", about, header_action, cx)
            .child(access_card)
            .child(host_grid)
            .child(relays_section)
            .child(devices_section)
            .child(tty_card)
            .children(actions_card)
            .children(feedback_el)
    }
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
