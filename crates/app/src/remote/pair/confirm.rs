use std::time::{Duration, Instant};

use detached_core::error::{Error, Result};
use gpui_kit::{
    App, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Styled,
    Subscription, Task, Window, div,
};
use kernel::calls::WriteOutcome;
use kernel::remote::LinkState;
use kernel::remote::devices::{self, Command, Devices, Knock, Reply};
use kit::Tone;
use kit::basis::{column, small};
use kit::controls::{Button, button};
use kit::patterns::{said, setting, settings};
use kit::tokens::space;

use super::{
    InviteTarget, countdown, deadline_from, open_invite_for, sheet_page, window, words_shown,
};

enum Status {
    Asks,
    /// Said here, not on the other side yet.
    Said,
    Over(&'static str),
    Error(String),
}

pub(super) struct ConfirmSheet {
    target: InviteTarget,
    knock: Knock,
    deadline: Instant,
    status: Status,
    busy: bool,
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
        let deadline = deadline_from(knock.ttl, knock.expires_at, cx);
        let handle = window.window_handle();
        let watch = match &target {
            InviteTarget::Local { .. } => {
                let weak = cx.weak_entity();
                devices::observe(cx, move |cx| {
                    let weak = weak.clone();
                    cx.defer(move |cx| {
                        _ = handle.update(cx, |_, window, cx| {
                            _ = weak.update(cx, |this, cx| this.follow(window, cx));
                        });
                    });
                })
            }
            InviteTarget::Remote { remote, .. } => {
                cx.observe_in(remote, window, |this, _, window, cx| {
                    this.follow(window, cx);
                })
            }
        };
        let mut sheet = Self {
            target,
            knock,
            deadline,
            status: Status::Asks,
            busy: false,
            _tick_task: None,
            _watch: watch,
        };
        sheet.start_tick(cx);
        cx.on_release(|sheet, cx| {
            if matches!(sheet.status, Status::Asks) {
                cx.defer(super::tell_of_knocks);
            }
        })
        .detach();
        sheet
    }

    fn start_tick(&mut self, cx: &mut Context<Self>) {
        self._tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let left = this.update(cx, |this, cx| {
                    cx.notify();
                    if !matches!(this.status, Status::Asks | Status::Said) {
                        return Duration::ZERO;
                    }
                    let now = cx.background_executor().now();
                    let left = this.deadline.saturating_duration_since(now);
                    if left.is_zero() {
                        this.status = Status::Over("The code is over: it lives five minutes");
                    }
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

    fn devices(&self, cx: &App) -> Option<Devices> {
        match &self.target {
            InviteTarget::Local { .. } => devices::snapshot(cx),
            InviteTarget::Remote { remote, .. } => remote.read(cx).devices().cloned(),
        }
    }

    /// What became of the request, here or on another device.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.status, Status::Asks | Status::Said) || self.busy {
            return;
        }
        let Some(devices) = self.devices(cx) else {
            if let InviteTarget::Remote { remote, name, .. } = &self.target
                && matches!(
                    remote.read(cx).state(),
                    LinkState::Refused(_) | LinkState::Down
                )
            {
                self.status = Status::Error(format!("{name} is not connected"));
                cx.notify();
            }
            return;
        };
        if devices.pending.iter().any(|k| k.id == self.knock.id) {
            return;
        }
        let said = matches!(self.status, Status::Said);
        if devices.paired.contains_key(&self.knock.endpoint) {
            if said {
                return self.done(true, window, cx);
            }
            self.status = Status::Over("Answered on another device: it is connected");
        } else if cx.background_executor().now() >= self.deadline {
            self.status = Status::Over("The code is over: it lives five minutes");
        } else {
            self.status = Status::Over("Its words differ, or it went away. Nothing was connected");
        }
        cx.notify();
    }

    fn done(&mut self, connected: bool, window: &mut Window, cx: &mut Context<Self>) {
        let name = &self.knock.name;
        let line = match connected {
            true => format!("{name} is connected"),
            false => format!("{name} was not let in"),
        };
        kernel::activity::say(line, false, cx);
        self.status = Status::Over("");
        window::sink_it(cx.entity_id(), window, cx);
    }

    pub(super) fn decide(&mut self, same: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.status, Status::Asks) || self.busy {
            return;
        }
        let knock = self.knock.id.clone();
        let command = match same {
            true => Command::Approve { knock },
            false => Command::Deny { knock },
        };
        let sent: Task<Result<Reply>> = match &self.target {
            InviteTarget::Local { .. } => devices::local(cx, command),
            InviteTarget::Remote { remote, .. } => {
                let sent = remote.read(cx).manage(command, cx);
                cx.spawn(async move |_, _| match sent.await {
                    WriteOutcome::Confirmed(reply) => Ok(reply),
                    WriteOutcome::Refused(e) => Err(e),
                    WriteOutcome::Unknown => Err(Error::Other("The answer did not arrive".into())),
                })
            }
        };
        self.busy = true;
        crate::spawn_entity_in(window, cx, async move |this, cx| match sent.await {
            Ok(_) => {
                _ = this.update_in(cx, |this, window, cx| {
                    this.busy = false;
                    if !same || this.knock.host.is_none() {
                        return this.done(same, window, cx);
                    }
                    this.status = Status::Said;
                    this.follow(window, cx);
                    cx.notify();
                });
            }
            Err(e) => crate::tell(&this, cx, e.to_string(), |this, why, cx| {
                (this.busy, this.status) = (false, Status::Error(why.to_owned()));
                cx.notify();
                window::in_sight(cx.entity_id(), cx)
            }),
        })
        .detach();
        cx.notify();
    }

    fn stands(&self, cx: &App) -> String {
        let left = self
            .deadline
            .saturating_duration_since(cx.background_executor().now());
        match &self.status {
            Status::Asks | Status::Said => countdown(left),
            Status::Over(_) | Status::Error(_) => "Nothing waits here any more".into(),
        }
    }
}

impl Render for ConfirmSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (name, here) = (&self.knock.name, self.target.name());
        let fault = match &self.status {
            Status::Over(line) => Some((*line).to_owned()),
            Status::Error(e) => Some(e.clone()),
            Status::Asks | Status::Said => None,
        };
        let question = match self.status {
            Status::Said => format!("Waiting for the same answer on {name}"),
            _ => format!("{name} shows four words too. All four the same?"),
        };
        let gets = settings()
            .child(setting("remote.confirm.name", format!("{name} can")).says(
                "remote.confirm.access",
                format!("Work in {here}: repositories, missions, terminals and settings"),
            ))
            .child(
                setting("remote.confirm.back", format!("{here} can"))
                    .about(format!("Nothing in {name}, until it lets this one in")),
            );
        let body = column()
            .gap(space::LG)
            .child(words_shown(
                "remote.confirm.fingerprint",
                &self.knock.words(),
                cx,
            ))
            .children(fault.is_none().then(|| small(question).wraps()))
            .children(
                fault
                    .clone()
                    .map(|e| said("remote.confirm.error", e, Tone::Bad)),
            )
            .child(gets);
        let busy = self.busy;
        let say = |id: &'static str, label: &'static str, same: bool| {
            button(id, label)
                .busy(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.decide(same, window, cx);
                }))
        };
        let close = button("remote.confirm.close", "Close")
            .on_click(|_, window, cx| window::sink(window, cx));
        let acts: Vec<Button> = match self.status {
            Status::Asks => vec![
                say("remote.confirm.deny", "They differ", false),
                say("remote.confirm.approve", "Same words", true).main(),
            ],
            Status::Said => vec![close],
            _ => {
                let target = self.target.clone();
                let again = button("remote.confirm.newInvite", "New code")
                    .main()
                    .on_click(move |_, window, cx| open_invite_for(target.clone(), window, cx));
                vec![close, again]
            }
        };
        let title = format!("{name} wants in");
        let sub = said("remote.confirm.expiry", self.stands(cx), Tone::Dim);
        div()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers.secondary(cx) && e.keystroke.key == "enter" {
                    cx.stop_propagation();
                    this.decide(true, window, cx);
                }
            }))
            .child(sheet_page("remote.confirm.sheet", title, sub, body, acts))
    }
}
