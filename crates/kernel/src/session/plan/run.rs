use std::collections::HashSet;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::said::Why;
use detached_core::sessions::tasks::StepReport;
use detached_core::sessions::tasks::tree::{self, Delivery};
use detached_core::sessions::tasks::{self, Lead, List, Run as Saved, State, Stuck, Task as Entry};
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, Shared, pending, select};
use futures::{FutureExt, StreamExt};
use gpui::{App, AsyncApp, Task};

use super::worker::{Turn, runs_on};
use super::{
    Control, Key, LOOK, Owner, change, changed, freed, look_later, plans, plans_mut, wake, work,
};
use crate::calls::ScopeId;
use crate::{blocking, clock, inbox, invalidate, keep_awake};

const ATTEMPTS: u32 = 5;
/// How long to wait for a limit whose reset the provider does not tell, in ms.
const LIMIT: u64 = 600_000;

pub(super) struct Run {
    pub(super) owner: Owner,
    pub(super) id: u32,
    pub(super) stopped: Shared<oneshot::Receiver<()>>,
    pokes: mpsc::UnboundedReceiver<()>,
    /// The lead was told that the last turn met a limit.
    told_limit: bool,
}

pub(super) struct Open {
    pub(super) list: List,
    pub(super) task: Entry,
    pub(super) run: Saved,
}

/// `placed` when `claim` gave the task its place under the owner's limit.
pub(super) fn start(cx: &mut App, owner: Owner, task: &Entry, lead: Option<&Lead>, placed: bool) {
    let (stop, stopped) = oneshot::channel();
    let (poke, pokes) = mpsc::unbounded();
    let mut run = Run {
        owner: owner.clone(),
        id: task.id,
        stopped: stopped.shared(),
        pokes,
        told_limit: false,
    };
    let key = run.key();
    let home = task.run.as_ref().map(|r| r.home.clone());
    let task_run = crate::spawn(cx, async move |cx| {
        let ended = run.execute(cx).await;
        cx.update(|cx| {
            plans_mut(cx).runs.remove(&run.key());
            keep_awake::refresh(cx);
            inbox::changed(cx);
            match ended {
                Ok(()) | Err(Error::Cancelled) => freed(cx, &run.owner, true),
                Err(e) => {
                    crate::activity::say(format!("A task stopped. {e}"), true, cx);
                    freed(cx, &run.owner, false);
                    look_later(cx, run.owner.clone());
                }
            }
        });
    });
    plans_mut(cx).runs.insert(
        key,
        Control {
            owner,
            title: task.title.clone(),
            home: home.unwrap_or_default(),
            lead: lead.map(|l| l.id.clone()),
            tree: None,
            stop: Some(stop),
            halted: false,
            rests: !placed,
            poke,
            worker: None,
            given: vec![],
            op: None,
            _run: task_run,
        },
    );
    keep_awake::refresh(cx);
    inbox::changed(cx);
}

impl Run {
    pub(super) fn key(&self) -> Key {
        (self.owner.1.clone(), self.id)
    }

    fn stopping(&self) -> bool {
        self.stopped.peek().is_some()
    }

    pub(super) fn control<'a>(&self, cx: &'a mut App) -> &'a mut Control {
        let control = plans_mut(cx).runs.get_mut(&self.key());
        control.expect("a run keeps its control until it ends")
    }

    async fn execute(&mut self, cx: &mut AsyncApp) -> Result<()> {
        loop {
            if self.stopping() {
                return Ok(());
            }
            if cx.update(|cx| self.control(cx).halted) {
                return self.pause(cx).await;
            }
            let open = match self.open(cx).await {
                Ok(Some(open)) => open,
                Ok(None) => return Ok(()),
                Err(Error::Cancelled) => continue,
                Err(e) => return self.stuck(cx, e.into()).await,
            };
            let told = !open.run.notes.is_empty();
            if let Some(question) = open.run.question.clone().filter(|_| !told) {
                if (open.list.lead.is_none() || open.task.why.is_none())
                    && self.ask(cx, &open, question).await?
                {
                    return Ok(());
                }
                self.rest(cx);
                self.wait(cx, None).await;
            } else if let Some(report) = open.run.reported.clone().filter(|_| !told) {
                if self.deliver(cx, open, report).await? {
                    return Ok(());
                }
            } else if let Some(at) = self.still_limited(cx, &open).await {
                self.told_limit = true;
                self.limited(cx, &open, Some(at)).await?;
            } else if self.place(cx, &open).await? && self.turn(cx, open).await? {
                return Ok(());
            }
        }
    }

    /// Until something changed in the list, or `after`.
    async fn wait(&mut self, cx: &AsyncApp, after: Option<Duration>) {
        let timer = match after {
            Some(after) => cx.background_executor().timer(after).boxed_local(),
            None => pending().boxed_local(),
        };
        let news = select(self.pokes.next(), self.stopped.clone());
        _ = select(timer, news).await;
        while self.pokes.try_recv().is_ok() {}
    }

    /// Gives its place under the owner's limit back, for the next one to take at once.
    fn rest(&self, cx: &mut AsyncApp) {
        cx.update(|cx| {
            if !std::mem::replace(&mut self.control(cx).rests, true) {
                freed(cx, &self.owner, true);
            }
        });
    }

    /// Takes a place under the owner's limit unless the task has one; false when there was none.
    async fn place(&mut self, cx: &mut AsyncApp, open: &Open) -> Result<bool> {
        let full = cx.update(|cx| {
            if !self.control(cx).rests {
                return None;
            }
            let full = work::room(cx) == 0;
            self.control(cx).rests = full;
            full.then(|| work::waits(cx))
        });
        let Some(full) = full else {
            return Ok(true);
        };
        if open.task.why.as_ref() != Some(&full) {
            self.save(cx, |task, _| task.why = Some(full)).await?;
        }
        self.wait(cx, Some(LOOK)).await;
        Ok(false)
    }

    /// When the limit resets that the task waited for as the app quit.
    async fn still_limited(&self, cx: &AsyncApp, open: &Open) -> Option<u64> {
        if !matches!(open.task.why, Some(Why::Limit(_))) || !open.run.notes.is_empty() {
            return None;
        }
        let (list, task) = (open.list.clone(), open.task.clone());
        let limit = cx.update(|cx| {
            let (core, now) = (crate::core(cx).clone(), clock::now(cx));
            blocking::run(cx, move || {
                let (provider, model) = runs_on(&core, &list, &task);
                tasks::limit(&core, &provider, model.as_deref(), now)
            })
        });
        limit.await
    }

    /// Says that the task waits for a limit, to the lead once, and waits for it.
    async fn limited(&mut self, cx: &mut AsyncApp, open: &Open, resets: Option<u64>) -> Result<()> {
        self.rest(cx);
        let why = tasks::waits_for_limit(resets);
        let text = format!(
            "Task {}, {}: {why}.\n\nWait, or put it in `later` with `track` and then give it another \
             agent or model.",
            self.id, open.task.title,
        );
        let saved = self.save(cx, |task, _| task.why = Some(why)).await?;
        if saved && !self.told_limit {
            self.wake(cx, &open.list, text);
        }
        self.told_limit = true;
        let at = resets.unwrap_or_else(|| cx.update(|cx| clock::now(cx)) + LIMIT);
        self.wait_for_limit(cx, at, open).await?;
        self.save(cx, |task, _| task.why = None).await.map(|_| ())
    }

    /// Until the limit resets at `at`, or the task is told something or goes to another agent or model.
    async fn wait_for_limit(&mut self, cx: &AsyncApp, at: u64, open: &Open) -> Result<()> {
        let mut reset = clock::until(at, cx).boxed_local();
        loop {
            let news = select(self.pokes.next(), self.stopped.clone());
            if let Either::Left(_) = select(&mut reset, news).await {
                return Ok(());
            }
            if self.stopping() || cx.update(|cx| self.control(cx).halted) {
                return Ok(());
            }
            let (was, id) = ((open.list.clone(), open.task.clone()), self.id);
            let (ws, session) = self.owner.clone();
            let changed = cx.update(|cx| {
                let core = crate::core(cx).clone();
                blocking::run(cx, move || {
                    let list = tasks::list(&core, &ws, &session)?;
                    let task = list.task(id).filter(|t| t.state == State::Now);
                    Ok::<_, Error>(task.is_none_or(|task| {
                        task.run.as_ref().is_some_and(|run| !run.notes.is_empty())
                            || runs_on(&core, &list, task) != runs_on(&core, &was.0, &was.1)
                    }))
                })
            });
            if changed.await? {
                return Ok(());
            }
        }
    }

    /// The task with its worktree; None once it should no longer run.
    async fn open(&self, cx: &mut AsyncApp) -> Result<Option<Open>> {
        let (owner, task_id) = (self.owner.clone(), self.id);
        let opened = cx.update(|cx| {
            let op = blocking::QueryId::new(cx);
            let op_id = op.id;
            self.control(cx).op = Some(op);
            let core = crate::core(cx).clone();
            blocking::run(cx, move || {
                let at = (owner.0.as_str(), owner.1.as_str());
                let list = tasks::list(&core, at.0, at.1)?;
                let Some(task) = list.task(task_id).filter(|t| t.state == State::Now) else {
                    return Ok(None);
                };
                let made = core.op(op_id, |cancel| tree::open(&core, at, task, cancel))?;
                let (list, run) = tasks::change(&core, at.0, at.1, |list| {
                    let task = list.tasks.iter_mut().find(|t| t.id == task_id);
                    Ok(task.filter(|t| t.state == State::Now).map(|task| {
                        let run = task.run.get_or_insert_default();
                        (run.home, run.tree) = (made.home.clone(), made.tree.clone());
                        (run.branch, run.base) = (made.branch.clone(), made.base.clone());
                        run.clone()
                    }))
                })?;
                match run {
                    Some(run) => {
                        Ok(list
                            .task(task_id)
                            .cloned()
                            .map(|task| Open { list, task, run }))
                    }
                    None => tree::remove(&core, &made).map(|_| None),
                }
            })
        });
        let opened: Result<Option<Open>> = opened.await;
        cx.update(|cx| {
            let tree = (opened.as_ref().ok()).and_then(|o| Some(o.as_ref()?.run.tree.clone()));
            let control = self.control(cx);
            control.op = None;
            if tree.is_some() {
                control.tree = tree;
            }
        });
        opened
    }

    /// Changes the task while it should run; false once it should not.
    pub(super) async fn save(
        &self,
        cx: &mut AsyncApp,
        f: impl FnOnce(&mut Entry, &mut Saved) + Send + 'static,
    ) -> Result<bool> {
        cx.update(|cx| self.saving(cx, f)).await
    }

    pub(super) fn saving(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut Entry, &mut Saved) + Send + 'static,
    ) -> Task<Result<bool>> {
        let id = self.id;
        change(cx, &self.owner, move |list| {
            let task = list.tasks.iter_mut().find(|t| t.id == id);
            let Some(task) = task.filter(|t| t.state == State::Now) else {
                return false;
            };
            let mut run = task.run.take().unwrap_or_default();
            f(task, &mut run);
            task.run = Some(run);
            true
        })
    }

    /// One turn of the worker; true ends the run.
    async fn turn(&mut self, cx: &mut AsyncApp, open: Open) -> Result<bool> {
        let turn = self.work(cx, &open).await;
        if self.stopping() {
            return Ok(true);
        }
        self.told_limit &= matches!(turn, Turn::Limited(_));
        match turn {
            Turn::Reported(report) => {
                self.save(cx, |_, run| run.reported = Some(report)).await?;
            }
            Turn::Asked(question) => {
                if self.ask(cx, &open, question).await? {
                    return Ok(true);
                }
                self.rest(cx);
            }
            Turn::Limited(resets) => self.limited(cx, &open, resets).await?,
            Turn::Gone => return Ok(true),
            Turn::Halted => {
                self.pause(cx).await?;
                return Ok(true);
            }
            Turn::Hopeless(why) => {
                self.stuck(cx, why).await?;
                return Ok(true);
            }
            Turn::Failed(why) => return self.failed(cx, why).await,
        }
        Ok(false)
    }

    /// Brings the reported work into the mission's branch; true ends the run.
    async fn deliver(&mut self, cx: &mut AsyncApp, open: Open, report: StepReport) -> Result<bool> {
        let repo = open
            .task
            .repo
            .clone()
            .unwrap_or_else(|| open.run.home.clone());
        let turn = cx.update(|cx| plans_mut(cx).lands.entry(repo).or_default().clone());
        let turn = match select(turn.lock().boxed_local(), self.stopped.clone()).await {
            Either::Left((turn, _)) => turn,
            Either::Right(_) => return Ok(true),
        };
        let checks = "Its work is checked with the rest";
        self.save(cx, |task, _| task.why = Some(checks.into()))
            .await?;
        let delivered = cx.update(|cx| {
            let op = blocking::QueryId::new(cx);
            let id = op.id;
            self.control(cx).op = Some(op);
            let (core, task, run) = (crate::core(cx).clone(), open.task.clone(), open.run.clone());
            blocking::run(cx, move || {
                core.op(id, |cancel| {
                    tree::deliver(&core, &task, &run, &report, cancel)
                })
            })
        });
        let delivered = delivered.await;
        drop(turn);
        cx.update(|cx| {
            self.control(cx).op = None;
            let scope = ScopeId::local(self.owner.0.clone());
            invalidate::checked(cx, &scope, &open.run.tree);
            if matches!(delivered, Ok(Delivery::Done(_))) {
                invalidate::status_family(cx, &scope, &open.run.home);
            } else {
                invalidate::status_in(cx, &scope, &open.run.home).detach();
            }
        });
        match delivered {
            Ok(Delivery::Done(said)) => self.done(cx, said).await.map(|()| true),
            Ok(Delivery::Again(why)) => self.failed(cx, why).await,
            Ok(Delivery::Blocked(why)) => {
                self.rest(cx);
                self.save(cx, |task, _| task.why = Some(why.into())).await?;
                self.wait(cx, Some(LOOK)).await;
                Ok(false)
            }
            Err(Error::Cancelled) => Ok(false),
            Err(e) => self.stuck(cx, e.into()).await.map(|()| true),
        }
    }

    async fn done(&self, cx: &mut AsyncApp, said: String) -> Result<()> {
        let id = self.id;
        let done = cx.update(|cx| {
            change(cx, &self.owner, move |list| {
                let Some(title) = list.task(id).map(|t| t.title.clone()) else {
                    return Ok(());
                };
                if list.lead.is_some() {
                    list.news
                        .push(format!("Task {id} is done: {title}. {said}"));
                }
                list.close(id, State::Done)?;
                if let Some(task) = list.tasks.iter_mut().find(|t| t.id == id) {
                    task.report = Some(said);
                }
                Ok(())
            })
        });
        done.await?
    }

    /// Sends the work back to its worker with `why`; true once it is stuck.
    async fn failed(&self, cx: &mut AsyncApp, why: Stuck) -> Result<bool> {
        let words = why.to_agent();
        let id = self.id;
        let again = cx.update(|cx| {
            change(cx, &self.owner, move |list| {
                let task = list.tasks.iter_mut().find(|t| t.id == id)?;
                let run = task.run.as_mut().filter(|_| task.state == State::Now)?;
                run.attempts += 1;
                run.reported = None;
                run.notes.push(words);
                task.why = None;
                Some(run.attempts < ATTEMPTS)
            })
        });
        match again.await? {
            Some(true) => Ok(false),
            Some(false) => self.stuck(cx, why).await.map(|()| true),
            None => Ok(true),
        }
    }

    /// Records `question` and wakes the lead, or leaves the task waiting for the owner when none leads.
    async fn ask(&self, cx: &mut AsyncApp, open: &Open, question: String) -> Result<bool> {
        if open.list.lead.is_none() {
            self.save(cx, move |task, run| {
                (task.state, task.why, task.at_once) =
                    (State::Waiting, Some(question.into()), false);
                run.question = None;
            })
            .await?;
            return Ok(true);
        }
        let why = format!("Asked the lead: {question}");
        let asked = question.clone();
        let saved = self.save(cx, |task, run| {
            task.why = Some(why.into());
            run.question = Some(asked);
        });
        if saved.await? {
            let text = format!(
                "The worker of task {}, {}, asks:\n{question}\n\nAnswer with `track`: the \
                 task's id and a `note`. When only the owner can decide, set its state to \
                 `waiting` and say what in `why`.",
                self.id, open.task.title,
            );
            self.wake(cx, &open.list, text);
        }
        Ok(false)
    }

    async fn stuck(&self, cx: &mut AsyncApp, why: Stuck) -> Result<()> {
        let (id, words) = (self.id, why.to_person());
        let done = cx.update(|cx| {
            change(cx, &self.owner, move |list| {
                let task = list.tasks.iter_mut().find(|t| t.id == id);
                let task = task.filter(|t| t.state == State::Now)?;
                (task.state, task.why, task.at_once) = (State::Stuck, Some(words.into()), false);
                let task = task.clone();
                list.told();
                Some((task, list.clone()))
            })
        });
        let Some((task, list)) = done.await? else {
            return Ok(());
        };
        let at = task.run.filter(|r| !r.tree.is_empty());
        let at = at.map_or(String::new(), |r| {
            format!("\n\nIts work so far is on {} in {}.", r.branch, r.tree)
        });
        let text = format!(
            "Task {id} is stuck: {}\n{}{at}\n\nWith `track`, give it a `note` to let its worker \
             go on, change it, split it, or set it to `waiting` when only the owner can decide.",
            task.title,
            why.to_agent(),
        );
        self.wake(cx, &list, text);
        Ok(())
    }

    /// The owner pressed Stop.
    async fn pause(&self, cx: &mut AsyncApp) -> Result<()> {
        let id = self.id;
        let done = cx.update(|cx| {
            change(cx, &self.owner, move |list| {
                list.paused = true;
                let task = list.tasks.iter_mut().find(|t| t.id == id);
                if let Some(task) = task.filter(|t| t.state == State::Now) {
                    (task.state, task.why, task.at_once) = (State::Next, None, false);
                }
            })
        });
        done.await
    }

    pub(super) fn lead(&self, cx: &mut App, list: &List) -> Option<String> {
        self.control(cx)
            .lead
            .clone()
            .or_else(|| list.lead.as_ref().map(|lead| lead.id.clone()))
    }

    fn wake(&self, cx: &mut AsyncApp, list: &List, text: String) {
        cx.update(|cx| {
            if let Some(lead) = self.lead(cx, list) {
                wake(cx, &self.owner, &lead, text);
            }
        });
    }
}

/// What to tell the lead of the tasks that began to wait for a usage limit.
pub(super) fn limit_waits(before: &List, list: &List) -> Option<String> {
    fn why(t: &Entry) -> Option<&Why> {
        let waits = t.state == State::Next && matches!(t.why, Some(Why::Limit(_)));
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

/// Removes worktrees of closed tasks outside the claims lock.
pub(super) async fn clean_over(cx: &mut AsyncApp, owner: &Owner, list: List) -> Result<()> {
    let cleaned = cx.update(|cx| {
        let core = crate::core(cx).clone();
        let open: HashSet<String> = (plans(cx).runs.values())
            .filter_map(|c| c.tree.clone())
            .collect();
        let (ws, id) = owner.clone();
        let over = list.over.clone();
        let titles: Vec<_> = list.tasks.iter().map(|t| (t.id, t.title.clone())).collect();
        blocking::run(cx, move || {
            let (mut gone, mut stays) = (vec![], vec![]);
            for run in over.iter().filter(|run| !open.contains(&run.tree)) {
                let Ok(kept) = tree::remove(&core, run) else {
                    continue;
                };
                let task_id = run.branch.rsplit('/').next().and_then(|n| n.parse().ok());
                let title = task_id
                    .and_then(|n: u32| {
                        titles
                            .iter()
                            .find(|(id, _)| *id == n)
                            .map(|(_, t)| t.as_str())
                    })
                    .unwrap_or("A task");
                stays.extend(kept.iter().map(|branch| tree::stays(title, branch)));
                gone.push(run.clone());
            }
            if !gone.is_empty() {
                tasks::change(&core, &ws, &id, |list| {
                    list.over.retain(|run| !gone.contains(run));
                    Ok(())
                })?;
            }
            Ok::<_, Error>((!gone.is_empty(), stays))
        })
    });
    let (removed, stays) = cleaned.await?;
    if removed || !stays.is_empty() {
        cx.update(|cx| {
            if removed {
                changed(cx, owner);
            }
            for text in &stays {
                crate::activity::say(text.clone(), false, cx);
            }
            if !stays.is_empty()
                && let Some(lead) = &list.lead
            {
                wake(cx, owner, &lead.id, stays.join("\n"));
            }
        });
    }
    Ok(())
}
