use std::collections::HashSet;
use std::time::{Duration, Instant};

use detached_core::remote::invite_tag;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyWindowHandle, App, Context, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
};
use kernel::remote::LinkState;
use kernel::remote::devices::{self, Command, InviteStatus, Knock};
use kit::Tone;
use kit::basis::{code, column, row, small, spinner};
use kit::controls::{Button, button, copy};
use kit::patterns::said;
use kit::tokens::space;

use super::{
    INVITE_ID, InviteTarget, QrMatrix, build_invitation, countdown, deadline_from, open_confirm,
    qr_card, sheet_page, window,
};

enum InviteState {
    /// The machine lets nobody in, so a code would be of no use.
    Off,
    Loading,
    Ready {
        code: String,
        encoded: String,
        qr: Option<QrMatrix>,
        deadline: Instant,
    },
    Expired,
    Error(String),
}

pub(super) struct InviteSheet {
    target: InviteTarget,
    window: AnyWindowHandle,
    state: InviteState,
    baseline_knocks: HashSet<String>,
    baseline_repaired: usize,
    transitioned: bool,
    _issue_task: Option<Task<()>>,
    _tick_task: Option<Task<()>>,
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
            baseline_knocks: HashSet::new(),
            baseline_repaired: 0,
            transitioned: false,
            _issue_task: None,
            _tick_task: None,
            _watch: watch,
        };
        sheet.start(cx);
        sheet
    }

    /// A code when the machine lets others in, the question whether it should when not.
    fn start(&mut self, cx: &mut Context<Self>) {
        if let InviteTarget::Remote { .. } = &self.target {
            return self.issue(cx);
        }
        let load = devices::local(cx, Command::List);
        self._issue_task = Some(cx.spawn(async move |this, cx| {
            let loaded = load.await;
            _ = this.update(cx, |this, cx| {
                let on = devices::snapshot(cx).is_some_and(|d| d.enabled);
                match loaded {
                    Err(e) => this.state = InviteState::Error(e.to_string()),
                    Ok(_) if on => return this.issue(cx),
                    Ok(_) => this.state = InviteState::Off,
                }
                cx.notify();
            });
        }));
    }

    fn let_in(&mut self, cx: &mut Context<Self>) {
        self.state = InviteState::Loading;
        let turned = devices::local(cx, Command::SetEnabled(true));
        self._issue_task = Some(cx.spawn(async move |this, cx| {
            let turned = turned.await;
            _ = this.update(cx, |this, cx| match turned {
                Ok(_) => this.issue(cx),
                Err(e) => {
                    this.state = InviteState::Error(e.to_string());
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn issue(&mut self, cx: &mut Context<Self>) {
        self.state = InviteState::Loading;
        self.transitioned = false;
        self._tick_task = None;
        if let InviteTarget::Remote { remote, .. } = &self.target {
            let remote = remote.read(cx);
            let pending = remote.devices().into_iter().flat_map(|d| &d.pending);
            self.baseline_knocks = pending.map(|k| k.id.clone()).collect();
            self.baseline_repaired = remote.repaired();
        }
        let target = self.target.clone();
        let handle = self.window;
        self._issue_task = Some(cx.spawn(async move |this, cx| {
            let built = build_invitation(&target, cx).await;
            _ = this.update(cx, |this, cx| {
                this.state = match built {
                    Ok((invite, encoded, qr, _)) => InviteState::Ready {
                        code: invite.code,
                        encoded,
                        qr,
                        deadline: deadline_from(invite.ttl, invite.expires_at, cx),
                    },
                    Err(err) => InviteState::Error(err.to_string()),
                };
                this.start_tick(cx);
                cx.notify();
            });
            _ = handle.update(cx, |_, window, cx| {
                _ = this.update(cx, |this, cx| this.check_knock(window, cx));
            });
        }));
        cx.notify();
    }

    fn start_tick(&mut self, cx: &mut Context<Self>) {
        self._tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let left = this.update(cx, |this, cx| {
                    let InviteState::Ready { deadline, .. } = &this.state else {
                        return Duration::ZERO;
                    };
                    let left = deadline.saturating_duration_since(cx.background_executor().now());
                    if left.is_zero() {
                        this.state = InviteState::Expired;
                    }
                    cx.notify();
                    left
                });
                let Ok(left) = left else { break };
                if left.is_zero() {
                    break;
                }
                let delay = left.min(Duration::from_secs(1));
                cx.background_executor().timer(delay).await;
            }
        }));
    }

    fn end(&mut self, state: InviteState, cx: &mut Context<Self>) {
        self._tick_task = None;
        self.state = state;
        cx.notify();
    }

    fn check_knock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transitioned {
            return;
        }
        let InviteState::Ready { code, .. } = &self.state else {
            return;
        };
        match &self.target {
            InviteTarget::Local { .. } => match devices::invite_status(cx, code) {
                Ok(InviteStatus::Pending(knock)) => self.transition_to_confirm(knock, window, cx),
                Ok(InviteStatus::Repaired(_)) => self.done(window, cx),
                Ok(InviteStatus::Waiting | InviteStatus::Refused(_)) => {}
                Err(_) => self.end(InviteState::Expired, cx),
            },
            InviteTarget::Remote { remote, name, .. } => {
                let r = remote.read(cx);
                // Which code it came with is not told.
                if r.repaired() != self.baseline_repaired {
                    return self.done(window, cx);
                }
                if let Some(devices) = r.devices() {
                    if !devices.enabled {
                        let line = format!("{name} lets nobody in any more");
                        return self.end(InviteState::Error(line), cx);
                    }
                    let tag = invite_tag(code);
                    let ours = |k: &&Knock| match &k.invite {
                        Some(of) => *of == tag,
                        None => !self.baseline_knocks.contains(&k.id),
                    };
                    if let Some(knock) = devices.pending.iter().find(ours).cloned() {
                        self.transition_to_confirm(knock, window, cx);
                    }
                } else if matches!(r.state(), LinkState::Refused(_) | LinkState::Down) {
                    let line = format!("{name} is not connected");
                    self.end(InviteState::Error(line), cx);
                }
            }
        }
    }

    /// Closes when a device the machine knew is in again: there is nothing to confirm.
    fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.transitioned = true;
        self._tick_task = None;
        window.defer(cx, |window, cx| {
            if window::afloat(window, cx) == Some(INVITE_ID) {
                window::sink(window, cx);
            }
        });
    }

    fn transition_to_confirm(&mut self, knock: Knock, window: &mut Window, cx: &mut Context<Self>) {
        self.transitioned = true;
        self._tick_task = None;
        let target = self.target.clone();
        window.defer(cx, move |window, cx| {
            if window::afloat(window, cx) == Some(INVITE_ID) {
                open_confirm(target, knock, window, cx);
            }
        });
    }

    fn stands(&self, cx: &App) -> String {
        match &self.state {
            InviteState::Off => "Other computers cannot connect to it now".into(),
            InviteState::Loading => "Making a code".into(),
            InviteState::Ready { deadline, .. } => {
                countdown(deadline.saturating_duration_since(cx.background_executor().now()))
            }
            InviteState::Expired => "The code is over".into(),
            InviteState::Error(_) => "There is no code".into(),
        }
    }
}

impl Render for InviteSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.target.name();
        let mut acts: Vec<Button> = vec![
            button("remote.invite.close", "Close")
                .quiet()
                .on_click(|_, window, cx| window::sink(window, cx)),
        ];
        let again = button("remote.invite.regenerate", "New code")
            .on_click(cx.listener(|this, _, _, cx| this.start(cx)));
        let body = column().gap(space::LG);
        let body = match &self.state {
            InviteState::Off => {
                acts.push(
                    button("remote.invite.letIn", "Let them in")
                        .main()
                        .on_click(cx.listener(|this, _, _, cx| this.let_in(cx))),
                );
                body.child(
                    small("One that connects works here as you do. It needs a code from this window, and both of you compare four words first.")
                        .wraps(),
                )
            }
            InviteState::Loading => body.child(row().child(spinner(Tone::Runs.color(cx)))),
            InviteState::Error(e) => {
                acts.push(again.main());
                body.child(said("remote.invite.error", e.clone(), Tone::Bad))
            }
            InviteState::Expired => {
                acts.push(again.main());
                body.child(said(
                    "remote.invite.error",
                    "A code lives five minutes. This one is over",
                    Tone::Dim,
                ))
            }
            InviteState::Ready { encoded, qr, .. } => {
                acts.push(again);
                body.child(
                    small("On the other computer: Machines, Connect a machine, then paste this code. It shows four words then, and so does this window.")
                        .wraps(),
                )
                .child(
                    row()
                        .gap(space::LG)
                        .child(
                            row()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .id("remote.invite.code")
                                        .test_support()
                                        .aria_label(encoded.clone())
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(code(encoded.clone())),
                                )
                                .child(copy(
                                    "remote.invite.copy",
                                    "Copy the code",
                                    encoded.clone(),
                                )),
                        )
                        .child(qr_card("remote.invite.qr", qr.as_ref(), cx)),
                )
            }
        };
        let title = format!("Connect to {name}");
        let sub = said("remote.invite.expiry", self.stands(cx), Tone::Dim);
        sheet_page("remote.invite.sheet", title, sub, body, acts)
    }
}
