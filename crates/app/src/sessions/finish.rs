//! Finishing a mission: what is left of it, then its agents and processes stop, its worktrees
//! without changes go and it moves to History.

pub(super) mod drafts;
mod left;
mod plan;
mod steps;
mod view;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::git::worktree::Cleanup;
use detached_core::sessions::MAIN;
use detached_core::sessions::finish::{Edit, Job, Outcome, Record, Summary, Target};
use futures::future::join_all;
use gpui_kit::{
    AnyView, App, AppContext, AsyncApp, AsyncWindowContext, Context, Entity, Subscription, Task,
    WeakEntity, Window,
};
use kernel::calls::{Scope, ScopeId};
use kernel::own::{owned, set_own};
use kernel::workspace::Workspace;
use kernel::{activity, ui_state};
use kit::controls::{FieldEvent, FieldState};

use crate::{notices, repos, settings, window};
use drafts::Unseen;
use left::{Left, Stock, Tree};

/// How long the merge requests are waited for before the sheet shows without them.
const PATIENCE: Duration = Duration::from_secs(3);

pub(super) const FIELDS: [&str; 4] = ["Goal", "Result", "Checks", "What remains"];

/// Waits for another workspace or machine to open before showing the sheet there.
struct Waiting {
    _sub: Option<Subscription>,
}

pub(super) fn register(cx: &mut App) {
    notices::opens("finish", reopen, cx);
}

fn reopen(of: &str, window: &mut Window, cx: &mut App) {
    let Ok((scope, target)) = serde_json::from_str::<(ScopeId, Target)>(of) else {
        return;
    };
    reopen_in(scope, target, window, cx);
}

fn reopen_in(scope: ScopeId, target: Target, window: &mut Window, cx: &mut App) {
    set_own(Waiting { _sub: None }, cx);
    if let Some(other) = window::elsewhere(&scope, cx) {
        let open = move |w: &mut Window, cx: &mut App| reopen_in(scope, target, w, cx);
        return window::go_to(other, open, cx);
    }
    let session = match target {
        Target::Session(id) => Some(id),
        Target::Workspace => None,
    };
    let start_scope = Workspace::get(cx).scope().id().clone();
    window::clear(window, cx);
    repos::open_place(scope.clone(), session.clone(), window, cx);
    if Workspace::get(cx).scope().id() == &scope {
        open_ready(&scope, session, window, cx);
        return;
    }
    let handle = window.window_handle();
    let ws = Workspace::global(cx);
    let sub = cx.observe(&ws, move |w, cx| {
        let (switching, cur) = {
            let v = w.read(cx).view(cx);
            (v.switching(), v.scope().id().clone())
        };
        if switching {
            return;
        }
        if cur == scope {
            set_own(Waiting { _sub: None }, cx);
            let _ = handle.update(cx, |_, window, cx| {
                if !window::covered(window, cx) {
                    open_ready(&scope, session.clone(), window, cx);
                }
            });
        } else if cur != start_scope {
            set_own(Waiting { _sub: None }, cx);
        }
    });
    set_own(Waiting { _sub: Some(sub) }, cx);
}

fn open_ready(scope: &ScopeId, session: Option<String>, window: &mut Window, cx: &mut App) {
    if let Some(id) = &session {
        let live = Workspace::get(cx)
            .sessions_in(scope)
            .iter()
            .any(|set| set.id == *id && set.visible());
        if !live {
            return activity::say("That mission is no longer open", false, cx);
        }
    }
    open(session, window, cx);
}

/// The missions being finished; the first that has something to say is over the window.
struct Finish(Vec<Entity<Sheet>>);

pub(super) fn overlay(_: &mut Window, cx: &mut App) -> AnyView {
    let view = cx.new(|_| Finish(vec![]));
    set_own(view.downgrade(), cx);
    view.into()
}

/// Finishes the mission, or every mission of the workspace; asks only when something is left.
pub(crate) fn open(session: Option<String>, window: &mut Window, cx: &mut App) {
    let target = session.map_or(Target::Workspace, Target::Session);
    let Some(all) = owned::<WeakEntity<Finish>>(cx).and_then(WeakEntity::upgrade) else {
        return;
    };
    let here = Workspace::get(cx).scope().id().clone();
    let meets = |sheet: &Sheet| {
        let both = [&sheet.target, &target];
        *sheet.scope.id() == here && (both[0] == both[1] || both.contains(&&Target::Workspace))
    };
    let (mut others, now) = (all.read(cx).0.iter(), &*cx);
    if others.any(|s| s.read(now).busy && meets(s.read(now))) {
        return activity::say("It is being finished already", false, cx);
    }
    let sheet = cx.new(|cx| Sheet::new(target.clone(), window, cx));
    all.update(cx, |all, cx| {
        all.0.retain(|other| {
            let other = other.read(cx);
            other.busy || !other.shown && !meets(other)
        });
        all.0.push(sheet);
        cx.notify();
    });
}

struct Sheet {
    scope: Scope,
    workspace: String,
    target: Target,
    words: [Entity<FieldState>; 4],
    trees: Vec<Tree>,
    /// Whether the words for History show.
    says: bool,
    history: Option<Vec<Record>>,
    stock: Stock,
    unseen: Vec<Unseen>,
    /// Files with text that a finish kept as drafts, until they are told.
    kept: BTreeSet<PathBuf>,
    /// Whether the worktrees without changes go.
    remove: bool,
    /// Until something needs an answer there is nothing on screen.
    shown: bool,
    closed: bool,
    busy: bool,
    error: Option<String>,
    since: window::Since,
    _fill: Option<Task<()>>,
    _task: Option<Task<()>>,
    _patience: Task<()>,
    _workspace: Subscription,
    _typed: [Subscription; 4],
}

impl Sheet {
    fn new(target: Target, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let workspace = w.name(cx).unwrap_or(&scope.id().workspace).to_owned();
        let missions = plan::missions(scope.id(), &target, cx);
        let missions = missions.into_iter().cloned().collect();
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
            stock: Stock::new(&scope, missions, cx),
            unseen: vec![],
            kept: BTreeSet::new(),
            scope,
            workspace,
            words,
            says: false,
            trees: vec![],
            history: None,
            remove: true,
            shown: false,
            closed: false,
            target,
            busy: false,
            error: None,
            since: window::Since::now(window, cx),
            _fill: None,
            _task: None,
            _patience: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PATIENCE).await;
                let _ = this.update(cx, |sheet, cx| {
                    if !sheet.busy && sheet.since.here_in(cx) {
                        sheet.show(cx);
                    }
                    cx.notify();
                });
            }),
            _workspace: Workspace::observe(cx, |sheet: &mut Sheet, cx| {
                sheet.follow(cx);
                sheet.landed(cx);
            }),
            _typed,
        };
        sheet.read(window, cx);
        sheet.fill(window, cx);
        sheet
    }

    /// Takes what came into the missions or left them; a finish that runs changes them itself.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let missions = plan::missions(self.scope.id(), &self.target, cx);
        if self.busy || missions.iter().copied().eq(&self.stock.missions) {
            return self.stock.follow(&self.scope, cx);
        }
        let missions = missions.into_iter().cloned().collect();
        self.stock = Stock::new(&self.scope, missions, cx);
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

    /// Starts the words with the ones typed here before, else the mission's goal and open tasks, and
    /// looks for drafts on the disk.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        self.says |= typed.is_some();
        let draft = match self.target.clone() {
            Target::Session(id) => self.scope.finish_draft(cx, id),
            Target::Workspace => Task::ready(Ok(Summary::default())),
        };
        let sessions = plan::sessions(self.scope.id(), &self.target, cx);
        let unseen = drafts::unseen(self.scope.id(), &sessions, cx);
        let looks: Vec<_> = plan::missions(self.scope.id(), &self.target, cx)
            .into_iter()
            .map(|set| self.scope.inspect_worktrees(cx, set.id.clone()))
            .collect();
        self._fill = Some(cx.spawn_in(window, async move |this, cx| {
            let words = |s: Summary| [s.goal, s.outcome, s.checks, s.remaining];
            let said = [typed, draft.await.ok().map(words)];
            let unseen = unseen.await;
            // One that cannot be read is looked at again before it goes, and told then.
            let looks = join_all(looks).await.into_iter().flatten().flatten();
            let trees = looks.filter_map(|(member, lost)| Tree::of(&member, &lost.ok()?));
            let trees = trees.collect();
            let _ = this.update_in(cx, |sheet, window, cx| {
                for (i, field) in sheet.words.iter().enumerate() {
                    let mut texts = said.iter().flatten().map(|said| &said[i]);
                    if let Some(text) = texts.find(|text| !text.is_empty())
                        && field.read(cx).value().is_empty()
                    {
                        field.update(cx, |input, cx| input.set_value(text.clone(), window, cx));
                    }
                }
                (sheet.unseen, sheet.trees, sheet._fill) = (unseen, trees, None);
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
                        sheet.show(cx);
                    }
                }
                sheet.decide(window, cx);
            });
        }));
    }

    fn landed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let sheet = cx.entity().downgrade();
        if let Some(window) = window::main_window(cx) {
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    sheet.update(cx, |sheet, cx| sheet.decide(window, cx))
                });
            });
        }
    }

    fn left(&self, cx: &App) -> Vec<Left> {
        let mut left = self.stock.left(&self.scope, cx);
        left.extend(left::running(&self.scope, &self.target, &self.unseen, cx));
        if self.remove {
            left.extend(left::edited(&self.scope, &self.trees, cx));
        }
        left
    }

    /// What git ignores and goes with the worktrees, in words.
    fn goes(&self, cx: &App) -> Option<String> {
        let w = Workspace::get(cx);
        let of = |tree: &Tree| {
            Some(format!(
                "{}: {}",
                w.name_of_in(self.scope.id(), &tree.repo),
                tree.goes.as_ref()?
            ))
        };
        let all: Vec<_> = self.trees.iter().filter_map(of).collect();
        (self.remove && !all.is_empty())
            .then(|| format!("With the worktrees go {}.", all.join("; ")))
    }

    fn pending(&self) -> Option<Record> {
        plan::last_pending(self.history.as_ref()?, &self.target)
    }

    /// Shows the sheet once something is left; finishes when nothing is.
    fn decide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.closed || self.shown || self.busy || self.history.is_none() || self._fill.is_some()
        {
            return;
        }
        let asks = self.target != Target::Workspace && self.scope.is_connected();
        if !asks || self.pending().is_some() || !self.left(cx).is_empty() {
            self.show(cx);
        } else if self.stock.ready(&self.scope, cx) {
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
        let mut works = plan::blockers(self.scope.id(), &self.target, cx).into_iter();
        if let Some(why) = works.next() {
            self.error = Some(format!("Still at work: {why}"));
            self.show(cx);
            return cx.notify();
        }
        let begin = Edit::Begin {
            jobs: plan::jobs(self.scope.id(), &self.target, &self.unseen, cx),
            target: self.target.clone(),
            summary: self.summary(cx),
        };
        let (scope, saved) = (self.scope.clone(), self.pending());
        let trees = self.remove.then(|| self.trees.clone());
        let mut also = self.stock.unpushed(&self.scope, cx);
        also.extend(self.goes(cx));
        let mut kept = std::mem::take(&mut self.kept);
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = finish(&this, &scope, saved.map(|r| r.id), begin, &mut kept, cx).await;
            if let (Ok(record), Some(trees)) = (&result, trees) {
                clear(scope, record, trees, cx);
            }
            let _ = this.update_in(cx, |sheet, _, cx| {
                sheet.busy = false;
                match result {
                    Ok(record) => {
                        ui_state::remove(&sheet.note_key(), cx);
                        also.insert(0, done_words(&record));
                        activity::say(also.join(" "), false, cx);
                        for file in kept {
                            drafts::say_kept(sheet.scope.id(), file, cx);
                        }
                        sheet.close(cx);
                    }
                    Err(e) => {
                        sheet.kept = kept;
                        sheet.error = Some(e.to_string());
                        sheet.show(cx);
                        sheet.follow(cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Closes the sheet and lets go of a finish that stopped on the way.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(record) = self.pending() {
            let drop = self.scope.edit_finish(cx, Edit::Drop { id: record.id });
            kernel::spawn(cx, async move |cx| {
                if let Err(e) = drop.await {
                    cx.update(|cx| activity::say(e.to_string(), true, cx));
                }
            })
            .detach();
        }
        self.close(cx);
    }

    fn target_name(&self, cx: &App) -> String {
        let sets = Workspace::get(cx).sessions_in(self.scope.id());
        match &self.target {
            Target::Workspace => self.workspace.clone(),
            Target::Session(id) => sets
                .iter()
                .find(|set| set.id == *id)
                .map_or("The mission", |set| &set.name)
                .to_owned(),
        }
    }

    fn tell_left(&self, cx: &mut App) {
        let name = self.target_name(cx);
        let (title, body, level) = match &self.error {
            Some(why) => (
                format!("{name} is not finished"),
                Some(why.clone()),
                activity::Level::Error,
            ),
            None => (
                format!("{name} is not finished: something is left"),
                None,
                activity::Level::Warn,
            ),
        };
        let of = serde_json::to_string(&(self.scope.id(), &self.target)).unwrap_or_default();
        let notice = activity::Notice {
            level,
            title,
            body,
            action: Some((
                "Open".into(),
                activity::ToastAction::Open { what: "finish", of },
            )),
            ..Default::default()
        };
        activity::notify(notice, cx);
    }

    /// Comes over the window, behind those that are there already; if the person has moved on,
    /// closes quietly and leaves a notice that goes back to the sheet.
    fn show(&mut self, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        if !self.shown && !self.since.here_in(cx) {
            self.tell_left(cx);
            self.close(cx);
            return;
        }
        let all = owned::<WeakEntity<Finish>>(cx).and_then(WeakEntity::upgrade);
        if let Some(all) = all.filter(|_| !self.shown) {
            let own = cx.entity_id();
            all.update(cx, |all, cx| {
                if let Some(at) = all.0.iter().position(|sheet| sheet.entity_id() == own) {
                    let sheet = all.0.remove(at);
                    all.0.push(sheet);
                }
                cx.notify();
            });
        }
        self.shown = true;
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.closed = true;
        let own = cx.entity_id();
        let all = owned::<WeakEntity<Finish>>(cx).and_then(WeakEntity::upgrade);
        if let Some(all) = all {
            all.update(cx, |all, cx| {
                all.0.retain(|sheet| sheet.entity_id() != own);
                cx.notify();
            });
        }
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
        (None, _) => "Finished. Nothing went into History.".into(),
        (Some(name), 0) => format!("Finished: {name}. It is in History."),
        (Some(_), more) => format!("Finished {} missions. They are in History.", more + 1),
    }
}

/// Removes the worktrees that hold nothing of their own, but for what `told` says of them.
fn clear(scope: Scope, record: &Record, told: Vec<Tree>, cx: &mut AsyncWindowContext) {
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
                let Some(lost) = lost.ok().filter(Cleanup::clean) else {
                    continue;
                };
                let told = told.iter().find(|tree| tree.path == member.path);
                let new = |f: &&String| !told.is_some_and(|tree| tree.edited.contains(f));
                if let Some(file) = lost.edited.iter().find(new) {
                    let words = format!("{} stays: {file} was changed there", member.path);
                    cx.update(|cx| activity::say(words, false, cx));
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
    kept: &mut BTreeSet<PathBuf>,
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
    let _ = sheet.update(cx, |sheet, cx| sheet.remember(&record, cx));
    if record.completed.is_some() {
        return Ok(record);
    }
    let roster = record.jobs.clone();
    let new = cx.update(|_, cx| {
        let known = |job: &Job| roster.iter().any(|old| old.key() == job.key());
        let mut jobs = plan::jobs(scope.id(), &record.target, &[], cx).into_iter();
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
        let outcome = steps::execute(scope, &record, job, kept, cx)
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
