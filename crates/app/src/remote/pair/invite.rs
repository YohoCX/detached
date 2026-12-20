use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, ClipboardItem, Context, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription,
    Task, Window, div, px,
};
use kernel::remote::LinkState;
use kernel::remote::devices::{self, InviteStatus, Knock};

use super::super::fingerprint_for;
use super::{
    INVITE_ID, InviteTarget, QrMatrix, build_invitation, deadline_from, format_countdown,
    invite_qr_card, open_confirm, section_label, sheet_header, shell, truncate_middle,
};
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

enum InviteState {
    Loading,
    Ready {
        code: String,
        encoded: String,
        qr: Option<QrMatrix>,
        host_id: String,
        deadline: Instant,
    },
    Expired {
        host_id: String,
    },
    Error(String),
}

pub(super) struct InviteSheet {
    target: InviteTarget,
    window: AnyWindowHandle,
    state: InviteState,
    copied: bool,
    baseline_knocks: HashSet<String>,
    transitioned: bool,
    _issue_task: Option<Task<()>>,
    _tick_task: Option<Task<()>>,
    _copied_task: Option<Task<()>>,
    _watch: Subscription,
}

impl InviteSheet {
    pub(super) fn new(target: InviteTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = window.window_handle();
        let watch = match &target {
            InviteTarget::Local { .. } => {
                let weak = cx.weak_entity();
                devices::observe(cx, move |cx| {
                    let weak = weak.clone();
                    cx.defer(move |cx| {
                        _ = handle.update(cx, |_, window, cx| {
                            _ = weak.update(cx, |this, cx| this.check_knock(window, cx));
                        });
                    });
                })
            }
            InviteTarget::Remote { remote, .. } => {
                cx.observe_in(remote, window, |this, _, window, cx| {
                    this.check_knock(window, cx);
                })
            }
        };
        let mut sheet = Self {
            target,
            window: handle,
            state: InviteState::Loading,
            copied: false,
            baseline_knocks: HashSet::new(),
            transitioned: false,
            _issue_task: None,
            _tick_task: None,
            _copied_task: None,
            _watch: watch,
        };
        sheet.issue(cx);
        sheet
    }

    fn issue(&mut self, cx: &mut Context<Self>) {
        self.state = InviteState::Loading;
        self.copied = false;
        self.transitioned = false;
        self._tick_task = None;
        self._copied_task = None;
        self.baseline_knocks = match &self.target {
            InviteTarget::Local { .. } => HashSet::new(),
            InviteTarget::Remote { remote, .. } => remote
                .read(cx)
                .devices()
                .map(|d| d.pending.iter().map(|k| k.id.clone()).collect())
                .unwrap_or_default(),
        };
        let target = self.target.clone();
        let handle = self.window;
        self._issue_task = Some(cx.spawn(async move |this, cx| {
            let built = build_invitation(&target, cx).await;
            let ready = this
                .update(cx, |this, cx| {
                    let ok = match built {
                        Ok((invite, encoded, qr, host_id)) => {
                            let deadline = deadline_from(invite.expires_at, cx);
                            this.state = InviteState::Ready {
                                code: invite.code,
                                encoded,
                                qr,
                                host_id,
                                deadline,
                            };
                            this.start_tick(cx);
                            true
                        }
                        Err(err) => {
                            this.state = InviteState::Error(err.to_string());
                            false
                        }
                    };
                    cx.notify();
                    ok
                })
                .unwrap_or(false);
            if ready {
                cx.update(|cx| {
                    _ = handle.update(cx, |_, window, cx| {
                        _ = this.update(cx, |this, cx| this.check_knock(window, cx));
                    });
                });
            }
        }));
        cx.notify();
    }

    fn start_tick(&mut self, cx: &mut Context<Self>) {
        self._tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, cx| {
                        let now = cx.background_executor().now();
                        match &this.state {
                            InviteState::Ready {
                                deadline, host_id, ..
                            } => {
                                let rem = deadline.saturating_duration_since(now);
                                if rem.is_zero() {
                                    this.state = InviteState::Expired {
                                        host_id: host_id.clone(),
                                    };
                                    cx.notify();
                                    None
                                } else {
                                    cx.notify();
                                    Some(rem.min(Duration::from_secs(1)))
                                }
                            }
                            _ => None,
                        }
                    })
                    .ok()
                    .flatten();
                let Some(delay) = wait else {
                    break;
                };
                cx.background_executor().timer(delay).await;
            }
        }));
    }

    fn check_knock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transitioned {
            return;
        }
        let InviteState::Ready { code, host_id, .. } = &self.state else {
            return;
        };
        let code = code.clone();
        let host_id = host_id.clone();
        match &self.target {
            InviteTarget::Local { .. } => match devices::invite_status(cx, &code) {
                Ok(InviteStatus::Pending(knock)) => self.transition_to_confirm(knock, window, cx),
                Ok(InviteStatus::Repaired(_)) => {
                    self.transitioned = true;
                    self._tick_task = None;
                    window.defer(cx, |window, cx| {
                        if shell::overlay_active(window, cx).as_deref() == Some(INVITE_ID) {
                            shell::close_overlay(window, cx);
                        }
                    });
                }
                Ok(InviteStatus::Waiting | InviteStatus::Refused(_)) => {}
                Err(_) => {
                    self._tick_task = None;
                    self.state = InviteState::Expired { host_id };
                    cx.notify();
                }
            },
            InviteTarget::Remote { remote, .. } => {
                let r = remote.read(cx);
                if let Some(devices) = r.devices() {
                    if !devices.enabled {
                        self._tick_task = None;
                        self.state = InviteState::Error("Remote access was turned off.".into());
                        cx.notify();
                        return;
                    }
                    if let Some(knock) = devices
                        .pending
                        .iter()
                        .find(|k| !self.baseline_knocks.contains(&k.id))
                        .cloned()
                    {
                        self.transition_to_confirm(knock, window, cx);
                    }
                } else if matches!(r.state(), LinkState::Refused(_) | LinkState::Down) {
                    self._tick_task = None;
                    self.state = InviteState::Error("Lost connection to the host.".into());
                    cx.notify();
                }
            }
        }
    }

    fn transition_to_confirm(&mut self, knock: Knock, window: &mut Window, cx: &mut Context<Self>) {
        self.transitioned = true;
        self._tick_task = None;
        let target = self.target.clone();
        window.defer(cx, move |window, cx| {
            if shell::overlay_active(window, cx).as_deref() == Some(INVITE_ID) {
                open_confirm(target, knock, window, cx);
            }
        });
    }

    fn copy_code(&mut self, cx: &mut Context<Self>) {
        let InviteState::Ready { encoded, .. } = &self.state else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(encoded.clone()));
        self.copied = true;
        self._copied_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            _ = this.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_header(&self, cx: &App) -> AnyElement {
        let now = cx.background_executor().now();
        let name = self.target.name();
        let (signal, sub) = match &self.state {
            InviteState::Loading => (None, format!("Generating one-time invitation for {name}…")),
            InviteState::Ready { deadline, .. } => (
                None,
                format!(
                    "One-time invitation for {name} · {}",
                    format_countdown(deadline.saturating_duration_since(now))
                ),
            ),
            InviteState::Expired { .. } => {
                (Some(Signal::Fail), format!("Invitation for {name} expired"))
            }
            InviteState::Error(_) => (
                Some(Signal::Fail),
                format!("Could not create an invitation for {name}"),
            ),
        };
        sheet_header(
            signal,
            "Invite a new device".into(),
            sub,
            Some("remote.invite.expiry"),
            cx,
        )
    }
}

impl Render for InviteSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let body: AnyElement = match &self.state {
            InviteState::Loading => div()
                .h(px(160.))
                .flex()
                .child(ui::loading(cx))
                .into_any_element(),
            InviteState::Error(err) => ui::card(div(), cx)
                .p(space::LG)
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    div()
                        .id("remote.invite.error")
                        .test_support()
                        .aria_label(err.clone())
                        .text_size(text::body())
                        .text_color(t.error)
                        .child(err.clone()),
                )
                .child(
                    div().flex().child(
                        ui::button("remote.invite.regenerate", "Try again", cx)
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Try again")
                            .on_hint_click(cx.listener(|this, _, _, cx| this.issue(cx))),
                    ),
                )
                .into_any_element(),
            InviteState::Ready {
                encoded,
                qr,
                host_id,
                ..
            } => {
                let fp = fingerprint_for(host_id).join(" · ");
                let copy_label = if self.copied { "Copied" } else { "Copy code" };
                div()
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(
                        div()
                            .flex()
                            .gap(space::LG)
                            .items_stretch()
                            .child(
                                ui::card(div(), cx)
                                    .flex_1()
                                    .min_w_0()
                                    .p(space::LG)
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .gap(space::MD)
                                    .child(section_label("Text code (for Mac / Linux)", cx))
                                    .child(
                                        ui::card_inset(div(), cx)
                                            .id("remote.invite.code")
                                            .test_support()
                                            .aria_label(encoded.clone())
                                            .p(space::MD)
                                            .overflow_hidden()
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .text_color(t.fg)
                                            .child(truncate_middle(encoded, 56)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(space::SM)
                                            .child(
                                                ui::primary_button(
                                                    "remote.invite.copy",
                                                    copy_label,
                                                    cx,
                                                )
                                                .justify_center()
                                                .min_w(ui::theme::remote::copy_code_min())
                                                .test_support()
                                                .role(Role::Button)
                                                .aria_label(copy_label)
                                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                                    this.copy_code(cx);
                                                })),
                                            )
                                            .child(
                                                ui::quiet_button(
                                                    "remote.invite.regenerate",
                                                    "Regenerate",
                                                    cx,
                                                )
                                                .test_support()
                                                .role(Role::Button)
                                                .aria_label("Regenerate")
                                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                                    this.issue(cx);
                                                })),
                                            ),
                                    ),
                            )
                            .child(invite_qr_card("remote.invite.qr", qr.as_ref(), cx)),
                    )
                    .child(host_fingerprint_card(fp, cx))
                    .into_any_element()
            }
            InviteState::Expired { host_id } => {
                let fp = fingerprint_for(host_id).join(" · ");
                div()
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
                                    .gap(space::MD)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(ui::signal_dot(Signal::Fail, cx))
                                    .child("Invitation expired"),
                            )
                            .child(
                                div()
                                    .id("remote.invite.error")
                                    .test_support()
                                    .aria_label("This one-time invitation expired after 5 minutes.")
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child("This one-time invitation expired after 5 minutes. Generate a fresh one to pair a device."),
                            )
                            .child(
                                div().flex().child(
                                    ui::primary_button(
                                        "remote.invite.regenerate",
                                        "Generate new invitation",
                                        cx,
                                    )
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Generate new invitation")
                                    .on_hint_click(cx.listener(|this, _, _, cx| {
                                        this.issue(cx);
                                    })),
                                ),
                            ),
                    )
                    .child(host_fingerprint_card(fp, cx))
                    .into_any_element()
            }
        };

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
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(ui::kbd("Esc", cx))
                    .child("close"),
            )
            .child(
                ui::quiet_button("remote.invite.close", "Close", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Close")
                    .on_hint_click(|_, window, cx| shell::close_overlay(window, cx)),
            )
            .into_any_element();

        ui::pinned(div().p(space::XL).child(body), footer, cx)
            .id("remote.invite.sheet")
            .test_support()
    }
}

fn host_fingerprint_card(fp: String, cx: &App) -> AnyElement {
    let t = theme(cx);
    ui::card(div(), cx)
        .p(space::LG)
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(
            div()
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child("Host fingerprint (for visual check)"),
        )
        .child(
            div()
                .id("remote.invite.fingerprint")
                .test_support()
                .aria_label(fp.clone())
                .font_family(mono(cx))
                .text_size(text::small())
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.fg)
                .child(fp),
        )
        .child(
            div()
                .text_size(text::label())
                .text_color(t.muted)
                .child("When the new device knocks, a confirmation sheet appears here with its name and four-word key."),
        )
        .into_any_element()
}
