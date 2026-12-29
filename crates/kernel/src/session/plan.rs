//! The list that runs itself: starts a worker for each task that is ready, and wakes the lead for
//! what needs it.

mod run;
mod worker;

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use detached_core::backend::{self, Prompt};
use detached_core::error::Result;
use detached_core::host::{Act, AskLeadAct};
use detached_core::said::Why;
use detached_core::sessions::tasks::{
    self, Edit, Lead, List, State as TaskState, StepReport, Task as Entry,
};
use detached_core::state::AppState;
use futures::channel::{mpsc, oneshot};
use futures::lock::Mutex;
use gpui::{App, AsyncApp, Entity, EntityId, Task, WeakEntity};
use serde_json::Value;

use super::access::Room;
use super::{Item, SendMode, Session, Sessions, Submission, work};
use crate::calls::ScopeId;
use crate::council::live;
use crate::inbox::{self, DETACHED};
use crate::invalidate;
use crate::resource::On;
use crate::settings::Settings;
use crate::{blocking, workset};

/// How soon a task that waits for memory, a limit or the owner's edits is looked at again.
const LOOK: Duration = Duration::from_secs(20);

type Owner = (String, String);
type Key = (String, u32);

#[derive(Default)]
pub(super) struct Plans {
    runs: HashMap<Key, Control>,
    /// The missions whose list is being looked at, and whether to look once more.
    passes: HashMap<Owner, bool>,
    /// The missions looked at again after `LOOK`.
    held: HashSet<Owner>,
    /// A repository takes one finished task at a time.
    lands: HashMap<String, Arc<Mutex<()>>>,
    /// One mission at a time takes places under the owner's limit.
    claims: Arc<Mutex<()>>,
    /// Places held for an in-flight `tasks::claim` until `pass` starts its runs.
    reserved: usize,
}

struct Control {
    owner: Owner,
    title: String,
    home: String,
    lead: Option<String>,
    /// Its worktree, once made.
    tree: Option<String>,
    stop: Option<oneshot::Sender<()>>,
    /// The owner stopped its worker or its lead.
    halted: bool,
    /// It waits for its lead or a limit and holds no place under the owner's limit.
    rests: bool,
    poke: mpsc::UnboundedSender<()>,
    worker: Option<WeakEntity<Session>>,
    /// The notes its turn was given, by the receipts of their messages; its prompt has none.
    given: Vec<(Option<String>, Vec<String>)>,
    op: Option<blocking::QueryId>,
    _run: Task<()>,
}

fn plans(cx: &App) -> &Plans {
    &cx.global::<Sessions>().plans
}

fn plans_mut(cx: &mut App) -> &mut Plans {
    &mut cx.global_mut::<Sessions>().plans
}

/// The lead's `track`: changes the list, or only reads it.
pub(super) fn track(
    cx: &mut App,
    me: Entity<Session>,
    (ws, id): Owner,
    edit: Edit,
) -> Task<Result<List>> {
    if edit.is_read() {
        let core = crate::core(cx).clone();
        return blocking::run(cx, move || Ok(tasks::list(&core, &ws, &id)?.for_lead()));
    }
    let lead = lead(me.read(cx));
    if let Some(lead) = &lead {
        inbox::set_wake(cx, &lead.id, true);
    }
    let owner = (ws.clone(), id.clone());
    let done = workset::tasks::apply(cx, ws, id, move |core, ws, id| match lead {
        Some(lead) => tasks::edit_as_lead(core, ws, id, &edit, lead),
        None => tasks::edit(core, ws, id, &edit),
    });
    cx.spawn(async move |cx| {
        let list = done.await?;
        if let Some(lead) = &list.lead {
            let id = lead.id.clone();
            cx.update(|cx| {
                for run in plans_mut(cx).runs.values_mut().filter(|c| c.owner == owner) {
                    run.lead = Some(id.clone());
                }
            });
        }
        Ok(list.for_lead())
    })
}

fn lead(s: &Session) -> Option<Lead> {
    Some(Lead {
        id: s.id.clone()?,
        provider: s.spec.provider.id.into(),
        model: s.option("model").map(Into::into),
        effort: s.option("effort").map(Into::into),
        mode: s.option("mode").unwrap_or_default().into(),
        plugins: s.plugin_filter(),
    })
}

pub(super) const NEWS: &str = "\n\nIn the task list since your last turn:";

pub(super) const UNNAMED: &str = "\n\nThe branch of this mission has no name yet:";

/// What to add to the lead's prompt.
pub(super) fn news(core: &AppState, room: Option<&Room>) -> String {
    let Some(Room {
        owner: (ws, id),
        worker: None,
    }) = room
    else {
        return String::new();
    };
    let news = tasks::take_news(core, ws, id).unwrap_or_default();
    let mut text = match news.is_empty() {
        true => String::new(),
        false => format!("{NEWS}\n- {}", news.join("\n- ")),
    };
    if detached_core::sessions::waits_for_name(core, ws, id) {
        text.push_str(UNNAMED);
        text.push_str(
            " as soon as you know what is asked, call `detached_act` with `name`: a `name` for the \
             mission and a `branch` of two to four English words, such as `faster-search`.",
        );
    }
    text
}

/// A task's worker has a question for the lead.
pub(super) fn ask_lead(
    s: &mut Session,
    cx: &mut gpui::Context<Session>,
    ask: AskLeadAct,
) -> std::result::Result<Value, String> {
    if ask.question.trim().is_empty() {
        return Err("Ask one question.".into());
    }
    if !s.step_active() {
        return Err("The task is no longer running.".into());
    }
    s.acted(Act::AskLead(ask), cx);
    Ok("The lead was asked. End your turn; the answer comes as a message.".into())
}

/// Keeps the commit of a step for the check that follows its turn.
pub(super) fn report(
    s: &mut Session,
    cx: &mut gpui::Context<Session>,
    mut report: StepReport,
) -> std::result::Result<Value, String> {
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

/// Goes on with every list after a start of the app.
pub(crate) fn recover(cx: &mut App) {
    crate::spawn(cx, async move |cx| {
        Settings::when_ready(cx).await;
        let (core, broken) = cx.update(|cx| (crate::core(cx).clone(), work::settings_broken(cx)));
        let found = cx.update(|cx| {
            blocking::run(cx, move || {
                let stopped = tasks::stop_old_plans(&core);
                let mut owners = vec![];
                if !broken {
                    for ws in core.get_settings().workspaces {
                        for (id, list) in tasks::all(&core, &ws.id).unwrap_or_default() {
                            let open =
                                |t: &Entry| matches!(t.state, TaskState::Now | TaskState::Next);
                            if !list.over.is_empty() || list.tasks.iter().any(open) {
                                owners.push((ws.id.clone(), id));
                            }
                        }
                    }
                }
                (stopped, owners)
            })
        });
        let (stopped, owners) = found.await;
        cx.update(|cx| {
            for plan in stopped {
                changed(cx, &plan.owner);
                wake(cx, &plan.owner, &plan.lead, plan.text);
            }
            for owner in owners {
                look(cx, owner);
            }
        });
    })
    .detach();
}

/// Starts what can start in the mission's list and stops what no longer should run.
pub(crate) fn look(cx: &mut App, owner: Owner) {
    if cx.try_global::<Sessions>().is_none() {
        return;
    }
    if let Some(again) = plans_mut(cx).passes.get_mut(&owner) {
        *again = true;
        return;
    }
    plans_mut(cx).passes.insert(owner.clone(), false);
    crate::spawn(cx, async move |cx| {
        loop {
            if let Err(e) = pass(cx, &owner).await {
                cx.update(|cx| {
                    crate::activity::say(format!("The task list stopped. {e}"), true, cx)
                });
            }
            let again = cx.update(|cx| {
                let passes = &mut plans_mut(cx).passes;
                let again = passes.get_mut(&owner).is_some_and(std::mem::take);
                if !again {
                    passes.remove(&owner);
                }
                again
            });
            if !again {
                return;
            }
        }
    })
    .detach();
}

struct Seen {
    list: List,
    changed: bool,
    started: Vec<u32>,
    /// Something waits for memory, a limit or a setting.
    held: bool,
    idle: Option<String>,
    /// What to tell the lead of tasks that wait for a limit now.
    limited: Option<String>,
    /// The work of closed tasks that did not come in.
    stays: Vec<String>,
}

async fn pass(cx: &mut AsyncApp, owner: &Owner) -> Result<()> {
    let claims = cx.update(|cx| plans(cx).claims.clone());
    let claiming = claims.lock().await;
    let seen = cx.update(|cx| {
        let core = crate::core(cx).clone();
        let policy = work::policy(cx).err().map(|why| why.to_person());
        let room = work::room(cx);
        plans_mut(cx).reserved = if room == usize::MAX { 0 } else { room };
        let (free, full) = (Cell::new(room), work::waits(cx));
        // The machine a test runs on may be short of memory.
        let machine = !cx.is_test();
        let led = super::all(cx).find_map(|s| {
            let s = s.read(cx);
            let mine = s.spec.session_chat && s.who.workset.as_ref() == Some(owner);
            mine.then(|| s.free())
        });
        let open: HashSet<String> = (plans(cx).runs.values())
            .filter_map(|c| c.tree.clone())
            .collect();
        let (ws, id) = owner.clone();
        blocking::run(cx, move || {
            let before = tasks::list(&core, &ws, &id)?;
            let held = Cell::new(false);
            let hold = |list: &List, task: &Entry| {
                let why = policy
                    .clone()
                    .or_else(|| (!task.at_once).then(|| step_by_step(list, led)).flatten());
                let why = why.map(Why::from).or_else(|| {
                    let (provider, model) = worker::runs_on(&core, list, task);
                    let running = list.running().next().is_some();
                    (!task.at_once).then(|| {
                        tasks::short(&core, &provider, model.as_deref(), running, machine)
                    })?
                });
                let why = why.or_else(|| match free.get() {
                    0 => Some(full.clone()),
                    n => {
                        free.set(n - 1);
                        None
                    }
                });
                held.set(held.get() || why.is_some());
                why
            };
            let (list, started) = tasks::claim(&core, &ws, &id, hold)?;
            let limited = limit_waits(&before, &list);
            let idle = tasks::idle_news(&core, &ws, &id)?;
            let (mut gone, mut stays) = (vec![], vec![]);
            for run in list.over.iter().filter(|run| !open.contains(&run.tree)) {
                let Ok(kept) = tasks::tree::remove(&core, run) else {
                    continue;
                };
                let id = run.branch.rsplit('/').next().and_then(|id| id.parse().ok());
                let title = id.and_then(|id| Some(list.task(id)?.title.as_str()));
                let title = title.unwrap_or("A task");
                stays.extend(kept.iter().map(|branch| tasks::tree::stays(title, branch)));
                gone.push(run.clone());
            }
            if !gone.is_empty() {
                tasks::change(&core, &ws, &id, |list| {
                    list.over.retain(|run| !gone.contains(run));
                    Ok(())
                })?;
            }
            Ok(Seen {
                changed: list != before,
                list,
                started: started.iter().map(|t| t.id).collect(),
                held: held.get(),
                idle,
                limited,
                stays,
            })
        })
    });
    let seen: Result<Seen> = seen.await;
    let list = cx.update(|cx| {
        let list = seen.map(|seen| apply_seen(cx, owner, seen));
        plans_mut(cx).reserved = 0;
        list
    });
    drop(claiming);
    cx.update(|cx| {
        live::poke(cx, None);
        if let Ok(list) = &list {
            list.running().for_each(|task| tell(cx, owner, task));
        }
    });
    list.map(|_| ())
}

fn apply_seen(cx: &mut App, owner: &Owner, seen: Seen) -> List {
    if seen.changed {
        changed(cx, owner);
    }
    let now: HashMap<u32, &Entry> = seen.list.running().map(|t| (t.id, t)).collect();
    let gone: Vec<Key> = (plans(cx).runs.iter())
        .filter(|((_, id), c)| c.owner == *owner && !now.contains_key(id))
        .map(|(key, _)| key.clone())
        .collect();
    gone.iter().for_each(|key| stop(cx, key));
    for task in now.values() {
        let key = (owner.1.clone(), task.id);
        if let Some(c) = plans_mut(cx).runs.get_mut(&key) {
            if let Some(lead) = &seen.list.lead {
                c.lead = Some(lead.id.clone());
            }
            _ = c.poke.unbounded_send(());
            continue;
        }
        let placed = seen.started.contains(&task.id);
        run::start(cx, owner.clone(), task, seen.list.lead.as_ref(), placed);
    }
    seen.stays
        .iter()
        .for_each(|t| crate::activity::say(t.clone(), false, cx));
    if let Some(lead) = &seen.list.lead {
        let stays = (!seen.stays.is_empty()).then(|| seen.stays.join("\n"));
        for text in seen.limited.into_iter().chain(seen.idle).chain(stays) {
            wake(cx, owner, &lead.id, text);
        }
    }
    if seen.held {
        look_later(cx, owner.clone());
    }
    seen.list
}

/// What to tell the lead of the tasks that began to wait for a usage limit.
fn limit_waits(before: &List, list: &List) -> Option<String> {
    fn why(t: &Entry) -> Option<&Why> {
        let waits = t.state == TaskState::Next && matches!(t.why, Some(Why::Limit(_)));
        t.why.as_ref().filter(|_| waits)
    }
    let new = |t: &&Entry| before.task(t.id).and_then(why).is_none();
    let lines: Vec<_> = (list.tasks.iter().filter(new))
        .filter_map(|t| Some(format!("Task {}, {}: {}.", t.id, t.title, why(t)?)))
        .collect();
    (!lines.is_empty()).then(|| {
        format!(
            "{}\n\nWait, or give another agent or model with `track`.",
            lines.join("\n")
        )
    })
}

/// A mission that goes step by step starts nothing without the owner.
fn step_by_step(list: &List, led: Option<bool>) -> Option<String> {
    let lead = list.lead.as_ref()?;
    let own = led.unwrap_or_else(|| {
        let provider = detached_core::adapters::PROVIDERS
            .iter()
            .find(|p| p.id == lead.provider);
        let mode = provider.and_then(|p| p.parse_mode(&lead.mode));
        matches!(mode, Some(super::Mode::Auto | super::Mode::Full))
    });
    (!own).then(|| "The mission goes step by step: start it yourself".into())
}

/// Looks at the missions with a task that waits, as a place under the owner's limit is free.
fn freed(cx: &mut App, owner: &Owner) {
    let resting = plans(cx).runs.values().filter(|c| c.rests);
    let waiting = plans(cx).held.iter().chain(resting.map(|c| &c.owner));
    let all: BTreeSet<_> = waiting.chain([owner]).cloned().collect();
    all.into_iter().for_each(|owner| look(cx, owner));
}

fn look_later(cx: &mut App, owner: Owner) {
    if !plans_mut(cx).held.insert(owner.clone()) {
        return;
    }
    crate::spawn(cx, async move |cx| {
        cx.background_executor().timer(LOOK).await;
        cx.update(|cx| {
            plans_mut(cx).held.remove(&owner);
            look(cx, owner);
        });
    })
    .detach();
}

/// Steers a task's new notes into its running worker; one between turns reads them itself. They
/// stay in the list until the turn is over, so what the agent did not take goes in the next one.
fn tell(cx: &mut App, owner: &Owner, task: &Entry) {
    let Some(control) = plans_mut(cx).runs.get_mut(&(owner.1.clone(), task.id)) else {
        return;
    };
    let mut new = task.run.clone().unwrap_or_default();
    for (_, given) in &control.given {
        new.told(given);
    }
    let worker = control.worker.as_ref().and_then(WeakEntity::upgrade);
    let Some(worker) = worker.filter(|_| !new.notes.is_empty()) else {
        return;
    };
    if worker.read(cx).send_mode() != SendMode::Steer {
        return;
    }
    let receipt = backend::random();
    let words = Prompt::from(new.notes.join("\n\n"));
    if let Some(control) = plans_mut(cx).runs.get_mut(&(owner.1.clone(), task.id)) {
        control.given.push((Some(receipt.clone()), new.notes));
    }
    worker.update(cx, |s, cx| {
        s.steer(Submission::new(words, Some(receipt)), cx)
    });
}

/// Changes the list in the runner's name and shows it.
fn change<T: Send + 'static>(
    cx: &mut App,
    owner: &Owner,
    f: impl FnOnce(&mut List) -> T + Send + 'static,
) -> Task<Result<T>> {
    let (core, (ws, id)) = (crate::core(cx).clone(), owner.clone());
    let owner = owner.clone();
    let done = blocking::run(cx, move || {
        tasks::change(&core, &ws, &id, |list| Ok(f(list)))
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let (_, out) = done.await?;
            cx.update(|cx| changed(cx, &owner));
            Ok(out)
        },
    )
}

fn changed(cx: &mut App, (ws, _): &Owner) {
    invalidate::publish(cx, &ScopeId::local(ws.clone()), [On::Tasks].into());
}

fn wake(cx: &mut App, owner: &Owner, lead: &str, text: String) {
    let id = format!("tasks:{}:{}", owner.1, detached_core::backend::random());
    let sent = inbox::report_as(cx, DETACHED, lead, id, text);
    let lead = lead.to_owned();
    crate::spawn(cx, async move |cx| {
        let sent = sent.await;
        cx.update(|cx| match sent {
            Ok(()) => crate::chat::open_conductor(cx, lead),
            Err(e) => {
                let text = format!("The mission's chat was not told about its tasks. {e}");
                crate::activity::say(text, true, cx)
            }
        });
    })
    .detach();
}

fn stop(cx: &mut App, key: &Key) {
    let Some(c) = plans_mut(cx).runs.get_mut(key) else {
        return;
    };
    if let Some(stop) = c.stop.take() {
        _ = stop.send(());
    }
    end(cx, key);
}

/// Ends what the task runs at the moment.
fn end(cx: &mut App, key: &Key) {
    let Some(c) = plans(cx).runs.get(key) else {
        return;
    };
    if let Some(op) = &c.op {
        op.cancel();
    }
    _ = c.poke.unbounded_send(());
    if let Some(worker) = c.worker.as_ref().and_then(WeakEntity::upgrade) {
        worker.update(cx, |s, cx| s.cancel_and_end(cx));
    }
}

/// The owner stopped these conversations or workers: the tasks they lead or do go back to `Next`,
/// and the list pauses.
pub(crate) fn halt(cx: &mut App, ids: &[String], workers: &[EntityId]) {
    let named = |id: &Option<String>| id.as_ref().is_some_and(|id| ids.contains(id));
    halt_those(cx, |_, c, cx| {
        let worker = c.worker.as_ref().and_then(WeakEntity::upgrade);
        named(&c.lead)
            || worker.is_some_and(|w| named(&w.read(cx).id) || workers.contains(&w.entity_id()))
    });
    pause_led(cx, ids, workers);
}

/// Pauses lists led by stopped chats that still have `Next` tasks, even with no live run.
fn pause_led(cx: &mut App, ids: &[String], workers: &[EntityId]) {
    if ids.is_empty() || cx.try_global::<Sessions>().is_none() {
        return;
    }
    let mut owners: BTreeSet<Owner> = plans(cx)
        .held
        .iter()
        .chain(plans(cx).passes.keys())
        .cloned()
        .collect();
    for s in super::all(cx) {
        let run = s.read(cx);
        let hit =
            run.id.as_ref().is_some_and(|id| ids.contains(id)) || workers.contains(&s.entity_id());
        if hit && let Some(owner) = &run.who.workset {
            owners.insert(owner.clone());
        }
    }
    for ws in &Settings::get(cx).workspaces {
        let scope = ScopeId::local(ws.id.clone());
        if let Some(lists) = workset::tasks::loaded_all(cx, &scope) {
            for (session, list) in lists {
                let led = list.lead.as_ref().is_some_and(|l| ids.contains(&l.id));
                let next = list.tasks.iter().any(|t| t.state == TaskState::Next);
                if !list.paused && led && next {
                    owners.insert((ws.id.clone(), session.clone()));
                }
            }
        }
    }
    if owners.is_empty() {
        return;
    }
    let ids = ids.to_vec();
    let claims = plans(cx).claims.clone();
    crate::spawn(cx, async move |cx| {
        let _claiming = claims.lock().await;
        let paused = cx.update(|cx| {
            let core = crate::core(cx).clone();
            blocking::run(cx, move || {
                let mut paused = vec![];
                for owner in owners {
                    let Ok(list) = tasks::list(&core, &owner.0, &owner.1) else {
                        continue;
                    };
                    let should_pause = |list: &List| {
                        !list.paused
                            && list.lead.as_ref().is_some_and(|l| ids.contains(&l.id))
                            && list.tasks.iter().any(|t| t.state == TaskState::Next)
                    };
                    if !should_pause(&list) {
                        continue;
                    }
                    let done = tasks::change(&core, &owner.0, &owner.1, |list| {
                        if !should_pause(list) {
                            return Ok(false);
                        }
                        list.paused = true;
                        for task in &mut list.tasks {
                            if task.state == TaskState::Next {
                                (task.why, task.at_once) = (None, false);
                            }
                        }
                        Ok(true)
                    });
                    if matches!(done, Ok((_, true))) {
                        paused.push(owner);
                    }
                }
                paused
            })
        });
        let paused = paused.await;
        cx.update(|cx| {
            for owner in paused {
                changed(cx, &owner);
            }
        });
    })
    .detach();
}

/// `halt` for all the tasks of a mission.
pub(crate) fn halt_mission(cx: &mut App, session: &str) {
    halt_those(cx, |(id, _), _, _| id == session);
}

fn halt_those(cx: &mut App, hit: impl Fn(&Key, &Control, &App) -> bool) {
    let hit: Vec<Key> = (plans(cx).runs.iter())
        .filter(|(key, c)| hit(key, c, cx))
        .map(|(key, _)| key.clone())
        .collect();
    for key in hit {
        if let Some(c) = plans_mut(cx).runs.get_mut(&key) {
            c.halted = true;
        }
        end(cx, &key);
    }
}

/// Stops the tasks of a mission that goes.
pub(crate) fn stop_mission(cx: &mut App, session: &str) {
    let hit: Vec<Key> = (plans(cx).runs.keys())
        .filter(|(id, _)| id == session)
        .cloned()
        .collect();
    for key in hit {
        stop(cx, &key);
    }
}

/// How many tasks hold a place under the owner's limit.
pub(super) fn places(cx: &App) -> usize {
    let plans = plans(cx);
    let active = plans.runs.values().filter(|c| !c.rests).count();
    active.saturating_add(plans.reserved)
}

/// The chat that leads the task `worker` does.
pub(crate) fn lead_of(cx: &App, worker: EntityId) -> Option<String> {
    let mut runs = plans(cx).runs.values();
    let does = |c: &&Control| c.worker.as_ref().is_some_and(|w| w.entity_id() == worker);
    runs.find(does)?.lead.clone()
}

/// The title of the task `worker` does.
pub fn task_title(cx: &App, worker: EntityId) -> Option<String> {
    let mut runs = plans(cx).runs.values();
    let does = |c: &&Control| c.worker.as_ref().is_some_and(|w| w.entity_id() == worker);
    Some(runs.find(does)?.title.clone())
}

/// The lead goes on as the conversation of `s`.
pub(super) fn lead_moved(cx: &mut App, s: &Session, old: String) -> Task<Result<()>> {
    let (Some(owner), Some(new)) = (s.who.workset.clone(), lead(s)) else {
        return Task::ready(Ok(()));
    };
    let move_runs = |cx: &mut App, old: &str, new: &str| {
        let led = |c: &&mut Control| c.lead.as_deref() == Some(old);
        for run in plans_mut(cx).runs.values_mut().filter(led) {
            run.lead = Some(new.to_owned());
        }
    };
    let (old_run, new_run) = (old.clone(), new.id.clone());
    move_runs(cx, &old_run, &new_run);
    let done = change(cx, &owner, move |list| {
        if let Some(lead) = list.lead.as_mut().filter(|l| l.id == old) {
            *lead = new;
        }
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            done.await?;
            cx.update(|cx| {
                move_runs(cx, &old_run, &new_run);
                if plans(cx).passes.contains_key(&owner) {
                    look(cx, owner);
                }
            });
            Ok(())
        },
    )
}

/// Tasks that start from now on take the model and the effort of `s`, when it leads them.
pub(super) fn lead_works_on(s: &Session, cx: &mut App) {
    let owner = (s.who.workset.clone()).filter(|_| s.spec.session_chat && !s.is_mirror());
    let (Some(owner), Some(now)) = (owner, lead(s)) else {
        return;
    };
    let (core, (ws, id)) = (crate::core(cx).clone(), owner.clone());
    let saved = blocking::run(cx, move || {
        let other = |l: &Lead| l.id == now.id && (&l.model, &l.effort) != (&now.model, &now.effort);
        if !tasks::list(&core, &ws, &id)?
            .lead
            .as_ref()
            .is_some_and(other)
        {
            return Ok(false);
        }
        tasks::change(&core, &ws, &id, |list| {
            if let Some(lead) = list.lead.as_mut().filter(|l| l.id == now.id) {
                (lead.model, lead.effort) = (now.model, now.effort);
            }
            Ok(true)
        })
        .map(|(_, saved)| saved)
    });
    crate::spawn(cx, async move |cx| {
        let saved: Result<bool> = saved.await;
        cx.update(|cx| match saved {
            Ok(true) => changed(cx, &owner),
            Ok(false) => {}
            Err(e) => {
                let text = format!("The tasks do not know the new model of their chat. {e}");
                crate::activity::background(text, cx);
            }
        });
    })
    .detach();
}

/// The title of a task at work in one of `homes`, or in any of the mission's.
pub(crate) fn at_work(cx: &App, session: &str, homes: Option<&[&str]>) -> Option<String> {
    let hit = |((id, _), c): &(&Key, &Control)| match homes {
        Some(homes) => homes.contains(&c.home.as_str()),
        None => id == session,
    };
    plans(cx)
        .runs
        .iter()
        .find(hit)
        .map(|(_, c)| c.title.clone())
}

pub(crate) fn any(cx: &App) -> bool {
    !plans(cx).runs.is_empty()
}

pub(crate) fn titles(cx: &App) -> impl Iterator<Item = &str> {
    plans(cx).runs.values().map(|c| c.title.as_str())
}

#[cfg(test)]
mod tests;
