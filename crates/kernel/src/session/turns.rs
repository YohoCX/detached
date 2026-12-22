use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use detached_core::api;
use detached_core::backend::{self, Mode, Prompt, Setting, StopReason};
use detached_core::council::record as council_record;
use detached_core::knowledge;
use detached_core::run_record::Metrics;
use detached_core::state::Cancel;
use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui::Context;

use super::access::access;
use super::events::name;
use super::{
    ActiveTurn, End, Item, PreparedTurn, PromptState, SendMode, Session, Sessions, State, Steering,
    Submission, plan, prompt_rows,
};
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
    eprintln!("session wake {outcome} ({id}, {why}): {reason}");
}

impl Session {
    /// Starts a turn: the trust check and the worktrees' snapshots first, then the prompt. While the
    /// session starts, the prompt waits for it.
    pub fn prompt(&mut self, text: String, cx: &mut Context<Self>) {
        self.prompt_parts(text.into(), cx);
    }

    /// `prompt` with attachments.
    pub fn prompt_parts(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        self.submit(prompt.into(), cx);
    }

    pub(crate) fn submit(&mut self, submission: Submission, cx: &mut Context<Self>) {
        if self.is_mirror() || self.worker.is_some() {
            return;
        }
        if let Some(id) = &submission.receipt {
            self.prompt_states.insert(id.clone(), PromptState::Queued);
        }
        if self.can_reinsert() {
            let steer_now = self.queue.is_empty();
            self.queue.push_back(submission);
            if steer_now {
                self.steer_next(cx);
            }
            return cx.notify();
        }
        if self.open.is_none() || self.state != State::Idle {
            let _ = self.return_prompt(submission);
            return cx.notify();
        }
        if let Some(id) = &self.id {
            inbox::user_turn(cx, id);
        }
        self.retries = 0;
        self.record_prompt(&submission, self.items.len());
        self.begin(submission, cx);
    }

    fn record_prompt(&mut self, submission: &Submission, at: usize) {
        let prompt = &submission.prompt;
        let mut rows = Vec::new();
        if !prompt.text.is_empty() {
            rows.push(Item::User(prompt.text.clone()));
        }
        if !prompt.parts.is_empty() {
            rows.push(Item::Attached(prompt.chips()));
        }
        if rows.is_empty() {
            return;
        }
        let count = rows.len();
        prompt_rows::splice(&mut self.prompt_rows, at, 0, count);
        if let Some(id) = &submission.receipt {
            self.prompt_rows.insert(at + count - 1, id.clone());
        }
        self.items.splice(at..at, rows);
        self.structure_rev += 1;
        if at <= self.whole {
            self.whole += count;
        }
        self.reindex_tools(at);
    }

    pub(super) fn steer_next(&mut self, cx: &mut Context<Self>) {
        if !self.step_active()
            || self.steering.is_some()
            || !self.backend.caps().steer
            || self.assembly.is_some()
            // An answer can end or move the session: what is typed meanwhile waits for the next turn.
            || !self.replies.is_empty()
        {
            return;
        }
        let (Some(open), Some(submission)) = (&self.open, self.queue.front()) else {
            return;
        };
        if submission.waits {
            return;
        }
        let (tx, rx) = oneshot::channel();
        if !matches!(
            open.steer(
                &submission.prompt,
                Box::new(move |outcome| {
                    let _ = tx.send(outcome);
                })
            ),
            Ok(true)
        ) {
            return;
        }
        let at = self.items.len();
        // Later stream chunks belong after this prompt, even if they arrive before its receipt.
        self.whole = at;
        self.steering = self.queue.pop_front().map(|submission| Steering {
            submission,
            at,
            return_on_rejection: false,
            returned: VecDeque::new(),
        });
        self.task(cx, async move |this, cx| {
            let outcome = rx.await.unwrap_or(backend::SteerOutcome::Unknown);
            this.update(cx, |s, cx| s.steered(outcome, cx)).ok();
        });
    }

    /// Puts `text` into the running turn of a worker.
    pub(super) fn steer(&mut self, text: String, cx: &mut Context<Self>) {
        self.queue.push_back(Prompt::from(text).into());
        self.steer_next(cx);
    }

    fn steered(&mut self, outcome: backend::SteerOutcome, cx: &mut Context<Self>) {
        use backend::SteerOutcome::*;

        let Some(mut pending) = self.steering.take() else {
            return;
        };
        let submission = pending.submission;
        match outcome {
            Accepted | Unknown => {
                self.record_prompt(&submission, pending.at.min(self.items.len()));
                if let Some(id) = submission.receipt {
                    let state = if matches!(outcome, Accepted) {
                        PromptState::Sent
                    } else {
                        PromptState::Unconfirmed
                    };
                    self.prompt_states.insert(id, state);
                }
                if matches!(outcome, Unknown) {
                    self.note(
                        "Delivery of the message to the active turn could not be confirmed.".into(),
                    );
                } else {
                    if let Some(id) = self.id.as_deref().filter(|_| !self.cancelled) {
                        inbox::user_turn(cx, id);
                    }
                    self.steer_next(cx);
                }
            }
            Rejected if pending.return_on_rejection => {
                pending.returned.push_front(submission);
            }
            Rejected => self.queue.push_front(submission),
        }
        self.return_submissions(pending.returned);
        if self.state == State::Idle && self.resume_at.is_none() {
            self.next_turn(cx);
            self.arm_hibernation(cx);
        }
        cx.notify();
    }

    pub fn worker_outcome(&self) -> detached_core::inbox::WorkerOutcome {
        use detached_core::inbox::WorkerOutcome;
        let stop = self.items.iter().rev().find_map(|item| match item {
            Item::End { stop, .. } => Some(*stop),
            _ => None,
        });
        match stop.flatten() {
            _ if self.cancelled => WorkerOutcome::Cancelled,
            Some(StopReason::EndTurn) => WorkerOutcome::Completed,
            Some(StopReason::Cancelled) => WorkerOutcome::Cancelled,
            _ => WorkerOutcome::Failed,
        }
    }

    pub fn is_worker(&self) -> bool {
        self.worker.is_some() || self.mirrored_worker
    }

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
            State::Idle if self.pending_prompts().next().is_some() => Some("queued prompts"),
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

    pub(super) fn begin(&mut self, prompt: Submission, cx: &mut Context<Self>) {
        self.prepare_prompt(prompt, false, cx);
    }

    pub(super) fn prepare_prompt(
        &mut self,
        prompt: Submission,
        assembly: bool,
        cx: &mut Context<Self>,
    ) {
        (self.state, self.cancelled, self.done) = (State::Running, false, false);
        self.reset_plugin_cancel();
        (self.resume_at, self.retry_at) = (None, None);
        self.hibernation = None;
        let core = crate::core(cx).clone();
        let (spec, was) = (self.spec.clone(), self.access.clone());
        let repos = match self.seat {
            Some(_) => vec![],
            None => self.repos(cx),
        };
        let (accept, room) = (self.accept(), self.room());
        let ws = self.workspace.workspace.clone();
        let command = prompt.prompt.text.starts_with('/');
        let ready = blocking::run(cx, move || {
            let moved = match access(&core, &spec, accept.as_deref(), room.as_ref()) {
                Ok(found) => found != was,
                Err(_) => room.is_some(),
            };
            let repos = was
                .repos
                .map_or(repos, |repos| repos.into_iter().map(|r| r.path).collect());
            let snap = |r: String| match api::snapshot_if_present(&core, &r) {
                Ok(Some(t)) => Some((Ok(t), r)),
                Ok(None) => None,
                Err(e) => Some((Err(e), r)),
            };
            (!moved).then(|| {
                let settings = core.get_settings();
                let trees = repos
                    .into_iter()
                    .filter(|r| Path::new(r).join(".git").exists())
                    .filter(|r| !knowledge::is_read_only_in(&settings, &ws, Path::new(r), None))
                    .filter_map(snap)
                    .collect();
                let news = plan::news(&core, room.filter(|_| !command));
                PreparedTurn { trees, news }
            })
        });
        self.task(cx, async move |this, cx| {
            let ready = ready.await;
            this.update(cx, |s, cx| s.send(ready, prompt, assembly, cx))
                .ok();
        });
        cx.notify();
    }

    /// Sends the prompt once the turn's snapshots are taken; None when the trust files moved.
    fn send(
        &mut self,
        ready: Option<PreparedTurn>,
        submission: Submission,
        assembly: bool,
        cx: &mut Context<Self>,
    ) {
        if assembly && self.cancelled && self.ending.is_none() && ready.is_some() {
            self.retract(&submission);
            return self.wake_cancelled(cx);
        }
        let end = match (ready, self.ending.take()) {
            (None, _) => Some(End::Trust),
            (Some(_), Some(end)) => Some(end),
            (Some(_), None) if self.worker.is_some() && self.cancelled => Some(End::Closed),
            (Some(_), None) if self.woken && self.cancelled => {
                return self.wake_cancelled(cx);
            }
            (Some(ready), None) => return self.prompted(ready, submission, assembly, cx),
        };
        if !self.woken && self.worker.is_none() {
            self.retract(&submission);
            if !assembly && let Some(prompt) = self.return_prompt(submission) {
                (self.unsent, self.kept) = (Some(prompt.text), prompt.parts);
            }
        }
        self.close(end.unwrap_or(End::Closed), cx);
    }

    fn wake_cancelled(&mut self, cx: &mut Context<Self>) {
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

    /// Takes the prompt's items back out; a note may have come after them, as a trust's.
    fn retract(&mut self, submission: &Submission) {
        let prompt = &submission.prompt;
        let user = !prompt.text.is_empty();
        let at = match &submission.receipt {
            Some(receipt) => {
                prompt_rows::first(&self.prompt_rows, receipt, user && !prompt.parts.is_empty())
            }
            None => self.items.iter().rposition(|i| match i {
                Item::User(t) => user && *t == prompt.text,
                Item::Attached(_) => !user,
                _ => false,
            }),
        };
        if let Some(i) = at {
            let attached = matches!(self.items.get(i + 1), Some(Item::Attached(_)));
            let count = 1 + usize::from(user && attached);
            self.items.drain(i..i + count);
            self.structure_rev += 1;
            prompt_rows::splice(&mut self.prompt_rows, i, count, 0);
            self.reindex_tools(i);
        }
    }

    fn prompted(
        &mut self,
        ready: PreparedTurn,
        submission: Submission,
        assembly: bool,
        cx: &mut Context<Self>,
    ) {
        let mut prompt = submission.prompt.clone();
        prompt.text.push_str(&ready.news);
        let Some(o) = self.open.as_ref().filter(|_| self.state == State::Running) else {
            if submission.receipt.is_some() {
                self.retract(&submission);
            }
            let _ = self.return_prompt(submission);
            return cx.notify();
        };
        let began = cx.background_executor().now();
        let scope = self.worker_scope.take();
        let sent = if self.woken {
            o.prompt_in_mode(&prompt, self.wake_mode())
        } else {
            o.prompt(&prompt)
        };
        if sent.is_ok() && self.cancelled {
            o.cancel();
        }
        match sent {
            Ok(()) => {
                if let Some(id) = submission.receipt {
                    self.prompt_states.insert(id, PromptState::Sent);
                }
                let mut starts = vec![];
                for (tree, repo) in ready.trees {
                    match tree {
                        Ok(t) => starts.push((repo, t)),
                        Err(e) => {
                            self.fail(format!("No snapshot of {} for this turn: {e}", name(&repo)))
                        }
                    }
                }
                self.turn = Some(ActiveTurn {
                    began,
                    began_ms: council_record::now(),
                    starts,
                    metrics: Metrics::default(),
                    model_choice: self.option("model").map(String::from),
                    reported: None,
                    cost: None,
                    scope,
                });
            }
            Err(e) => {
                self.state = State::Idle;
                self.reset_plugin_cancel();
                if !self.woken {
                    self.retract(&submission);
                    if !assembly {
                        self.queue.push_front(submission);
                    }
                }
                self.return_queue();
                self.fail(format!("The prompt did not reach the agent: {e}"));
                self.unwake();
            }
        }
        self.arm_hibernation(cx);
        cx.notify();
    }

    pub(super) fn return_prompt(&mut self, submission: Submission) -> Option<Prompt> {
        match submission.receipt {
            Some(id) => {
                self.prompt_states.insert(id, PromptState::Returned);
                None
            }
            None => Some(submission.prompt),
        }
    }

    pub fn unqueue(&mut self, i: usize, cx: &mut Context<Self>) -> Option<Prompt> {
        if self.is_mirror() {
            return None;
        }
        let queue_index = i.checked_sub(usize::from(self.is_steering()))?;
        let p = self.queue.remove(queue_index)?;
        cx.notify();
        self.return_prompt(p)
    }

    pub fn take_queued(
        &mut self,
        key: u64,
        removed: bool,
        cx: &mut Context<Self>,
    ) -> Option<Submission> {
        let index = self
            .queue
            .iter()
            .position(|submission| submission.queue_key == key)?;
        let submission = self.queue.remove(index)?;
        if removed && let Some(receipt) = &submission.receipt {
            self.prompt_states
                .insert(receipt.clone(), PromptState::Returned);
        }
        cx.notify();
        Some(submission)
    }

    pub(crate) fn can_reinsert(&self) -> bool {
        matches!(self.state, State::Starting | State::Running)
            || self.resume_at.is_some()
            || self.steering.is_some()
    }

    pub fn send_mode(&self) -> SendMode {
        if !self.can_reinsert() {
            return SendMode::Send;
        }
        let steers = if self.is_mirror() {
            self.state == State::Running
                && self.mirrored_queue.is_empty()
                && !self.is_waiting()
                && self.caps().steer
        } else {
            self.step_active()
                && self.steering.is_none()
                && self.queue.is_empty()
                && self.backend.caps().steer
                && self.assembly.is_none()
                && self.replies.is_empty()
        };
        if steers {
            SendMode::Steer
        } else {
            SendMode::Queue
        }
    }

    pub(crate) fn reinsert_queued(&mut self, submission: Submission, cx: &mut Context<Self>) {
        if let Some(receipt) = &submission.receipt {
            self.prompt_states
                .insert(receipt.clone(), PromptState::Queued);
        }
        let index = self
            .queue
            .iter()
            .position(|p| p.queue_key > submission.queue_key)
            .unwrap_or(self.queue.len());
        self.queue.insert(index, submission);
        self.steer_next(cx);
        cx.notify();
    }

    pub(super) fn return_queue(&mut self) {
        let queued = std::mem::take(&mut self.queue);
        if let Some(pending) = &mut self.steering {
            pending.return_on_rejection = true;
            pending.returned.extend(queued);
        } else {
            self.return_submissions(queued);
        }
    }

    fn return_submissions(&mut self, queued: VecDeque<Submission>) {
        let all: Vec<_> = queued
            .into_iter()
            .filter_map(|p| self.return_prompt(p))
            .collect();
        if !all.is_empty() {
            self.returned = Some(
                all.iter()
                    .map(|p| p.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            );
            self.kept = all.into_iter().flat_map(|p| p.parts).collect();
        }
    }

    /// Cancels the running turn and returns the queued prompts.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        if let Some(why) = self.wake_due.take() {
            log_wake(self.id.as_deref(), why, "dropped", "session cancelled");
        }
        (self.restart_at, self.resume_at) = (None, None);
        (self.retry_at, self.retries) = (None, 0);
        self.resume = false;
        self.assembly_resume = None;
        self.assembly = None;
        self.return_queue();
        cx.notify();
        let (Some(o), State::Running) = (&self.open, &self.state) else {
            return;
        };
        self.cancel_plugins();
        if self.turn.is_some() {
            o.cancel();
        }
        self.cancelled = true;
        self.drop_replies(cx);
    }

    pub(super) fn reset_plugin_cancel(&self) {
        *self.plugin_cancel.lock().unwrap() = Cancel::default();
    }

    pub(super) fn cancel_plugins(&self) {
        self.plugin_cancel
            .lock()
            .unwrap()
            .store(true, Ordering::SeqCst);
    }
}
