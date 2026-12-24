mod recovery;
mod run;
mod worker;

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use detached_core::asks::{Danger, Row};
use detached_core::backend::{self, Answer, Mode, Reply, Spec, Tool};
use detached_core::error::Error;
use detached_core::host::{Act, ResumeLoop, StopLoop};
use detached_core::plugins::PluginFilter;
use detached_core::run_record::{GateResult, Metrics, PlanStep, Store};
use detached_core::sessions::plan_loop::{Guard, Plan, StepReport};
use futures::channel::oneshot;
use futures::future::{FutureExt, Shared};
use gpui::{App, Context, Entity, EntityId, Task, WeakEntity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Item, Session, Sessions, State, all, work};
use crate::calls::ScopeId;
use crate::resource::On;
use crate::{blocking, inbox, invalidate};

pub(crate) use recovery::recover;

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

/// Whether the plans saved by the last run are still being read; no worker starts before that.
pub fn recovering(cx: &App) -> bool {
    cx.global::<Sessions>().recovering_plans
}

pub(super) fn busy(cx: &App, repo: &str) -> bool {
    holder(cx, repo).is_some()
}

/// Why a plan holds the checkout, for the refusal that tells the agent what to do.
pub(super) fn holder(cx: &App, repo: &str) -> Option<String> {
    let sessions = cx.global::<Sessions>();
    if recovering(cx) {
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

/// The chat that started the plan whose step `worker` does.
pub(super) fn conductor_of(cx: &App, worker: EntityId) -> Option<String> {
    let mut loops = cx.global::<Sessions>().loops.values();
    let at_work = |c: &&Control| c.worker.as_ref().is_some_and(|w| w.entity_id() == worker);
    Some(loops.find(at_work)?.view.conductor.clone())
}

pub(super) fn step_title(cx: &App, worker: EntityId) -> Option<String> {
    let mut loops = cx.global::<Sessions>().loops.values();
    let at_work = |c: &&Control| c.worker.as_ref().is_some_and(|w| w.entity_id() == worker);
    Some(loops.find(at_work)?.view.step.item.clone())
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
    let spec = match work::spec(s, &plan.repo, &plan.agent, cx) {
        Ok(spec) => spec,
        Err(error) => return Task::ready(Err(error)),
    };
    let reservation = super::mission::reserve(s, act.clone(), cx);
    crate::spawn_or(
        cx,
        || Err(STOPPED.into()),
        async move |cx| {
            let (mission_revision, receipt) = match reservation.await? {
                super::mission::Launch::Started(result) => return Ok(result),
                super::mission::Launch::Start { revision, receipt } => (revision, receipt),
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
                let tool = card(&plan, &base);
                let reply = Reply::new(move |a| _ = said.send(a));
                me.update(cx, |s, cx| s.ask_action(tool, None, reply, cx));
                Ok::<_, String>(answer)
            })?;
            match answer.await {
                Ok(Answer::Allow) => {}
                Ok(Answer::Reject) => return Err("Declined by the user.".into()),
                _ => return Err("The turn ended before the plan started.".into()),
            }
            cx.update(|cx| allowed(cx, &me, &plan.repo))?;
            let (result, saved) = cx.update(|cx| {
                allowed(cx, &me, &plan.repo)?;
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

fn card(plan: &Plan, head: &str) -> Tool {
    let mut input = json!({"checkout": plan.repo, "stage_branch": plan.branch,
        "head": head, "steps": plan.steps});
    if let Some(budget) = plan.budget {
        input["budget"] = json!(budget);
    }
    if !plan.agent.is_empty() {
        input["agent"] = json!(plan.agent);
    }
    if let Some(plugins) = &plan.plugins {
        input["plugins"] = json!(plugins);
    }
    Tool {
        id: KIND.into(),
        kind: Some(KIND.into()),
        title: Some(format!("Run {} steps on {}", plan.steps.len(), plan.branch)),
        input: Some(input),
        ..Default::default()
    }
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
        true => {
            let why = "The repository's settings changed since you trusted them";
            s.ask_owner(tool, Danger::new(Row::Access, "", why), reply, cx);
        }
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

fn notice(cx: &mut App, text: String) {
    crate::activity::say(text, true, cx);
}

#[cfg(test)]
mod tests;
