use detached_remote::PathKind;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;

use super::super::super::{PathInfo, client_fingerprint, live_path, switch_to_host};
use super::super::{
    error_line, fingerprint_pills, format_countdown, section_label, shell, short_id,
    this_device_label,
};
use super::{ConnectSheet, ConnectStep, WaitStatus};
use crate::keymap;
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

impl Render for ConnectSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let now = cx.background_executor().now();
        let (body, footer): (AnyElement, AnyElement) = match &self.step {
            ConnectStep::Paste => {
                let words = client_fingerprint(cx);
                let fp_label = words.join(" · ");
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(section_label("Invitation code", cx))
                            .child(
                                div()
                                    .font_family(mono(cx))
                                    .child(ui::input(&self.code_input, cx).id("remote.connect.code")),
                            )
                            .when_some(self.error.clone(), |d, err| {
                                d.child(error_line("remote.connect.error", err, cx))
                            }),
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
                                    .child("Where to get an invitation"),
                            )
                            .child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child("On any paired device open Settings › Remote › Invite device, or on the home machine's terminal run detached-cli pair."),
                            )
                            .child(
                                ui::card_inset(div(), cx)
                                    .mt(space::XS)
                                    .px(space::MD)
                                    .py(space::SM)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(section_label(this_device_label(), cx))
                                    .child(
                                        div()
                                            .id("remote.connect.fingerprint")
                                            .test_support()
                                            .aria_label(fp_label.clone())
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.fg)
                                            .child(fp_label),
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
                            .child("cancel"),
                    )
                    .child(
                        ui::primary_button("remote.connect.continue", "Continue", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Continue")
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.decode_and_continue(cx);
                            })),
                    )
                    .into_any_element();
                (body, footer)
            }
            ConnectStep::Verify {
                invitation,
                deadline,
            } => {
                let host_fp = invitation.fingerprint();
                let host_fp_label = host_fp.join(" · ");
                let expired = deadline.is_some_and(|deadline| deadline <= now);
                let expiry = deadline.map(|d| {
                    if expired {
                        "Invitation expired".into()
                    } else {
                        format_countdown(d.saturating_duration_since(now))
                    }
                });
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
                                            .id("remote.connect.hostName")
                                            .test_support()
                                            .aria_label(invitation.name.clone())
                                            .text_size(text::title())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(invitation.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .id("remote.connect.route")
                                            .test_support()
                                            .aria_label(invitation.route_label())
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child(invitation.route_label()),
                                    ),
                            )
                            .child(section_label("Host key fingerprint", cx))
                            .child(fingerprint_pills(
                                "remote.connect.hostFingerprint",
                                &host_fp,
                                &host_fp_label,
                                cx,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(space::MD)
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(format!(
                                        "iroh endpoint ed25519 · {}",
                                        short_id(&invitation.host)
                                    ))
                                    .when_some(expiry, |d, exp| {
                                        d.child(
                                            div()
                                                .id("remote.connect.expiry")
                                                .test_support()
                                                .aria_label(exp.clone())
                                                .child(exp),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(section_label(device_name_prompt(), cx))
                            .child(ui::input(&self.name_input, cx).id("remote.connect.name"))
                            .when_some(self.error.clone(), |d, err| {
                                d.child(error_line("remote.connect.error", err, cx))
                            }),
                    )
                    .into_any_element();
                let footer = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        ui::quiet_button("remote.connect.back", "← Back", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Back")
                            .on_hint_click(cx.listener(|this, _, _, cx| this.back_to_paste(cx))),
                    )
                    .child(if expired {
                        ui::primary_button("remote.connect.newInvite", "Enter new invitation", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Enter new invitation")
                            .on_hint_click(cx.listener(|this, _, window, cx| {
                                this.replace_invitation(window, cx)
                            }))
                    } else {
                        ui::primary_button("remote.connect.knock", "Send pairing request", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Send pairing request")
                            .on_hint_click(cx.listener(|this, _, _, cx| this.start_knock(cx)))
                    })
                    .into_any_element();
                (body, footer)
            }
            ConnectStep::Waiting {
                invitation,
                deadline,
                status,
                ..
            } => {
                let client_fp = client_fingerprint(cx).join(" · ");
                let host_fp = invitation.fingerprint().join(" · ");
                match status {
                    WaitStatus::Knocking => {
                        let exp = deadline
                            .map(|d| format_countdown(d.saturating_duration_since(now)))
                            .unwrap_or_else(|| "waiting…".into());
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
                                                    .gap(space::MD)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.fg)
                                                    .child(ui::signal_dot(Signal::Pulse, cx))
                                                    .child(format!(
                                                        "Knocking on {}",
                                                        invitation.name
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id("remote.connect.expiry")
                                                    .test_support()
                                                    .aria_label(exp.clone())
                                                    .font_family(mono(cx))
                                                    .text_size(text::label())
                                                    .text_color(t.muted)
                                                    .child(exp),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(text::small())
                                            .text_color(t.muted)
                                            .child("Confirm the four words below match the prompt on your home window, phone, or host TTY:"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap(space::MD)
                                            .child(fingerprint_compare_card(
                                                "remote.connect.fingerprint",
                                                this_device_label(),
                                                client_fp,
                                                cx,
                                            ))
                                            .child(fingerprint_compare_card(
                                                "remote.connect.hostFingerprint",
                                                invitation.name.clone(),
                                                host_fp,
                                                cx,
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child("Every other paired client will also be notified once approved."),
                            )
                            .into_any_element();
                        let footer = div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(space::MD)
                            .child(
                                ui::quiet_button("remote.connect.cancel", "Cancel request", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Cancel request")
                                    .on_hint_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_knock(cx);
                                    })),
                            )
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
                            .into_any_element();
                        (body, footer)
                    }
                    WaitStatus::Syncing => {
                        let body = ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .items_center()
                            .gap(space::MD)
                            .child(ui::signal_dot(Signal::Pulse, cx))
                            .child(
                                div()
                                    .text_size(text::body())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(format!("Approved — syncing {}…", invitation.name)),
                            )
                            .into_any_element();
                        let footer = div()
                            .flex()
                            .justify_end()
                            .child(
                                ui::quiet_button("remote.connect.close", "Close", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Close")
                                    .on_hint_click(|_, window, cx| {
                                        shell::close_overlay(window, cx)
                                    }),
                            )
                            .into_any_element();
                        (body, footer)
                    }
                    WaitStatus::Failed { heading, detail } => {
                        let body = ui::card(div(), cx)
                            .p(space::LG)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::MD)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(ui::signal_dot(Signal::Fail, cx))
                                    .child(*heading),
                            )
                            .child(
                                div()
                                    .id("remote.connect.error")
                                    .test_support()
                                    .aria_label(detail.clone())
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child(detail.clone()),
                            )
                            .into_any_element();
                        let expired = *heading == "Invitation expired";
                        let footer = div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(space::MD)
                            .child(
                                ui::button("remote.connect.close", "Close", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Close")
                                    .on_hint_click(|_, window, cx| {
                                        shell::close_overlay(window, cx)
                                    }),
                            )
                            .child(if expired {
                                ui::primary_button(
                                    "remote.connect.newInvite",
                                    "Enter new invitation",
                                    cx,
                                )
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Enter new invitation")
                                .on_hint_click(cx.listener(
                                    |this, _, window, cx| this.replace_invitation(window, cx),
                                ))
                            } else {
                                ui::quiet_button("remote.connect.back", "Try another code", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Try another code")
                                    .on_hint_click(cx.listener(|this, _, window, cx| {
                                        this.replace_invitation(window, cx)
                                    }))
                            })
                            .into_any_element();
                        (body, footer)
                    }
                }
            }
            ConnectStep::Connected {
                invitation, remote, ..
            } => {
                let scope = remote.read(cx).scope().id().clone();
                let summary = synced_summary(&scope, cx);
                let (path_left, path_right) = path_summary(&invitation.host, cx);
                let chord = keymap::chord_for("workspace.switch", cx);
                let open_label = format!("Open {}", invitation.name);
                let target_remote = remote.clone();
                let body = ui::card(div(), cx)
                    .p(space::LG)
                    .flex()
                    .flex_col()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::MD)
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(ui::signal_dot(Signal::Ready, cx))
                            .child("Paired & live"),
                    )
                    .child(
                        div()
                            .id("remote.connect.synced")
                            .test_support()
                            .aria_label(summary.clone())
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(summary),
                    )
                    .child(
                        ui::card_inset(div(), cx)
                            .px(space::MD)
                            .py(space::SM)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(space::MD)
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child(path_left)
                            .child(div().text_color(t.muted).child(path_right)),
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
                            .child("Added to Workspace switcher")
                            .when(!chord.is_empty(), |d| d.child(ui::kbd(chord, cx))),
                    )
                    .child(
                        ui::primary_button("remote.connect.open", open_label.clone(), cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label(open_label)
                            .on_hint_click(move |_, window, cx| {
                                switch_to_host(target_remote.clone(), cx);
                                shell::close_overlay(window, cx);
                            }),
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
        .id("remote.connect.sheet")
        .test_support()
    }
}

fn fingerprint_compare_card(
    id: &'static str,
    heading: impl Into<SharedString>,
    words: String,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    ui::card_inset(div(), cx)
        .id(id)
        .test_support()
        .aria_label(words.clone())
        .flex_1()
        .min_w_0()
        .p(space::MD)
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(section_label(heading, cx))
        .child(
            div()
                .font_family(mono(cx))
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(words),
        )
        .into_any_element()
}

fn synced_summary(scope: &ScopeId, cx: &App) -> String {
    let ws = Workspace::get(cx);
    let (repos, _) = crate::util::repo_counts(ws.repos_in(scope));
    let sessions = ws.sessions_in(scope).len();
    let asks = Waiting::get(cx)
        .entries()
        .filter(|e| e.scope.as_ref() == Some(scope))
        .count();
    let mut parts = Vec::new();
    if repos > 0 {
        parts.push(ui::fmt::count(repos, "repository", "repositories"));
    }
    if sessions > 0 {
        parts.push(ui::fmt::count(sessions, "session", "sessions"));
    }
    if asks > 0 {
        parts.push(ui::fmt::count(asks, "waiting ask", "waiting asks"));
    }
    if parts.is_empty() {
        "Synced host workspace.".into()
    } else {
        format!("Synced {}.", parts.join(", "))
    }
}

fn path_summary(host_id: &str, cx: &App) -> (String, String) {
    match live_path(host_id, cx) {
        Some(PathInfo {
            kind: PathKind::Relayed,
            latency_ms: Some(ms),
        }) => ("Path: Via relay".into(), format!("{ms} ms · encrypted E2E")),
        Some(PathInfo {
            kind: PathKind::Relayed,
            latency_ms: None,
        }) => ("Path: Via relay".into(), "encrypted E2E".into()),
        Some(PathInfo {
            latency_ms: Some(ms),
            ..
        }) => (
            "Path: Direct UDP".into(),
            format!("{ms} ms · encrypted E2E"),
        ),
        Some(_) => ("Path: Direct UDP".into(), "encrypted E2E".into()),
        None => ("Path: Live link".into(), "encrypted E2E".into()),
    }
}

fn device_name_prompt() -> &'static str {
    if cfg!(target_os = "macos") {
        "Name for this Mac"
    } else {
        "Name for this device"
    }
}
