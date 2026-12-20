use std::time::{Duration, Instant};

use detached_core::backend;
use detached_core::council::record::now;
use detached_core::error::Error;
use detached_core::host::ResumeLoop;
use detached_core::run_record::{GateResult, Metrics, PlanStep, StepRecord};
use detached_core::sessions::plan_loop::{Guard, Recovery, StepReport};
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, select};
use futures::stream::StreamExt;
use gpui::{App, AsyncApp, Task};

use super::super::{Sessions, all};
use super::{
    Attempt, Control, MAX_ATTEMPTS, Next, Patience, Pause, Phase, Progress, Run, STOPPED,
    StepState, WorkerError, notice,
};
use crate::workset::tasks;
use crate::{blocking, inbox};

impl Run {
    pub(super) fn control<'a>(&self, cx: &'a mut App) -> &'a mut Control {
        cx.global_mut::<Sessions>()
            .loops
            .get_mut(&self.id)
            .expect("active plan")
    }

    pub(super) fn running(&self, cx: &App) -> Result<(), String> {
        if cx.global::<Sessions>().loops[&self.id].stop.is_none() {
            return Err(STOPPED.into());
        }
        Ok(())
    }

    pub(super) async fn chats_first(&self, cx: &mut AsyncApp) -> Result<(), String> {
        loop {
            let wait = cx.update(|cx| {
                self.running(cx)?;
                let chat = all(cx).find(|s| {
                    let s = s.read(cx);
                    s.spec.provider.id == self.spec.provider.id
                        && s.spec.kind == backend::Kind::Chat
                        && s.seat.is_none()
                        && !s.is_worker()
                        && s.id.as_ref() != Some(&self.launch.conductor)
                        && s.replies.is_empty()
                        && s.busy()
                });
                Ok::<_, String>(chat.map(|chat| {
                    let (changed, updates) = mpsc::unbounded();
                    let released = changed.clone();
                    let watch = cx.observe(&chat, move |_, _| _ = changed.unbounded_send(()));
                    let release =
                        cx.observe_release(&chat, move |_, _| _ = released.unbounded_send(()));
                    (updates, watch, release)
                }))
            })?;
            let Some((mut updates, _watch, _release)) = wait else {
                return Ok(());
            };
            if matches!(
                select(self.cancelled.clone(), updates.next()).await,
                Either::Left(_)
            ) {
                return Err(STOPPED.into());
            }
        }
    }

    pub(super) async fn execute(&self, mut p: Progress, cx: &mut AsyncApp) -> Result<(), Error> {
        if p.tasks.is_none() {
            let steps = self
                .launch
                .plan
                .steps
                .iter()
                .map(|s| s.item.clone())
                .collect();
            let owner = self.launch.owner.clone();
            let started = cx.update(|cx| tasks::plan_started(cx, owner, &self.id, steps));
            p.tasks = Some(started.await);
            self.save(cx, &p).await?;
        }
        let mut state = self.save_progress(cx, None).await?;
        loop {
            let running = cx.update(|cx| self.running(cx)).is_ok();
            if running && !self.checkpoint(cx, &mut p).await? {
                break;
            }
            if !running && !matches!(p.phase, Phase::Settled { .. }) {
                break;
            }
            let guard = p.baseline.clone();
            match p.phase.clone() {
                Phase::Ready { reset, .. } => {
                    if let Some(at) = reset
                        && let Some(deadline) = reset_deadline(cx, at)
                    {
                        let executor = cx.background_executor();
                        let timer =
                            executor.timer(deadline.saturating_duration_since(executor.now()));
                        if matches!(select(self.cancelled.clone(), timer).await, Either::Left(_)) {
                            break;
                        }
                    }
                    if self.chats_first(cx).await.is_err() {
                        break;
                    }
                    p.step.attempts += 1;
                    let mut attempt = Attempt::default();
                    let id = backend::random();
                    let result = match self.worker(cx, &mut p, &mut attempt, &state, &id).await {
                        Ok(report) => {
                            p.step.report = Some(report);
                            if let Phase::Dispatched { attempt: saved, .. } = &mut p.phase {
                                *saved = attempt.clone();
                            }
                            self.save(cx, &p).await?;
                            let guard = guard.as_ref().expect("a dispatch has a trust checkpoint");
                            self.verify(cx, &mut p.step, &mut attempt, &id, guard).await
                        }
                        Err(WorkerError::Failed(why)) => Err(why),
                        Err(WorkerError::Checkpoint(error)) => return Err(error),
                    };
                    if self.interrupted(cx, &mut p, &attempt).await? {
                        continue;
                    }
                    self.settle(cx, &mut p, attempt, result).await?;
                }
                Phase::Dispatched {
                    id,
                    head,
                    mut attempt,
                } => {
                    let guard = guard.as_ref().expect("recovery has a trust checkpoint");
                    let recovered = self
                        .recover_dispatch(cx, p.step.report.clone(), id.clone(), head, guard)
                        .await;
                    let recovered = match recovered {
                        Ok(recovered) => recovered,
                        Err(error) => {
                            if self.interrupted(cx, &mut p, &attempt).await? {
                                continue;
                            }
                            let resume = cx.update(|cx| {
                                self.running(cx).ok()?;
                                let (reply, resume) = oneshot::channel();
                                let control = self.control(cx);
                                control.view.state = StepState::Paused(error.to_string());
                                control.resume = Some(Pause {
                                    reply,
                                    approval: None,
                                    step: false,
                                    trust: false,
                                });
                                inbox::changed(cx);
                                let text =
                                    format!("Plan {} paused during recovery. {error}", self.id);
                                self.report(cx, text.clone()).detach();
                                notice(cx, text);
                                Some(resume)
                            });
                            let Some(resume) = resume else { break };
                            if resume.await.is_err() {
                                break;
                            }
                            continue;
                        }
                    };
                    match recovered {
                        Recovery::Verify(report) => {
                            p.step.report = Some(report);
                            let result =
                                self.verify(cx, &mut p.step, &mut attempt, &id, guard).await;
                            if self.interrupted(cx, &mut p, &attempt).await? {
                                continue;
                            }
                            self.settle(cx, &mut p, attempt, result).await?;
                        }
                        Recovery::Rerun { head, backup } => {
                            let hint = backup.map(|backup| {
                                format!("Interrupted edits were saved at {backup}tree and {backup}index.")
                            });
                            if let Some(text) = &hint {
                                cx.update(|cx| notice(cx, text.clone()));
                            }
                            p.step.attempts -= 1;
                            p.step.worker = None;
                            p.step.report = None;
                            p.step.failure = Some("The previous dispatch was interrupted.".into());
                            p.recovery_head = Some(head);
                            p.spent = p.spent.saturating_add(attempt.metrics.total_tokens());
                            p.metrics.add_turn(&attempt.metrics);
                            p.phase = Phase::Ready { hint, reset: None };
                            self.save(cx, &p).await?;
                        }
                    }
                }
                Phase::Settled { at, gate, next } => {
                    let record = StepRecord {
                        id: PlanStep::record_id(&self.id, p.step.index),
                        finished_at_ms: at,
                        metrics: p.metrics.clone(),
                        gate,
                        step: Some(p.step.clone()),
                    };
                    state = self.save_progress(cx, Some(record)).await?;
                    let paused = if let Next::Pause { approval, .. } = &next {
                        cx.update(|cx| {
                            self.running(cx).ok()?;
                            let (reply, resume) = oneshot::channel();
                            self.control(cx).resume = Some(Pause {
                                reply,
                                approval: approval.clone(),
                                step: p.step.failure.is_some(),
                                trust: false,
                            });
                            Some(resume)
                        })
                    } else {
                        None
                    };
                    cx.update(|cx| self.publish(cx, &p));
                    let task = p.tasks.as_deref().and_then(|t| t.get(p.step.index - 1));
                    if let Some(&task) = task.filter(|_| p.step.failure.is_none()) {
                        let owner = self.launch.owner.clone();
                        cx.update(|cx| tasks::step_passed(cx, owner, task));
                    }
                    self.deliver(cx, &p.step, self.outcome(&p.step, &next))
                        .await?;
                    let (hint, reset) = match next {
                        Next::Stop => break,
                        Next::Pause { reset, approval } => {
                            let Some(resume) = paused else { break };
                            let approval = approval.clone();
                            let Some(hint) = self.resumed(cx, &mut p, resume, approval).await?
                            else {
                                break;
                            };
                            (hint, reset)
                        }
                        Next::Sleep(at) => (None, Some(at)),
                        Next::Continue => (None, None),
                    };
                    if p.step.failure.is_none() {
                        if p.step.index == self.launch.plan.steps.len() {
                            break;
                        }
                        let report = p.step.report.take().expect("a passed step has a report");
                        p.step = Progress::step(
                            &self.id,
                            &self.launch,
                            p.step.index + 1,
                            report.sha.clone(),
                        );
                        p.previous = Some(report);
                        p.metrics = Metrics::default();
                        p.patience = Patience::default();
                        p.recovery_head = None;
                        p.quota_attempts = 0;
                    }
                    p.phase = Phase::Ready { hint, reset };
                    self.save(cx, &p).await?;
                }
            }
        }

        let (store, id) = (self.store.clone(), self.id.clone());
        cx.update(|cx| blocking::run(cx, move || store.finish_plan(&id)))
            .await
    }

    /// Waits for the resume; a `commit` is verified as a reported step, and a failure pauses again.
    async fn resumed(
        &self,
        cx: &mut AsyncApp,
        p: &mut Progress,
        mut resume: oneshot::Receiver<ResumeLoop>,
        approval: Option<String>,
    ) -> Result<Option<Option<String>>, Error> {
        loop {
            let Ok(ResumeLoop { hint, commit, .. }) = resume.await else {
                return Ok(None);
            };
            let Some(sha) = commit else {
                return Ok(Some(hint));
            };
            let mut step = p.step.clone();
            step.report = Some(StepReport {
                sha: sha.to_ascii_lowercase(),
                summary: hint.unwrap_or_else(|| "Accepted by the conductor.".into()),
            });
            let guard = p
                .baseline
                .clone()
                .expect("a paused step has a trust checkpoint");
            let result = self
                .verify(
                    cx,
                    &mut step,
                    &mut Attempt::default(),
                    &backend::random(),
                    &guard,
                )
                .await;
            if cx.update(|cx| self.running(cx)).is_err() {
                return Ok(None);
            }
            let text = match result {
                Ok(()) => {
                    step.failure = None;
                    p.step = step;
                    p.phase = Phase::Settled {
                        at: now(),
                        gate: Some(GateResult::Passed),
                        next: Next::Continue,
                    };
                    self.save(cx, p).await?;
                    let task = p.tasks.as_deref().and_then(|t| t.get(p.step.index - 1));
                    if let Some(&task) = task {
                        let owner = self.launch.owner.clone();
                        cx.update(|cx| tasks::step_passed(cx, owner, task));
                    }
                    let text = self.outcome(&p.step, &Next::Continue);
                    _ = cx.update(|cx| self.report(cx, text)).await;
                    return Ok(Some(None));
                }
                Err(why) => {
                    p.step.failure = Some(why.clone());
                    p.step.log_id = step.log_id;
                    let (reply, next) = oneshot::channel();
                    resume = next;
                    cx.update(|cx| {
                        let control = self.control(cx);
                        control.view.step.clone_from(&p.step);
                        control.view.state = StepState::Paused(why.clone());
                        control.resume = Some(Pause {
                            reply,
                            approval: approval.clone(),
                            step: true,
                            trust: false,
                        });
                        inbox::changed(cx);
                    });
                    self.outcome(
                        &p.step,
                        &Next::Pause {
                            approval: None,
                            reset: None,
                        },
                    )
                }
            };
            _ = cx.update(|cx| self.report(cx, text)).await;
        }
    }

    fn report(&self, cx: &mut App, text: String) -> Task<Result<(), Error>> {
        let conductor = &self.launch.conductor;
        inbox::report_as(
            cx,
            conductor,
            conductor,
            format!("report:{}", backend::random()),
            text,
        )
    }

    async fn guard(&self, cx: &mut AsyncApp) -> Result<Guard, Error> {
        let (launch, provider) = (self.launch.clone(), self.spec.provider);
        cx.update(|cx| {
            let core = crate::core(cx).clone();
            blocking::run(cx, move || {
                launch.plan.guard(&core, &launch.owner, provider)
            })
        })
        .await
    }

    async fn guard_issue(&self, cx: &mut AsyncApp, p: &Progress) -> Option<String> {
        match (p.baseline.as_ref(), self.guard(cx).await) {
            (_, Err(e)) => Some(e.to_string()),
            (Some(guard), Ok(current)) => guard.check(&current).err().map(|e| e.to_string()),
            (None, Ok(_)) => Some("This saved plan needs a trust and ref checkpoint.".into()),
        }
    }

    async fn interrupted(
        &self,
        cx: &mut AsyncApp,
        p: &mut Progress,
        attempt: &Attempt,
    ) -> Result<bool, Error> {
        if cx.update(|cx| self.running(cx)).is_err() {
            return Ok(false);
        }
        let reason = self.guard_issue(cx, p).await.or_else(|| {
            attempt
                .trust_changed
                .then(|| "The plan worker's checkout or trust changed.".into())
        });
        let Some(reason) = reason else {
            return Ok(false);
        };
        if let Phase::Dispatched { attempt: saved, .. } = &mut p.phase {
            *saved = attempt.clone();
        } else {
            p.step.attempts -= 1;
        }
        p.checkpoint = Some(reason);
        self.save(cx, p).await?;
        Ok(true)
    }

    async fn checkpoint(&self, cx: &mut AsyncApp, p: &mut Progress) -> Result<bool, Error> {
        if p.checkpoint.is_none() {
            p.checkpoint = self.guard_issue(cx, p).await;
        }
        while let Some(reason) = p.checkpoint.clone() {
            self.save(cx, p).await?;
            let resume = cx.update(|cx| {
                self.running(cx).ok()?;
                let (reply, resume) = oneshot::channel();
                self.control(cx).resume = Some(Pause {
                    reply,
                    approval: Some(reason.clone()),
                    step: false,
                    trust: true,
                });
                Some(resume)
            });
            let Some(resume) = resume else {
                return Ok(false);
            };
            let text = format!(
                "Plan {} paused at a checkpoint in step {}. {reason}",
                self.id, p.step.index,
            );
            let saved = cx.update(|cx| {
                let conductor = &self.launch.conductor;
                inbox::report_as(
                    cx,
                    conductor,
                    conductor,
                    format!("report:{}", backend::random()),
                    text,
                )
            });
            if let Err(e) = saved.await {
                cx.update(|cx| notice(cx, format!("Could not save the plan report. {e}")));
            }
            let Ok(ResumeLoop { hint, .. }) = resume.await else {
                return Ok(false);
            };
            match self
                .guard(cx)
                .await
                .and_then(|g| g.require_trusted().map(|()| g))
            {
                Ok(current) => {
                    p.baseline = Some(current);
                    p.checkpoint = None;
                    if let Phase::Ready { hint: previous, .. } = &mut p.phase
                        && hint.is_some()
                    {
                        *previous = hint;
                    }
                    self.save(cx, p).await?;
                }
                Err(e) => p.checkpoint = Some(e.to_string()),
            }
        }
        Ok(cx.update(|cx| self.running(cx)).is_ok())
    }

    async fn settle(
        &self,
        cx: &mut AsyncApp,
        p: &mut Progress,
        attempt: Attempt,
        result: Result<(), String>,
    ) -> Result<(), Error> {
        p.spent = p.spent.saturating_add(attempt.metrics.total_tokens());
        p.metrics.add_turn(&attempt.metrics);
        let stopped = cx.update(|cx| self.running(cx)).is_err();
        if result.is_err() && attempt.quota {
            p.quota_attempts += 1;
        }
        let hard_stop =
            result.is_err() && p.step.attempts.saturating_sub(p.quota_attempts) >= MAX_ATTEMPTS;
        let finished = result.is_ok() && p.step.index == self.launch.plan.steps.len();
        let budget_reason = if !stopped
            && !hard_stop
            && !finished
            && p.budget.is_some_and(|b| p.spent >= b)
        {
            p.budget.take().map(|b| format!(
                "The plan reached its budget of {b} tokens ({} reported). Continuing requires approval.", p.spent
            ))
        } else {
            None
        };
        let reset = attempt.reset.filter(|at| reset_deadline(cx, *at).is_some());
        let stalled = (result.is_err() && !attempt.quota)
            .then(|| p.patience.observe(attempt.tree, attempt.failing_set))
            .flatten();
        let gate = match &result {
            Ok(()) => Some(GateResult::Passed),
            Err(_) if p.step.log_id.is_some() => Some(GateResult::Failed),
            Err(_) => None,
        };
        p.step.failure = result.err().map(|why| {
            if stopped {
                STOPPED.into()
            } else if hard_stop {
                format!("The step reached the hard limit of {MAX_ATTEMPTS} attempts.\n{why}")
            } else if let Some(reason) = &budget_reason {
                format!("{reason}\n{why}")
            } else if let Some(at) = reset {
                format!("Rate limited. Waiting for the reset at {at} ms since the epoch.\n{why}")
            } else if let Some(reason) = stalled {
                format!("{reason}\n{why}")
            } else {
                why
            }
        });
        let approval = budget_reason.or_else(|| stalled.map(str::to_owned));
        let next = if stopped || hard_stop {
            Next::Stop
        } else if approval.is_some() || (p.step.failure.is_some() && reset.is_none()) {
            if stalled.is_some() {
                p.patience = Patience::default();
            }
            Next::Pause { approval, reset }
        } else if let Some(at) = reset {
            Next::Sleep(at)
        } else {
            Next::Continue
        };
        p.phase = Phase::Settled {
            at: now(),
            gate,
            next,
        };
        self.save(cx, p).await
    }

    fn outcome(&self, step: &PlanStep, next: &Next) -> String {
        if let Some(why) = &step.failure {
            let state = match next {
                Next::Stop => "stopped",
                Next::Sleep(_) => "sleeping",
                _ => "paused",
            };
            format!("Plan {} {state} at step {}. {why}", self.id, step.index)
        } else {
            let report = step.report.as_ref().expect("a passed step has a report");
            let mut text = format!(
                "Plan {} passed step {} of {} at {}.\n{}",
                self.id,
                step.index,
                self.launch.plan.steps.len(),
                report.sha,
                report.summary,
            );
            if let Next::Pause {
                approval: Some(reason),
                ..
            } = next
            {
                text.push('\n');
                text.push_str(reason);
            }
            text
        }
    }

    pub(super) async fn save(&self, cx: &mut AsyncApp, progress: &Progress) -> Result<(), Error> {
        let (store, launch, id, saved) = (
            self.store.clone(),
            self.launch.clone(),
            self.id.clone(),
            progress.clone(),
        );
        cx.update(|cx| blocking::run(cx, move || store.save_plan(&id, &(&*launch, saved))))
            .await?;
        if !matches!(progress.phase, Phase::Settled { .. }) || progress.checkpoint.is_some() {
            cx.update(|cx| self.publish(cx, progress));
        }
        Ok(())
    }

    fn publish(&self, cx: &mut App, progress: &Progress) {
        let control = self.control(cx);
        control.view.step.clone_from(&progress.step);
        if control.stop.is_some() {
            control.view.state = progress.state();
        }
        inbox::changed(cx);
    }

    fn save_progress(
        &self,
        cx: &mut AsyncApp,
        record: Option<StepRecord>,
    ) -> Task<Result<String, Error>> {
        let (store, launch, id) = (self.store.clone(), self.launch.clone(), self.id.clone());
        cx.update(|cx| {
            blocking::run(cx, move || {
                if let Some(record) = record {
                    store.save_step(&record)?;
                }
                store.write_plan_state(&id, &launch.plan, &launch.start)
            })
        })
    }

    async fn deliver(&self, cx: &mut AsyncApp, step: &PlanStep, text: String) -> Result<(), Error> {
        cx.update(|cx| {
            let from = step.worker.as_deref().unwrap_or(&self.launch.conductor);
            let id = format!("report:{}-{}-{}", self.id, step.index, step.attempts);
            inbox::report_as(cx, from, &self.launch.conductor, id, text)
        })
        .await
    }
}

fn reset_deadline(cx: &AsyncApp, at: u64) -> Option<Instant> {
    let delay = Duration::from_millis(at.checked_sub(now().max(0) as u64)?);
    (!delay.is_zero()).then_some(delay)?;
    cx.background_executor().now().checked_add(delay)
}
