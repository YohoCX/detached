use std::path::Path;
use std::sync::Arc;

use detached_core::backend::{Cause, Mode, StopReason};
use detached_core::error::Error;
use detached_core::host::Act;
use detached_core::processes::gate;
use detached_core::run_record::{PlanStep, TurnOutcome};
use detached_core::sessions::plan_loop::{Guard, StepReport};
use futures::channel::oneshot;
use gpui::AsyncApp;

use super::super::access::Step;
use super::super::{End, Item, Session, State, Worker, limits, work};
use super::recovery;
use super::{Attempt, Phase, Progress, Run, StepState, WorkerError};
use crate::{blocking, inbox};

impl Run {
    pub(super) async fn worker(
        &self,
        cx: &mut AsyncApp,
        p: &mut Progress,
        attempt: &mut Attempt,
        state: &str,
        dispatch: &str,
    ) -> Result<StepReport, WorkerError> {
        let Phase::Ready { hint, .. } = p.phase.clone() else {
            unreachable!("dispatch starts from a ready step");
        };
        let step = &mut p.step;
        let guard = p
            .baseline
            .clone()
            .expect("a dispatch has a trust checkpoint");
        let trust = guard.key.clone();
        let past = step.worker.clone();
        let retry = step.failure.take();
        step.report = None;
        step.log_id = None;
        let started = cx.update(|cx| {
            let (core, launch) = (crate::core(cx).clone(), self.launch.clone());
            let (base, index, resuming) = (
                p.recovery_head
                    .clone()
                    .unwrap_or_else(|| step.base_sha.clone()),
                step.index - 1,
                past.is_some(),
            );
            let state = state.to_owned();
            let previous = p.previous.clone();
            let provider = self.spec.provider;
            blocking::run(cx, move || {
                recovery::check_recovery_policy(&core)?;
                guard.check(&launch.plan.guard(&core, &launch.owner, provider)?)?;
                let (checkout, head) =
                    launch
                        .plan
                        .step_checkout(&core, &launch.owner, &base, resuming)?;
                let brief = launch.plan.brief(index, &head, &state, previous.as_ref());
                Ok::<_, Error>((checkout, head, brief))
            })
        });
        let (checkout, head, brief) = started.await.map_err(|e| e.to_string())?;
        let prompt = match (retry, &past) {
            (Some(why), Some(_)) => format!(
                concat!(
                    "Retry this step in the same checkout at {head}.\n{why}\n{}\n\nSTATE\n{}\n\n",
                    "Commit any correction on the stage branch. Keep all other refs unchanged and leave pushing to the owner. \
                     Run every command in the foreground and wait for it; give a long command a long \
                     timeout instead of sending it to the background. Ending your turn ends the step \
                     and kills what still runs, so never end it to wait for something. \
                     Call report_step with the full SHA and a summary."
                ),
                hint.as_deref().unwrap_or_default(),
                state.trim_end(),
                head = head,
                why = why,
            ),
            (Some(why), None) => {
                format!(
                    "{brief}\n\nPrevious attempt\n{why}\n{}",
                    hint.unwrap_or_default()
                )
            }
            (None, _) => brief,
        };
        let (closed, exit) = oneshot::channel::<()>();
        let mut worker = cx.update(|cx| {
            self.running(cx)?;
            work::policy(cx)?;
            let mut spec = self.spec.clone();
            spec.exit_guard = Some(Arc::new(closed));
            let worker = work::Live::open(
                spec,
                past.clone(),
                checkout,
                self.launch.owner.clone(),
                Worker::Step(Step { trust, home: None }),
                self.launch.plugins.clone(),
                cx,
            );
            self.control(cx).worker = Some(worker.session.downgrade());
            Ok::<_, String>(worker)
        })?;
        let report = async {
            let id = worker.ready(cx).await?;
            let expected = cx.update(|cx| match &past {
                Some(past) => *past == id,
                None => id != self.launch.conductor && self.control(cx).workers.insert(id.clone()),
            });
            if !expected {
                return Err(WorkerError::Failed(
                    "The backend returned an unexpected worker conversation.".into(),
                ));
            }
            if past.is_none() {
                // Only the loop's first worker turns wake on, so the owner's off sticks.
                let wake = p.step.index == 1 && p.step.attempts == 1;
                let conductor = self.launch.conductor.clone();
                cx.update(|cx| inbox::join_worker(cx, conductor, id.clone(), wake))
                    .await
                    .map_err(|e| e.to_string())?;
            }
            self.chats_first(cx).await?;
            p.step.worker = Some(id);
            p.recovery_head = None;
            p.phase = Phase::Dispatched {
                id: dispatch.into(),
                head,
                attempt: Attempt::default(),
            };
            self.save(cx, p).await.map_err(WorkerError::Checkpoint)?;
            cx.update(|cx| {
                self.running(cx)?;
                work::policy(cx)?;
                let s = worker.session.read(cx);
                if s.state != State::Idle {
                    return Err("The worker closed before it received its brief.".to_string());
                }
                if s.option("mode").and_then(Mode::parse) != Some(Mode::Full) {
                    return Err("The worker did not enter orchestrator mode.".into());
                }
                worker.begin(prompt, None, cx);
                Ok(())
            })?;
            worker.finish(cx).await;
            let mut cached_reset = None;
            let report = cx.update(|cx| {
                let s = worker.session.read(cx);
                let turn = s.last_run();
                if let Some(turn) = turn {
                    attempt.metrics.add_turn(&turn.metrics);
                }
                self.running(cx)?;
                attempt.tree.clone_from(&s.step_tree);
                if let Some(failure) = &s.failure {
                    attempt.quota = limits::limited(failure);
                    match failure.cause {
                        Some(Cause::RateLimited { resets }) => attempt.reset = Some(resets),
                        None | Some(Cause::UsageLimitExceeded)
                            if attempt.quota && s.supports_limits() =>
                        {
                            cached_reset = Some(limits::reset_after(
                                failure,
                                s.spec.provider.id,
                                s.account.clone(),
                                cx,
                            ));
                        }
                        _ => {}
                    }
                }
                if s.state != State::Idle
                    || s.cancelled
                    || !turn.is_some_and(|t| t.outcome == TurnOutcome::Stopped(StopReason::EndTurn))
                {
                    return Err(work::report(s));
                }
                s.items
                    .iter()
                    .find_map(|i| match i {
                        Item::Act(Act::ReportStep(report)) => Some(report.clone()),
                        _ => None,
                    })
                    .ok_or_else(|| "The worker ended without report_step.".into())
            });
            if let Some(reset) = cached_reset {
                attempt.reset = reset.await;
            }
            report.map_err(WorkerError::Failed)
        }
        .await;
        cx.update(|cx| {
            attempt.trust_changed = worker.session.read(cx).state == State::Ended(End::Trust);
            worker.session.update(cx, Session::end);
        });
        // The backend holds the guard until its process exits.
        let _ = exit.await;
        cx.update(|cx| self.control(cx).worker = None);
        report
    }

    pub(super) async fn verify(
        &self,
        cx: &mut AsyncApp,
        step: &mut PlanStep,
        attempt: &mut Attempt,
        dispatch: &str,
        guard: &Guard,
    ) -> Result<(), String> {
        let report = step.report.clone().expect("verification requires a report");
        let dispatch = dispatch.to_owned();
        let done = cx.update(|cx| {
            self.running(cx)?;
            let op = blocking::QueryId::new(cx);
            let id = op.id;
            let control = self.control(cx);
            control.gate = Some(op);
            control.view.step.clone_from(step);
            control.view.state = StepState::Checking;
            inbox::changed(cx);
            let (core, launch) = (crate::core(cx).clone(), self.launch.clone());
            let (guard, provider) = (guard.clone(), self.spec.provider);
            let base = step.base_sha.clone();
            Ok::<_, String>(blocking::run(cx, move || {
                core.op(id, |cancel| {
                    let plan = &launch.plan;
                    guard.check(&plan.guard(&core, &launch.owner, provider)?)?;
                    plan.verify(&core, &launch.owner, &base, &report)?;
                    let gate = gate::run_once_on(
                        &core,
                        Path::new(&plan.repo),
                        &plan.branch,
                        &report.sha,
                        &dispatch,
                        cancel,
                    )?;
                    guard.check(&plan.guard(&core, &launch.owner, provider)?)?;
                    plan.verify(&core, &launch.owner, &base, &report)?;
                    Ok::<_, Error>(gate)
                })
            }))
        })?;
        let gate = done.await;
        cx.update(|cx| {
            let scope = crate::workspace::Workspace::get(cx).local_id().clone();
            crate::invalidate::checked(cx, &scope, &self.launch.plan.repo);
            self.control(cx).gate = None;
            self.running(cx)
        })?;
        let gate = gate.map_err(|e| e.to_string())?;
        step.log_id = Some(gate.log_id.clone());
        if gate.exit_code != Some(0) {
            attempt.failing_set = gate.failing_set;
            return Err(format!(
                "The check failed.\n{}\nFull log query\n{{ repo(path: {:?}) {{ gateLog(id: {:?}) {{ text nextOffset }} }} }}",
                gate.summary, self.launch.plan.repo, gate.log_id,
            ));
        }
        Ok(())
    }
}
