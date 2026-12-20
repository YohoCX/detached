use std::time::{Duration, Instant};

use detached_core::error::{Error, Result};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    Role, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::WriteOutcome;
use kernel::remote::devices::{self, Command, Knock, Reply};

use super::super::fingerprint_for;
use super::{
    InviteTarget, deadline_from, error_line, fingerprint_pills, format_countdown, open_invite_for,
    section_label, sheet_header, shell, short_id,
};
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

enum ConfirmStatus {
    Pending,
    Working,
    Expired,
    Resolved(&'static str),
    Error(String),
}

enum Decision {
    Local(Task<Result<Reply>>),
    Remote(Task<WriteOutcome<Reply>>),
}

pub(super) struct ConfirmSheet {
    target: InviteTarget,
    knock: Knock,
    deadline: Instant,
    status: ConfirmStatus,
    _action_task: Option<Task<()>>,
    _tick_task: Option<Task<()>>,
    _watch: Subscription,
}

impl ConfirmSheet {
    pub(super) fn new(
        target: InviteTarget,
        knock: Knock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let deadline = deadline_from(knock.expires_at, cx);
        let handle = window.window_handle();
        let watch = match &target {
            InviteTarget::Local { .. } => {
                let weak = cx.weak_entity();
                devices::observe(cx, move |cx| {
                    let weak = weak.clone();
                    cx.defer(move |cx| {
                        _ = handle.update(cx, |_, _, cx| {
                            _ = weak.update(cx, |this, cx| this.sync_pending(cx));
                        });
                    });
                })
            }
            InviteTarget::Remote { remote, .. } => {
                cx.observe(remote, |this, _, cx| this.sync_pending(cx))
            }
        };
        let mut sheet = Self {
            target,
            knock,
            deadline,
            status: ConfirmStatus::Pending,
            _action_task: None,
            _tick_task: None,
            _watch: watch,
        };
        sheet.start_tick(cx);
        sheet
    }

    fn start_tick(&mut self, cx: &mut Context<Self>) {
        self._tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, cx| {
                        if !matches!(this.status, ConfirmStatus::Pending) {
                            return None;
                        }
                        let rem = this
                            .deadline
                            .saturating_duration_since(cx.background_executor().now());
                        if rem.is_zero() {
                            this.status = ConfirmStatus::Expired;
                            cx.notify();
                            None
                        } else {
                            cx.notify();
                            Some(rem.min(Duration::from_secs(1)))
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

    fn sync_pending(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.status, ConfirmStatus::Pending) {
            return;
        }
        let snapshot = match &self.target {
            InviteTarget::Local { .. } => devices::snapshot(cx),
            InviteTarget::Remote { remote, .. } => remote.read(cx).devices().cloned(),
        };
        let Some(devices) = snapshot else {
            return;
        };
        if devices.pending.iter().any(|k| k.id == self.knock.id) {
            return;
        }
        self._tick_task = None;
        if devices.paired.contains_key(&self.knock.endpoint) {
            self.status = ConfirmStatus::Resolved("Already approved on another device.");
        } else if cx.background_executor().now() >= self.deadline {
            self.status = ConfirmStatus::Expired;
        } else {
            self.status = ConfirmStatus::Resolved("Pairing request was already resolved.");
        }
        cx.notify();
    }

    pub(super) fn decide(&mut self, approve: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.status, ConfirmStatus::Pending) {
            return;
        }
        self.status = ConfirmStatus::Working;
        self._tick_task = None;
        let knock_id = self.knock.id.clone();
        let device_name = self.knock.name.clone();
        let command = if approve {
            Command::Approve { knock: knock_id }
        } else {
            Command::Deny { knock: knock_id }
        };
        let pending = match &self.target {
            InviteTarget::Local { .. } => Decision::Local(devices::local(cx, command)),
            InviteTarget::Remote { remote, .. } => {
                Decision::Remote(remote.read(cx).manage(command, cx))
            }
        };
        self._action_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match pending {
                Decision::Local(task) => task.await.map(|_| ()),
                Decision::Remote(task) => match task.await {
                    WriteOutcome::Confirmed(_) => Ok(()),
                    WriteOutcome::Refused(err) => Err(err),
                    WriteOutcome::Unknown => Err(Error::Other(
                        "Host reply was lost before confirmation.".into(),
                    )),
                },
            };
            _ = this.update_in(cx, |this, window, cx| match result {
                Ok(()) => {
                    let msg = if approve {
                        format!("Paired {device_name}")
                    } else {
                        format!("Denied {device_name}")
                    };
                    kernel::activity::say(msg, false, cx);
                    shell::close_overlay(window, cx);
                }
                Err(err) => {
                    let text = err.to_string();
                    if text.to_ascii_lowercase().contains("expired") {
                        this.status = ConfirmStatus::Expired;
                    } else {
                        this.status = ConfirmStatus::Error(text);
                    }
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn render_header(&self, cx: &App) -> AnyElement {
        let now = cx.background_executor().now();
        let (signal, sub) = match &self.status {
            ConfirmStatus::Pending | ConfirmStatus::Working => (
                Some(Signal::Wait),
                format!(
                    "A device knocked using your one-time invitation · {}",
                    format_countdown(self.deadline.saturating_duration_since(now))
                ),
            ),
            ConfirmStatus::Expired => (
                Some(Signal::Fail),
                "This pairing request expired before confirmation".into(),
            ),
            ConfirmStatus::Resolved(msg) => (Some(Signal::Neutral), (*msg).into()),
            ConfirmStatus::Error(_) => (
                Some(Signal::Fail),
                "Could not confirm this pairing request".into(),
            ),
        };
        sheet_header(
            signal,
            "Confirm new device".into(),
            sub,
            Some("remote.confirm.expiry"),
            cx,
        )
    }
}

impl Render for ConfirmSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let fp = fingerprint_for(&self.knock.endpoint);
        let fp_label = fp.join(" · ");
        let host_name = self.target.name().to_owned();
        let access_copy = format!(
            "Full equal access: approving grants chats, git, files, Settings, pairing and revoking, and {host_name} terminal tabs. Confirm the four words match on {}.",
            self.knock.name
        );
        let active = matches!(self.status, ConfirmStatus::Pending);
        let working = matches!(self.status, ConfirmStatus::Working);
        let issue = match &self.status {
            ConfirmStatus::Expired => {
                Some("Invitation expired — generate a new invitation to pair.".to_owned())
            }
            ConfirmStatus::Resolved(msg) => Some((*msg).to_owned()),
            ConfirmStatus::Error(err) => Some(err.clone()),
            ConfirmStatus::Pending | ConfirmStatus::Working => None,
        };

        let footer: AnyElement = if active || working {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(space::MD)
                .child(
                    ui::disabled(
                        ui::quiet_button("remote.confirm.deny", "Deny", cx)
                            .role(Role::Button)
                            .aria_label("Deny")
                            .when(working, |b| b.opacity(0.5))
                            .on_hint_click(cx.listener(|this, _, window, cx| {
                                this.decide(false, window, cx);
                            })),
                        working,
                    )
                    .test_support(),
                )
                .child(
                    ui::disabled(
                        ui::primary_button("remote.confirm.approve", "Approve device", cx)
                            .role(Role::Button)
                            .aria_label("Approve device")
                            .when(working, |b| b.opacity(0.5))
                            .on_hint_click(cx.listener(|this, _, window, cx| {
                                this.decide(true, window, cx);
                            })),
                        working,
                    )
                    .test_support(),
                )
                .into_any_element()
        } else {
            let target = self.target.clone();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(space::MD)
                .child(
                    ui::quiet_button("remote.confirm.newInvite", "New invitation", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("New invitation")
                        .on_hint_click(move |_, window, cx| {
                            open_invite_for(target.clone(), window, cx);
                        }),
                )
                .child(
                    ui::button("remote.confirm.close", "Close", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Close")
                        .on_hint_click(|_, window, cx| shell::close_overlay(window, cx)),
                )
                .into_any_element()
        };

        let body = div()
            .p(space::XL)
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
                            .id("remote.confirm.name")
                            .test_support()
                            .aria_label(self.knock.name.clone())
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(self.knock.name.clone()),
                    )
                    .child(section_label("Device key fingerprint", cx))
                    .child(fingerprint_pills(
                        "remote.confirm.fingerprint",
                        &fp,
                        &fp_label,
                        cx,
                    ))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!(
                                "iroh endpoint ed25519 · {}",
                                short_id(&self.knock.endpoint)
                            )),
                    ),
            )
            .child(
                ui::card(div(), cx)
                    .id("remote.confirm.access")
                    .test_support()
                    .aria_label(access_copy.clone())
                    .p(space::LG)
                    .text_size(text::small())
                    .text_color(t.fg)
                    .child(access_copy),
            )
            .when_some(issue, |d, err| {
                d.child(error_line("remote.confirm.error", err, cx))
            });

        ui::pinned(
            body,
            div()
                .px(space::XL)
                .py(space::LG)
                .child(footer)
                .into_any_element(),
            cx,
        )
        .id("remote.confirm.sheet")
        .test_support()
    }
}
