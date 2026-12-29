//! Turns the host starts on new messages.

use std::time::Duration;

use detached_core::backend::{self, Mode, Prompt, Setting};
use detached_core::logger;
use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui::Context;

use super::access::access;
use super::{End, Item, Session, Sessions, State};
use crate::blocking;
use crate::inbox::{self, Wake};

const WAKE_MODE_TIMEOUT: Duration = Duration::from_secs(10);
const TRUST_WAKE: &str = "New messages wait: this chat stopped because its settings changed. Your next message reopens it.";
const WAKE_RETRY: Duration = Duration::from_secs(30);
const WAKE_RETRIES: u8 = 3;

fn wake_label(why: Wake) -> &'static str {
    match why {
        Wake::Retry => "retry",
        Wake::Message => "message",
        Wake::Plugin => "plugin",
        Wake::Watch => "watch",
        Wake::Report => "report",
    }
}

pub(super) fn log_wake(id: Option<&str>, why: Wake, outcome: &str, reason: &str) {
    let id = id.unwrap_or("<none>");
    let why = wake_label(why);
    logger::info(
        "agent",
        format!("The wake of {id} by {why} is {outcome}: {reason}"),
    );
}

impl Session {
    /// A woken turn keeps the owner's Auto or Full while the agent runs in it, otherwise it asks.
    pub(super) fn wake_mode(&self) -> Mode {
        match self.spec.provider.parse_mode(&self.spec.mode) {
            Some(m @ (Mode::Auto | Mode::Full)) if self.option("mode") == Some(m.as_str()) => m,
            _ => Mode::Ask,
        }
    }

    /// New messages: an idle session takes a woken turn in `wake_mode`, a busy one once idle.
    pub(crate) fn wake(&mut self, why: Wake, cx: &mut Context<Self>) {
        if self.is_mirror() {
            log_wake(self.id.as_deref(), why, "dropped", "mirror session");
            return;
        }
        if self.worker.is_some() {
            log_wake(self.id.as_deref(), why, "dropped", "worker session");
            return;
        }
        if self.wakeable_end() {
            self.wake_due = self.wake_due.max(Some(why));
            log_wake(self.id.as_deref(), why, "deferred", "waiting to reopen");
            return cx.notify();
        }
        if self.state == State::Ended(End::Trust) {
            self.wake_on_trust(why, cx);
            return;
        }
        if let Some(reason) = self.wake_defer_reason() {
            if matches!(self.state, State::Ended(_)) {
                log_wake(self.id.as_deref(), why, "dropped", reason);
            } else {
                self.wake_due = self.wake_due.max(Some(why));
                log_wake(self.id.as_deref(), why, "deferred", reason);
            }
            return;
        }
        let Some(id) = self.id.clone().filter(|_| self.open.is_some()) else {
            self.wake_due = self.wake_due.max(Some(why));
            log_wake(self.id.as_deref(), why, "deferred", "no open backend");
            return;
        };
        let why = self.wake_due.take().map_or(why, |due| due.max(why));
        let id = &id;
        let why = match why {
            Wake::Retry if inbox::pending_report(cx, id) => Wake::Message,
            Wake::Retry => {
                log_wake(Some(id), why, "dropped", "no pending report for retry");
                self.unwake();
                return cx.notify();
            }
            why => why,
        };
        if !inbox::unread(cx, id) {
            log_wake(Some(id), why, "dropped", "nothing unread");
            return self.unwake();
        }
        if self.start_fresh(cx) {
            self.wake_due = Some(why);
            return;
        }
        let mode = self.wake_mode();
        if !inbox::spend(cx, id, why, mode) {
            log_wake(Some(id), why, "dropped", "wake budget held");
            self.note(inbox::HELD.into());
            self.unwake();
            return cx.notify();
        }
        self.wake_counted = inbox::counts(why, mode);
        (self.state, self.woken, self.cancelled) = (State::Running, true, false);
        self.reset_plugin_cancel();
        self.hibernation = None;
        self.confirm_wake(mode, true, cx);
    }

    fn wake_defer_reason(&self) -> Option<&'static str> {
        match self.state {
            State::Ended(_) => Some("session ended"),
            State::Starting => Some("session starting"),
            State::Running => Some("turn running"),
            State::Idle if self.restores() => Some("files are being put back"),
            State::Idle if self.steering.is_some() => Some("queued prompts"),
            State::Idle if self.resume_at.is_some() => Some("waiting for limit reset"),
            State::Idle if self.retry_at.is_some() => Some("waiting for transient retry"),
            State::Idle => None,
        }
    }

    fn wake_on_trust(&mut self, why: Wake, cx: &mut Context<Self>) {
        log_wake(
            self.id.as_deref(),
            why,
            "deferred",
            "ended on trust; rechecking trust",
        );
        let core = crate::core(cx).clone();
        let (spec, was) = (self.spec.clone(), self.access.clone());
        let (accept, room) = (self.accept(), self.room());
        let check = blocking::run(cx, move || {
            access(&core, &spec, accept.as_deref(), room.as_ref())
                .is_ok_and(|found| was.trust_passes(&found, accept.is_some()))
        });
        self.task(cx, async move |this, cx| {
            let passed = check.await;
            this.update(cx, |s, cx| {
                if s.state != State::Ended(End::Trust) {
                    return;
                }
                if passed {
                    s.trust_wake = true;
                    s.wake_due = s.wake_due.max(Some(why));
                    log_wake(
                        s.id.as_deref(),
                        why,
                        "deferred",
                        "trust passed; waiting to reopen",
                    );
                } else {
                    log_wake(s.id.as_deref(), why, "dropped", "trust still fails");
                    let note = Item::Note(TRUST_WAKE.into());
                    if s.items.last() != Some(&note) {
                        s.note(TRUST_WAKE.into());
                    }
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn confirm_wake(&mut self, mode: Mode, can_retry: bool, cx: &mut Context<Self>) {
        let Some(o) = &self.open else { return };
        let (ack, answer) = oneshot::channel();
        let tx = cx.global::<Sessions>().tx.clone();
        let confirmed: backend::SettingAck = Box::new(move |result| {
            // Apply the backend's config update before starting the turn.
            let _ = tx.unbounded_send(Box::new(move |_| _ = ack.send(result)));
        });
        if self.option("mode") == Some(mode.as_str()) {
            confirmed(Ok(()));
        } else if let Err(e) = o.set_with_ack(Setting::Mode(mode.as_str().into()), Some(confirmed))
        {
            self.fail(format!("The wake could not set its mode: {e}"));
            return self.wake_cancelled(cx);
        }
        self.wake_pending = true;
        let timeout = cx.background_executor().timer(WAKE_MODE_TIMEOUT);
        self.task(cx, async move |this, cx| {
            let result = match select(answer, timeout).await {
                Either::Left((Ok(result), _)) => Some(result),
                _ => None,
            };
            this.update(cx, |s, cx| s.wake_confirmed(result, mode, can_retry, cx))
                .ok();
        });
        cx.notify();
    }

    fn wake_confirmed(
        &mut self,
        result: Option<std::result::Result<(), String>>,
        mode: Mode,
        can_retry: bool,
        cx: &mut Context<Self>,
    ) {
        if !std::mem::take(&mut self.wake_pending) {
            return;
        }
        if let Some(end) = self.ending.take() {
            return self.close(end, cx);
        }
        match result {
            None => {
                if let Some(o) = &self.open {
                    o.abandon_setting_ack();
                }
                if can_retry && !self.cancelled {
                    return self.confirm_wake(mode, false, cx);
                }
                if !self.cancelled {
                    self.note("The agent did not confirm the wake mode after two attempts. The message is still in the inbox.".into());
                }
                self.wake_cancelled(cx);
            }
            Some(Ok(())) if !self.cancelled && self.option("mode") == Some(mode.as_str()) => {
                self.wake_retries = 0;
                self.push_item(Item::Woken);
                self.begin(Prompt::from(inbox::WAKE).into(), cx);
            }
            Some(result) => {
                if let Err(why) = result {
                    self.fail(format!("The wake could not set its mode: {why}"));
                } else if !self.cancelled {
                    self.fail("The agent changed mode before the wake could start.".into());
                }
                self.wake_cancelled(cx);
            }
        }
    }

    /// After the last woken turn: the owner's mode back, then what the owner picked meanwhile.
    pub(super) fn unwake(&mut self) {
        if !std::mem::take(&mut self.woken) {
            return;
        }
        let picked = std::mem::take(&mut self.picked);
        let mode = picked.iter().any(|s| matches!(s, Setting::Mode(_)));
        let back = (!mode && self.spec.mode != self.wake_mode().as_str())
            .then(|| Setting::Mode(self.spec.mode.clone()));
        for setting in back.into_iter().chain(picked) {
            if let Err(e) = self.set(setting) {
                self.fail(format!("Not set after the woken turns: {e}"));
            }
        }
    }

    /// A wake that came to nothing does not count.
    pub(super) fn refund_wake(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.wake_counted) {
            inbox::refund(cx, self.id.as_deref().unwrap_or_default());
        }
    }

    pub(super) fn wake_cancelled(&mut self, cx: &mut Context<Self>) {
        self.state = State::Idle;
        self.reset_plugin_cancel();
        self.wake_due = None;
        self.return_queue();
        self.unwake();
        let retry = !self.cancelled && self.wake_retries < WAKE_RETRIES;
        if let Some(id) = self
            .id
            .clone()
            .filter(|id| retry && inbox::pending_report(cx, id))
        {
            self.wake_retries += 1;
            log_wake(
                Some(&id),
                Wake::Report,
                "deferred",
                "wake cancelled; retrying in 30s",
            );
            self.wake_retry = Some(crate::spawn_entity(cx, async move |this, cx| {
                cx.background_executor().timer(WAKE_RETRY).await;
                this.update(cx, |s, cx| {
                    s.wake_retry = None;
                    if inbox::pending_report(cx, &id) {
                        s.wake(Wake::Report, cx);
                    }
                })
                .ok();
            }));
        } else {
            let reason = if self.cancelled {
                "wake cancelled by stop"
            } else if self.wake_retries >= WAKE_RETRIES {
                "wake retries exhausted"
            } else {
                "wake cancelled without pending report"
            };
            log_wake(self.id.as_deref(), Wake::Retry, "dropped", reason);
        }
        self.arm_hibernation(cx);
        cx.notify();
    }
}
