use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use detached_core::adapters::{self, Config, CouncilStart, PROVIDERS};
use detached_core::backend::{self, Answer, Cause, Mode, Reply, Spec, StopReason, Tool};
use detached_core::council::record::now;
use detached_core::error::Error;
use detached_core::host::{Act, ResumeLoop, StopLoop};
use detached_core::plugins::PluginFilter;
use detached_core::processes::gate;
use detached_core::run_record::{GateResult, Metrics, PlanStep, StepRecord, Store, TurnOutcome};
use detached_core::sessions::plan_loop::{Guard, Plan, Recovery, StepReport};
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, FutureExt, Shared, select};
use futures::stream::StreamExt;
use gpui::{App, AsyncApp, Context, Entity, Task, WeakEntity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{End, Item, Session, Sessions, State, Worker, all, limits, work};
use crate::activity::Activity;
use crate::calls::ScopeId;
use crate::resource::On;
use crate::workset::tasks;
use crate::{blocking, inbox, invalidate};

pub const KIND: &str = "loop";
const STOPPED: &str = "The plan loop was stopped.";
const MAX_ATTEMPTS: usize = 5;

pub(super) struct Control {
    workspace: String,
    view: StepView,
    stop: Option<oneshot::Sender<()>>,
    resume: Option<Pause>,
    /// Dropped with the plan, which wakes whoever waits for its checkout.
    ended: Vec<oneshot::Sender<()>>,
    worker: Option<WeakEntity<Session>>,
    gate: Option<blocking::QueryId>,
    workers: HashSet<String>,
    _run: Task<()>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepView {
    pub repo: String,
    pub workset: String,
    pub conductor: String,
    pub total: usize,
    pub step: PlanStep,
    pub state: StepState,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StepState {
    Ready,
    Working,
    Checking,
    Paused(String),
    Sleeping(u64),
    Settled(Option<GateResult>),
    Stopping,
}

pub(crate) fn local_plans(cx: &App) -> impl Iterator<Item = &StepView> {
    cx.global::<Sessions>().loops.values().map(|c| &c.view)
}

pub fn plans<'a>(scope: &'a ScopeId, cx: &'a App) -> impl Iterator<Item = &'a StepView> {
    cx.global::<Sessions>()
        .loops
        .values()
        .filter(|c| scope.is_local() && c.workspace == scope.workspace)
        .map(|c| &c.view)
        .chain(
            inbox::Messages::in_scope(scope, cx)
                .into_iter()
                .flat_map(|view| &view.plans),
        )
}

struct Pause {
    reply: oneshot::Sender<ResumeLoop>,
    approval: Option<String>,
    /// A failed step, which `commit` can accept.
    step: bool,
    /// A trust checkpoint, which the user answers in any mode.
    trust: bool,
}

pub(super) fn busy(cx: &App, repo: &str) -> bool {
    holder(cx, repo).is_some()
}

/// Why a plan holds the checkout, for the refusal that tells the agent what to do.
pub(super) fn holder(cx: &App, repo: &str) -> Option<String> {
    let sessions = cx.global::<Sessions>();
    if sessions.recovering_plans {
        return Some("Saved plans are still being recovered; try again shortly.".into());
    }
    let (id, c) = sessions.loops.iter().find(|(_, c)| c.view.repo == repo)?;
    let state = match &c.view.state {
        StepState::Paused(_) => "paused",
        StepState::Stopping => "stopping",
        _ => "running",
    };
    Some(format!(
        "Plan {id} is {state} at step {} of {} and holds this checkout. Resume it with \
         resume_loop or stop it with stop_loop.",
        c.view.step.index, c.view.total,
    ))
}

pub(crate) fn recover(cx: &mut App) {
    cx.global_mut::<Sessions>().recovering_plans = true;
    let core = crate::core(cx).clone();
    let load = blocking::run(cx, move || {
        let mut seen = HashSet::new();
        let mut active = Vec::new();
        let mut errors = Vec::new();
        for repo in core.all_repos() {
            let result = (|| {
                let store = Arc::new(Store::open(&core, Path::new(&repo.path))?);
                if !store
                    .plan_store()
                    .is_some_and(|path| seen.insert(path.to_owned()))
                {
                    return Ok::<_, Error>(());
                }
                for saved in store.active_plans::<(Launch, Progress)>()? {
                    match saved {
                        Ok((id, (launch, progress))) => {
                            let checkout = Store::open(&core, Path::new(&launch.plan.repo));
                            match checkout {
                                Ok(checkout) if checkout.plan_store() == store.plan_store() => {
                                    active.push((id, launch, store.clone(), progress));
                                }
                                _ => errors.push(Error::Other(format!(
                                    "Plan {id} no longer has its recorded checkout {}.",
                                    launch.plan.repo
                                ))),
                            }
                        }
                        Err(e) => errors.push(e),
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                errors.push(e);
            }
        }
        (active, errors)
    });
    crate::spawn(cx, async move |cx| {
        let (active, errors) = load.await;
        cx.update(|cx| {
            cx.global_mut::<Sessions>().recovering_plans = false;
            for error in errors {
                notice(cx, format!("Could not read a plan checkpoint. {error}"));
            }
            for (id, launch, store, progress) in active {
                let provider = PROVIDERS.iter().copied().find(|p| p.id == launch.provider);
                if let Some(provider) = provider
                    && !busy(cx, &launch.plan.repo)
                    && (1..=launch.plan.steps.len()).contains(&progress.step.index)
                    && progress.step.plan == id
                    && (!matches!(progress.phase, Phase::Dispatched { .. })
                        || progress.step.attempts > 0)
                {
                    let mut spec = Spec::new(provider, &launch.plan.repo, backend::Kind::Chat);
                    spec.model.clone_from(&launch.model);
                    spec.effort.clone_from(&launch.effort);
                    spec.validate_choices = true;
                    drop(launch_run(cx, id, launch, spec, store, progress, None));
                } else {
                    notice(
                        cx,
                        format!("Could not recover plan {id} in {}.", launch.plan.repo),
                    );
                }
            }
        });
    })
    .detach();
}

pub(crate) fn stop(cx: &mut App, group: &[String]) -> Vec<Entity<Session>> {
    stop_where(cx, |_, c| {
        group
            .iter()
            .any(|id| *id == c.view.conductor || c.workers.contains(id))
    })
}

fn stop_where(cx: &mut App, hit: impl Fn(&str, &Control) -> bool) -> Vec<Entity<Session>> {
    let workers = cx
        .global_mut::<Sessions>()
        .loops
        .iter_mut()
        .filter(|(id, c)| hit(id, c))
        .filter_map(|(_, c)| {
            if let Some(stop) = c.stop.take() {
                _ = stop.send(());
            }
            c.view.state = StepState::Stopping;
            c.resume = None;
            if let Some(gate) = &c.gate {
                gate.cancel();
            }
            c.worker.as_ref().and_then(WeakEntity::upgrade)
        })
        .collect();
    inbox::changed(cx);
    workers
}

pub(super) fn start(cx: &mut App, me: Entity<Session>, plan: Plan) -> Task<Result<Value, String>> {
    let s = me.read(cx);
    let (Some(at), Some(conductor), Some(owner)) =
        (s.turn_at(), s.id.clone(), s.who.workset.clone())
    else {
        return Task::ready(Err(
            "Launch the plan from an active turn of a session chat.".into(),
        ));
    };
    let allowed = move |cx: &App, me: &Entity<Session>, repo: &str| {
        if !me.read(cx).same_turn(Some(at)) {
            return Err("The turn ended before the plan started.".to_string());
        }
        work::policy(cx)?;
        if let Some(plan) = holder(cx, repo) {
            return Err(plan);
        }
        if all(cx).any(|s| {
            let s = s.read(cx);
            s.is_worker() && s.spec.repo == repo && !matches!(s.state, State::Ended(_))
        }) {
            return Err("A worker already uses this checkout.".into());
        }
        Ok(())
    };
    if let Err(e) = work::policy(cx) {
        return Task::ready(Err(e));
    }
    if crate::workspace::Workspace::get(cx).is_read_only_in(s.workspace(), &plan.repo) {
        return Task::ready(Err(format!(
            "{} is a read-only knowledge base repository.",
            plan.repo
        )));
    }
    let act = Act::Loop(plan.clone());
    let mission_revision = match super::mission::authorize(s, &act, cx) {
        Ok(revision) => revision,
        Err(error) => return Task::ready(Err(error)),
    };
    let spec = match work::spec(s, &plan.repo, &plan.agent, cx) {
        Ok(spec) => spec,
        Err(error) => return Task::ready(Err(error)),
    };
    let reservation = super::mission::reserve(cx, owner.clone(), mission_revision, act.clone());
    crate::spawn_or(
        cx,
        || Err(STOPPED.into()),
        async move |cx| {
            let receipt = match reservation.await? {
                super::mission::Launch::Started(result) => return Ok(result),
                super::mission::Launch::Start(receipt) => receipt,
            };
            let prepared = cx.update(|cx| {
                allowed(cx, &me, &plan.repo)?;
                let (core, owner, plan) = (crate::core(cx).clone(), owner.clone(), plan.clone());
                let provider = spec.provider;
                Ok::<_, String>(blocking::run(cx, move || {
                    let base = plan.prepare(&core, &owner)?;
                    let guard = plan.guard(&core, &owner, provider)?;
                    guard.require_trusted()?;
                    let store = Store::open(&core, Path::new(&plan.repo))?;
                    Ok::<_, Error>((base, guard, Arc::new(store)))
                }))
            })?;
            let (base, guard, store) = prepared.await.map_err(|e| e.to_string())?;
            let answer = cx.update(|cx| {
                allowed(cx, &me, &plan.repo)?;
                let (said, answer) = oneshot::channel();
                let mut input = json!({"checkout": plan.repo, "stage_branch": plan.branch,
                "head": base, "steps": plan.steps});
                if let Some(budget) = plan.budget {
                    input["budget"] = json!(budget);
                }
                if !plan.agent.is_empty() {
                    input["agent"] = json!(plan.agent);
                }
                if let Some(plugins) = &plan.plugins {
                    input["plugins"] = json!(plugins);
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
            let (result, saved) = cx.update(|cx| {
                allowed(cx, &me, &plan.repo)?;
                if super::mission::authorize(me.read(cx), &act, cx)? != mission_revision {
                    return Err("The mission scope changed before the loop opened.".into());
                }
                let id = backend::random();
                let result = launch_result(&id, &plan);
                let plugins = me.read(cx).worker_plugins(plan.plugins.as_deref());
                let launch = Launch {
                    plan,
                    owner,
                    conductor,
                    provider: spec.provider.id.into(),
                    model: spec.model.clone(),
                    effort: spec.effort.clone(),
                    start: base,
                    mission_revision,
                    plugins,
                };
                let mut progress = Progress::first(&id, &launch);
                progress.baseline = Some(guard);
                Ok::<_, String>((
                    result,
                    launch_run(cx, id, launch, spec, store, progress, receipt),
                ))
            })?;
            saved.await.map_err(|_| STOPPED)??;
            cx.update(|cx| me.update(cx, |s, cx| s.acted(act, cx)));
            Ok(result)
        },
    )
}

fn launch_result(id: &str, plan: &Plan) -> Value {
    json!({"plan": id, "steps": plan.steps.len(), "repo": plan.repo})
}

fn restore_launch_receipt(
    core: &detached_core::state::AppState,
    launch: &Launch,
    revision: u64,
    id: &str,
) -> Result<(), Error> {
    use detached_core::sessions::mission::{Launch as Reservation, reserve_launch};

    let result = launch_result(id, &launch.plan);
    match reserve_launch(
        core,
        &launch.owner,
        revision,
        &Act::Loop(launch.plan.clone()),
    )? {
        Reservation::Started(saved) if saved == result => Ok(()),
        Reservation::Started(_) => Err(Error::Other(format!(
            "Plan {id} conflicts with the recorded mission request."
        ))),
        Reservation::Reserved(receipt) => receipt.save(result),
    }
}

fn launch_run(
    cx: &mut App,
    id: String,
    launch: Launch,
    mut spec: Spec,
    store: Arc<Store>,
    progress: Progress,
    receipt: Option<detached_core::sessions::mission::LaunchReceipt>,
) -> oneshot::Receiver<Result<(), String>> {
    spec.mode = Mode::Full.as_str().into();
    spec.local_git = true;
    let (stop, cancelled) = oneshot::channel();
    let workspace = launch.owner.0.clone();
    let view = StepView {
        repo: launch.plan.repo.clone(),
        workset: launch.owner.1.clone(),
        conductor: launch.conductor.clone(),
        total: launch.plan.steps.len(),
        step: progress.step.clone(),
        state: progress.state(),
    };
    let workers = progress.step.worker.clone().into_iter().collect();
    let run = Run {
        id: id.clone(),
        launch: Arc::new(launch),
        spec,
        store,
        cancelled: cancelled.shared(),
    };
    let (started, saved) = oneshot::channel();
    let task = crate::spawn(cx, async move |cx| {
        let mut result = run.save(cx, &progress).await;
        let mut receipt_saved = false;
        if result.is_ok()
            && let Some(receipt) = receipt
        {
            let id = run.id.clone();
            let launched = launch_result(&id, &run.launch.plan);
            let store = run.store.clone();
            result = cx
                .update(|cx| {
                    blocking::run(cx, move || {
                        if let Err(error) = receipt.save(launched) {
                            store.finish_plan(&id)?;
                            return Err(error);
                        }
                        Ok(())
                    })
                })
                .await;
            receipt_saved = result.is_ok();
        } else if result.is_ok()
            && let Some(revision) = run.launch.mission_revision
        {
            let launch = run.launch.clone();
            let id = run.id.clone();
            result = cx
                .update(|cx| {
                    let core = crate::core(cx).clone();
                    blocking::run(cx, move || {
                        restore_launch_receipt(&core, &launch, revision, &id)
                    })
                })
                .await;
            receipt_saved = result.is_ok();
        }
        if receipt_saved {
            let scope = ScopeId::local(run.launch.owner.0.clone());
            cx.update(|cx| invalidate::publish(cx, &scope, [On::Mission].into()));
        }
        _ = started.send(result.as_ref().map(|_| ()).map_err(ToString::to_string));
        let result = match result {
            Ok(()) => run.execute(progress, cx).await,
            Err(e) => Err(e),
        };
        cx.update(|cx| {
            cx.global_mut::<Sessions>().loops.remove(&run.id);
            crate::keep_awake::refresh(cx);
            inbox::changed(cx);
            if let Err(e) = result {
                notice(cx, format!("Plan {} could not continue. {e}", run.id));
            }
        });
    });
    cx.global_mut::<Sessions>().loops.insert(
        id,
        Control {
            workspace,
            view,
            stop: Some(stop),
            resume: None,
            ended: vec![],
            worker: None,
            gate: None,
            workers,
            _run: task,
        },
    );
    crate::keep_awake::refresh(cx);
    inbox::changed(cx);
    saved
}

pub(super) fn resume(
    cx: &mut App,
    me: Entity<Session>,
    act: ResumeLoop,
) -> Task<Result<Value, String>> {
    let at = me.read(cx).turn_at();
    let allowed = move |cx: &App, me: &Entity<Session>| {
        if at.is_none() || !me.read(cx).same_turn(at) {
            return Err("Resume the plan from an active turn of its chat.".into());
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
        .filter(|c| id == Some(&c.view.conductor) && c.stop.is_some())
        .and_then(|c| c.resume.as_ref());
    let Some(pause) = pause else {
        return Task::ready(Err("This chat has no paused step for that plan.".into()));
    };
    if let Some(sha) = &act.commit
        && !(pause.step
            && matches!(sha.len(), 40 | 64)
            && sha.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Task::ready(Err(
            "`commit` takes the full SHA and only a failed step accepts one.".into(),
        ));
    }
    let Some(reason) = &pause.approval else {
        return Task::ready(unpause(cx, act));
    };
    let trust = pause.trust;
    let (said, answer) = oneshot::channel();
    let tool = Tool {
        id: KIND.into(),
        kind: Some(KIND.into()),
        title: Some("Continue the paused plan".into()),
        input: Some(json!({"plan": act.plan, "resume_reason": reason})),
        ..Default::default()
    };
    let reply = Reply::new(move |a| _ = said.send(a));
    me.update(cx, |s, cx| match trust {
        true => s.ask_user(tool, None, reply, cx),
        false => s.ask_action(tool, None, reply, cx),
    });
    crate::spawn_or(
        cx,
        || Err(STOPPED.into()),
        async move |cx| match answer.await {
            Ok(Answer::Allow) => cx.update(|cx| {
                allowed(cx, &me)?;
                unpause(cx, act)
            }),
            Ok(Answer::Reject) => Err("Declined by the user.".into()),
            _ => Err("The turn ended before the plan resumed.".into()),
        },
    )
}

fn unpause(cx: &mut App, act: ResumeLoop) -> Result<Value, String> {
    let pause = cx
        .global_mut::<Sessions>()
        .loops
        .get_mut(&act.plan)
        .and_then(|c| c.resume.take())
        .ok_or("This chat has no paused step for that plan.")?;
    let result = json!({"plan": act.plan, "resuming": true, "accepting": act.commit});
    pause.reply.send(act).map_err(|_| STOPPED)?;
    Ok(result)
}

pub(super) fn stop_plan(
    cx: &mut App,
    me: Entity<Session>,
    act: StopLoop,
) -> Task<Result<Value, String>> {
    let at = me.read(cx).turn_at();
    let Some((workspace, workset)) = me.read(cx).who.workset.clone() else {
        return Task::ready(Err("Only a named session's chat can stop its plans.".into()));
    };
    let Some(c) = cx.global::<Sessions>().loops.get(&act.plan) else {
        return Task::ready(Err(format!("There is no running plan {}.", act.plan)));
    };
    if c.workspace != workspace || c.view.workset != workset {
        return Task::ready(Err(format!(
            "Plan {} belongs to session {}, not this one.",
            act.plan, c.view.workset
        )));
    }
    let (said, answer) = oneshot::channel();
    let tool = Tool {
        id: KIND.into(),
        kind: Some(KIND.into()),
        title: Some("Stop the plan".into()),
        input: Some(json!({"plan": act.plan, "stop": true})),
        ..Default::default()
    };
    let reply = Reply::new(move |a| _ = said.send(a));
    me.update(cx, |s, cx| s.ask_action(tool, None, reply, cx));
    crate::spawn_or(
        cx,
        || Err(STOPPED.into()),
        async move |cx| {
            match answer.await {
                Ok(Answer::Allow) => {}
                Ok(Answer::Reject) => return Err("Declined by the user.".into()),
                _ => return Err("The turn ended before the plan stopped.".into()),
            }
            let ended = cx.update(|cx| {
                if !me.read(cx).same_turn(at) {
                    return Err("The turn ended before the plan stopped.".to_string());
                }
                let c = cx.global_mut::<Sessions>().loops.get_mut(&act.plan);
                let c = c.ok_or_else(|| format!("Plan {} already ended.", act.plan))?;
                let (end, ended) = oneshot::channel();
                c.ended.push(end);
                for worker in stop_where(cx, |id, _| id == act.plan) {
                    worker.update(cx, |run, cx| run.cancel_and_end(cx));
                }
                Ok(ended)
            })?;
            _ = ended.await;
            Ok(json!({"plan": act.plan, "stopped": true}))
        },
    )
}

pub(super) fn report(
    s: &mut Session,
    cx: &mut Context<Session>,
    mut report: StepReport,
) -> Result<Value, String> {
    report.check()?;
    if !s.step_active()
        || s.items
            .iter()
            .any(|i| matches!(i, Item::Act(Act::ReportStep(_))))
    {
        return Err("The running step accepts one report per attempt.".into());
    }
    report.sha.make_ascii_lowercase();
    s.acted(Act::ReportStep(report), cx);
    Ok("Recorded. End your turn so Detached can verify the commit and run the check.".into())
}

#[derive(Serialize, Deserialize)]
struct Launch {
    plan: Plan,
    owner: (String, String),
    conductor: String,
    provider: String,
    model: Option<String>,
    effort: Option<String>,
    start: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mission_revision: Option<u64>,
    #[serde(default)]
    plugins: PluginFilter,
}

struct Run {
    id: String,
    launch: Arc<Launch>,
    spec: Spec,
    store: Arc<Store>,
    cancelled: Shared<oneshot::Receiver<()>>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Attempt {
    metrics: Metrics,
    tree: Option<String>,
    failing_set: Option<String>,
    quota: bool,
    reset: Option<u64>,
    #[serde(skip)]
    trust_changed: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Patience {
    tree: (Option<String>, u8),
    failing_set: (Option<String>, u8),
}

#[derive(Clone, Serialize, Deserialize)]
struct Progress {
    step: PlanStep,
    previous: Option<StepReport>,
    metrics: Metrics,
    spent: u64,
    budget: Option<u64>,
    patience: Patience,
    recovery_head: Option<String>,
    phase: Phase,
    #[serde(default)]
    baseline: Option<Guard>,
    #[serde(default)]
    checkpoint: Option<String>,
    /// The ids of the steps' tasks, once written.
    #[serde(default)]
    tasks: Option<Vec<u32>>,
    /// The step's attempts that hit a usage limit, which the hard limit does not count.
    #[serde(default)]
    quota_attempts: usize,
}

#[derive(Clone, Serialize, Deserialize)]
enum Phase {
    Ready {
        hint: Option<String>,
        reset: Option<u64>,
    },
    Dispatched {
        id: String,
        head: String,
        attempt: Attempt,
    },
    Settled {
        at: i64,
        gate: Option<GateResult>,
        next: Next,
    },
}

#[derive(Clone, Serialize, Deserialize)]
enum Next {
    Continue,
    Pause {
        approval: Option<String>,
        reset: Option<u64>,
    },
    Sleep(u64),
    Stop,
}

impl Progress {
    fn state(&self) -> StepState {
        if let Some(reason) = &self.checkpoint {
            return StepState::Paused(reason.clone());
        }
        match &self.phase {
            Phase::Ready {
                reset: Some(at), ..
            } => StepState::Sleeping(*at),
            Phase::Ready { .. } => StepState::Ready,
            Phase::Dispatched { .. } if self.step.report.is_some() => StepState::Checking,
            Phase::Dispatched { .. } => StepState::Working,
            Phase::Settled {
                next: Next::Pause { approval, .. },
                ..
            } => StepState::Paused(
                approval
                    .as_ref()
                    .or(self.step.failure.as_ref())
                    .cloned()
                    .unwrap_or_default(),
            ),
            Phase::Settled {
                next: Next::Sleep(at),
                ..
            } => StepState::Sleeping(*at),
            Phase::Settled { gate, .. } => StepState::Settled(*gate),
        }
    }

    fn first(id: &str, launch: &Launch) -> Self {
        Self {
            step: Self::step(id, launch, 1, launch.start.clone()),
            previous: None,
            metrics: Metrics::default(),
            spent: 0,
            budget: launch.plan.budget,
            patience: Patience::default(),
            recovery_head: None,
            phase: Phase::Ready {
                hint: None,
                reset: None,
            },
            baseline: None,
            checkpoint: None,
            tasks: None,
            quota_attempts: 0,
        }
    }

    fn step(id: &str, launch: &Launch, index: usize, base_sha: String) -> PlanStep {
        PlanStep {
            plan: id.into(),
            index,
            item: launch.plan.steps[index - 1].item.clone(),
            branch: launch.plan.branch.clone(),
            base_sha,
            worker: None,
            attempts: 0,
            report: None,
            failure: None,
            log_id: None,
        }
    }
}

enum WorkerError {
    Failed(String),
    Checkpoint(Error),
}

impl From<String> for WorkerError {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

impl Patience {
    fn observe(
        &mut self,
        tree: Option<String>,
        failing_set: Option<String>,
    ) -> Option<&'static str> {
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

    async fn execute(&self, mut p: Progress, cx: &mut AsyncApp) -> Result<(), Error> {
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
                    let recovered = cx
                        .update(|cx| {
                            let core = crate::core(cx).clone();
                            let launch = self.launch.clone();
                            let report = p.step.report.clone();
                            let dispatch = id.clone();
                            let plan_id = self.id.clone();
                            let store = self.store.clone();
                            let (guard, provider) = (guard.clone(), self.spec.provider);
                            blocking::run(cx, move || {
                                check_recovery_policy(&core)?;
                                guard.check(&launch.plan.guard(
                                    &core,
                                    &launch.owner,
                                    provider,
                                )?)?;
                                let recovered = launch.plan.recover(
                                    &core,
                                    &launch.owner,
                                    &head,
                                    &dispatch,
                                    report,
                                )?;
                                if let Recovery::Rerun {
                                    backup: Some(prefix),
                                    ..
                                } = &recovered
                                {
                                    let _ = store.record_plan_ref(&plan_id, prefix);
                                }
                                Ok::<_, Error>(recovered)
                            })
                        })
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

    async fn save(&self, cx: &mut AsyncApp, progress: &Progress) -> Result<(), Error> {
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

    async fn worker(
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
                check_recovery_policy(&core)?;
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
                Worker::Step(trust),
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

    async fn verify(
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

    async fn deliver(&self, cx: &mut AsyncApp, step: &PlanStep, text: String) -> Result<(), Error> {
        cx.update(|cx| {
            let from = step.worker.as_deref().unwrap_or(&self.launch.conductor);
            let id = format!("report:{}-{}-{}", self.id, step.index, step.attempts);
            inbox::report_as(cx, from, &self.launch.conductor, id, text)
        })
        .await
    }
}

fn check_recovery_policy(core: &detached_core::state::AppState) -> Result<(), Error> {
    let config: Config = core
        .get_settings()
        .block(adapters::BLOCK)
        .unwrap_or_default();
    if config.council == CouncilStart::Never {
        return Err(Error::Other(
            "Settings no longer allow the plan to start workers.".into(),
        ));
    }
    Ok(())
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

    #[cfg(unix)]
    #[gpui::test]
    fn auto_mode_resumes_a_budget_pause_and_a_trust_checkpoint_still_waits(
        cx: &mut gpui::TestAppContext,
    ) {
        use detached_core::backend::Setting;

        use super::super::Answer as SessionAnswer;
        use super::super::tests::{Fake, boot_fake, plan_chat, turn};
        use crate::wait_until;

        let f = boot_fake(cx, Fake::Claude);
        let (chat, checkout) = plan_chat(&f, "true", cx);
        chat.update(cx, |s, _| s.set(Setting::Mode(Mode::Auto.as_str().into())))
            .unwrap();
        wait_until(cx, |cx| chat.read(cx).option("mode") == Some("auto"));
        let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
        let pause = |cx: &mut gpui::TestAppContext, plan: &str, trust: bool| {
            let (reply, resumed) = oneshot::channel();
            let (stop, _) = oneshot::channel();
            let step = PlanStep {
                plan: plan.into(),
                index: 1,
                item: String::new(),
                branch: String::new(),
                base_sha: String::new(),
                worker: None,
                attempts: 1,
                report: None,
                failure: None,
                log_id: None,
            };
            let control = Control {
                workspace: String::new(),
                view: StepView {
                    repo: checkout.clone(),
                    workset: String::new(),
                    conductor: conductor.clone(),
                    total: 1,
                    step,
                    state: StepState::Paused("Paused.".into()),
                },
                stop: Some(stop),
                resume: Some(Pause {
                    reply,
                    approval: Some("Paused.".into()),
                    step: false,
                    trust,
                }),
                ended: vec![],
                worker: None,
                gate: None,
                workers: HashSet::new(),
                _run: Task::ready(()),
            };
            cx.update(|cx| {
                cx.global_mut::<Sessions>()
                    .loops
                    .insert(plan.into(), control)
            });
            resumed
        };
        let resume = |plan: &str| {
            let act = json!({"action": "resume_loop", "args": {"plan": plan}});
            format!("act {act}")
        };

        let mut budget = pause(cx, "budget", false);
        assert!(turn(&chat, &resume("budget"), cx).contains(r#""resuming":true"#));
        assert_eq!(budget.try_recv().unwrap().unwrap().plan, "budget");
        chat.read_with(cx, |s, _| {
            assert!(s.items.iter().any(|i| matches!(i,
                Item::Ask { answer: SessionAnswer::Auto, tool, .. } if tool.id == KIND)));
        });

        let mut trust = pause(cx, "trust", true);
        chat.update(cx, |s, cx| s.prompt(resume("trust"), cx));
        wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
        assert_eq!(trust.try_recv(), Ok(None));
        chat.update(cx, |s, cx| {
            let ask = s.replies.keys().next().unwrap().clone();
            s.answer(&ask, SessionAnswer::Once, cx).unwrap();
        });
        wait_until(cx, |cx| chat.read(cx).state == State::Idle);
        assert_eq!(trust.try_recv().unwrap().unwrap().plan, "trust");
    }

    #[cfg(unix)]
    #[gpui::test]
    fn stop_loop_ends_its_own_session_s_plan_outside_a_turn_and_refuses_another_s(
        cx: &mut gpui::TestAppContext,
    ) {
        use detached_core::backend::Setting;

        use super::super::tests::{Fake, boot_fake, plan_chat};
        use crate::wait_until;

        let f = boot_fake(cx, Fake::Claude);
        let (chat, checkout) = plan_chat(&f, "true", cx);
        chat.update(cx, |s, _| s.set(Setting::Mode(Mode::Auto.as_str().into())))
            .unwrap();
        wait_until(cx, |cx| chat.read(cx).option("mode") == Some("auto"));
        let (workspace, workset) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
        let plan = |cx: &mut gpui::TestAppContext, id: &str, workset: &str, repo: &str| {
            let step = PlanStep {
                plan: id.into(),
                index: 2,
                item: String::new(),
                branch: String::new(),
                base_sha: String::new(),
                worker: None,
                attempts: 1,
                report: None,
                failure: None,
                log_id: None,
            };
            let (stop, _) = oneshot::channel();
            let control = Control {
                workspace: workspace.clone(),
                view: StepView {
                    repo: repo.into(),
                    workset: workset.into(),
                    conductor: "someone".into(),
                    total: 3,
                    step,
                    state: StepState::Paused("Paused.".into()),
                },
                stop: Some(stop),
                resume: None,
                ended: vec![],
                worker: None,
                gate: None,
                workers: HashSet::new(),
                _run: Task::ready(()),
            };
            cx.update(|cx| cx.global_mut::<Sessions>().loops.insert(id.into(), control));
        };
        plan(cx, "mine", &workset, &checkout);
        plan(cx, "theirs", "other", "/elsewhere");
        let stop = |cx: &mut gpui::TestAppContext, id: &str| {
            let (chat, act) = (chat.clone(), StopLoop { plan: id.into() });
            cx.update(|cx| stop_plan(cx, chat, act))
        };
        let theirs = stop(cx, "theirs");
        let refused = cx.foreground_executor().block_test(theirs);
        assert_eq!(
            refused,
            Err("Plan theirs belongs to session other, not this one.".into())
        );
        assert!(chat.read_with(cx, |s, _| s.turn_at().is_none()));
        assert!(cx.read(|cx| {
            holder(cx, &checkout)
                .unwrap()
                .contains("Plan mine is paused at step 2 of 3")
        }));
        let stopped = stop(cx, "mine");
        wait_until(cx, |cx| {
            cx.global::<Sessions>().loops["mine"].view.state == StepState::Stopping
        });
        cx.update(|cx| cx.global_mut::<Sessions>().loops.remove("mine"));
        let done = cx.foreground_executor().block_test(stopped).unwrap();
        assert_eq!(done, json!({"plan": "mine", "stopped": true}));
        assert!(!cx.read(|cx| busy(cx, &checkout)));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn archiving_waits_for_a_background_task_and_a_loop_in_any_phase(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::tests::{Fake, boot_fake, plan_chat};
        use crate::workspace::Workspace;

        let f = boot_fake(cx, Fake::Claude);
        let (chat, checkout) = plan_chat(&f, "true", cx);
        let (workspace, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
        let (scope, set) = cx.read(|cx| {
            let w = Workspace::get(cx);
            let scope = w.local_id().clone();
            let set = w.sessions_in(&scope).iter().find(|s| s.id == id).cloned();
            (scope, set.unwrap())
        });
        let blocker = |cx: &mut gpui::TestAppContext| {
            cx.read(|cx| crate::workset::blocker(&scope, &set, None, cx))
        };
        assert_eq!(blocker(cx), None);

        let council = cx.update(|cx| {
            crate::council::live::start(
                detached_core::council::run::Start {
                    repo: checkout.clone(),
                    branch: "main".into(),
                    remote: false,
                    base: "main".into(),
                    mode: "review".into(),
                    untrusted: false,
                    budget: None,
                    codex: false,
                    roles: vec![],
                    over: Default::default(),
                    head: None,
                    ..Default::default()
                },
                cx,
            )
        });
        assert!(blocker(cx).unwrap().contains("Council"));
        assert!(
            cx.read(crate::workset::running_work)
                .iter()
                .any(|w| w.contains("Council"))
        );
        council.update(cx, |c, _| c.phase = crate::council::live::Phase::Ended);
        assert_eq!(blocker(cx), None);

        let task = backend::Task {
            id: "bg".into(),
            description: "npm run watch".into(),
        };
        chat.update(cx, |s, _| s.tasks.push(task));
        assert!(blocker(cx).unwrap().contains("background task"));
        chat.update(cx, |s, _| s.tasks.clear());

        let step = PlanStep {
            plan: "p".into(),
            index: 2,
            item: String::new(),
            branch: String::new(),
            base_sha: String::new(),
            worker: None,
            attempts: 1,
            report: None,
            failure: None,
            log_id: None,
        };
        let control = Control {
            workspace,
            view: StepView {
                repo: checkout,
                workset: id,
                conductor: String::new(),
                total: 3,
                step,
                state: StepState::Sleeping(0),
            },
            stop: None,
            resume: None,
            worker: None,
            ended: vec![],
            gate: None,
            workers: HashSet::new(),
            _run: Task::ready(()),
        };
        cx.update(|cx| {
            cx.global_mut::<Sessions>()
                .loops
                .insert("p".into(), control)
        });
        assert!(blocker(cx).unwrap().contains("step 2 of 3; stop it first"));
        assert!(
            cx.read(crate::workset::running_work)
                .iter()
                .any(|w| w.contains("step 2 of 3"))
        );
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_dropped_loop_reports_and_recovers_once_on_a_new_host(cx: &mut gpui::TestAppContext) {
        use std::fs;

        use detached_core::sessions;
        use detached_core::state::AppState;

        use super::super::Answer as SessionAnswer;
        use super::super::tests::{
            Fake, act_prompt, approve_fixture_mission, boot_fake, plan_room,
        };
        use crate::calls::{AskAnswer, ChatAction, OpenChat, WriteOutcome};
        use crate::chat;
        use crate::inbox::{MessageAction, Messages};
        use crate::remote::{LinkState, Remote};
        use crate::wait_until;
        use crate::workspace::Workspace;
        let _client = crate::boot(cx);
        let mut host = cx.new_app();
        let f = boot_fake(&mut host, Fake::Claude);
        // Manual mode, so the loop's card waits for the remote answer.
        detached_core::chat_settings::Preset::save(&f.core, |p| {
            p.choices(detached_core::adapters::CLAUDE.id).mode = Some("ask".into())
        })
        .unwrap();
        let ((workspace, workset), checkout) =
            plan_room(&f, "echo checked >> ../gate-runs", &mut host);
        let folder = sessions::chat_root(&f.core, &workspace, &workset)
            .unwrap()
            .join("conductor")
            .display()
            .to_string();
        let connect = |host: &gpui::TestAppContext, cx: &mut gpui::TestAppContext| {
            let remote = host.read(|server| {
                cx.update(|cx| Remote::loopback("home".into(), workspace.clone(), server, cx))
            });
            wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
            let scope = cx.read(|cx| remote.read(cx).scope().clone());
            (remote, scope)
        };
        let (remote, scope) = connect(&host, cx);
        let executor = cx.foreground_executor().clone();
        let launch = json!({"action": "loop", "args": {
            "repo": checkout, "branch": "loop-tree", "budget": 1, "steps": [
                {"item": "fake: wait release-step; write result.txt done; commit Result; report-step Checked result",
                    "check": "Check the result"},
                {"item": "Second step", "check": "Check the second result"}
            ]
        }});
        approve_fixture_mission(
            &f.core,
            &(workspace.clone(), workset.clone()),
            std::slice::from_ref(&launch),
        );
        let prompt = act_prompt(&launch);
        let chat = executor
            .block_test(cx.read(|cx| {
                scope.open_chat(
                    cx,
                    OpenChat::New {
                        workset: workset.clone(),
                        repo: Some(folder.clone()),
                        prompt: Some(("launch".into(), prompt.into())),
                    },
                )
            }))
            .unwrap();
        let ask = |cx: &App| {
            let chat = chat::by_id(scope.id(), &chat.id, cx)?;
            let session = chat.read(cx).current()?.read(cx);
            let id = session.items.iter().find_map(|item| match item {
                Item::Ask { id, tool, .. } if tool.id == KIND => Some(id.clone()),
                _ => None,
            })?;
            Some((session.entry_id().to_owned(), session.id.clone()?, id))
        };
        wait_until(cx, |cx| ask(cx).is_some());
        let (entry, conductor, id) = cx.read(ask).unwrap();
        cx.update(|cx| inbox::join(cx, &conductor, Some("Local".into())));
        let messages = |entry, action| {
            executor.block_test(cx.read(|cx| {
                scope.chat_action(cx, chat.id.clone(), ChatAction::Messages { entry, action })
            }))
        };
        assert!(matches!(
            messages("old".into(), MessageAction::NewGroup),
            WriteOutcome::Refused(_)
        ));
        assert!(matches!(
            messages(entry.clone(), MessageAction::NewGroup),
            WriteOutcome::Confirmed(())
        ));
        executor
            .block_test(cx.read(|cx| {
                scope.answer_ask(cx, entry, id, AskAnswer::Permission(SessionAnswer::Once))
            }))
            .unwrap();

        wait_until(cx, |cx| {
            plans(scope.id(), cx).any(|p| p.state == StepState::Working && p.step.worker.is_some())
        });
        let (plan, worker) = cx.read(|cx| {
            let view = plans(scope.id(), cx).next().unwrap();
            (view.step.plan.clone(), view.step.worker.clone().unwrap())
        });
        drop(remote);
        wait_until(&mut host, |cx| crate::remote::subscribed(cx).is_empty());
        fs::write(f.dir.path().join("claude-config/release-step"), "").unwrap();
        wait_until(&mut host, |cx| {
            Messages::get(cx).inbox(&conductor).len() == 1
        });
        let store = Store::open(&f.core, Path::new(&checkout)).unwrap();
        let records = store.steps().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].gate, Some(GateResult::Passed));

        let (remote, _) = connect(&host, cx);
        let paused =
            |cx: &App| {
                plans(scope.id(), cx).any(|p| {
                p.step.plan == plan && p.step.index == 1
                    && matches!(&p.state, StepState::Paused(reason) if reason.contains("budget"))
                    && p.step.report.as_ref().is_some_and(|r| r.summary == "Checked result")
            })
            };
        wait_until(cx, paused);
        let expected = host.read(|cx| Messages::get(cx).inbox(&conductor).to_vec());
        cx.read(|cx| {
            let view = Messages::in_scope(scope.id(), cx).unwrap();
            assert_eq!(view.inbox(&conductor), expected);
            let group = view.group(&conductor).unwrap();
            assert_eq!(group.name, "Group 1");
            assert!(group.members.contains(&worker));
            assert_eq!(Messages::get(cx).group(&conductor).unwrap().name, "Local");
            assert!(plans(Workspace::get(cx).local_id(), cx).next().is_none());
        });

        drop(remote);
        wait_until(&mut host, |cx| crate::remote::subscribed(cx).is_empty());
        drop(host);
        let mut host = cx.new_app();
        let core = Arc::new(AppState::new(
            f.core.config_dir.clone(),
            f.core.get_settings(),
            f.core.env(),
            f.core.tokens.clone(),
        ));
        assert_eq!(f.core.data_dir, core.data_dir);
        host.update(|cx| crate::init(core, cx));
        let (_remote, scope) = connect(&host, cx);
        wait_until(&mut host, |cx| {
            cx.global::<Sessions>()
                .loops
                .get(&plan)
                .is_some_and(|c| c.resume.is_some())
        });
        wait_until(cx, paused);
        let reopened = executor
            .block_test(cx.read(|cx| {
                scope.open_chat(
                    cx,
                    OpenChat::Resume {
                        workset,
                        repo: folder,
                        provider: detached_core::adapters::CLAUDE.id.into(),
                        id: conductor.clone(),
                    },
                )
            }))
            .unwrap();
        wait_until(cx, |cx| chat::by_id(scope.id(), &reopened.id, cx).is_some());
        let stop = cx.read(|cx| {
            let chat = chat::by_id(scope.id(), &reopened.id, cx).unwrap();
            assert!(chat.read(cx).can_stop(cx));
            assert_eq!(
                Messages::in_scope(scope.id(), cx)
                    .unwrap()
                    .inbox(&conductor),
                expected,
            );
            let entry = chat
                .read(cx)
                .current()
                .unwrap()
                .read(cx)
                .entry_id()
                .to_owned();
            scope.chat_action(cx, reopened.id, ChatAction::Stop { entry })
        });
        assert!(matches!(
            executor.block_test(stop),
            WriteOutcome::Confirmed(())
        ));
        wait_until(cx, |cx| plans(scope.id(), cx).next().is_none());
        assert_eq!(store.steps().unwrap(), records);
        assert_eq!(
            fs::read_to_string(f.dir.path().join("gate-runs")).unwrap(),
            "checked\n",
        );
        cx.read(|cx| {
            assert_eq!(
                Messages::in_scope(scope.id(), cx)
                    .unwrap()
                    .inbox(&conductor),
                expected,
            );
        });
    }

    #[cfg(unix)]
    #[gpui::test]
    fn recovery_reuses_a_landed_steps_completed_gate(cx: &mut gpui::TestAppContext) {
        replay(cx, false);
    }

    #[cfg(unix)]
    #[gpui::test]
    fn recovery_backs_up_dirty_edits_and_dispatches_the_step_again(cx: &mut gpui::TestAppContext) {
        replay(cx, true);
    }

    #[cfg(unix)]
    fn replay(cx: &mut gpui::TestAppContext, dirty: bool) {
        use super::super::tests::{Fake, boot_fake, plan_chat};
        use detached_core::adapters::CLAUDE;
        use detached_core::git::runner::{Kind, out};
        use detached_core::sessions::plan_loop::Step;
        use detached_core::state::Cancel;
        use std::fs;

        let f = boot_fake(cx, Fake::Claude);
        crate::wait_until(cx, |cx| !cx.global::<Sessions>().recovering_plans);
        let (chat, repo) = plan_chat(&f, "echo checked >> ../gate-runs", cx);
        let git = |args: &[&str], kind| out(&f.core.env(), Path::new(&repo), args, kind).unwrap();
        let start = git(&["rev-parse", "HEAD"], Kind::Read).trim().to_owned();
        let (owner, conductor) = chat.read_with(cx, |s, _| {
            (s.who.workset.clone().unwrap(), s.id.clone().unwrap())
        });
        let launch = Launch {
            plan: Plan {
                agent: Default::default(),
                repo: repo.clone(),
                branch: "loop-tree".into(),
                steps: vec![Step {
                    item: "fake: write result.txt rerun; commit Rerun; report-step Reran".into(),
                    check: "Check the result".into(),
                    paths: vec![],
                }],
                request_id: None,
                budget: None,
                plugins: None,
            },
            owner,
            conductor: conductor.clone(),
            provider: CLAUDE.id.into(),
            model: None,
            effort: None,
            start: start.clone(),
            mission_revision: None,
            plugins: PluginFilter::default(),
        };
        let store = Store::open(&f.core, Path::new(&repo)).unwrap();
        let mut p = Progress::first("plan", &launch);
        p.baseline = Some(launch.plan.guard(&f.core, &launch.owner, &CLAUDE).unwrap());
        p.step.attempts = 1;
        p.phase = Phase::Dispatched {
            id: "dispatch".into(),
            head: start,
            attempt: Attempt::default(),
        };
        store.save_plan("plan", &(&launch, p)).unwrap();
        let started = cx.update(|cx| {
            tasks::plan_started(
                cx,
                launch.owner.clone(),
                "plan",
                vec![launch.plan.steps[0].item.clone()],
            )
        });
        let original_tasks = cx.foreground_executor().block_test(started);
        let checked = if dirty {
            fs::write(Path::new(&repo).join("abandoned.txt"), "unfinished").unwrap();
            None
        } else {
            git(&["commit", "--allow-empty", "-m", "Landed"], Kind::Write);
            let sha = git(&["rev-parse", "HEAD"], Kind::Read).trim().to_owned();
            let gate = gate::run_once_on(
                &f.core,
                Path::new(&repo),
                "loop-tree",
                &sha,
                "dispatch",
                &Cancel::default(),
            )
            .unwrap();
            Some((sha, gate.log_id))
        };

        cx.update(recover);
        crate::wait_until(cx, |cx| !busy(cx, &repo));
        let (ws, owner) = &launch.owner;
        let tasks = detached_core::sessions::tasks::list(&f.core, ws, owner).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, original_tasks[0]);
        let records = store.steps().unwrap();
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record.gate, Some(GateResult::Passed));
        let step = record.step.as_ref().unwrap();
        let report = step.report.as_ref().unwrap();
        if let Some((sha, log_id)) = checked {
            assert_eq!((&report.sha, report.summary.as_str()), (&sha, "Landed"));
            assert_eq!(step.log_id.as_deref(), Some(log_id.as_str()));
            assert!(step.worker.is_none());
        } else {
            assert_eq!(report.summary, "Reran");
            assert!(step.worker.is_some());
            assert!(!Path::new(&repo).join("abandoned.txt").exists());
            let refs = git(
                &[
                    "for-each-ref",
                    "--format=%(refname)",
                    "refs/detached/loop/dispatch/",
                ],
                Kind::Read,
            );
            let tree = refs.lines().find(|name| name.ends_with("/tree")).unwrap();
            assert_eq!(
                git(&["show", &format!("{tree}:abandoned.txt")], Kind::Read),
                "unfinished"
            );
        }
        assert_eq!(
            fs::read_to_string(f.dir.path().join("gate-runs")).unwrap(),
            "checked\n"
        );
        assert!(
            store
                .active_plans::<(Launch, Progress)>()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            cx.update(|cx| inbox::Messages::get(cx).inbox(&conductor).len()),
            1
        );
    }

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
