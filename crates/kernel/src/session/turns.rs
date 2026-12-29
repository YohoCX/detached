use std::collections::VecDeque;
use std::mem::take;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;

use detached_core::api;
use detached_core::backend::{self, Prompt, StopReason, Turn, TurnConfig};
use detached_core::council::record as council_record;
use detached_core::knowledge;
use detached_core::run_record::Metrics;
use detached_core::state::Cancel;
use futures::channel::oneshot;
use gpui::Context;

use super::access::access;
use super::wakes::log_wake;
use super::{
    ActiveTurn, End, Item, PreparedTurn, PromptState, SendMode, Session, State, Steering,
    Submission, fresh, plan, prompt_rows,
};
use crate::blocking;
use crate::inbox;
use crate::workspace::Workspace;

/// A stopped turn that has not ended by then loses its process.
pub(super) const STOP_WAIT: Duration = Duration::from_secs(5);

/// Runs `f` over `items` on up to eight threads, preserving order.
pub(super) fn each_repo<T: Send, R: Send>(items: Vec<T>, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    let len = items.len();
    if len <= 1 {
        return items.into_iter().map(f).collect();
    }
    let next = Mutex::new(items.into_iter().enumerate());
    let done = Mutex::new(Vec::with_capacity(len));
    std::thread::scope(|sc| {
        let (f, next, done) = (&f, &next, &done);
        for _ in 0..len.min(8) {
            sc.spawn(move || {
                loop {
                    let job = next.lock().unwrap().next();
                    let Some((i, item)) = job else { break };
                    let r = f(item);
                    done.lock().unwrap().push((i, r));
                }
            });
        }
    });
    let mut out = done.into_inner().unwrap();
    out.sort_unstable_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, r)| r).collect()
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
            self.give_back(submission);
            return cx.notify();
        }
        if self.restores() {
            self.queue.push_back(submission);
            return cx.notify();
        }
        if self.hands_over(&submission.prompt.text, cx) {
            self.hand_over(cx);
            return self.queue.push_front(submission);
        }
        if !submission.prompt.text.starts_with('/') && self.start_fresh(cx) {
            return self.queue.push_front(submission);
        }
        if let Some(id) = &self.id {
            inbox::user_turn(cx, id);
        }
        self.retries = 0;
        if let Some(given) = self.given.take() {
            self.queue.push_front(submission);
            return self.give(given, cx);
        }
        let submission = self.to_give(submission);
        self.record_prompt(&submission, self.items.len());
        self.give(submission, cx);
    }

    /// Sends the person's message, and keeps it until the agent shows that it has it.
    pub(super) fn give(&mut self, submission: Submission, cx: &mut Context<Self>) {
        self.given = Some(submission.clone());
        self.begin(submission, cx);
    }

    /// Whether the agent has its last prompt: it said or did something since, or ended its turn.
    pub(crate) fn has_heard(&self) -> bool {
        let since = self.items.iter().rev();
        let mut since = since.take_while(|i| !i.is_user_turn());
        self.state == State::Idle && !self.cancelled
            || since.any(|i| {
                matches!(
                    i,
                    Item::Text(_)
                        | Item::Thought(_)
                        | Item::Tool(_)
                        | Item::Ask { .. }
                        | Item::Act(_)
                )
            })
    }

    /// What a woken turn says does not answer the person's message.
    pub(super) fn given_is_heard(&mut self) {
        let given = self.given.take_if(|_| !self.woken);
        self.heard.extend(given.and_then(|given| given.receipt));
    }

    /// Drops what an agent of an earlier run has heard after all.
    pub(crate) fn forget_heard(&mut self) {
        let (heard, waits) = take(&mut self.queue)
            .into_iter()
            .partition::<VecDeque<_>, _>(|waits| waits.is_heard(&self.items));
        self.queue = waits;
        for receipt in heard.into_iter().filter_map(|heard| heard.receipt) {
            self.heard.push(receipt.clone());
            self.prompt_states.insert(receipt, PromptState::Sent);
        }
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
        let next = self.queue.pop_front();
        self.steering = next.map(|submission| Steering {
            submission: self.to_give(submission),
            at,
            return_on_rejection: false,
        });
        self.task(cx, async move |this, cx| {
            let outcome = rx.await.unwrap_or(backend::SteerOutcome::Unknown);
            this.update(cx, |s, cx| s.steered(outcome, cx)).ok();
        });
    }

    /// Puts `submission` into the running turn of a worker.
    pub(super) fn steer(&mut self, submission: Submission, cx: &mut Context<Self>) {
        self.queue.push_back(submission);
        self.steer_next(cx);
    }

    fn steered(&mut self, outcome: backend::SteerOutcome, cx: &mut Context<Self>) {
        use backend::SteerOutcome::*;

        let Some(pending) = self.steering.take() else {
            return;
        };
        let submission = pending.submission;
        match outcome {
            Accepted | Unknown => {
                self.record_prompt(&submission, pending.at.min(self.items.len()));
                if let Some(id) = submission.receipt {
                    let state = if matches!(outcome, Accepted) {
                        self.heard.push(id.clone());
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
            Rejected if pending.return_on_rejection => self.give_back(submission),
            Rejected => self.queue.push_front(submission),
        }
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
        self.forget_waits();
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
        let last = self.opening();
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
                let writable: Vec<String> = repos
                    .into_iter()
                    .filter(|r| Path::new(r).join(".git").exists())
                    .filter(|r| !knowledge::is_read_only_in(&settings, &ws, Path::new(r), None))
                    .collect();
                let trees = each_repo(writable, snap).into_iter().flatten().collect();
                let room = room.filter(|_| !command);
                let mut news = plan::news(&core, room.as_ref());
                if let Some(last) = last.filter(|_| !command) {
                    news.push_str(&fresh::opening(&core, room.as_ref(), &last));
                }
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
            if self.gives_back && !assembly {
                self.take_out(submission);
            } else {
                self.retract(&submission);
                if !assembly {
                    self.unsent = Some(submission);
                }
            }
        }
        self.close(end.unwrap_or(End::Closed), cx);
    }

    /// Takes what did not go out back into the queue. What was given again after a crash stands
    /// in the run before and waits as given: in the box it would be said twice.
    fn take_out(&mut self, submission: Submission) {
        if self.retract(&submission) {
            self.queue.push_front(submission);
        } else {
            self.given = Some(submission);
        }
    }

    /// Takes the prompt's items back out, if this run has them; a note may have come after them,
    /// as a trust's.
    fn retract(&mut self, submission: &Submission) -> bool {
        self.given = None;
        let prompt = &submission.prompt;
        let user = !prompt.text.is_empty();
        let at = match &submission.receipt {
            Some(receipt) => {
                prompt_rows::first(&self.prompt_rows, receipt, user && !prompt.parts.is_empty())
            }
            None => {
                let from = self.history.min(self.items.len());
                let own = self.items[from..].iter().rposition(|i| match i {
                    Item::User(t) => user && *t == prompt.text,
                    Item::Attached(_) => !user,
                    _ => false,
                });
                own.map(|i| from + i)
            }
        };
        if let Some(i) = at {
            let attached = matches!(self.items.get(i + 1), Some(Item::Attached(_)));
            let count = 1 + usize::from(user && attached);
            self.items.drain(i..i + count);
            self.whole = self.whole.min(self.items.len());
            self.structure_rev += 1;
            prompt_rows::splice(&mut self.prompt_rows, i, count, 0);
            self.reindex_tools(i);
        }
        at.is_some()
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
        let (waits, words) = self.owner_waits(cx);
        let command = submission.prompt.text.starts_with('/');
        if !command {
            prompt.text.push_str(&words);
        }
        let Some(o) = self.open.as_ref().filter(|_| self.state == State::Running) else {
            // After a crash the next agent is given it, and may have it by now.
            let over =
                self.cancelled || matches!(self.state, State::Ended(End::Closed | End::Trust));
            // What the app says by itself was never counted in the chat.
            if over && submission.given.is_some() {
                self.retract(&submission);
                self.give_back(submission);
            }
            return cx.notify();
        };
        let began = cx.background_executor().now();
        let scope = self.worker_scope.take();
        let sent = if self.woken {
            o.prompt_in_mode(&prompt, self.wake_mode())
        } else {
            o.prompt(&prompt)
        };
        match sent {
            Ok(()) => {
                if !command {
                    self.renewal.fresh = None;
                    self.told_waits = waits;
                }
                if let Some(id) = submission.receipt {
                    self.prompt_states.insert(id, PromptState::Sent);
                }
                let mut starts = vec![];
                for (tree, repo) in ready.trees {
                    match tree {
                        Ok(t) => starts.push((repo, t)),
                        Err(e) => {
                            let name = Workspace::get(cx).name_of_in(&self.workspace, &repo);
                            self.fail(format!("No snapshot of {name} for this turn: {e}"));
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
                if self.cancelled {
                    self.interrupt(cx);
                }
            }
            Err(e) => {
                self.state = State::Idle;
                self.reset_plugin_cancel();
                if !self.woken && assembly {
                    self.retract(&submission);
                } else if !self.woken {
                    self.take_out(submission);
                }
                self.return_queue();
                self.fail(format!("The prompt did not reach the agent: {e}"));
                if self.woken {
                    self.refund_wake(cx);
                    return self.wake_cancelled(cx);
                }
            }
        }
        self.arm_hibernation(cx);
        cx.notify();
    }

    /// Gives a message the agent has not heard back to who wrote it.
    pub(crate) fn give_back(&mut self, submission: Submission) {
        match submission.receipt {
            Some(id) => _ = self.prompt_states.insert(id, PromptState::Returned),
            None => self.returned.push(submission),
        }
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

    /// Returns what was queued before `ended`; what was said after one saw the end goes out.
    pub(super) fn return_older(&mut self, ended: u64) {
        let edited = self.editing.take_if(|edited| edited.queue_key >= ended);
        let queued = take(&mut self.queue).into_iter();
        let (before, after) = queued.partition(|submission| submission.queue_key < ended);
        self.queue = before;
        self.return_queue();
        (self.queue, self.editing) = (after, edited);
    }

    /// Cancels the running turn and returns the queued prompts.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        if let Some(why) = self.wake_due.take() {
            log_wake(self.id.as_deref(), why, "dropped", "session cancelled");
        }
        (self.restart_at, self.restart_at_ms, self.resume_at) = (None, None, None);
        self.resume_wakes = false;
        self.retries = 0;
        if self.retry_at.take().is_some() {
            self.note("It is not tried again.".into());
        }
        self.resume = false;
        self.assembly_resume = None;
        self.assembly = None;
        self.return_queue();
        if self.state != State::Running {
            self.given = None;
        }
        self.stop_turn(cx);
        cx.notify();
    }

    pub(super) fn stop_turn(&mut self, cx: &mut Context<Self>) {
        if self.state != State::Running || self.open.is_none() || self.cancelled {
            return;
        }
        self.cancelled = true;
        self.cancel_plugins();
        self.interrupt(cx);
        self.drop_replies(cx);
    }

    /// Asks the agent to end its turn, and ends its process when it does not in `STOP_WAIT`.
    pub(super) fn interrupt(&mut self, cx: &mut Context<Self>) {
        let (Some(o), Some(at)) = (&self.open, self.turn_at()) else {
            return;
        };
        o.cancel();
        self.task(cx, async move |this, cx| {
            cx.background_executor().timer(STOP_WAIT).await;
            this.update(cx, |s, cx| {
                if s.cancelled && s.turn_at() == Some(at) {
                    s.kill(cx);
                }
            })
            .ok();
        });
    }

    /// Ends the process of a turn deaf to its stop; the conversation goes on in a new one.
    fn kill(&mut self, cx: &mut Context<Self>) {
        let Some(o) = self.open.take() else { return };
        o.kill();
        let next = match self.renewing() {
            true => "",
            false => " Your next message goes on from here.",
        };
        self.note(format!(
            "{} did not stop, so its process was ended.{next}",
            self.spec.provider.short_name
        ));
        self.ending.get_or_insert(End::Hibernated);
        let turn = Turn {
            stop: StopReason::Cancelled,
            tokens: None,
            cache_read: None,
            cache_write: None,
        };
        self.turn_ended(Ok(turn), TurnConfig::default(), cx);
    }

    /// A stop was asked for and the turn has not ended.
    pub fn stopping(&self) -> bool {
        self.cancelled && self.state == State::Running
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

    /// Why the last turn failed, never leaking an earlier turn's error.
    pub fn failure_reason(&self) -> Option<String> {
        if let Some(f) = &self.failure {
            return Some(match f.cause {
                Some(backend::Cause::OutOfExtraUsage) => self.spec.provider.out_of_extra_usage(),
                _ => f.text.clone(),
            });
        }
        let mut ends = 0;
        for item in self.items.iter().rev() {
            match item {
                Item::End { .. } => {
                    ends += 1;
                    if ends > 1 {
                        break;
                    }
                }
                Item::User(_) => break,
                Item::Error(said) => return Some(said.clone()),
                _ => {}
            }
        }
        None
    }

    pub(crate) fn end_reason(&self) -> Option<String> {
        self.failure
            .as_ref()
            .map(|f| f.text.clone())
            .or_else(|| match &self.state {
                State::Ended(end) => Some(end.clone().reason()),
                _ => None,
            })
    }
}

impl End {
    pub(crate) fn reason(self) -> String {
        match self {
            Self::Crashed(e) | Self::Failed(e) => e,
            Self::Trust => "Its tree's agent settings changed.".into(),
            Self::Closed | Self::Hibernated => "Its session closed.".into(),
        }
    }
}
