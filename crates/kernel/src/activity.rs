//! What the app is doing and has said: running ops, notices, and the persisted log of
//! errors and warnings.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use detached_core::app_log;
pub use detached_core::app_log::Level;
use detached_core::state::AppState;
use gpui::{
    App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, Subscription, Task,
    WeakEntity, WindowId,
};
use serde::{Deserialize, Serialize};

use crate::blocking;
use crate::calls::{Scope, ScopeId, WriteOutcome};
use crate::doc::Doc;
use crate::workspace::{self, Workspace};

const TOAST_TICK_MS: u64 = 250;

/// A running network op, shown in the menu's foot with its latest progress line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Op {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub repo: String,
    pub label: String,
    pub line: String,
    pub recent: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastSignal {
    Neutral,
    Ready,
    Wait,
    Fail,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToastAction {
    Command(String),
    Url(String),
    Doc(Doc),
    Session(String),
    /// Takes the mission back out of History.
    BringBack {
        scope: crate::calls::ScopeId,
        id: String,
    },
    /// Takes a chat back out of History, into the mission of `owner`.
    BringBackChat {
        scope: crate::calls::ScopeId,
        owner: Option<(String, String)>,
        edit: crate::calls::HistoryEdit,
    },
    ShowHiddenFile {
        scope: crate::calls::ScopeId,
        name: String,
    },
    EditWorkspace {
        scope: crate::calls::ScopeId,
        edits: Vec<crate::calls::WorkspaceEdit>,
    },
    RevokeDevice {
        host: Option<String>,
        endpoint: String,
        name: String,
    },
    ForwardPort {
        host: String,
        port: u16,
        open: bool,
    },
}

/// `files` lists `repo`'s files a checkout left in conflict; `open` is a file an Open button shows
/// in its default app.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notice {
    pub id: u64,
    /// The window it is said in: that whose work it comes from.
    pub window: Option<WindowId>,
    pub level: Level,
    pub signal: Option<ToastSignal>,
    pub title: String,
    pub body: Option<String>,
    pub repo: Option<String>,
    pub files: Vec<String>,
    pub open: Option<PathBuf>,
    pub reveal: Option<PathBuf>,
    pub action: Option<(String, ToastAction)>,
    /// Auto-dismiss duration in ms; ignored for `Level::Error` and `ToastSignal::Fail` (they stay until dismissed).
    pub duration_ms: Option<u64>,
}

/// An entry in the app log.
#[derive(Clone, Debug, PartialEq)]
pub struct Logged {
    /// Increases across clears for the lifetime of the log; a repeat takes a new one.
    pub id: u64,
    /// The id it first had.
    pub first: u64,
    /// How many times it was said.
    pub count: u32,
    /// Unix seconds.
    pub at: i64,
    pub level: Level,
    pub text: String,
    pub unread: bool,
}

impl Logged {
    pub fn matches(&self, filter: Option<Level>) -> bool {
        filter.is_none_or(|level| self.level == level)
    }
}

/// Persisted log entries kept at most.
const LOG: usize = app_log::MAX_ENTRIES;
/// Active toasts kept at most; older ones drop while remaining in `log`.
const NOTICES: usize = 50;

/// An op on `repo` ended.
pub struct OpEnded {
    pub scope: ScopeId,
    pub repo: String,
}

/// Emitted on toast countdown and pause updates so only toast views re-render.
pub struct NoticeTick;

#[derive(Default)]
pub struct Activity {
    pub ops: Vec<Op>,
    pub notices: Vec<Notice>,
    /// Log entries, oldest first.
    pub log: Vec<Logged>,
    pub unread: usize,
    last_event: u64,
    data_dir: Option<PathBuf>,
    loaded: bool,
    dirty: bool,
    saving: bool,
    quitting: bool,
    _quit: Option<Subscription>,
    op_scopes: HashMap<u64, ScopeId>,
    host_ops: HashMap<ScopeId, (String, Vec<Op>)>,
    last_notice: u64,
    timers: HashMap<u64, (u64, u64)>,
    paused: HashSet<u64>,
    keyboard_paused: HashSet<u64>,
    hint_mode: bool,
}

struct GlobalActivity(Entity<Activity>);

impl Global for GlobalActivity {}

impl EventEmitter<OpEnded> for Activity {}
impl EventEmitter<NoticeTick> for Activity {}

pub(crate) fn init(cx: &mut App) {
    let data_dir = crate::try_core(cx).map(|c| c.data_dir.clone());
    let activity = cx.new(|_| Activity {
        loaded: data_dir.is_none(),
        data_dir: data_dir.clone(),
        ..Activity::default()
    });
    let quit_activity = activity.clone();
    let quit = cx.on_app_quit(move |cx| {
        let save = quit_activity.update(cx, |a, cx| a.flush_on_quit(cx));
        async move {
            if let Some(save) = save {
                save.await;
            }
        }
    });
    activity.update(cx, |a, _| a._quit = Some(quit));
    cx.set_global(GlobalActivity(activity.clone()));
    if let Some(dir) = data_dir {
        let loaded = blocking::run(cx, move || app_log::load(&dir));
        crate::spawn(cx, async move |cx| {
            let entries = loaded.await;
            cx.update(|cx| {
                activity.update(cx, |a, cx| a.merge_loaded(entries, cx));
            });
        })
        .detach();
    }
}

/// Says `text` through the global `Activity`.
pub fn say(text: impl Into<String>, error: bool, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| a.say(text, error, cx));
}

/// Keeps a failure of work nobody waits for: a read row in the log, with no notice.
pub fn background(text: impl Into<String>, cx: &mut App) {
    let text = text.into();
    Activity::global(cx).update(cx, |a, cx| a.keep(Level::Warn, text, false, cx));
}

/// Whether a failure with `text` is in the log, already read and with no notice.
#[cfg(test)]
pub(crate) fn quiet(cx: &App, text: &str) -> bool {
    let a = Activity::global(cx).read(cx);
    let mut log = a.log.iter();
    a.notices.is_empty()
        && log.any(|e| e.level == Level::Warn && !e.unread && e.text.contains(text))
}

/// Posts a notice toast on the global `Activity`.
pub fn notify(notice: Notice, cx: &mut App) -> u64 {
    Activity::global(cx).update(cx, |a, cx| a.notify(notice, cx))
}

impl Activity {
    pub fn global(cx: &App) -> Entity<Activity> {
        cx.global::<GlobalActivity>().0.clone()
    }

    pub fn host_ops(&self, scope: &ScopeId) -> Option<(&str, &[Op])> {
        let (boot, ops) = self.host_ops.get(scope)?;
        Some((boot, ops))
    }

    pub fn cancel_host_op(scope: &Scope, boot: &str, id: u64, cx: &App) -> Task<WriteOutcome<()>> {
        scope.cancel_host_op(cx, boot, id)
    }

    pub(crate) fn project_ops(
        &mut self,
        scope: ScopeId,
        boot: String,
        ops: Vec<Op>,
        cx: &mut Context<Self>,
    ) {
        self.host_ops.insert(scope, (boot, ops));
        cx.notify();
    }

    pub(crate) fn clear_host_ops(&mut self, scope: &ScopeId, cx: &mut Context<Self>) {
        if self.host_ops.remove(scope).is_some() {
            cx.notify();
        }
    }

    pub fn ops_in(&self, scope: &ScopeId) -> impl Iterator<Item = &Op> {
        self.ops
            .iter()
            .filter(move |op| self.op_scopes.get(&op.id) == Some(scope))
            .chain(self.host_ops(scope).into_iter().flat_map(|(_, ops)| ops))
    }

    /// A notice of one line. An ordinary one takes the place of the last, and a failure that of the
    /// same one.
    pub fn say(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        let n = Notice {
            window: workspace::window(cx),
            level: if error { Level::Error } else { Level::Info },
            title: text.into(),
            ..Notice::default()
        };
        let mut last = n.clone();
        let before = self.notices.iter().find(|old| {
            last.id = old.id;
            if !error {
                last.title.clone_from(&old.title);
            }
            **old == last
        });
        if let Some(id) = before.map(|old| old.id) {
            self.dismiss(id, cx);
        }
        self.notify(n, cx);
    }

    /// Keeps an entry in the log; an error or a warning starts unread.
    pub fn record(&mut self, level: Level, text: impl Into<String>, cx: &mut Context<Self>) {
        self.keep(level, text.into(), level != Level::Info, cx);
    }

    /// Whether the persisted log has loaded and has no pending write.
    pub fn log_saved(&self) -> bool {
        self.loaded && !self.dirty && !self.saving
    }

    /// A repeat moves its row to the end and stays read if the row was.
    fn keep(&mut self, level: Level, text: String, unread: bool, cx: &mut Context<Self>) {
        let text = detached_core::redact::text(&text);
        let same = |e: &Logged| e.level == level && e.text == text;
        let before = self.log.iter().position(same).map(|i| self.log.remove(i));
        self.last_event += 1;
        self.log.push(Logged {
            id: self.last_event,
            first: before.as_ref().map_or(self.last_event, |e| e.first),
            count: before.as_ref().map_or(1, |e| e.count + 1),
            at: detached_core::os::now(),
            level,
            unread: before.as_ref().map_or(unread, |e| e.unread),
            text,
        });
        if self.log.len() > LOG {
            self.log.remove(0);
        }
        self.unread = self.log.iter().filter(|e| e.unread).count();
        self.dirty = true;
        if self.loaded {
            self.schedule_save(cx);
        }
        cx.notify();
    }

    fn merge_loaded(&mut self, loaded: Vec<app_log::Entry>, cx: &mut Context<Self>) {
        self.loaded = true;
        if loaded.is_empty() {
            if self.dirty {
                self.schedule_save(cx);
            }
            return;
        }
        let live = std::mem::take(&mut self.log);
        self.last_event = 0;
        for entry in loaded {
            self.last_event += 1;
            self.log.push(Logged {
                id: self.last_event,
                first: self.last_event,
                count: entry.count.max(1),
                at: entry.at,
                level: entry.level,
                text: entry.text,
                unread: false,
            });
        }
        for mut entry in live {
            self.last_event += 1;
            entry.id = self.last_event;
            entry.first = self.last_event;
            self.log.push(entry);
        }
        let extra = self.log.len().saturating_sub(LOG);
        if extra > 0 {
            self.log.drain(..extra);
        }
        self.unread = self.log.iter().filter(|e| e.unread).count();
        if self.dirty {
            self.schedule_save(cx);
        }
        cx.notify();
    }

    fn snapshot_log(&self) -> Vec<app_log::Entry> {
        self.log
            .iter()
            .map(|e| app_log::Entry {
                at: e.at,
                level: e.level,
                text: e.text.clone(),
                count: e.count,
            })
            .collect()
    }

    pub fn clear_log(&mut self, cx: &mut Context<Self>) {
        self.log.clear();
        self.unread = 0;
        self.dirty = true;
        self.schedule_save(cx);
        cx.notify();
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.saving || !self.dirty || self.quitting {
            return;
        }
        let Some(dir) = self.data_dir.clone() else {
            self.dirty = false;
            return;
        };
        self.saving = true;
        self.dirty = false;
        let entries = self.snapshot_log();
        let done = blocking::run(cx, move || {
            let _ = app_log::save(&dir, &entries);
        });
        crate::spawn_entity(cx, async move |this, cx| {
            done.await;
            this.update(cx, |a, cx| {
                a.saving = false;
                if a.dirty {
                    a.schedule_save(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn flush_on_quit(&mut self, cx: &mut Context<Self>) -> Option<Task<()>> {
        self.quitting = true;
        if !self.dirty || !self.loaded {
            return None;
        }
        self.dirty = false;
        let dir = self.data_dir.clone()?;
        let entries = self.snapshot_log();
        Some(blocking::run(cx, move || {
            let _ = app_log::save(&dir, &entries);
        }))
    }

    #[cfg(unix)]
    pub fn events(
        &self,
        epoch: &str,
        after: Option<detached_core::owner::EventCursor>,
    ) -> detached_core::owner::EventPage {
        use detached_core::owner::{EVENTS_PER_PAGE, EventCursor, EventPage, EventRecord};

        let floor = self
            .log
            .first()
            .map_or(self.last_event, |entry| entry.id - 1);
        let after =
            after.filter(|c| c.epoch == epoch && (floor..=self.last_event).contains(&c.seq));
        let start = after.as_ref().map_or(floor, |c| c.seq);
        let entries: Vec<_> = self
            .log
            .iter()
            .filter(|entry| entry.id > start)
            .take(EVENTS_PER_PAGE)
            .map(|item| EventRecord {
                seq: item.id,
                at: item.at,
                level: match item.level {
                    Level::Info => "info",
                    Level::Warn => "warn",
                    Level::Error => "error",
                }
                .into(),
                text: item.text[..item.text.floor_char_boundary(3072)].into(),
                truncated: item.text.len() > 3072,
            })
            .collect();
        EventPage {
            cursor: EventCursor {
                epoch: epoch.into(),
                seq: entries.last().map_or(start, |e| e.seq),
            },
            reset: after.is_none(),
            entries,
        }
    }

    pub fn read_log(&mut self, cx: &mut Context<Self>) {
        self.read_log_through(None, self.last_event, cx);
    }

    pub fn read_log_through(&mut self, filter: Option<Level>, last: u64, cx: &mut Context<Self>) {
        let before = self.unread;
        for entry in &mut self.log {
            if entry.unread && entry.id <= last && entry.matches(filter) {
                entry.unread = false;
                self.unread -= 1;
            }
        }
        if self.unread != before {
            cx.notify();
        }
    }

    /// Adds `n` with a fresh id; info notices go away after 6 s, warnings and failures stay until dismissed.
    pub fn notify(&mut self, n: Notice, cx: &mut Context<Self>) -> u64 {
        self.notify_with_details(n, None, cx)
    }

    /// With `details` for the log alone.
    pub fn notify_with_details(
        &mut self,
        mut n: Notice,
        details: Option<String>,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.last_notice += 1;
        let id = self.last_notice;
        n.id = id;
        n.window = workspace::window(cx);
        let actionable = n.action.is_some() || n.open.is_some() || n.reveal.is_some();
        if n.level != Level::Info || actionable {
            let text = std::iter::once(n.title.as_str())
                .chain(n.body.as_deref())
                .chain(details.as_deref().filter(|d| Some(*d) != n.body.as_deref()))
                .collect::<Vec<_>>()
                .join("\n");
            self.record(n.level, text, cx);
        }
        let auto_ms = if n.level == Level::Error || n.signal == Some(ToastSignal::Fail) {
            0
        } else {
            n.duration_ms
                .unwrap_or(if n.level == Level::Info { 6_000 } else { 0 })
        };
        if auto_ms > 0 {
            self.timers.insert(id, (auto_ms, auto_ms));
            crate::spawn_entity(cx, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(TOAST_TICK_MS))
                        .await;
                    let keep = this
                        .update(cx, |a, cx| a.tick_notice(id, TOAST_TICK_MS, cx))
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            })
            .detach();
        }
        self.notices.push(n);
        if self.notices.len() > NOTICES {
            self.dismiss(self.notices[0].id, cx);
        } else {
            cx.notify();
        }
        id
    }

    fn tick_notice(&mut self, id: u64, step: u64, cx: &mut Context<Self>) -> bool {
        let paused = self.is_paused(id);
        let Some((remaining, _)) = self.timers.get_mut(&id) else {
            return false;
        };
        if paused {
            return true;
        }
        *remaining = remaining.saturating_sub(step);
        if *remaining == 0 {
            self.dismiss(id, cx);
            return false;
        }
        cx.emit(NoticeTick);
        true
    }

    /// Remaining and total auto-dismiss milliseconds for notice `id`, if it auto-dismisses.
    pub fn remaining(&self, id: u64) -> Option<(u64, u64)> {
        self.timers.get(&id).copied()
    }

    pub fn is_paused(&self, id: u64) -> bool {
        self.hint_mode || self.paused.contains(&id) || self.keyboard_paused.contains(&id)
    }

    pub fn set_paused(&mut self, id: u64, paused: bool, cx: &mut Context<Self>) {
        let changed = if paused {
            self.paused.insert(id)
        } else {
            self.paused.remove(&id)
        };
        if changed {
            cx.emit(NoticeTick);
        }
    }

    pub fn set_notice_keyboard_paused(&mut self, id: u64, paused: bool, cx: &mut Context<Self>) {
        let changed = if paused {
            self.timers.contains_key(&id) && self.keyboard_paused.insert(id)
        } else {
            self.keyboard_paused.remove(&id)
        };
        if changed {
            cx.emit(NoticeTick);
        }
    }

    pub fn set_notice_hint_mode(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.hint_mode != open {
            self.hint_mode = open;
            cx.emit(NoticeTick);
        }
    }

    pub fn config_problem(problem: &detached_core::settings::FileProblem, cx: &mut App) {
        let file = problem
            .file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let (title, body, reveal) = match &problem.backup {
            Some(backup) => (
                format!("{file} could not be read and was moved aside"),
                format!("Saved as {}. {}", backup.display(), problem.error),
                backup,
            ),
            None => (
                format!("{file} could not be read"),
                problem.error.clone(),
                &problem.file,
            ),
        };
        if let Some(activity) = cx.try_global::<GlobalActivity>() {
            activity.0.clone().update(cx, |a, cx| {
                a.notify(
                    Notice {
                        level: Level::Warn,
                        title,
                        body: Some(body),
                        reveal: Some(reveal.clone()),
                        ..Notice::default()
                    },
                    cx,
                );
            });
        }
    }

    pub fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        self.notices.retain(|n| n.id != id);
        self.timers.remove(&id);
        self.paused.remove(&id);
        self.keyboard_paused.remove(&id);
        cx.notify();
    }

    /// Takes away the notices that say `text`, which is no longer so.
    pub(crate) fn no_longer(&mut self, text: &str, cx: &mut Context<Self>) {
        let old = self.notices.iter().filter(|n| n.title.contains(text));
        for id in old.map(|n| n.id).collect::<Vec<_>>() {
            self.dismiss(id, cx);
        }
    }

    pub fn dismiss_all(&mut self, cx: &mut Context<Self>) {
        for n in std::mem::take(&mut self.notices) {
            self.dismiss(n.id, cx);
        }
    }

    /// Runs a cancellable op (`f` gets the op id and a progress sink) with its latest progress line in
    /// the menu's foot, then emits `OpEnded`.
    pub fn run_op<R: Send + 'static>(
        &mut self,
        repo: &str,
        label: &str,
        f: impl FnOnce(&AppState, u64, &(dyn Fn(&str) + Sync)) -> R + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<R> {
        let scope = Workspace::get(cx).local_id().clone();
        self.run_op_in(scope, repo, label, f, cx)
    }

    pub(crate) fn run_op_in<R: Send + 'static>(
        &mut self,
        scope: ScopeId,
        repo: &str,
        label: &str,
        f: impl FnOnce(&AppState, u64, &(dyn Fn(&str) + Sync)) -> R + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<R> {
        self.run_tagged(scope, (repo, label), None, f, cx)
    }

    pub(crate) fn run_tagged<R: Send + 'static>(
        &mut self,
        scope: ScopeId,
        (repo, label): (&str, &str),
        tag: Option<String>,
        f: impl FnOnce(&AppState, u64, &(dyn Fn(&str) + Sync)) -> R + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<R> {
        let core = crate::core(cx).clone();
        let id = core.ops.id();
        self.op_scopes.insert(id, scope.clone());
        self.ops.push(Op {
            id,
            tag,
            repo: repo.into(),
            label: label.into(),
            line: String::new(),
            recent: vec![],
        });
        cx.notify();
        let weak = cx.weak_entity();
        let done = blocking::stream(
            cx,
            move |send| {
                let result = f(&core, id, &|line: &str| send(line.to_string()));
                core.ops.finish(id);
                result
            },
            move |lines: Vec<String>, cx| {
                weak.update(cx, |a, cx| {
                    if let (Some(op), Some(line)) =
                        (a.ops.iter_mut().find(|o| o.id == id), lines.last())
                    {
                        op.line.clone_from(line);
                        op.recent.extend(lines);
                        let excess = op.recent.len().saturating_sub(8);
                        op.recent.drain(..excess);
                        cx.notify();
                    }
                })
                .ok();
            },
        );
        // Created before spawn so dropping an unpolled Task still clears the op.
        let mut guard = OpGuard {
            op: Some((id, scope, repo.to_string())),
            core: crate::core(cx).clone(),
            activity: cx.weak_entity(),
            life: crate::Lifetime::of(cx),
            cx: cx.to_async(),
        };
        cx.spawn(async move |this, cx| {
            let r = done.await;
            if let Some((id, scope, repo)) = guard.op.take()
                && !guard.life.is_closed()
            {
                this.update(cx, |a, cx| a.end_op(id, scope, repo, cx)).ok();
            }
            r
        })
    }

    fn end_op(&mut self, id: u64, scope: ScopeId, repo: String, cx: &mut Context<Self>) {
        self.ops.retain(|o| o.id != id);
        self.op_scopes.remove(&id);
        cx.emit(OpEnded { scope, repo });
        cx.notify();
    }

    pub fn cancel_op(id: u64, cx: &App) {
        crate::core(cx).ops.cancel(id);
    }

    /// Stops an operation of `scope`, wherever that is.
    pub fn cancel_in(scope: &Scope, id: u64, cx: &App) {
        if scope.id().is_local() {
            Self::cancel_op(id, cx);
        } else if let Some((boot, _)) = Activity::global(cx).read(cx).host_ops(scope.id()) {
            Self::cancel_host_op(scope, boot, id, cx).detach();
        }
    }
}

struct OpGuard {
    op: Option<(u64, ScopeId, String)>,
    core: Arc<AppState>,
    activity: WeakEntity<Activity>,
    life: crate::Lifetime,
    cx: AsyncApp,
}

impl Drop for OpGuard {
    fn drop(&mut self) {
        if let Some((id, scope, repo)) = self.op.take() {
            self.core.ops.cancel(id);
            if !self.life.is_closed() {
                let (activity, life) = (self.activity.clone(), self.life.clone());
                // Defer so dropping inside an Activity or App borrow never re-enters App.
                self.cx
                    .spawn(async move |cx| {
                        if !life.is_closed() {
                            activity
                                .update(cx, |a, cx| a.end_op(id, scope, repo, cx))
                                .ok();
                        }
                    })
                    .detach();
            }
        }
    }
}

#[cfg(test)]
mod tests;
