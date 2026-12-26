//! Finishing a mission: what is left of it, then its agents and processes stop, its worktrees
//! without changes go and it moves to History.

pub(super) mod drafts;
mod left;
mod plan;
mod steps;
mod view;

use crate::window;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::sessions::MAIN;
use detached_core::sessions::finish::{Edit, Job, Outcome, Record, Summary, Target};
use futures::channel::oneshot;
use gpui_kit::{
    AnyView, App, AppContext, AsyncApp, AsyncWindowContext, Context, Entity, Subscription, Task,
    WeakEntity, Window,
};
use kernel::calls::Scope;
use kernel::own::{owned, set_own};
use kernel::workspace::Workspace;
use kernel::{activity, ui_state};
use kit::controls::{FieldEvent, FieldState};

use crate::settings;
use left::{Left, Stock};

/// How long the merge requests are waited for before the sheet shows without them.
const PATIENCE: Duration = Duration::from_secs(3);

pub(super) const FIELDS: [&str; 4] = ["Goal", "Result", "Checks", "What remains"];

/// Holds the sheet over the window.
struct Finish(Option<Entity<Sheet>>);

pub(super) fn overlay(_: &mut Window, cx: &mut App) -> AnyView {
    let view = cx.new(|_| Finish(None));
    set_own(view.downgrade(), cx);
    view.into()
}

/// Finishes the mission, or every mission of the workspace; asks only when something is left.
pub(crate) fn open(session: Option<String>, window: &mut Window, cx: &mut App) {
    let target = session.map_or(Target::Workspace, Target::Session);
    show(target, None, window, cx);
}

fn close(cx: &mut App) {
    set(None, cx);
}

fn set(sheet: Option<Entity<Sheet>>, cx: &mut App) {
    let shown = owned::<WeakEntity<Finish>>(cx).and_then(WeakEntity::upgrade);
    if let Some(shown) = shown {
        shown.update(cx, |shown, cx| {
            shown.0 = sheet;
            cx.notify();
        });
    }
}

/// Opens each conductor's proposal in the window that opens its workspace; with no window they are
/// refused.
pub(crate) fn watch(cx: &mut App) {
    let show_waiting = |cx: &mut App| {
        let windows = window::mains(cx);
        if windows.is_empty() {
            for proposal in kernel::finish::take(cx, None) {
                let _ = proposal.done.send(Err(kernel::finish::NO_FORM.into()));
            }
        }
        for window in windows {
            _ = window.update(cx, |_, window, cx| {
                let Some(open) = Workspace::get(cx).id().map(str::to_owned) else {
                    return;
                };
                for proposal in kernel::finish::take(cx, Some(&open)) {
                    let target = Target::Session(proposal.session);
                    let said = Some((proposal.summary, proposal.done));
                    show(target, said, window, cx);
                }
            });
        }
    };
    // The workspace exists once a session proposes, not yet when features register.
    let mut watching = false;
    kernel::finish::observe(cx, move |cx| {
        if !std::mem::replace(&mut watching, true) {
            kernel::workspace::observe_all(cx, show_waiting).detach();
        }
        show_waiting(cx);
    })
    .detach();
}

type Said = (Summary, oneshot::Sender<kernel::finish::Answer>);

fn show(target: Target, said: Option<Said>, window: &mut Window, cx: &mut App) {
    let sheet = cx.new(|cx| Sheet::new(target, said, window, cx));
    set(Some(sheet), cx);
}

struct Sheet {
    scope: Scope,
    workspace: String,
    target: Target,
    words: [Entity<FieldState>; 4],
    /// Whether the words for History show.
    says: bool,
    history: Option<Vec<Record>>,
    stock: Stock,
    /// Whether the worktrees without changes go.
    remove: bool,
    done: Option<oneshot::Sender<kernel::finish::Answer>>,
    /// Until something needs an answer there is nothing on screen.
    shown: bool,
    busy: bool,
    error: Option<String>,
    _fill: Option<Task<()>>,
    _task: Option<Task<()>>,
    _patience: Task<()>,
    _workspace: Subscription,
    _typed: [Subscription; 4],
}

impl Sheet {
    fn new(
        target: Target,
        said: Option<Said>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let workspace = w.name(cx).unwrap_or(&scope.id().workspace).to_owned();
        let missions = plan::missions(scope.id(), &target, cx).into_iter();
        let missions: Vec<_> = missions.cloned().collect();
        let (proposed, done) = said.unzip();
        let words = FIELDS.map(|label| cx.new(|cx| FieldState::new(window, cx).placeholder(label)));
        let _typed = std::array::from_fn(|i| {
            cx.subscribe(&words[i], move |sheet: &mut Self, field, e, cx| {
                if matches!(e, FieldEvent::Change) {
                    let mut typed = sheet.typed(cx).unwrap_or_default();
                    typed[i] = field.read(cx).value().to_string();
                    ui_state::set(&sheet.note_key(), typed, cx);
                }
            })
        });
        let mut sheet = Self {
            stock: Stock::new(&scope, &missions, cx),
            scope,
            workspace,
            words,
            says: done.is_some(),
            history: None,
            remove: true,
            shown: done.is_some(),
            done,
            target,
            busy: false,
            error: None,
            _fill: None,
            _task: None,
            _patience: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PATIENCE).await;
                let _ = this.update(cx, |sheet, cx| {
                    sheet.shown |= !sheet.busy;
                    cx.notify();
                });
            }),
            _workspace: Workspace::observe(cx, |_: &mut Sheet, cx| cx.notify()),
            _typed,
        };
        sheet.read(window, cx);
        sheet.fill(proposed, window, cx);
        sheet
    }

    /// Where the words typed here wait until a finish took them.
    fn note_key(&self) -> String {
        let mission = match &self.target {
            Target::Session(id) => id,
            Target::Workspace => MAIN,
        };
        self.scope.id().ui_key("finish.note", &[mission])
    }

    fn typed(&self, cx: &App) -> Option<[String; 4]> {
        ui_state::get(&self.note_key(), cx)
    }

    /// Starts the words with the ones typed here before, then the agent's, then the mission's goal
    /// and open tasks.
    fn fill(&mut self, proposed: Option<Summary>, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        self.says |= typed.is_some();
        let draft = match self.target.clone() {
            Target::Session(id) => self.scope.finish_draft(cx, id),
            Target::Workspace => Task::ready(Ok(Summary::default())),
        };
        self._fill = Some(cx.spawn_in(window, async move |this, cx| {
            let words = |s: Summary| [s.goal, s.outcome, s.checks, s.remaining];
            let said = [typed, proposed.map(words), draft.await.ok().map(words)];
            let _ = this.update_in(cx, |sheet, window, cx| {
                for (i, field) in sheet.words.iter().enumerate() {
                    let mut texts = said.iter().flatten().map(|said| &said[i]);
                    if let Some(text) = texts.find(|text| !text.is_empty())
                        && field.read(cx).value().is_empty()
                    {
                        field.update(cx, |input, cx| input.set_value(text.clone(), window, cx));
                    }
                }
                sheet._fill = None;
                sheet.decide(window, cx);
            });
        }));
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.scope.work_history(cx);
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |sheet, window, cx| {
                match result {
                    Ok(history) => {
                        sheet.history = Some(history);
                        sheet.error = None;
                    }
                    Err(error) => {
                        sheet.error = Some(error.to_string());
                        sheet.shown = true;
                    }
                }
                sheet.decide(window, cx);
            });
        }));
    }

    fn landed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let sheet = cx.entity().downgrade();
        if let Some(window) = crate::window::main_window(cx) {
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    sheet.update(cx, |sheet, cx| sheet.decide(window, cx))
                });
            });
        }
    }

    fn left(&self, cx: &App) -> Vec<Left> {
        let mut left = self.stock.left(&self.scope, cx);
        left.extend(left::running(&self.scope, &self.target, cx));
        left
    }

    fn pending(&self) -> Option<Record> {
        plan::last_pending(self.history.as_ref()?, &self.target)
    }

    /// Shows the sheet once something is left; finishes when nothing is.
    fn decide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.shown || self.busy || self.history.is_none() || self._fill.is_some() {
            return;
        }
        let asks = self.target != Target::Workspace && self.scope.is_connected();
        if !asks || self.pending().is_some() || !self.left(cx).is_empty() {
            self.shown = true;
        } else if self.stock.ready(cx) {
            self.run(window, cx);
        }
    }

    fn remember(&mut self, record: &Record, cx: &mut Context<Self>) {
        let history = self.history.get_or_insert_with(Vec::new);
        history.retain(|r| r.id != record.id);
        history.push(record.clone());
        cx.notify();
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let begin = Edit::Begin {
            jobs: plan::jobs(self.scope.id(), &self.target, cx),
            target: self.target.clone(),
            summary: self.summary(cx),
        };
        let (scope, saved, remove) = (self.scope.clone(), self.pending(), self.remove);
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = finish(&this, &scope, saved.map(|r| r.id), begin, cx).await;
            if let (Ok(record), true) = (&result, remove) {
                clear(scope, record, cx);
            }
            let _ = this.update_in(cx, |sheet, _, cx| {
                sheet.busy = false;
                match result {
                    Ok(record) => {
                        ui_state::remove(&sheet.note_key(), cx);
                        activity::say(done_words(&record), false, cx);
                        close(cx);
                    }
                    Err(e) => {
                        sheet.error = Some(e.to_string());
                        sheet.shown = true;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Closes the sheet and lets go of a finish that stopped on the way.
    fn cancel(&self, cx: &mut Context<Self>) {
        if let Some(record) = self.pending() {
            let drop = self.scope.edit_finish(cx, Edit::Drop { id: record.id });
            kernel::spawn(cx, async move |cx| {
                if let Err(e) = drop.await {
                    cx.update(|cx| activity::say(e.to_string(), true, cx));
                }
            })
            .detach();
        }
        close(cx);
    }

    fn summary(&self, cx: &App) -> Summary {
        let words = self.words.each_ref();
        let [goal, outcome, checks, remaining] =
            words.map(|field| field.read(cx).value().trim().to_string());
        Summary {
            goal,
            outcome,
            checks,
            remaining,
        }
    }
}

fn done_words(record: &Record) -> String {
    let mut names = record.jobs.iter().filter_map(|job| match job {
        Job::Archive { name, .. } => Some(name.as_str()),
        _ => None,
    });
    match (names.next(), names.count()) {
        (Some(name), 0) => format!("Finished: {name}. It is in History."),
        (_, more) => format!("Finished {} missions. They are in History.", more + 1),
    }
}

/// Removes the worktrees that hold nothing of their own.
fn clear(scope: Scope, record: &Record, cx: &mut AsyncWindowContext) {
    let sessions = record.jobs.iter().filter_map(|job| match job {
        Job::Archive { session, .. } => Some(session.clone()),
        _ => None,
    });
    let sessions: Vec<_> = sessions.collect();
    let clear = async move |cx: &mut AsyncApp| {
        for id in sessions {
            let rows = cx
                .update(|cx| scope.inspect_worktrees(cx, id.clone()))
                .await;
            let rows = match rows {
                Ok(rows) => rows,
                Err(e) => {
                    cx.update(|cx| activity::say(e.to_string(), true, cx));
                    continue;
                }
            };
            for (member, lost) in rows {
                if !lost.is_ok_and(|lost| lost.clean()) {
                    continue;
                }
                let (how, tag) = ((false, false), detached_core::backend::random());
                let done = cx.update(|cx| {
                    settings::remove_member((&scope, id.clone()), member, how, tag, cx)
                });
                if let Err(e) = done.await {
                    cx.update(|cx| activity::say(e, true, cx));
                }
            }
        }
    };
    let _ = cx.update(|_, cx| kernel::spawn(cx, clear).detach());
}

/// Does the jobs of the finish `saved` stopped at, or of a new one.
async fn finish(
    sheet: &WeakEntity<Sheet>,
    scope: &Scope,
    saved: Option<String>,
    begin: Edit,
    cx: &mut AsyncWindowContext,
) -> Result<Record> {
    let gone = |_| Error::Cancelled;
    let mut record = match saved {
        // An acknowledgement can be lost after the host persisted a step.
        Some(id) => {
            let history = cx.update(|_, cx| scope.work_history(cx)).map_err(gone)?;
            let found = history.await?.into_iter().find(|r| r.id == id);
            found.ok_or_else(|| Error::Other("Someone else finished this meanwhile.".into()))?
        }
        None => {
            let edit = cx.update(|_, cx| scope.edit_finish(cx, begin));
            edit.map_err(gone)?.await?
        }
    };
    let _ = sheet.update(cx, |sheet, cx| {
        sheet.remember(&record, cx);
        // The agent waits on this call, so it hears the owner's yes before its own stop.
        if let Some(done) = sheet.done.take() {
            let _ = done.send(Ok(()));
        }
    });
    if record.completed.is_some() {
        return Ok(record);
    }
    let roster = record.jobs.clone();
    let new = cx.update(|_, cx| {
        let known = |job: &Job| roster.iter().any(|old| old.key() == job.key());
        let mut jobs = plan::jobs(scope.id(), &record.target, cx).into_iter();
        jobs.find(|job| matches!(job, Job::Agent { .. } | Job::Process { .. }) && !known(job))
    });
    if let Some(job) = new.map_err(gone)? {
        let what = plan::label(&job);
        return Err(Error::Other(format!(
            "Meanwhile new work began: {what}. Let it end first."
        )));
    }
    for job in roster {
        let key = job.key();
        if matches!(record.results.get(&key), Some(Outcome::Confirmed(_))) {
            continue;
        }
        let outcome = steps::execute(scope, &record, job, cx)
            .await
            .map_or_else(|e| Outcome::Failed(e.to_string()), Outcome::Confirmed);
        let failed = match &outcome {
            Outcome::Failed(why) => Some(why.clone()),
            Outcome::Confirmed(_) => None,
        };
        let edit = Edit::Record {
            id: record.id.clone(),
            key,
            outcome,
        };
        let edit = cx.update(|_, cx| scope.edit_finish(cx, edit));
        record = edit.map_err(gone)?.await?;
        let _ = sheet.update(cx, |sheet, cx| sheet.remember(&record, cx));
        if let Some(error) = failed {
            return Err(Error::Other(error));
        }
    }
    Ok(record)
}
