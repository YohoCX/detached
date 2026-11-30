use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use detached_core::backend::{self, Answer, Reply, Spec, StopReason, Tool};
use detached_core::error::Error;
use detached_core::host::{Act, ResumeLoop};
use detached_core::processes::gate;
use detached_core::run_record::{GateResult, Metrics, PlanStep, StepRecord, Store, TurnOutcome};
use detached_core::sessions::plan_loop::{Plan, StepReport};
use futures::channel::oneshot;
use gpui::{App, AsyncApp, Context, Entity, Task, WeakEntity};
use serde_json::{Value, json};

use super::{Item, Session, Sessions, State, Worker, all, work};
use crate::activity::Activity;
use crate::{blocking, inbox};

pub const KIND: &str = "loop";
const STOPPED: &str = "The plan loop was stopped.";

pub(super) struct Control {
    repo: String,
    conductor: String,
    stopped: bool,
    resume: Option<oneshot::Sender<Option<String>>>,
    worker: Option<WeakEntity<Session>>,
    gate: Option<blocking::QueryId>,
    workers: HashSet<String>,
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
            c.stopped = true;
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
            let tool = Tool {
                id: KIND.into(),
                kind: Some(KIND.into()),
                title: Some(format!("Run {} steps on {}", plan.steps.len(), plan.branch)),
                input: Some(json!({"checkout": plan.repo, "stage_branch": plan.branch,
                    "head": base, "steps": plan.steps})),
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
            cx.global_mut::<Sessions>().loops.insert(
                id.clone(),
                Control {
                    repo: plan.repo.clone(),
                    conductor: conductor.clone(),
                    stopped: false,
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

pub(super) fn resume(cx: &mut App, me: &Entity<Session>, act: ResumeLoop) -> Result<Value, String> {
    let s = me.read(cx);
    let at = s.turn_at();
    if at.is_none() || !s.same_turn(at) {
        return Err("Resume the plan from an active mission turn.".into());
    }
    work::policy(cx)?;
    let id = s.id.clone();
    let reply = cx
        .global_mut::<Sessions>()
        .loops
        .get_mut(&act.plan)
        .filter(|c| id.as_deref() == Some(&c.conductor) && !c.stopped)
        .and_then(|c| c.resume.take())
        .ok_or("This mission chat has no paused step for that plan.")?;
    reply.send(act.hint).map_err(|_| STOPPED)?;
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
}

impl Run {
    fn control<'a>(&self, cx: &'a mut App) -> &'a mut Control {
        cx.global_mut::<Sessions>()
            .loops
            .get_mut(&self.id)
            .expect("active plan")
    }

    fn running(&self, cx: &App) -> Result<(), String> {
        if cx.global::<Sessions>().loops[&self.id].stopped {
            return Err(STOPPED.into());
        }
        Ok(())
    }

    async fn execute(&self, start: String, cx: &mut AsyncApp) -> Result<(), Error> {
        let mut base = start.clone();
        let mut state = self.save_progress(cx, &start, None).await?;
        let mut previous = None;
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
            loop {
                if cx.update(|cx| self.running(cx)).is_err() {
                    return Ok(());
                }
                details.attempts += 1;
                let result = self
                    .attempt(
                        cx,
                        &mut details,
                        &mut metrics,
                        &state,
                        previous.as_ref(),
                        hint.take(),
                    )
                    .await;
                let gate = match &result {
                    Ok(()) => Some(GateResult::Passed),
                    Err(_) if details.log_id.is_some() => Some(GateResult::Failed),
                    Err(_) => None,
                };
                details.failure = result.err();
                let record = StepRecord {
                    id: PlanStep::record_id(&self.id, details.index),
                    finished_at_ms: detached_core::council::record::now(),
                    metrics: metrics.clone(),
                    gate,
                    step: Some(details.clone()),
                };
                state = self.save_progress(cx, &start, Some(record)).await?;
                if let Some(why) = &details.failure {
                    let paused = cx.update(|cx| {
                        self.running(cx).ok()?;
                        let (tx, rx) = oneshot::channel();
                        self.control(cx).resume = Some(tx);
                        Some(rx)
                    });
                    let state = if paused.is_some() { "paused" } else { "stopped" };
                    let text = format!("Plan {} {state} at step {}. {why}", self.id, details.index);
                    self.deliver(cx, &details, text).await;
                    let Some(resume) = paused else { return Ok(()) };
                    match resume.await {
                        Ok(guidance) => hint = guidance,
                        Err(_) => return Ok(()),
                    }
                } else {
                    let report = details.report.take().expect("a passed step has a report");
                    let text = format!(
                        "Plan {} passed step {} of {} at {}.\n{}",
                        self.id, details.index, self.plan.steps.len(), report.sha, report.summary,
                    );
                    self.deliver(cx, &details, text).await;
                    base.clone_from(&report.sha);
                    previous = Some(report);
                    break;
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
        metrics: &mut Metrics,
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
                    metrics.add_turn(&turn.metrics);
                }
                self.running(cx)?;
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

fn notice(cx: &mut App, text: String) {
    Activity::global(cx).update(cx, |a, cx| a.say(text, true, cx));
}
