//! Finishing a mission: what is left of it, then its agents and processes stop, its worktrees
//! without changes go and it moves to History.

mod drafts;
mod left;
mod plan;
mod steps;
mod view;

use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::sessions::finish::{Edit, Job, Outcome, Record, Summary, Target};
use futures::channel::oneshot;
use gpui_kit::{
    AnyView, App, AppContext, AsyncApp, AsyncWindowContext, Context, Entity, Global, Subscription,
    Task, WeakEntity, Window,
};
use kernel::activity;
use kernel::calls::Scope;
use kernel::workspace::Workspace;
use kit::controls::FieldState;

use left::{Left, Stock};

/// How long the merge requests are waited for before the sheet shows without them.
const PATIENCE: Duration = Duration::from_secs(3);

const FIELDS: [&str; 4] = ["Goal", "Result", "Checks", "What remains"];

/// Holds the sheet over the window.
struct Finish(Option<Entity<Sheet>>);

struct Shown(WeakEntity<Finish>);

impl Global for Shown {}

pub(super) fn overlay(_: &mut Window, cx: &mut App) -> AnyView {
    let view = cx.new(|_| Finish(None));
    cx.set_global(Shown(view.downgrade()));
    view.into()
}

/// Finishes the mission, or every mission of the workspace; asks only when something is left.
pub(crate) fn open(session: Option<String>, window: &mut Window, cx: &mut App) {
    let target = session.map_or(Target::Workspace, Target::Session);
    show(Some(target), None, window, cx);
}

/// What was finished before.
pub(crate) fn history(window: &mut Window, cx: &mut App) {
    show(None, None, window, cx);
}

fn close(cx: &mut App) {
    set(None, cx);
}

fn set(sheet: Option<Entity<Sheet>>, cx: &mut App) {
    let shown = cx.try_global::<Shown>().and_then(|s| s.0.upgrade());
    if let Some(shown) = shown {
        shown.update(cx, |shown, cx| {
            shown.0 = sheet;
            cx.notify();
        });
    }
}

/// Opens each conductor's proposal once its workspace is open; with no window they are refused.
pub(crate) fn watch(cx: &mut App) {
    let show_waiting = |cx: &mut App| {
        let window = cx.active_window().or_else(|| cx.windows().first().copied());
        let open = Workspace::get(cx).id().map(str::to_owned);
        let proposals = match (&window, &open) {
            (None, _) => kernel::finish::take(cx, None),
            (_, Some(open)) => kernel::finish::take(cx, Some(open)),
            _ => return,
        };
        for proposal in proposals {
            let Some(window) = window else {
                let _ = proposal.done.send(Err(kernel::finish::NO_FORM.into()));
                continue;
            };
            window
                .update(cx, |_, window, cx| {
                    let target = Target::Session(proposal.session);
                    let said = Some((proposal.summary, proposal.done));
                    show(Some(target), said, window, cx);
                })
                .ok();
        }
    };
    // The workspace exists once a session proposes, not yet when features register.
    let mut watching = false;
    kernel::finish::observe(cx, move |cx| {
        if !std::mem::replace(&mut watching, true) {
            cx.observe(&Workspace::global(cx), move |_, cx| show_waiting(cx))
                .detach();
        }
        show_waiting(cx);
    })
    .detach();
}

type Said = (Summary, oneshot::Sender<kernel::finish::Answer>);

fn show(target: Option<Target>, said: Option<Said>, window: &mut Window, cx: &mut App) {
    let sheet = cx.new(|cx| Sheet::new(target, said, window, cx));
    set(Some(sheet), cx);
}

struct Sheet {
    scope: Scope,
    workspace: String,
    /// None shows what was finished before.
    target: Option<Target>,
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
}

impl Sheet {
    fn new(
        target: Option<Target>,
        said: Option<Said>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let workspace = w.name(cx).unwrap_or(&scope.id().workspace).to_owned();
        let missions = target.as_ref().map(|target| {
            let sets = plan::missions(scope.id(), target, cx);
            sets.into_iter().cloned().collect::<Vec<_>>()
        });
        let (proposed, done) = said.unzip();
        let mut sheet = Self {
            stock: Stock::new(&scope, &missions.unwrap_or_default(), cx),
            scope,
            workspace,
            words: FIELDS.map(|label| cx.new(|cx| FieldState::new(window, cx).placeholder(label))),
            says: done.is_some(),
            history: None,
            remove: true,
            shown: done.is_some() || target.is_none(),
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
        };
        sheet.read(window, cx);
        sheet.fill(proposed, window, cx);
        sheet
    }

    /// Starts the words with the agent's, and the empty ones with the mission's goal and open tasks.
    fn fill(&mut self, proposed: Option<Summary>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Target::Session(id)) = self.target.clone() else {
            return;
        };
        let draft = self.scope.finish_draft(cx, id);
        let proposed = proposed.unwrap_or_default();
        self._fill = Some(cx.spawn_in(window, async move |this, cx| {
            let draft = draft.await.unwrap_or_default();
            let texts = [
                (proposed.goal, draft.goal),
                (proposed.outcome, draft.outcome),
                (proposed.checks, draft.checks),
                (proposed.remaining, draft.remaining),
            ]
            .map(|(said, drafted)| if said.is_empty() { drafted } else { said });
            let _ = this.update_in(cx, |sheet, window, cx| {
                for (field, text) in sheet.words.iter().zip(texts) {
                    if field.read(cx).value().is_empty() {
                        field.update(cx, |input, cx| input.set_value(text, window, cx));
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
        let Some(target) = &self.target else {
            return vec![];
        };
        let mut left = self.stock.left(&self.scope, cx);
        left.extend(left::running(&self.scope, target, cx));
        left
    }

    fn pending(&self) -> Option<Record> {
        plan::last_pending(self.history.as_ref()?, self.target.as_ref()?)
    }

    /// Shows the sheet once something is left; finishes when nothing is.
    fn decide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.shown || self.busy || self.history.is_none() || self._fill.is_some() {
            return;
        }
        let asks = self.target != Some(Target::Workspace) && self.scope.is_connected();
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
        let Some(target) = self.target.clone().filter(|_| !self.busy) else {
            return;
        };
        let begin = Edit::Begin {
            jobs: plan::jobs(self.scope.id(), &target, cx),
            target,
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
            let errors = match rows {
                Ok(rows) => super::archive::remove_trees(&scope, id, rows, cx).await,
                Err(e) => vec![e.to_string()],
            };
            cx.update(|cx| {
                for e in errors {
                    activity::say(e, true, cx);
                }
            });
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
