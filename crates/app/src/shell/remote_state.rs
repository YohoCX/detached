//! Host chip, thin connecting/reconnecting banner, and in-window down/revoked/mismatch states.

use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
    relative,
};
use kernel::remote::devices::Access;
use kernel::remote::{LinkState, Version};

use crate::remote::{self, HostView};
use ui::key_hints::HintClick;
use ui::theme::{mono, segment};
use ui::{self, Signal, radius, space, text, theme};

const SWITCH_LOCAL: &str = if cfg!(target_os = "macos") {
    "Switch to Mac workspace"
} else {
    "Switch to local workspace"
};

pub(super) fn host_chip(host: &HostView, cx: &App) -> AnyElement {
    let t = theme(cx);
    let meta = host.chip_meta();
    let label = format!("{} · {meta}", host.name);
    let tip = SharedString::from(format!("{} — open Settings › Remote", host.name));
    ui::pressable_shrink("title.host")
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .aria_description(host.state_tag())
        .max_w(theme::control::host_max())
        .h(segment::height())
        .px(space::MD)
        .gap(space::SM)
        .rounded(radius::PILL)
        .border_1()
        .border_color(t.line)
        .bg(t.card)
        .hover(|s| s.bg(t.card_hover))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .on_hint_click(|_, _, cx| crate::settings::open(cx, "remote"))
        .child(ui::signal_dot(host.signal(), cx))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(text::label())
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.fg)
                .child(host.name.clone()),
        )
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child(format!("· {meta}")),
        )
        .into_any_element()
}

pub(super) fn link_banner(host: &HostView, cx: &App) -> Option<AnyElement> {
    if !host.shows_banner() {
        return None;
    }
    let t = theme(cx);
    let (bg, signal, lead, detail, actions): (_, Signal, String, &'static str, Vec<AnyElement>) =
        match &host.state {
            LinkState::Connecting => (
                t.header_bg,
                Signal::Pulse,
                format!("Connecting to {}…", host.name),
                "Fetching latest session snapshot and PTY state.",
                vec![],
            ),
            LinkState::Reconnecting => {
                let lead = if host.attempt > 0 {
                    format!("Reconnecting to {} (attempt {})", host.name, host.attempt)
                } else {
                    format!("Reconnecting to {}", host.name)
                };
                let remote = host.remote.clone();
                let retry = ui::button("shell.linkBanner.retry", "Retry now", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Retry now")
                    .h(segment::height())
                    .on_hint_click(move |_, _, cx| remote.read(cx).retry())
                    .into_any_element();
                (
                    t.wait_bg,
                    Signal::Wait,
                    lead,
                    "— Reading cached chats, diffs & scrollback still works. Sending prompts, answering asks & terminal input wait for link.",
                    vec![retry],
                )
            }
            LinkState::Down => {
                let id = host.id.clone();
                let details = ui::quiet_button("shell.linkBanner.details", "Show status", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Show status")
                    .h(segment::height())
                    .on_hint_click(move |_, _, cx| remote::set_browse_cached(&id, false, cx))
                    .into_any_element();
                let remote = host.remote.clone();
                let retry = ui::button("shell.linkBanner.retry", "Retry now", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Retry now")
                    .h(segment::height())
                    .on_hint_click(move |_, _, cx| remote.read(cx).retry())
                    .into_any_element();
                (
                    t.fail_bg,
                    Signal::Fail,
                    format!("{} is unreachable", host.name),
                    "— Reading cached chats and diffs. Writes, asks and terminal input wait for the host to return.",
                    vec![details, retry],
                )
            }
            _ => return None,
        };
    let summary = SharedString::from(format!("{lead} {detail}"));
    Some(
        div()
            .id("shell.linkBanner")
            .test_support()
            .aria_label(summary.clone())
            .tooltip(move |window, cx| Tooltip::new(summary.clone()).build(window, cx))
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .h(theme::scale(px(34.)))
            .px(space::LG)
            .overflow_hidden()
            .bg(bg)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(space::MD)
                    .child(ui::signal_dot(signal, cx))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w(relative(0.5))
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(lead),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(t.muted)
                                    .child(detail),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::SM)
                    .children(actions),
            )
            .into_any_element(),
    )
}

pub(super) fn blocking_view(host: &HostView, cx: &App) -> Option<AnyElement> {
    if !host.blocks_workspace() {
        return None;
    }
    match &host.state {
        LinkState::Down => Some(down_view(host, cx)),
        LinkState::Refused(Access::Revoked) => Some(revoked_view(host, cx)),
        LinkState::Refused(access) => Some(refused_view(host, *access, cx)),
        LinkState::Incompatible {
            client,
            host: host_version,
        } => Some(incompatible_view(host, client, host_version, cx)),
        _ => None,
    }
}

fn down_view(host: &HostView, cx: &App) -> AnyElement {
    let t = theme(cx);
    let title = format!("{} is unreachable", host.name);
    let last_seen = match host.last_seen_at {
        Some(ts) => {
            let ago = crate::util::ago_text(ts, crate::util::now());
            match host.path_label() {
                Some(path) => {
                    format!("Last seen {ago} ({path}). Reconnect attempts timed out after 30s.")
                }
                None => format!("Last seen {ago}. Reconnect attempts timed out after 30s."),
            }
        }
        None => format!(
            "Could not reach {}. Reconnect attempts timed out after 30s.",
            host.name
        ),
    };
    let work_summary = if host.last_work.is_empty() {
        "No active turns or host terminals were running.".to_owned()
    } else {
        host.last_work
            .iter()
            .map(|w| format!("{} · {}", w.title, w.detail))
            .collect::<Vec<_>>()
            .join("; ")
    };
    let work_box = ui::card(div(), cx)
        .id("shell.hostDown.work")
        .test_support()
        .aria_label(work_summary)
        .p(space::LG)
        .flex()
        .flex_col()
        .gap(space::MD)
        .child(section_label(
            format!("What was running on {}", host.name),
            cx,
        ))
        .map(|box_div| {
            if host.last_work.is_empty() {
                box_div.child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child("No active turns or host terminals were running."),
                )
            } else {
                box_div.children(host.last_work.iter().enumerate().map(|(i, item)| {
                    ui::card_inset(div(), cx)
                        .id(("shell.hostDown.workRow", i))
                        .test_support()
                        .aria_label(format!("{} · {}", item.title, item.detail))
                        .px(space::MD)
                        .py(space::SM)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(space::MD)
                        .text_size(text::small())
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.fg)
                                .child(item.title.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(item.detail.clone()),
                        )
                }))
            }
        });

    let reassurance = ui::card(div(), cx)
        .p(space::LG)
        .text_size(text::small())
        .text_color(t.muted)
        .child(format!(
            "It restarts by itself: if Detached exited on {}, systemd --user restarts it automatically and this device will reconnect on its own. If the host is asleep or offline, wake it or check the host TTY.",
            host.name
        ));

    let cached_id = host.id.clone();
    let retry_remote = host.remote.clone();
    center_frame(
        state_card("shell.hostDown", title.clone())
            .child(state_heading(title, cx))
            .child(
                div()
                    .id("shell.hostDown.lastSeen")
                    .test_support()
                    .aria_label(last_seen.clone())
                    .text_size(text::body())
                    .text_color(t.muted)
                    .child(last_seen),
            )
            .child(work_box)
            .child(reassurance)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(space::XS)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(
                                ui::quiet_button("shell.hostDown.cached", "Read cached chats", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Read cached chats")
                                    .on_hint_click(move |_, _, cx| {
                                        remote::set_browse_cached(&cached_id, true, cx)
                                    }),
                            )
                            .child(
                                ui::button("shell.hostDown.switch", SWITCH_LOCAL, cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label(SWITCH_LOCAL)
                                    .on_hint_click(|_, _, cx| remote::switch_to_local(cx)),
                            ),
                    )
                    .child(
                        ui::primary_button("shell.hostDown.retry", "Retry now", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Retry now")
                            .on_hint_click(move |_, _, cx| retry_remote.read(cx).retry()),
                    ),
            ),
    )
}

fn revoked_view(host: &HostView, cx: &App) -> AnyElement {
    let t = theme(cx);
    let detail = match host.revoked_at {
        Some(ts) => format!(
            "Access to {} was revoked ({}). All live links, mirrored chats, and host terminal tabs closed immediately.",
            host.name,
            crate::util::when(ts)
        ),
        None => format!(
            "Access to {} was revoked. All live links, mirrored chats, and host terminal tabs closed immediately.",
            host.name
        ),
    };
    let remove_id = host.id.clone();
    let remove_label = format!("Remove {}", host.name);
    center_frame(
        state_card("shell.hostRevoked", "This device was revoked")
            .child(state_heading("This device was revoked", cx))
            .child(
                div()
                    .id("shell.hostRevoked.detail")
                    .test_support()
                    .aria_label(detail.clone())
                    .text_size(text::body())
                    .text_color(t.muted)
                    .child(detail),
            )
            .child(
                ui::card(div(), cx)
                    .p(space::LG)
                    .flex()
                    .flex_col()
                    .gap(space::MD)
                    .child(section_label("Revoked client key", cx))
                    .child(fingerprint_row(
                        "shell.hostRevoked.fingerprint",
                        &host.fingerprint,
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(format!(
                                "Your local workspaces are untouched. To reconnect, request a new invitation from any paired device or run detached-cli pair on {}.",
                                host.name
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(space::XS)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(
                                ui::quiet_button("shell.hostRevoked.switch", SWITCH_LOCAL, cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label(SWITCH_LOCAL)
                                    .on_hint_click(|_, _, cx| remote::switch_to_local(cx)),
                            )
                            .child(
                                ui::quiet_button(
                                    "shell.hostRevoked.remove",
                                    remove_label.clone(),
                                    cx,
                                )
                                .test_support()
                                .role(Role::Button)
                                .aria_label(remove_label)
                                .on_hint_click(move |_, window, cx| {
                                    remote::remove_host(&remove_id, window, cx)
                                }),
                            ),
                    )
                    .child(
                        ui::primary_button("shell.hostRevoked.pair", "Pair again…", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Pair again…")
                            .on_hint_click(|_, window, cx| remote::open_connect(window, cx)),
                    ),
            ),
    )
}

fn refused_view(host: &HostView, access: Access, cx: &App) -> AnyElement {
    let t = theme(cx);
    let (title, detail) = match access {
        Access::Off => (
            format!("Remote access is off on {}", host.name),
            format!(
                "Turn remote access back on in Settings › Remote on {} or run detached-cli remote on.",
                host.name
            ),
        ),
        Access::Unknown | Access::Revoked => (
            format!("This device is not paired with {}", host.name),
            format!(
                "Pair this device with {} using an invitation from a paired device or detached-cli pair.",
                host.name
            ),
        ),
    };
    let remove_id = host.id.clone();
    let remove_label = format!("Remove {}", host.name);
    let retry_remote = host.remote.clone();
    let mut card = state_card("shell.hostRefused", title.clone())
        .child(state_heading(title, cx))
        .child(
            div()
                .text_size(text::body())
                .text_color(t.muted)
                .child(detail),
        );
    if access == Access::Unknown {
        card = card.child(
            ui::card(div(), cx)
                .p(space::LG)
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(section_label("This device fingerprint", cx))
                .child(fingerprint_row(
                    "shell.hostRefused.fingerprint",
                    &host.fingerprint,
                    cx,
                )),
        );
    }
    center_frame(
        card.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pt(space::XS)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .child(
                            ui::quiet_button("shell.hostRefused.switch", SWITCH_LOCAL, cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label(SWITCH_LOCAL)
                                .on_hint_click(|_, _, cx| remote::switch_to_local(cx)),
                        )
                        .children((access == Access::Unknown).then(|| {
                            ui::quiet_button("shell.hostRefused.remove", remove_label.clone(), cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label(remove_label)
                                .on_hint_click(move |_, window, cx| {
                                    remote::remove_host(&remove_id, window, cx)
                                })
                        })),
                )
                .child(if access == Access::Unknown {
                    ui::primary_button("shell.hostRefused.pair", "Pair again…", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Pair again…")
                        .on_hint_click(|_, window, cx| remote::open_connect(window, cx))
                        .into_any_element()
                } else {
                    ui::primary_button("shell.hostRefused.retry", "Retry now", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Retry now")
                        .on_hint_click(move |_, _, cx| retry_remote.read(cx).retry())
                        .into_any_element()
                }),
        ),
    )
}

fn incompatible_view(
    host: &HostView,
    client: &Version,
    host_version: &Version,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let title = format!("Version mismatch with {}", host.name);
    let client_text = format!("v{} (protocol {})", client.build, client.protocol);
    let host_text = format!(
        "v{} (protocol {})",
        host_version.build, host_version.protocol
    );
    let summary = format!("This device: {client_text}; {}: {host_text}", host.name);
    let retry_remote = host.remote.clone();
    center_frame(
        state_card("shell.hostIncompatible", title.clone())
            .child(state_heading(title, cx))
            .child(
                div()
                    .text_size(text::body())
                    .text_color(t.muted)
                    .child("Update Detached so both devices speak the same remote protocol."),
            )
            .child(
                ui::card(div(), cx)
                    .id("shell.hostIncompatible.versions")
                    .test_support()
                    .aria_label(summary)
                    .p(space::LG)
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(version_row("This device", client_text, cx))
                    .child(version_row(host.name.clone(), host_text, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(space::XS)
                    .child(
                        ui::quiet_button("shell.hostIncompatible.switch", SWITCH_LOCAL, cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label(SWITCH_LOCAL)
                            .on_hint_click(|_, _, cx| remote::switch_to_local(cx)),
                    )
                    .child(
                        ui::primary_button("shell.hostIncompatible.retry", "Retry now", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Retry now")
                            .on_hint_click(move |_, _, cx| retry_remote.read(cx).retry()),
                    ),
            ),
    )
}

fn version_row(label: impl Into<SharedString>, value: String, cx: &App) -> Div {
    let t = theme(cx);
    ui::card_inset(div(), cx)
        .px(space::MD)
        .py(space::SM)
        .flex()
        .items_center()
        .justify_between()
        .text_size(text::small())
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.fg)
                .child(label.into()),
        )
        .child(div().font_family(mono(cx)).text_color(t.muted).child(value))
}

fn center_frame(card: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .items_center()
        .justify_center()
        .p(space::PAGE)
        .child(card)
        .into_any_element()
}

fn state_card(id: &'static str, label: impl Into<SharedString>) -> ObservedElement<Stateful<Div>> {
    div()
        .id(id)
        .test_support()
        .aria_label(label.into())
        .w(px(520.))
        .max_w_full()
        .flex()
        .flex_col()
        .gap(space::LG)
}

fn state_heading(title: impl Into<SharedString>, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .items_center()
        .gap(space::MD)
        .child(
            div()
                .flex_none()
                .size(space::MD)
                .rounded_full()
                .bg(t.fail_dot),
        )
        .child(
            div()
                .text_size(text::page())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(title.into()),
        )
}

fn section_label(label: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme(cx).muted)
        .child(label.into())
}

fn fingerprint_row(id: &'static str, words: &[String; 4], cx: &App) -> impl IntoElement {
    let t = theme(cx);
    div()
        .id(id)
        .test_support()
        .aria_label(words.join(" · "))
        .flex()
        .flex_wrap()
        .gap(space::SM)
        .children(words.iter().cloned().map(|word| {
            ui::card_inset(div(), cx)
                .px(space::MD)
                .py(space::XS)
                .font_family(mono(cx))
                .text_size(text::small())
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.fg)
                .child(word)
        }))
}
