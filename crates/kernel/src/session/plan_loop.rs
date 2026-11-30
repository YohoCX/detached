use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use detached_core::backend::{self, Answer, Cause, Reply, Spec, StopReason, Tool};
use detached_core::council::record::now;
use detached_core::error::Error;
use detached_core::host::{Act, ResumeLoop};
use detached_core::processes::gate;
use detached_core::run_record::{GateResult, Metrics, PlanStep, StepRecord, Store, TurnOutcome};
use detached_core::sessions::plan_loop::{Plan, StepReport};
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, FutureExt, Shared, select};
use futures::stream::StreamExt;
use gpui::{App, AsyncApp, Context, Entity, Task, WeakEntity};
use serde_json::{Value, json};

use super::{Item, Session, Sessions, State, Worker, all, work};
use crate::activity::Activity;
use crate::{blocking, inbox};

pub const KIND: &str = "loop";
const STOPPED: &str = "The plan loop was stopped.";
const MAX_ATTEMPTS: usize = 5;

pub(super) struct Control {
    repo: String,
    conductor: String,
    stop: Option<oneshot::Sender<()>>,
    resume: Option<Pause>,
    worker: Option<WeakEntity<Session>>,
    gate: Option<blocking::QueryId>,
    workers: HashSet<String>,
}

struct Pause {
    reply: oneshot::Sender<Option<String>>,
    approval: Option<String>,
}

pub(super) fn busy(cx: &App, repo: &str) -> bool {
    cx.global::<Sessions>()
        .loops
        .values()
        .any(|c| c.repo == repo)
}

pub(crate) fn stop(cx: &mut App, group: &[String]) -> Vec<Entity<Session>> {
    cx.global_mut::<Sessions>()
        .loops
        .values_mut()
        .filter(|c| group.iter().any(|id| *id == c.conductor || c.workers.contains(id)))
        .filter_map(|c| {
            if let Some(stop) = c.stop.take() {
                _ = stop.send(());
            }
            c.resume = None;
            if let Some(gate) = &c.gate {
                gate.cancel();
            }
            c.worker.as_ref().and_then(WeakEntity::upgrade)
        })
        .collect()
}

pub(super) fn start(cx: &mut App, me: Entity<Session>, plan: Plan) -> Task<Result<Value, String>> {
    let s = me.read(cx);
    let (Some(at), Some(conductor), Some(owner)) =
        (s.turn_at(), s.id.clone(), s.who.workset.clone())
    else {
        return Task::ready(Err("Launch the plan from an active mission turn.".into()));
    };
    let allowed = move |cx: &App, me: &Entity<Session>, repo: &str| {
        if !me.read(cx).same_turn(Some(at)) {
            return Err("The turn ended before the plan started.".to_string());
        }
        work::policy(cx)?;
        if busy(cx, repo)
            || all(cx).any(|s| {
                let s = s.read(cx);
                s.is_worker() && s.spec.repo == repo && !matches!(s.state, State::Ended(_))
            })
        {
            return Err("A worker or plan loop already uses this checkout.".into());
        }
        Ok(())
    };
    if let Err(e) = allowed(cx, &me, &plan.repo) {
        return Task::ready(Err(e));
    }
    let spec = work::spec(s, &plan.repo);
    let prepared = {
        let (core, owner, plan) = (crate::core(cx).clone(), owner.clone(), plan.clone());
        blocking::run(cx, move || {
            let base = plan.prepare(&core, &owner)?;
            let store = Store::open(&core, Path::new(&plan.repo))?;
            Ok::<_, Error>((base, Arc::new(store)))
        })
    };
    cx.spawn(async move |cx| {
        let (base, store) = prepared.await.map_err(|e| e.to_string())?;
        let answer = cx.update(|cx| {
            allowed(cx, &me, &plan.repo)?;
            let (said, answer) = oneshot::channel();
            let mut input = json!({"checkout": plan.repo, "stage_branch": plan.branch,
                "head": base, "steps": plan.steps});
            if let Some(budget) = plan.budget {
                input["budget"] = json!(budget);
            }
            let tool = Tool {
                id: KIND.into(),
                kind: Some(KIND.into()),
                title: Some(format!("Run {} steps on {}", plan.steps.len(), plan.branch)),
                input: Some(input),
                ..Default::default()
            };
            let reply = Reply::new(move |a| _ = said.send(a));
            me.update(cx, |s, cx| s.ask_action(tool, None, reply, cx));
            Ok::<_, String>(answer)
        })?;
        match answer.await {
            Ok(Answer::Allow) => {}
            Ok(Answer::Reject) => return Err("Declined by the user.".into()),
            _ => return Err("The turn ended before the plan started.".into()),
        }
        cx.update(|cx| {
            allowed(cx, &me, &plan.repo)?;
            let id = backend::random();
            let (stop, cancelled) = oneshot::channel();
            cx.global_mut::<Sessions>().loops.insert(
                id.clone(),
                Control {
                    repo: plan.repo.clone(),
                    conductor: conductor.clone(),
                    stop: Some(stop),
                    resume: None,
                    worker: None,
                    gate: None,
                    workers: HashSet::new(),
                },
            );
            me.update(cx, |s, cx| s.acted(Act::Loop(plan.clone()), cx));
            let result = json!({"plan": id, "steps": plan.steps.len(), "repo": plan.repo});
            let run = Run {
                id,
                plan: Arc::new(plan),
                owner,
                conductor,
                spec,
                store,
                cancelled: cancelled.shared(),
            };
            cx.spawn(async move |cx| {
                let result = run.execute(base, cx).await;
                cx.update(|cx| {
                    cx.global_mut::<Sessions>().loops.remove(&run.id);
                    if let Err(e) = result {
                        notice(cx, format!("Could not save plan progress. The plan stopped. {e}"));
                    }
                });
            })
            .detach();
            Ok(result)
        })
    })
}

pub(super) fn resume(
    cx: &mut App,
    me: Entity<Session>,
    act: ResumeLoop,
) -> Task<Result<Value, String>> {
    let at = me.read(cx).turn_at();
    let allowed = move |cx: &App, me: &Entity<Session>| {
        if at.is_none() || !me.read(cx).same_turn(at) {
            return Err("Resume the plan from an active mission turn.".into());
        }
        work::policy(cx)?;
        Ok(())
    };
    if let Err(e) = allowed(cx, &me) {
        return Task::ready(Err(e));
    }
    let id = me.read(cx).id.as_deref();
    let pause = cx
        .global::<Sessions>()
        .loops
        .get(&act.plan)
        .filter(|c| id == Some(&c.conductor) && c.stop.is_some())
        .and_then(|c| c.resume.as_ref());
    let Some(pause) = pause else {
        return Task::ready(Err("This mission chat has no paused step for that plan.".into()));
    };
    let Some(reason) = &pause.approval else {
        return Task::ready(unpause(cx, act));
    };
    let (said, answer) = oneshot::channel();
    let tool = Tool {
        id: KIND.into(),
        kind: Some(KIND.into()),
        title: Some("Continue the paused plan".into()),
        input: Some(json!({"plan": act.plan, "resume_reason": reason})),
        ..Default::default()
    };
    let reply = Reply::new(move |a| _ = said.send(a));
    me.update(cx, |s, cx| s.ask_action(tool, None, reply, cx));
    cx.spawn(async move |cx| match answer.await {
        Ok(Answer::Allow) => cx.update(|cx| {
            allowed(cx, &me)?;
            unpause(cx, act)
        }),
        Ok(Answer::Reject) => Err("Declined by the user.".into()),
        _ => Err("The turn ended before the plan resumed.".into()),
    })
}

fn unpause(cx: &mut App, act: ResumeLoop) -> Result<Value, String> {
    let pause = cx
        .global_mut::<Sessions>()
        .loops
        .get_mut(&act.plan)
        .and_then(|c| c.resume.take())
        .ok_or("This mission chat has no paused step for that plan.")?;
    pause.reply.send(act.hint).map_err(|_| STOPPED)?;
    Ok(json!({"plan": act.plan, "resuming": true}))
}

pub(super) fn report(
    s: &mut Session,
    cx: &mut Context<Session>,
    mut report: StepReport,
) -> Result<Value, String> {
    report.check()?;
    let at = s.turn_at();
    if at.is_none()
        || !s.same_turn(at)
        || s.items.iter().any(|i| matches!(i, Item::Act(Act::ReportStep(_))))
    {
        return Err("The running step accepts one report per attempt.".into());
    }
    report.sha.make_ascii_lowercase();
    s.acted(Act::ReportStep(report), cx);
    Ok("Recorded. End your turn so Detached can verify the commit and run the check.".into())
}

struct Run {
    id: String,
    plan: Arc<Plan>,
    owner: (String, String),
    conductor: String,
    spec: Spec,
    store: Arc<Store>,
    cancelled: Shared<oneshot::Receiver<()>>,
}

#[derive(Default)]
struct Attempt {
    metrics: Metrics,
    tree: Option<String>,
    failing_set: Option<String>,
    quota: bool,
    reset: Option<u64>,
}

#[derive(Default)]
struct Patience {
    tree: (Option<String>, u8),
    failing_set: (Option<String>, u8),
}

impl Patience {
    fn observe(&mut self, tree: Option<String>, failing_set: Option<String>) -> Option<&'static str> {
        fn unchanged(last: &mut (Option<String>, u8), next: Option<String>) -> bool {
            last.1 = if next.is_some() && last.0 == next {
                last.1 + 1
            } else {
                0
            };
            last.0 = next;
            last.1 >= 2
        }
        let tree = unchanged(&mut self.tree, tree);
        let failures = unchanged(&mut self.failing_set, failing_set);
        match (tree, failures) {
            (true, _) => Some("The stage diff was unchanged twice."),
            (_, true) => Some("The gate's failing set was unchanged twice."),
            _ => None,
        }
    }
}

impl Run {
    fn control<'a>(&self, cx: &'a mut App) -> &'a mut Control {
        cx.global_mut::<Sessions>()
            .loops
            .get_mut(&self.id)
            .expect("active plan")
    }

    fn running(&self, cx: &App) -> Result<(), String> {
        if cx.global::<Sessions>().loops[&self.id].stop.is_none() {
            return Err(STOPPED.into());
        }
        Ok(())
    }

    async fn chats_first(&self, cx: &mut AsyncApp) -> Result<(), String> {
        loop {
            let wait = cx.update(|cx| {
                self.running(cx)?;
                let chat = all(cx).find(|s| {
                    let s = s.read(cx);
                    s.spec.provider.id == self.spec.provider.id
                        && s.spec.kind == backend::Kind::Chat
                        && s.seat.is_none()
                        && !s.is_worker()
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

    async fn execute(&self, start: String, cx: &mut AsyncApp) -> Result<(), Error> {
        let mut base = start.clone();
        let mut state = self.save_progress(cx, &start, None).await?;
        let mut previous = None;
        let mut spent = 0u64;
        let mut budget = self.plan.budget;
        for (index, step) in self.plan.steps.iter().enumerate() {
            let mut details = PlanStep {
                plan: self.id.clone(),
                index: index + 1,
                item: step.item.clone(),
                branch: self.plan.branch.clone(),
                base_sha: base.clone(),
                worker: None,
                attempts: 0,
                report: None,
                failure: None,
                log_id: None,
            };
            let mut metrics = Metrics::default();
            let mut hint = None;
            let mut patience = Patience::default();
            loop {
                if self.chats_first(cx).await.is_err() {
                    return Ok(());
                }
                details.attempts += 1;
                let mut attempt = Attempt::default();
                let result = self
                    .attempt(
                        cx,
                        &mut details,
                        &mut attempt,
                        &state,
                        previous.as_ref(),
                        hint.take(),
                    )
                    .await;
                spent = spent.saturating_add(attempt.metrics.total_tokens());
                metrics.add_turn(&attempt.metrics);
                let stopped = cx.update(|cx| self.running(cx)).is_err();
                let hard_stop = result.is_err() && details.attempts >= MAX_ATTEMPTS;
                let finished = result.is_ok() && details.index == self.plan.steps.len();
                let spent_budget =
                    if !stopped && !hard_stop && !finished && budget.is_some_and(|b| spent >= b) {
                        budget.take()
                    } else {
                        None
                    };
                let reset = attempt.reset.and_then(|at| reset_deadline(cx, at).map(|d| (at, d)));
                let stalled = if result.is_err() && !attempt.quota {
                    patience.observe(attempt.tree, attempt.failing_set)
                } else {
                    None
                };
                let gate = match &result {
                    Ok(()) => Some(GateResult::Passed),
                    Err(_) if details.log_id.is_some() => Some(GateResult::Failed),
                    Err(_) => None,
                };
                let budget_reason = spent_budget.map(|b| format!(
                    "The plan reached its budget of {b} tokens ({spent} reported). Continuing requires approval."
                ));
                details.failure = result.err().map(|why| {
                    if stopped {
                        STOPPED.into()
                    } else if hard_stop {
                        format!("The step reached the hard limit of {MAX_ATTEMPTS} attempts.\n{why}")
                    } else if let Some(reason) = &budget_reason {
                        format!("{reason}\n{why}")
                    } else if let Some((at, _)) = reset {
                        format!("Rate limited. Waiting for the reset at {at} ms since the epoch.\n{why}")
                    } else if let Some(reason) = stalled {
                        format!("{reason}\n{why}")
                    } else {
                        why
                    }
                });
                let record = StepRecord {
                    id: PlanStep::record_id(&self.id, details.index),
                    finished_at_ms: now(),
                    metrics: metrics.clone(),
                    gate,
                    step: Some(details.clone()),
                };
                state = self.save_progress(cx, &start, Some(record)).await?;
                let approval = budget_reason.clone().or_else(|| stalled.map(str::to_owned));
                let paused = if approval.is_some() || (details.failure.is_some() && reset.is_none()) {
                    cx.update(|cx| {
                        if hard_stop || self.running(cx).is_err() {
                            return None;
                        }
                        let (reply, resume) = oneshot::channel();
                        self.control(cx).resume = Some(Pause { reply, approval });
                        Some(resume)
                    })
                } else {
                    None
                };
                let stopped = stopped || cx.update(|cx| self.running(cx)).is_err();
                let text = if let Some(why) = &details.failure {
                    let state = if stopped || hard_stop {
                        "stopped"
                    } else if paused.is_some() {
                        "paused"
                    } else {
                        "sleeping"
                    };
                    format!("Plan {} {state} at step {}. {why}", self.id, details.index)
                } else {
                    let report = details.report.as_ref().expect("a passed step has a report");
                    let mut text = format!(
                        "Plan {} passed step {} of {} at {}.\n{}",
                        self.id, details.index, self.plan.steps.len(), report.sha, report.summary,
                    );
                    if let Some(reason) = budget_reason {
                        text.push('\n');
                        text.push_str(&reason);
                    }
                    text
                };
                self.deliver(cx, &details, text).await;
                if stopped || hard_stop {
                    return Ok(());
                }
                if let Some(resume) = paused {
                    let Ok(guidance) = resume.await else {
                        return Ok(());
                    };
                    hint = guidance;
                    if stalled.is_some() {
                        patience = Patience::default();
                    }
                }
                if details.failure.is_none() {
                    let report = details.report.take().expect("a passed step has a report");
                    base.clone_from(&report.sha);
                    previous = Some(report);
                    break;
                }
                if let Some((_, deadline)) = reset {
                    let executor = cx.background_executor();
                    let timer = executor.timer(deadline.saturating_duration_since(executor.now()));
                    if matches!(select(self.cancelled.clone(), timer).await, Either::Left(_)) {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    fn save_progress(
        &self,
        cx: &mut AsyncApp,
        start: &str,
        record: Option<StepRecord>,
    ) -> Task<Result<String, Error>> {
        let (store, plan, id, start) =
            (self.store.clone(), self.plan.clone(), self.id.clone(), start.to_owned());
        cx.update(|cx| {
            blocking::run(cx, move || {
                if let Some(record) = record {
                    store.save_step(&record)?;
                }
                store.write_plan_state(&id, &plan, &start)
            })
        })
    }

    async fn attempt(
        &self,
        cx: &mut AsyncApp,
        step: &mut PlanStep,
        attempt: &mut Attempt,
        state: &str,
        previous: Option<&StepReport>,
        hint: Option<String>,
    ) -> Result<(), String> {
        let past = step.worker.clone();
        let retry = step.failure.take();
        step.report = None;
        step.log_id = None;
        let started = cx.update(|cx| {
            let (core, plan, owner) = (crate::core(cx).clone(), self.plan.clone(), self.owner.clone());
            let (base, index, resuming) = (step.base_sha.clone(), step.index - 1, past.is_some());
            let state = state.to_owned();
            let previous = previous.cloned();
            blocking::run(cx, move || {
                let (checkout, head) = plan.step_checkout(&core, &owner, &base, resuming)?;
                let brief = plan.brief(index, &head, &state, previous.as_ref());
                Ok::<_, Error>((checkout, head, brief))
            })
        });
        let (checkout, head, brief) = started.await.map_err(|e| e.to_string())?;
        let prompt = match (retry, &past) {
            (Some(why), Some(_)) => format!(
                concat!(
                    "Retry this step in the same checkout at {head}.\n{why}\n{}\n\nSTATE\n{}\n\n",
                    "Commit any correction and call report_step with the full SHA and a summary."
                ),
                hint.as_deref().unwrap_or_default(),
                state.trim_end(),
                head = head,
                why = why,
            ),
            (Some(why), None) => {
                format!("{brief}\n\nPrevious attempt\n{why}\n{}", hint.unwrap_or_default())
            }
            (None, _) => brief,
        };
        let (closed, exit) = oneshot::channel::<()>();
        let mut worker = cx.update(|cx| {
            self.running(cx)?;
            work::policy(cx)?;
            let mut spec = self.spec.clone();
            spec.exit_guard = Some(Arc::new(closed));
            let worker =
                work::Live::open(spec, past.clone(), checkout, self.owner.clone(), Worker::Step, cx);
            self.control(cx).worker = Some(worker.session.downgrade());
            Ok::<_, String>(worker)
        })?;
        let report = async {
            let id = worker.ready(cx).await?;
            let expected = cx.update(|cx| match &past {
                Some(past) => *past == id,
                None => id != self.conductor && self.control(cx).workers.insert(id.clone()),
            });
            if !expected {
                return Err("The backend returned an unexpected worker conversation.".into());
            }
            if past.is_none() {
                cx.update(|cx| inbox::join_worker(cx, self.conductor.clone(), id.clone()))
                    .await
                    .map_err(|e| e.to_string())?;
            }
            self.chats_first(cx).await?;
            cx.update(|cx| {
                self.running(cx)?;
                if worker.session.read(cx).state != State::Idle {
                    return Err("The worker closed before it received its brief.".to_string());
                }
                step.worker = Some(id);
                worker.begin(prompt, None, cx);
                Ok(())
            })?;
            worker.finish(cx).await;
            cx.update(|cx| {
                let s = worker.session.read(cx);
                let turn = s.last_run();
                if let Some(turn) = turn {
                    attempt.metrics.add_turn(&turn.metrics);
                }
                self.running(cx)?;
                attempt.tree.clone_from(&s.step_tree);
                if let Some(failure) = &s.failure {
                    let text = failure.text.to_ascii_lowercase();
                    attempt.quota = failure.cause.is_some()
                        || ["rate limit", "rate_limit", "usage limit", "429"]
                            .iter()
                            .any(|part| text.contains(part));
                    attempt.reset = match failure.cause {
                        Some(Cause::RateLimited { resets }) => Some(resets),
                        None if attempt.quota => s.limits.as_deref().and_then(|limits| {
                            limits
                                .iter()
                                .filter(|limit| limit.used >= 100.)
                                .try_fold(0, |latest, limit| Some(latest.max(limit.resets?)))
                        }),
                        _ => None,
                    };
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
            })
        }
        .await;
        cx.update(|cx| worker.session.update(cx, Session::end));
        // The backend holds the guard until its process exits.
        let _ = exit.await;
        cx.update(|cx| self.control(cx).worker = None);
        let report = report?;
        step.report = Some(report.clone());
        let done = cx.update(|cx| {
            self.running(cx)?;
            let op = blocking::QueryId::new(cx);
            let id = op.id;
            self.control(cx).gate = Some(op);
            let (core, plan, owner) = (crate::core(cx).clone(), self.plan.clone(), self.owner.clone());
            let base = step.base_sha.clone();
            Ok::<_, String>(blocking::run(cx, move || {
                core.op(id, |cancel| {
                    plan.verify(&core, &owner, &base, &report)?;
                    let gate = gate::run_on(
                        &core, Path::new(&plan.repo), &plan.branch, &report.sha, cancel,
                    )?;
                    plan.verify(&core, &owner, &base, &report)?;
                    Ok::<_, Error>(gate)
                })
            }))
        })?;
        let gate = done.await;
        cx.update(|cx| {
            self.control(cx).gate = None;
            self.running(cx)
        })?;
        let gate = gate.map_err(|e| e.to_string())?;
        step.log_id = Some(gate.log_id.clone());
        if gate.exit_code != Some(0) {
            attempt.failing_set = gate.failing_set;
            return Err(format!(
                "The check failed.\n{}\nFull log query\n{{ repo(path: {:?}) {{ gateLog(id: {:?}) {{ text nextOffset }} }} }}",
                gate.summary, self.plan.repo, gate.log_id,
            ));
        }
        Ok(())
    }

    async fn deliver(&self, cx: &mut AsyncApp, step: &PlanStep, text: String) {
        let saved = cx.update(|cx| {
            let from = step.worker.as_deref().unwrap_or(&self.conductor);
            let id = format!("report:{}-{}-{}", self.id, step.index, step.attempts);
            inbox::report_as(cx, from, &self.conductor, id, text)
        });
        if let Err(e) = saved.await {
            cx.update(|cx| notice(cx, format!("Could not save the plan report. {e}")));
        }
    }
}

fn reset_deadline(cx: &AsyncApp, at: u64) -> Option<Instant> {
    let delay = Duration::from_millis(at.checked_sub(now().max(0) as u64)?);
    (!delay.is_zero()).then_some(delay)?;
    cx.background_executor().now().checked_add(delay)
}

fn notice(cx: &mut App, text: String) {
    Activity::global(cx).update(cx, |a, cx| a.say(text, true, cx));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_failures_trigger_patience_even_when_the_diff_changes() {
        let mut patience = Patience::default();
        for (tree, failing_set, stalled) in [
            ("a", Some("x"), false),
            ("b", Some("x"), false),
            ("c", None, false),
            ("d", None, false),
            ("e", None, false),
            ("f", Some("x"), false),
            ("g", Some("x"), false),
            ("h", Some("x"), true),
        ] {
            let reason = patience.observe(Some(tree.into()), failing_set.map(String::from));
            assert_eq!(
                reason,
                stalled.then_some("The gate's failing set was unchanged twice.")
            );
        }
    }
}
