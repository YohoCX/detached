mod done;
mod enable;
mod invite;
mod own_server;
mod relays;

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use kernel::remote::devices;

use super::super::pair::{format_countdown, sheet_footer};
use super::super::relay_display_name;
use super::{SetupInvite, SetupSheet, SetupStep, fastest_public_ms};
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, radius, space, text, theme};

impl SetupSheet {
    fn render_dots(&self, cx: &App) -> AnyElement {
        let t = theme(cx);
        let steps: &[SetupStep] = if self.step == SetupStep::OwnServer || self.own_added {
            &[
                SetupStep::Enable,
                SetupStep::Relays,
                SetupStep::OwnServer,
                SetupStep::Invite,
                SetupStep::Done,
            ]
        } else {
            &[
                SetupStep::Enable,
                SetupStep::Relays,
                SetupStep::Invite,
                SetupStep::Done,
            ]
        };
        let active_idx = steps.iter().position(|s| *s == self.step).unwrap_or(0);
        div()
            .flex()
            .items_center()
            .gap(space::XS)
            .children(steps.iter().enumerate().map(|(i, _)| {
                let (w, color) = if i == active_idx {
                    (px(14.), t.fg)
                } else if i < active_idx {
                    (space::SM, t.ready_dot)
                } else {
                    (space::SM, t.line)
                };
                div().h(space::SM).w(w).rounded(radius::PILL).bg(color)
            }))
            .into_any_element()
    }

    pub(super) fn render_header(&self, cx: &App) -> AnyElement {
        let now = cx.background_executor().now();
        let name = &self.host_name;
        let (signal, title, sub): (Option<Signal>, String, String) = match self.step {
            SetupStep::Enable => (
                None,
                if devices::snapshot(cx).is_some_and(|state| state.enabled) {
                    "Remote access is on"
                } else {
                    "Enable remote access"
                }
                .into(),
                format!("Let your other devices connect to {name}"),
            ),
            SetupStep::Relays => {
                if !self.relays.public && self.relays.owned.is_empty() {
                    (
                        None,
                        "Direct links only".into(),
                        "Connections need a reachable direct path.".into(),
                    )
                } else {
                    (
                        None,
                        "Relays configured".into(),
                        "A route is confirmed after a device connects.".into(),
                    )
                }
            }
            SetupStep::OwnServer => (
                None,
                "Add your own server (optional)".into(),
                "Install detached-server and paste its one-time code".into(),
            ),
            SetupStep::Invite => match &self.invite {
                SetupInvite::Ready { deadline, .. } => (
                    None,
                    "Invite your first device".into(),
                    format!(
                        "One-time invitation for {name} · {}",
                        format_countdown(deadline.saturating_duration_since(now))
                    ),
                ),
                SetupInvite::Knocking { deadline, .. } => (
                    Some(Signal::Wait),
                    "Confirm new device".into(),
                    format!(
                        "A device knocked · {}",
                        format_countdown(deadline.saturating_duration_since(now))
                    ),
                ),
                SetupInvite::Expired => (
                    Some(Signal::Fail),
                    "Invite your first device".into(),
                    "Invitation expired — generate a fresh one".into(),
                ),
                _ => (
                    None,
                    "Invite your first device".into(),
                    format!("One-time invitation for {name}"),
                ),
            },
            SetupStep::Done => (
                Some(Signal::Ready),
                "Remote access is on".into(),
                format!("{name} is ready to reach from your other devices"),
            ),
        };
        let t = theme(cx);
        div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .children(signal.map(|s| ui::signal_dot(s, cx)))
                            .child(
                                div()
                                    .id("remote.setup.title")
                                    .test_support()
                                    .aria_label(title.clone())
                                    .truncate()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(title),
                            ),
                    )
                    .child(self.render_dots(cx)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(sub),
            )
            .into_any_element()
    }

    fn relay_summary(&self) -> String {
        let mut parts: Vec<String> = self
            .relays
            .owned
            .iter()
            .map(|r| {
                let host = relay_display_name(r.url.as_str());
                match self.latencies.get(r.url.as_str()).and_then(|ms| *ms) {
                    Some(ms) => format!("{host} ({ms} ms)"),
                    None => host,
                }
            })
            .collect();
        if self.relays.public {
            let label = match fastest_public_ms(&self.relays, &self.latencies) {
                Some(ms) => format!("Public relays (n0 · {ms} ms)"),
                None => "Public relays (n0)".into(),
            };
            parts.push(label);
        }
        if parts.is_empty() {
            "Direct only (no relays)".into()
        } else {
            parts.join(" · ")
        }
    }

    fn render_invite(&self, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let body = match &self.invite {
            SetupInvite::Idle | SetupInvite::Loading => div()
                .h(px(160.))
                .flex()
                .child(ui::loading(cx))
                .into_any_element(),
            SetupInvite::Ready {
                encoded,
                qr,
                host_id,
                ..
            } => self.invite_ready(encoded, qr.as_ref(), host_id, cx),
            SetupInvite::Knocking { knock, working, .. } => {
                self.invite_knocking(knock, *working, cx)
            }
            SetupInvite::Expired => self.invite_expired(cx),
            SetupInvite::Error(err) => self.invite_error(err, cx),
        };
        let back_step = if self.own_added {
            SetupStep::OwnServer
        } else {
            SetupStep::Relays
        };
        let footer = sheet_footer(
            ui::quiet_button("remote.setup.back", "← Back", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Back")
                .on_hint_click(cx.listener(move |this, _, _, cx| {
                    this._tick_task = None;
                    this.step = back_step;
                    cx.notify();
                })),
            ui::quiet_button("remote.setup.skip", "Skip for now", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Skip for now")
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this._tick_task = None;
                    this.step = SetupStep::Done;
                    cx.notify();
                })),
        );
        (body, footer)
    }
}

impl Render for SetupSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (body, footer) = match self.step {
            SetupStep::Enable => self.render_enable(window, cx),
            SetupStep::Relays => self.render_relays(window, cx),
            SetupStep::OwnServer => self.render_own_server(cx),
            SetupStep::Invite => self.render_invite(cx),
            SetupStep::Done => self.render_done(cx),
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
        .id("remote.setup.sheet")
        .test_support()
    }
}

fn summary_row(id: &'static str, label: &'static str, value: String, cx: &App) -> impl IntoElement {
    let t = theme(cx);
    let tip = SharedString::from(value.clone());
    div()
        .id(id)
        .test_support()
        .aria_label(value.clone())
        .flex()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(space::MD)
        .text_size(text::label())
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(div().flex_none().text_color(t.muted).child(label))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(mono(cx))
                .text_color(t.fg)
                .child(value),
        )
}
