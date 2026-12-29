use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use detached_core::api;
use detached_core::backend::{
    self, Cause, Event, Events, Exit, Failure, StopReason, Turn, TurnConfig, Update,
};
use detached_core::chat_settings::Preset;
use detached_core::council::record as council_record;
use detached_core::docs::{Docs, Need};
use detached_core::error::Error;
use detached_core::git;
use detached_core::run_record::{self, Metrics, TurnKind, TurnOutcome, TurnRecord};
use detached_core::state::AppState;
use detached_core::types::{FileChange, Side};
use futures::channel::mpsc;
use gpui::{App, Context, Task, WeakEntity};

use super::access::{Access, Worker, access};
use super::own::without_news;
use super::queue::next_key;
use super::recovery::{RETRY_AFTER, drop_ended_for, drop_from_all};
use super::transcript::ItemChange;
use super::{
    ActiveTurn, Back, End, HISTORY_UNAVAILABLE, Item, Job, NO_DONE, Session, Sessions, State,
    history_changed, limits, prompt_rows,
};
use crate::activity::{Activity, Level};
use crate::blocking;
use crate::inbox::{self, Wake};
use crate::workspace::Workspace;

/// A session's stream, as jobs for its entity; `id` is a resume's until `Opened` says it.
pub(super) fn events(
    me: WeakEntity<Session>,
    mut id: Option<String>,
    tx: mpsc::UnboundedSender<Job>,
) -> Events {
    Box::new(move |e| {
        if let Event::Opened(o) = &e {
            id = Some(o.id.clone());
        }
        let (me, id) = (me.clone(), id.clone());
        let _ = tx.unbounded_send(Box::new(move |cx| deliver(cx, &me, id, e)));
    })
}

/// Hands `e` to its session, even a gone one's id leaving `open` on its `Closed` or `Exited`.
pub(super) fn deliver(cx: &mut App, me: &WeakEntity<Session>, id: Option<String>, e: Event) {
    let owner = me.entity_id();
    match &e {
        Event::Opened(_) => {
            if let Some(id) = &id {
                let open = &mut cx.global_mut::<Sessions>().open;
                if open.get(id).is_some_and(|&current| current != owner) {
                    me.update(cx, |s, cx| s.reject_duplicate(cx)).ok();
                    drop_from_all(cx, owner);
                    return;
                }
                open.insert(id.clone(), owner);
                drop_ended_for(cx, id, owner);
            }
            me.update(cx, |s, cx| s.on(e, cx)).ok();
            history_changed(cx);
        }
        Event::Closed | Event::Exited(_) => {
            let removed = id.as_ref().is_some_and(|id| {
                let open = &mut cx.global_mut::<Sessions>().open;
                open.get(id) == Some(&owner) && open.remove(id).is_some()
            });
            me.update(cx, |s, cx| s.on(e, cx)).ok();
            if removed {
                wake(cx);
            }
        }
        _ => {
            me.update(cx, |s, cx| s.on(e, cx)).ok();
        }
    }
}

/// Starts the resumes that waited; one whose id is still loading or open waits on.
pub(super) fn wake(cx: &mut App) {
    let sessions = cx.global_mut::<Sessions>();
    for (id, ready) in &mut sessions.terminal {
        if !sessions.open.contains_key(id)
            && !sessions.loading.contains(id)
            && let Some(ready) = ready.take()
        {
            _ = ready.send(());
        }
    }
    let waiting = std::mem::take(&mut sessions.waiting);
    for s in waiting.iter().filter_map(WeakEntity::upgrade) {
        s.update(cx, |s, cx| s.start(cx));
    }
}

/// The cause an agent's exit gives its session.
fn crashed(x: &Exit) -> String {
    match x.stderr.trim().lines().last() {
        Some(last) => format!("The agent stopped unexpectedly: {last}"),
        None => "The agent stopped unexpectedly.".into(),
    }
}

struct TurnDiff {
    start: String,
    end: String,
    files: Vec<FileChange>,
    /// Added and removed.
    lines: Option<(usize, usize)>,
    needs: Vec<Need>,
}

type RepoChanges = (std::result::Result<Option<TurnDiff>, Error>, String);

fn turn_changes(core: &AppState, repo: &str, start: String) -> Result<Option<TurnDiff>, Error> {
    git::if_present(Path::new(repo), || {
        let end = api::snapshot(core, repo)?;
        let (mut files, mut lines, mut needs) = (vec![], None, vec![]);
        if end != start {
            let from = Side::Rev { rev: start.clone() };
            let to = Side::Rev { rev: end.clone() };
            files = api::list_changes(core, repo, &from, &to)?;
        }
        if !files.is_empty() {
            let paths: Vec<String> = files
                .iter()
                .flat_map(|f| f.orig_path.iter().chain([&f.path]).cloned())
                .collect();
            needs = Docs::read(Path::new(repo)).may_need(&paths);
            let range = format!("{start}..{end}");
            let counts = api::compare_line_counts(core, repo, &range).ok();
            lines = counts.map(|c| {
                let counted = c.values().flatten();
                counted.fold((0, 0), |sum, n| (sum.0 + n.0, sum.1 + n.1))
            });
        }
        Ok(TurnDiff {
            start,
            end,
            files,
            lines,
            needs,
        })
    })
}

impl Session {
    pub(super) fn on(&mut self, e: Event, cx: &mut Context<Self>) {
        let killed = self.state == State::Running && self.open.is_none();
        if killed || matches!(self.state, State::Ended(_)) {
            return;
        }
        let mode = self.option("mode").map(String::from);
        let opened = matches!(e, Event::Opened(_));
        match e {
            Event::Opened(o) => {
                self.runtime_generation = Some(backend::random());
                self.id = Some(o.id);
                (self.version, self.images) = (Some(o.version), o.images);
                self.reconfigured(o.config, cx);
                (self.models, self.commands, self.account) = (o.models, o.commands, o.account);
                let (core, id) = (crate::core(cx).clone(), self.spec.provider.id);
                let (models, account) = (self.models.clone(), self.account.clone());
                let efforts = self.config.iter().find(|c| c.id == "effort");
                let efforts = efforts.map(|c| c.values.clone());
                self.tell_left_out();
                let saved = blocking::run(cx, move || {
                    Preset::remember(&core, id, models, efforts, account)
                });
                crate::spawn(cx, async move |cx| {
                    if let Err(e) = saved.await {
                        cx.update(|cx| {
                            let text = format!("Could not cache {id} capabilities: {e}");
                            crate::activity::background(text, cx);
                        });
                    }
                })
                .detach();
                if let Some(note) = o.note {
                    self.note(note);
                }
                if o.unread {
                    self.note(HISTORY_UNAVAILABLE.into());
                }
            }
            Event::Update(u) => self.update(u, cx),
            Event::Ask(ask, reply) => self.asked(*ask, reply, cx),
            Event::Ended(r, config) => self.turn_ended(r, config, cx),
            Event::Closed => self.close(End::Closed, cx),
            Event::Exited(x) => {
                let said = crashed(&x);
                let code = x.code.map_or("a signal".into(), |c| format!("code {c}"));
                let log = format!("{} exited with {code}. {said}", self.spec.provider.name);
                Activity::global(cx).update(cx, |a, cx| a.record(Level::Warn, log, cx));
                self.fail(said.clone());
                if self.assembly.is_none() {
                    let cut = self.state == State::Running
                        || (self.retry_at.is_some() && self.wake_due.is_none());
                    self.restart_later(cut, cx);
                }
                self.close(End::Crashed(said), cx);
            }
        }
        // The agent drops a mode by itself, as `auto` on a model without it.
        let want = match self.woken {
            true => self.wake_mode().as_str().to_string(),
            false => self.spec.mode.clone(),
        };
        let now = self.option("mode");
        if let Some(now) = now.filter(|m| Some(*m) != mode.as_deref() && *m != want) {
            let p = self.spec.provider;
            let asked = p
                .parse_mode(&self.spec.mode)
                .map_or(&*self.spec.mode, |m| m.label());
            let actual = p.parse_mode(now).map_or(now, |m| m.label());
            let note = format!("Asked for {asked}, the session runs in {actual}.");
            if matches!(self.worker, Some(Worker::Step(_))) && self.state == State::Running {
                self.wind_up(End::Failed(note), cx);
            } else {
                self.note(note);
            }
        }
        // After the check: what `ready` applies has not reached the config yet.
        if opened && self.open.is_some() {
            self.ready(cx);
        }
        self.arm_hibernation(cx);
        cx.notify();
    }

    pub(crate) fn update(&mut self, u: Update, cx: &mut Context<Self>) {
        let mode_update = matches!(u, Update::Config(_) | Update::Mode(_));
        match u {
            Update::User(_)
            | Update::Attached(_)
            | Update::Text(_)
            | Update::Thought(_)
            | Update::Break
            | Update::PastTurn(_)
            | Update::Tool(_) => {
                if self.state == State::Running {
                    self.given_is_heard();
                }
                if let Update::Tool(tool) = &u
                    && self.turn.is_some()
                {
                    self.tool_times.heard(&tool.id, council_record::now());
                }
                let change = record(&mut self.items, &mut self.whole, &mut self.tools, u);
                self.note_change(change);
            }
            Update::Usage {
                used,
                size,
                cost,
                parts,
            } => {
                (self.usage, self.parts) = (Some((used, size)), parts);
                if let Some(c) = cost.filter(|c| c.is_finite() && *c >= 0.) {
                    if let Some(turn) = &mut self.turn
                        && turn.reported.is_none()
                    {
                        let delta = self.cost.map_or(c, |prev| (c - prev).max(0.));
                        if delta.is_finite() {
                            turn.cost = Some(turn.cost.unwrap_or(0.) + delta);
                        }
                    }
                    self.cost = Some(c);
                }
            }
            Update::ActualModel(model) => {
                if let Some(turn) = &mut self.turn {
                    turn.metrics.model = Some(model);
                }
            }
            Update::TurnUsage {
                tokens,
                cache_read,
                cache_write,
                cost,
            } => {
                if let Some(turn) = &mut self.turn {
                    turn.metrics.tokens = tokens;
                    turn.metrics.cache_read = cache_read.or(turn.metrics.cache_read);
                    turn.metrics.cache_write = cache_write.or(turn.metrics.cache_write);
                    turn.cost = cost.or(turn.cost);
                    turn.reported = Some((cx.background_executor().now(), council_record::now()));
                }
            }
            Update::TurnBegan => self.self_started(cx),
            Update::Commands(c) => self.commands = Some(c),
            Update::Tasks(t) => self.tasks = t,
            Update::Limits { windows, .. } => {
                self.limits = Some(windows.into_iter().filter(|l| !l.disabled).collect());
            }
            Update::Lacks(p) => self.lacks.push(p),
            Update::Trust => _ = self.changed.unbounded_send(()),
            Update::Refused(why) => {
                self.note(format!("The agent kept its setting: {why}"));
                if self.woken && self.state == State::Running {
                    return;
                }
                if let Some(m) = self.option("mode") {
                    self.spec.mode = m.into();
                }
                self.refused = true;
            }
            Update::Note(text) => self.note(text),
            Update::Config(c) => self.reconfigured(c, cx),
            Update::Mode(m) => {
                if let Some(c) = self.config.iter_mut().find(|c| c.id == "mode") {
                    c.value = m;
                }
            }
        }
        if mode_update
            && self.woken
            && !self.wake_pending
            && !self.cancelled
            && self.state == State::Running
            && let Some(mode) = self
                .option("mode")
                .filter(|&m| m != self.wake_mode().as_str())
        {
            self.note(format!(
                "The woken turn stopped when the agent reported mode {mode}."
            ));
            self.cancel(cx);
        }
    }

    /// A turn the agent began itself diffs against the previous turn's end snapshots.
    fn self_started(&mut self, cx: &mut Context<Self>) {
        if self.state != State::Idle || self.worker.is_some() || self.is_mirror() {
            return;
        }
        (self.state, self.cancelled, self.done) = (State::Running, false, false);
        self.reset_plugin_cancel();
        self.forget_waits();
        self.hibernation = None;
        self.turn = Some(ActiveTurn {
            began: cx.background_executor().now(),
            began_ms: council_record::now(),
            starts: self.last_snapshots.clone(),
            metrics: Metrics::default(),
            model_choice: self.option("model").map(String::from),
            reported: None,
            cost: None,
            scope: None,
        });
    }

    pub(super) fn reindex_tools(&mut self, from: usize) {
        for (i, item) in self.items.iter().enumerate().skip(from) {
            if let Item::Tool(t) = item {
                self.tools.insert(t.id.clone(), i);
            }
        }
    }

    /// The turn's end: its snapshots, what it changed and the trust re-hash, then idle again.
    pub(super) fn turn_ended(
        &mut self,
        r: std::result::Result<Turn, Failure>,
        config: TurnConfig,
        cx: &mut Context<Self>,
    ) {
        self.given_is_heard();
        let went = matches!(&r, Ok(turn) if matches!(
            turn.stop,
            StopReason::EndTurn | StopReason::MaxTokens | StopReason::MaxTurnRequests
        ));
        let goes_on = went && !self.cancelled && self.ending.is_none();
        let assembled = goes_on.then(|| self.await_assembly()).flatten();
        self.drop_replies(cx);
        self.failure = r.as_ref().err().cloned();
        if let Some(turn) = &mut self.turn {
            let ran = &mut turn.metrics.model;
            *ran = ran.take().or_else(|| config.model.clone());
        }
        let limited = (r.as_ref().err()).filter(|f| self.sees_to_limits() && limits::limited(f));
        let reset = limited.map(|f| limits::reset_after(self, f, cx));
        let transient = matches!(&r, Err(f) if f.cause == Some(Cause::Transient));
        let err = self.failure.as_ref().map(|f| f.text.as_str());
        crate::agents::Agents::note_turn(self.spec.provider, err, cx);
        let (stop, used) = match r {
            Ok(t) => (Some(t.stop), Some((t.tokens, t.cache_read, t.cache_write))),
            Err(f) if f.cause == Some(Cause::OutOfExtraUsage) => {
                self.note(self.spec.provider.out_of_extra_usage());
                (None, None)
            }
            Err(f) => {
                self.fail(format!("The turn failed: {}", f.text));
                (None, None)
            }
        };
        let (tokens, cache_read, cache_write) = used.unwrap_or_default();
        let (run, starts) = match self.turn.take() {
            Some(mut turn) => {
                let starts = std::mem::take(&mut turn.starts);
                turn.metrics.tokens = tokens.or(turn.metrics.tokens);
                turn.metrics.cache_read = cache_read.or(turn.metrics.cache_read);
                turn.metrics.cache_write = cache_write.or(turn.metrics.cache_write);
                let outcome = stop.map_or(TurnOutcome::Failed, TurnOutcome::Stopped);
                let run = self.finish_run(turn, outcome, config.effort.clone(), cx);
                (Some(run), starts)
            }
            None => (None, vec![]),
        };
        if self.who.can.contains(&"done") && !self.done {
            self.note(NO_DONE.into());
        }
        if let Some((ms, record)) = run {
            self.push_item(Item::End {
                stop,
                ms,
                config,
                record,
            });
        }
        let ended = next_key();
        self.task(cx, async move |this, cx| {
            if let Some(assembled) = assembled {
                _ = assembled.await;
            }
            let after = this.update(cx, |s, cx| {
                let found = s.after_turn(starts, cx);
                (found, s.access.clone(), s.room().is_some())
            });
            let Ok((found, was, named)) = after else {
                return;
            };
            let (all, found) = found.await;
            let reset = match reset {
                Some(reset) => reset.await,
                None => None,
            };
            this.update(cx, |s, cx| {
                s.apply_turn_changes(all, cx);
                let trust_moved = match &found {
                    Ok(found) => !was.settled(found),
                    Err(_) => named,
                };
                if let (false, Ok(found)) = (trust_moved, &found) {
                    s.settle(found.clone());
                }
                if s.ending.is_none()
                    && !s.finishing
                    && !s.refused
                    && trust_moved
                    && let (Some(assembly), Ok(found)) = (s.assembly.as_ref(), found)
                    && assembly.op.is_none()
                    && (!s.cancelled || assembly.interrupted)
                    && (went || assembly.interrupted && stop == Some(StopReason::Cancelled))
                    && was.assembly_change(&found, &assembly.paths, true)
                {
                    s.assembly_resume = Some(found);
                    s.restart_at = Some(cx.background_executor().now());
                }
                if s.assembly.take().is_some() && trust_moved && s.assembly_resume.is_none() {
                    s.return_queue();
                }
                match s.ending.take() {
                    Some(End::Hibernated) if s.goes_on() => s.swap(cx),
                    Some(end) => s.close(end, cx),
                    None if trust_moved && !s.finishing => s.close(End::Trust, cx),
                    None if s.state == State::Running => {
                        s.finish_running_turn(stop, transient, reset, ended, cx);
                    }
                    None => {}
                }
                s.arm_hibernation(cx);
                cx.notify();
            })
            .ok();
        });
    }

    /// What the turn changed since `starts`, and the settings there are now.
    fn after_turn(
        &self,
        starts: Vec<(String, String)>,
        cx: &App,
    ) -> Task<(Vec<RepoChanges>, Result<Access, Error>)> {
        let core = crate::core(cx).clone();
        let (spec, accept, room) = (self.spec.clone(), self.accept(), self.room());
        blocking::run(cx, move || {
            let all =
                super::turns::each_repo(starts, |(r, start)| (turn_changes(&core, &r, start), r));
            let found = access(&core, &spec, accept.as_deref(), room.as_ref());
            (all, found)
        })
    }

    fn apply_turn_changes(&mut self, all: Vec<RepoChanges>, cx: &mut Context<Self>) {
        let had_all = !all.is_empty();
        let mut vanished = false;
        let mut ends = Vec::with_capacity(all.len());
        for (changes, repo) in all {
            match changes {
                Ok(None) => vanished = true,
                Ok(Some(TurnDiff {
                    start,
                    end,
                    files,
                    lines,
                    needs,
                })) => {
                    crate::invalidate::status_in(cx, &self.workspace, &repo).detach();
                    ends.push((repo.clone(), end.clone()));
                    if self.who.can.contains(&"report_step") && repo == self.spec.repo {
                        self.step_tree = Some(end.clone());
                    }
                    if !files.is_empty() {
                        let at = self
                            .items
                            .iter()
                            .rposition(|i| matches!(i, Item::End { .. }))
                            .unwrap_or(self.items.len());
                        prompt_rows::splice(
                            &mut self.prompt_rows,
                            at,
                            0,
                            1 + usize::from(!needs.is_empty()),
                        );
                        if !needs.is_empty() {
                            let repo = repo.clone();
                            self.items.insert(at, Item::Docs { repo, needs });
                        }
                        let changes = Item::Changes {
                            id: backend::random(),
                            repo,
                            start,
                            end,
                            files,
                            lines,
                            back: Back::Idle,
                        };
                        self.items.insert(at, changes);
                        self.structure_rev += 1;
                        self.reindex_tools(at);
                    }
                }
                Err(e) => {
                    if self.who.can.contains(&"report_step") && repo == self.spec.repo {
                        self.step_tree = None;
                    }
                    let name = Workspace::get(cx).name_of_in(&self.workspace, &repo);
                    self.fail(format!("No snapshot of {name} after the turn: {e}"));
                }
            }
        }
        if had_all {
            self.last_snapshots = ends;
        }
        if vanished {
            crate::invalidate::rescan(cx);
        }
    }

    fn finish_running_turn(
        &mut self,
        stop: Option<StopReason>,
        transient: bool,
        reset: Option<u64>,
        ended: u64,
        cx: &mut Context<Self>,
    ) {
        self.state = State::Idle;
        self.reset_plugin_cancel();
        let id = self.id.clone();
        let transient = transient
            && !self.cancelled
            && self.seat.is_none()
            && self.spec.kind == backend::Kind::Chat;
        if !transient {
            self.retries = 0;
        }
        if transient && self.woken {
            self.refund_wake(cx);
        }
        let exhausted = transient && self.retries >= RETRY_AFTER.len();
        if exhausted {
            self.retries = 0;
            self.note(format!(
                "{}'s servers did not answer {} times in a row, so the turn stopped. Try again later.",
                self.spec.provider.short_name,
                RETRY_AFTER.len() + 1
            ));
        }
        let report = id
            .as_deref()
            .is_some_and(|id| inbox::pending_report(cx, id));
        let unread = id.as_deref().is_some_and(|id| inbox::unread(cx, id));
        let retry_wake = stop.is_none()
            && self.woken
            && !self.cancelled
            && !exhausted
            && (report || transient && unread);
        if retry_wake {
            self.wake_due
                .get_or_insert(if report { Wake::Retry } else { Wake::Message });
        }
        if let Some(at) = reset {
            self.limit_out(at, cx);
        }
        if let Some(at) = reset.filter(|_| !self.cancelled && self.unattended()) {
            self.wait_for_reset(at, retry_wake, cx);
        } else if transient && !exhausted && self.queue.is_empty() && self.steering.is_none() {
            self.retry_later(retry_wake, cx);
        } else {
            // A stop has already given back what was queued before it.
            let keep_queue = transient
                || self.cancelled
                || stop == Some(StopReason::EndTurn)
                || self.unattended()
                    && matches!(
                        stop,
                        Some(StopReason::MaxTokens | StopReason::MaxTurnRequests)
                    );
            if !keep_queue {
                self.return_older(ended);
            }
            self.next_turn(cx);
        }
    }

    pub(crate) fn next_turn(&mut self, cx: &mut Context<Self>) {
        if self.steering.is_some() || self.restores() || self.renew_if_free(cx) {
            return;
        }
        if let Some(p) = self.queue.pop_front() {
            self.unwake();
            self.submit(p, cx);
        } else if let Some(why) = self.wake_due.take() {
            self.wake(why, cx);
        } else {
            self.unwake();
        }
    }

    pub(super) fn interrupt_run(&mut self, cx: &App) {
        if let Some(turn) = self.turn.take() {
            self.finish_run(turn, TurnOutcome::Interrupted, None, cx);
        }
    }

    fn finish_run(
        &mut self,
        mut turn: ActiveTurn,
        outcome: TurnOutcome,
        effort: Option<String>,
        cx: &App,
    ) -> (u64, Option<Arc<TurnRecord>>) {
        if turn.reported.is_none() {
            turn.metrics.limit_share.clear();
        }
        let (at, finished_at_ms) = turn
            .reported
            .unwrap_or_else(|| (cx.background_executor().now(), council_record::now()));
        let ms = at.saturating_duration_since(turn.began).as_millis() as u64;
        turn.metrics.duration_ms = ms;
        self.tokens = self.tokens.saturating_add(turn.metrics.total_tokens());
        let Some(session) = self.id.clone() else {
            return (ms, None);
        };
        let kind = if self.who.council.is_some() {
            TurnKind::Council
        } else if matches!(self.worker, Some(Worker::Step(_))) {
            TurnKind::Step
        } else if matches!(self.worker, Some(Worker::Brief)) {
            TurnKind::Worker
        } else if self.spec.session_chat {
            TurnKind::Mission
        } else if self.spec.kind == backend::Kind::Draft {
            TurnKind::Draft
        } else {
            TurnKind::Chat
        };
        let record = Arc::new(TurnRecord {
            id: backend::random(),
            session,
            provider: self.spec.provider.id.into(),
            kind,
            finished_at_ms,
            metrics: turn.metrics,
            outcome,
            cost: turn.cost,
            cost_per_turn: true,
            scope: turn.scope,
            effort,
            mission: self.who.workset.as_ref().map(|(_, id)| id.clone()),
        });
        self.last_run = Some(record.clone());
        let to_save = record.clone();
        let store_repo = if self.who.council.is_some() {
            self.who
                .repo
                .as_deref()
                .or_else(|| self.who.subject.as_ref().map(|s| s.repo.as_str()))
                .unwrap_or(&self.spec.repo)
                .to_owned()
        } else {
            self.spec.repo.clone()
        };
        let core = crate::core(cx).clone();
        let saved = blocking::run(cx, move || {
            run_record::Store::open(&core, Path::new(&store_repo))?.save_turn(&to_save)
        });
        crate::spawn(cx, async move |cx| {
            let saved = saved.await;
            cx.update(|cx| match saved {
                Ok(()) => crate::usage::recorded(cx),
                Err(e) => {
                    crate::activity::say(format!("Could not save the turn record: {e}"), true, cx);
                }
            });
        })
        .detach();
        (ms, Some(record))
    }
}

pub(super) fn record(
    items: &mut Vec<Item>,
    whole: &mut usize,
    tools: &mut HashMap<String, usize>,
    update: Update,
) -> ItemChange {
    let open = items.len() > *whole;
    match (update, items.last_mut().filter(|_| open)) {
        (Update::User(t), _) if without_news(&t).is_empty() => ItemChange::None,
        (Update::User(t), Some(Item::User(was))) => {
            was.push_str(without_news(&t));
            ItemChange::Structural
        }
        (Update::Text(t), Some(Item::Text(was)))
        | (Update::Thought(t), Some(Item::Thought(was))) => {
            if t.is_empty() {
                return ItemChange::None;
            }
            let was_blank = was.trim_start().is_empty();
            was.push_str(&t);
            if was_blank && !was.trim_start().is_empty() {
                ItemChange::Structural
            } else {
                ItemChange::LastDelta
            }
        }
        (Update::User(t), _) => {
            items.push(Item::User(without_news(&t).into()));
            ItemChange::Structural
        }
        (Update::Attached(c), _) => {
            items.push(Item::Attached(c));
            ItemChange::Structural
        }
        (Update::Text(t), _) => {
            items.push(Item::Text(t));
            ItemChange::Structural
        }
        (Update::Thought(t), _) => {
            items.push(Item::Thought(t));
            ItemChange::Structural
        }
        (Update::Break, _) => {
            *whole = items.len();
            ItemChange::None
        }
        (Update::PastTurn(config), _) => {
            items.push(Item::PastTurn(config));
            ItemChange::Structural
        }
        (Update::Tool(t), _) => match tools.get(&t.id).and_then(|&i| items.get_mut(i)) {
            Some(Item::Tool(was)) => {
                let was_denied = was.status.as_deref() == Some("denied");
                was.update(t.hidden());
                if was_denied != (was.status.as_deref() == Some("denied")) {
                    ItemChange::Structural
                } else {
                    ItemChange::None
                }
            }
            _ => {
                tools.insert(t.id.clone(), items.len());
                items.push(Item::Tool(t.hidden()));
                ItemChange::Structural
            }
        },
        _ => ItemChange::None,
    }
}
