//! What the app is doing and has said: running ops, notices, the status message, and the log of
//! errors and warnings the Events app shows.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use detached_core::state::AppState;
use gpui::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity};
use serde::{Deserialize, Serialize};

use crate::blocking;
use crate::calls::{Scope, ScopeId, WriteOutcome};
use crate::doc::Doc;
use crate::workspace::Workspace;

const TOAST_TICK_MS: u64 = 250;

/// A running network op, shown in the status bar with its latest progress line.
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    #[default]
    Info,
    Warn,
    Error,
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
    ShowHiddenFile {
        scope: crate::calls::ScopeId,
        name: String,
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
    pub level: Level,
    pub signal: Option<ToastSignal>,
    pub title: String,
    pub body: Option<String>,
    pub repo: Option<String>,
    pub files: Vec<String>,
    pub open: Option<PathBuf>,
    pub reveal: Option<PathBuf>,
    pub action: Option<(String, ToastAction)>,
    /// Auto-dismiss duration in ms; ignored for `Level::Error` (failures stay until dismissed).
    pub duration_ms: Option<u64>,
}

/// An entry in the in-memory Events log.
#[derive(Clone, Debug, PartialEq)]
pub struct Logged {
    /// Increases across clears for the lifetime of the log.
    pub id: u64,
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

/// What the Events app keeps at most.
const LOG: usize = 500;
/// Active toasts kept at most; older ones drop while remaining in `log`.
const NOTICES: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub text: String,
    pub error: bool,
}

/// An op on `repo` ended.
pub struct OpEnded {
    pub scope: ScopeId,
    pub repo: String,
}

#[derive(Default)]
pub struct Activity {
    pub ops: Vec<Op>,
    pub notices: Vec<Notice>,
    pub message: Option<Message>,
    message_version: u64,
    /// Events, oldest first.
    pub log: Vec<Logged>,
    /// Retained entries the Events app has yet to show.
    pub unread: usize,
    last_event: u64,
    op_scopes: HashMap<u64, ScopeId>,
    host_ops: HashMap<ScopeId, (String, Vec<Op>)>,
    last_notice: u64,
    timers: HashMap<u64, (u64, u64)>,
    paused: HashSet<u64>,
    keyboard_paused: HashSet<u64>,
    hint_mode: bool,
    notice_timer: Option<Task<()>>,
}

/// Notified on toast countdown ticks so only toast views re-render.
pub struct NoticeTicks;

struct GlobalActivity {
    activity: Entity<Activity>,
    notice_ticks: Entity<NoticeTicks>,
}

impl Global for GlobalActivity {}

impl EventEmitter<OpEnded> for Activity {}

pub(crate) fn init(cx: &mut App) {
    let activity = cx.new(|_| Activity::default());
    let notice_ticks = cx.new(|_| NoticeTicks);
    cx.set_global(GlobalActivity {
        activity,
        notice_ticks,
    });
}

impl Activity {
    pub fn global(cx: &App) -> Entity<Activity> {
        cx.global::<GlobalActivity>().activity.clone()
    }

    pub fn notice_ticks(cx: &App) -> Entity<NoticeTicks> {
        cx.global::<GlobalActivity>().notice_ticks.clone()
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

    /// The single status message slot, for 10 s or until replaced or clicked away; an error stays
    /// in the log.
    pub fn say(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        let text = text.into();
        if error {
            self.record(Level::Error, text.clone(), cx);
        }
        self.set_message(text, error, cx);
    }

    fn set_message(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        self.message = Some(Message { text, error });
        self.message_version += 1;
        let version = self.message_version;
        crate::spawn_entity(cx, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            this.update(cx, |a, cx| {
                a.clear_message_if_current(version, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Keeps an error or warning for the Events app.
    pub fn record(&mut self, level: Level, text: impl Into<String>, cx: &mut Context<Self>) {
        self.last_event += 1;
        self.log.push(Logged {
            id: self.last_event,
            at: detached_core::os::now(),
            level,
            text: text.into(),
            unread: true,
        });
        if self.log.len() > LOG {
            self.unread -= usize::from(self.log.remove(0).unread);
        }
        self.unread += 1;
        cx.notify();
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

    pub fn clear_log(&mut self, cx: &mut Context<Self>) {
        self.clear_log_through(None, self.last_event, cx);
    }

    /// Entries arriving after the displayed count survive the clear.
    pub fn clear_log_through(&mut self, filter: Option<Level>, last: u64, cx: &mut Context<Self>) {
        let before = self.log.len();
        self.log
            .retain(|entry| entry.id > last || !entry.matches(filter));
        if self.log.len() != before {
            self.unread = self.log.iter().filter(|entry| entry.unread).count();
            cx.notify();
        }
    }

    pub fn message_version(&self) -> u64 {
        self.message_version
    }

    pub fn clear_message_if_current(&mut self, version: u64, cx: &mut Context<Self>) {
        if self.message_version == version && self.message.is_some() {
            self.clear_message(cx);
        }
    }

    pub fn clear_message(&mut self, cx: &mut Context<Self>) {
        self.message = None;
        cx.notify();
    }

    /// Adds `n` with a fresh id; info notices go away after 6 s, failures stay until dismissed.
    pub fn notify(&mut self, n: Notice, cx: &mut Context<Self>) -> u64 {
        self.notify_with_details(n, None, cx)
    }

    pub fn report(&mut self, n: Notice, details: Option<String>, cx: &mut Context<Self>) {
        self.set_message(n.title.clone(), n.level == Level::Error, cx);
        self.notify_with_details(n, details, cx);
    }

    pub fn notify_with_details(
        &mut self,
        mut n: Notice,
        details: Option<String>,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.last_notice += 1;
        let id = self.last_notice;
        n.id = id;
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
        }
        self.notices.push(n);
        while self.notices.len() > NOTICES {
            let oldest = self.notices.remove(0).id;
            self.timers.remove(&oldest);
            self.paused.remove(&oldest);
            self.keyboard_paused.remove(&oldest);
        }
        self.sync_notice_timer(cx);
        cx.notify();
        id
    }

    fn has_active_notice_timer(&self) -> bool {
        !self.hint_mode
            && self
                .timers
                .keys()
                .any(|id| !self.paused.contains(id) && !self.keyboard_paused.contains(id))
    }

    fn sync_notice_timer(&mut self, cx: &mut Context<Self>) {
        if !self.has_active_notice_timer() {
            self.notice_timer = None;
            return;
        }
        if self.notice_timer.is_some() {
            return;
        }
        self.notice_timer = Some(crate::spawn_entity(cx, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(TOAST_TICK_MS))
                    .await;
                let keep = this
                    .update(cx, |a, cx| a.tick_notices(TOAST_TICK_MS, cx))
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
    }

    fn tick_notices(&mut self, step: u64, cx: &mut Context<Self>) -> bool {
        let mut expired = Vec::new();
        let mut ticked = false;
        let ids: Vec<u64> = self.timers.keys().copied().collect();
        for id in ids {
            if self.is_paused(id) {
                continue;
            }
            if let Some((remaining, _)) = self.timers.get_mut(&id) {
                *remaining = remaining.saturating_sub(step);
                ticked = true;
                if *remaining == 0 {
                    expired.push(id);
                }
            }
        }
        if !expired.is_empty() {
            for id in expired {
                self.remove_notice(id);
            }
            cx.notify();
        } else if ticked {
            Self::notify_notice_ticks(cx);
        }
        let keep = self.has_active_notice_timer();
        if !keep {
            self.notice_timer = None;
        }
        keep
    }

    fn notify_notice_ticks(cx: &mut App) {
        if let Some(ticks) = cx
            .try_global::<GlobalActivity>()
            .map(|g| g.notice_ticks.clone())
        {
            ticks.update(cx, |_, cx| cx.notify());
        }
    }

    fn remove_notice(&mut self, id: u64) {
        self.notices.retain(|n| n.id != id);
        self.timers.remove(&id);
        self.paused.remove(&id);
        self.keyboard_paused.remove(&id);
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
            self.sync_notice_timer(cx);
            Self::notify_notice_ticks(cx);
        }
    }

    pub fn set_notice_keyboard_paused(&mut self, id: u64, paused: bool, cx: &mut Context<Self>) {
        let changed = if paused {
            self.timers.contains_key(&id) && self.keyboard_paused.insert(id)
        } else {
            self.keyboard_paused.remove(&id)
        };
        if changed {
            self.sync_notice_timer(cx);
            Self::notify_notice_ticks(cx);
        }
    }

    pub fn set_notice_hint_mode(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.hint_mode != open {
            self.hint_mode = open;
            self.sync_notice_timer(cx);
            Self::notify_notice_ticks(cx);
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
            activity.activity.clone().update(cx, |a, cx| {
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
        self.remove_notice(id);
        self.sync_notice_timer(cx);
        cx.notify();
    }

    /// Runs a cancellable op (`f` gets the op id and a progress sink) with its latest progress line in
    /// the status bar, then emits `OpEnded`.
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
        let activity = weak.clone();
        let work_core = core.clone();
        let done = blocking::stream(
            cx,
            move |send| {
                let result = f(&work_core, id, &|line: &str| send(line.to_string()));
                work_core.ops.finish(id);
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
        let guard = OpGuard {
            op: Some((id, scope, repo.to_string())),
            core,
            activity,
            life: crate::Lifetime::of(cx),
            cx: cx.to_async(),
        };
        cx.spawn(async move |_, cx| {
            let r = done.await;
            guard.finish(cx);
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
}

struct OpGuard {
    op: Option<(u64, ScopeId, String)>,
    core: Arc<AppState>,
    activity: WeakEntity<Activity>,
    life: crate::Lifetime,
    cx: AsyncApp,
}

impl OpGuard {
    fn finish(mut self, cx: &mut AsyncApp) {
        if let Some((id, scope, repo)) = self.op.take()
            && !self.life.is_closed()
        {
            self.activity
                .update(cx, |a, cx| a.end_op(id, scope, repo, cx))
                .ok();
        }
    }
}

impl Drop for OpGuard {
    fn drop(&mut self) {
        let Some((id, scope, repo)) = self.op.take() else {
            return;
        };
        self.core.ops.cancel(id);
        if self.life.is_closed() {
            return;
        }
        let activity = self.activity.clone();
        let life = self.life.clone();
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

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::atomic::Ordering;

    use gpui::TestAppContext;

    use super::*;

    fn boot(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Activity>) {
        let dir = crate::boot(cx);
        (dir, cx.update(|cx| Activity::global(cx)))
    }

    fn record(n: usize, activity: &Entity<Activity>, cx: &mut TestAppContext) {
        activity.update(cx, |a, cx| {
            (0..n).for_each(|i| a.record(Level::Warn, i.to_string(), cx))
        });
    }

    #[gpui::test]
    fn an_op_is_recorded_while_it_runs_and_removed_when_it_ends(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        let ended = Rc::new(RefCell::new(vec![]));
        let seen = ended.clone();
        let _sub = cx.update(|cx| {
            cx.subscribe(&activity, move |_, e: &OpEnded, _| {
                seen.borrow_mut().push(e.repo.clone())
            })
        });
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let task = activity.update(cx, |a, cx| {
            a.run_op(
                "/r",
                "Fetch",
                move |_, id, _| {
                    wait.recv().unwrap();
                    id
                },
                cx,
            )
        });
        let op = activity.read_with(cx, |a, _| a.ops.clone());
        assert_eq!((op.len(), op[0].repo.as_str()), (1, "/r"));
        go.send(()).unwrap();
        cx.executor().allow_parking();
        assert_eq!(cx.foreground_executor().block_test(task), op[0].id);
        assert!(activity.read_with(cx, |a, _| a.ops.is_empty()));
        assert_eq!(*ended.borrow(), ["/r"]);
    }

    #[gpui::test]
    fn a_cancel_reaches_the_running_op_and_it_stops(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        let task = activity.update(cx, |a, cx| {
            a.run_op(
                "/r",
                "Fetch",
                |core, id, _| {
                    core.op(id, |cancel| {
                        while !cancel.load(Ordering::SeqCst) {
                            std::thread::yield_now();
                        }
                        "cancelled"
                    })
                },
                cx,
            )
        });
        let id = activity.read_with(cx, |a, _| a.ops[0].id);
        cx.update(|cx| Activity::cancel_op(id, cx));
        cx.executor().allow_parking();
        assert_eq!(cx.foreground_executor().block_test(task), "cancelled");
        assert!(activity.read_with(cx, |a, _| a.ops.is_empty()));
    }

    #[gpui::test]
    fn info_notices_go_after_6_s_and_others_stay(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        let notice = |level| Notice {
            level,
            title: "t".into(),
            ..Notice::default()
        };
        let (info, warn) = activity.update(cx, |a, cx| {
            (
                a.notify(notice(Level::Info), cx),
                a.notify(notice(Level::Warn), cx),
            )
        });
        assert_ne!(info, warn);
        cx.executor().advance_clock(Duration::from_secs(5));
        assert_eq!(activity.read_with(cx, |a, _| a.notices.len()), 2);
        cx.executor().advance_clock(Duration::from_secs(1));
        let ids = activity.read_with(cx, |a, _| {
            a.notices.iter().map(|n| n.id).collect::<Vec<_>>()
        });
        assert_eq!(ids, [warn]);
    }

    #[cfg(unix)]
    #[gpui::test]
    fn event_pages_reset_expired_and_foreign_cursors(cx: &mut TestAppContext) {
        use detached_core::owner::{EVENTS_PER_PAGE, EventCursor};
        let (_dir, activity) = boot(cx);
        record(LOG + 2, &activity, cx);
        activity.read_with(cx, |a, _| {
            let expired = EventCursor {
                epoch: "host".into(),
                seq: 1,
            };
            let page = a.events("host", Some(expired));
            assert!(page.reset);
            assert_eq!(page.entries.len(), EVENTS_PER_PAGE);
            assert_eq!(page.entries[0].seq, 3);
            let next = a.events("host", Some(page.cursor.clone()));
            assert!(!next.reset);
            assert_eq!(next.entries[0].seq, page.cursor.seq + 1);
            let other = a.events("next host", Some(page.cursor));
            assert!(other.reset);
            assert_eq!(other.entries[0].seq, 3);
        });
    }

    #[gpui::test]
    fn a_report_keeps_diagnostics_in_one_event_and_shows_the_summary(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        let title = "Fetch failed";
        let details = "fatal: '/tmp/remote.git' does not appear to be a git repository";
        activity.update(cx, |a, cx| {
            a.report(
                Notice {
                    level: Level::Error,
                    title: title.into(),
                    ..Notice::default()
                },
                Some(details.into()),
                cx,
            );
        });
        activity.read_with(cx, |a, _| {
            assert_eq!(a.notices[0].title, title);
            assert!(a.notices[0].body.is_none());
            assert_eq!(
                a.message.as_ref(),
                Some(&Message {
                    text: title.into(),
                    error: true
                })
            );
            assert_eq!(a.log.len(), 1);
            assert_eq!(a.log[0].level, Level::Error);
            assert_eq!(a.log[0].text, format!("{title}\n{details}"));
        });
    }

    #[gpui::test]
    fn toast_hover_pauses_auto_dismiss_and_failures_stay(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        let (ready, fail) = activity.update(cx, |a, cx| {
            let ready = a.notify(
                Notice {
                    level: Level::Info,
                    signal: Some(ToastSignal::Ready),
                    title: "Ready".into(),
                    duration_ms: Some(4_000),
                    ..Notice::default()
                },
                cx,
            );
            let fail = a.notify(
                Notice {
                    level: Level::Error,
                    signal: Some(ToastSignal::Fail),
                    title: "CI failed".into(),
                    duration_ms: Some(2_000),
                    ..Notice::default()
                },
                cx,
            );
            (ready, fail)
        });
        assert_eq!(activity.read_with(cx, |a, _| a.remaining(fail)), None);
        cx.executor().advance_clock(Duration::from_secs(2));
        assert_eq!(
            activity.read_with(cx, |a, _| a.remaining(ready)),
            Some((2_000, 4_000))
        );
        activity.update(cx, |a, cx| a.set_paused(ready, true, cx));
        cx.executor().advance_clock(Duration::from_secs(5));
        assert_eq!(
            activity.read_with(cx, |a, _| a.remaining(ready)),
            Some((2_000, 4_000))
        );
        activity.update(cx, |a, cx| a.set_paused(ready, false, cx));
        cx.executor().advance_clock(Duration::from_secs(2));
        let ids: Vec<_> = activity.read_with(cx, |a, _| a.notices.iter().map(|n| n.id).collect());
        assert_eq!(ids, [fail]);
    }

    #[gpui::test]
    fn the_log_keeps_500_and_drops_the_oldest(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        record(LOG + 1, &activity, cx);
        activity.update(cx, |a, cx| {
            assert_eq!(a.log.len(), LOG);
            assert_eq!(a.unread, LOG);
            assert_eq!(a.log[0].text, "1");
            assert_eq!(a.log[LOG - 1].text, LOG.to_string());

            let last = a.log[LOG - 1].id;
            a.read_log(cx);
            a.record(Level::Error, "new", cx);
            assert_eq!(a.unread, 1);
            a.clear_log_through(None, last, cx);
            assert_eq!(a.log.len(), 1);
            assert_eq!(a.log[0].text, "new");
            assert_eq!(a.unread, 1);
        });
    }

    #[gpui::test]
    fn a_filtered_clear_preserves_read_state_and_later_entries(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        let last = activity.update(cx, |a, cx| {
            a.say("read error", true, cx);
            a.read_log(cx);
            a.notify(
                Notice {
                    level: Level::Warn,
                    title: "warning".into(),
                    duration_ms: Some(250),
                    ..Notice::default()
                },
                cx,
            );
            a.record(Level::Error, "unread error", cx);
            a.log.last().unwrap().id
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        activity.update(cx, |a, cx| {
            assert!(a.notices.is_empty());
            assert_eq!(a.log.len(), 3, "the warning outlives its toast");
            a.record(Level::Warn, "warning", cx);
            a.read_log_through(Some(Level::Warn), last, cx);
            a.clear_log_through(Some(Level::Warn), last, cx);
            assert_eq!(a.unread, 2);
            assert_eq!(
                a.log
                    .iter()
                    .map(|e| (e.text.as_str(), e.unread))
                    .collect::<Vec<_>>(),
                [
                    ("read error", false),
                    ("unread error", true),
                    ("warning", true)
                ]
            );
            assert!(a.log[2].id > last);

            a.read_log_through(Some(Level::Warn), a.log[2].id, cx);
            assert_eq!(a.unread, 1);
            assert!(a.log[1].unread);
            assert!(!a.log[2].unread);
            a.clear_log(cx);
            assert_eq!(a.message.as_ref().unwrap().text, "read error");
            a.record(Level::Warn, "warning", cx);
            a.clear_log_through(None, last, cx);
            assert_eq!((a.log.len(), a.unread), (1, 1));
        });
    }

    #[gpui::test]
    fn unread_counts_and_clears(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        record(2, &activity, cx);
        activity.update(cx, |a, cx| a.say("failed", true, cx));
        assert_eq!(activity.read_with(cx, |a, _| a.unread), 3);
        activity.update(cx, |a, cx| a.read_log(cx));
        assert_eq!(
            activity.read_with(cx, |a, _| (a.unread, a.log.len())),
            (0, 3)
        );
        record(1, &activity, cx);
        assert_eq!(activity.read_with(cx, |a, _| a.unread), 1);
        activity.update(cx, |a, cx| a.clear_log(cx));
        assert_eq!(
            activity.read_with(cx, |a, _| (a.unread, a.log.len())),
            (0, 0)
        );
    }

    #[gpui::test]
    fn actionable_info_notice_is_logged_while_plain_info_is_not(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        activity.update(cx, |a, cx| {
            a.notify(
                Notice {
                    level: Level::Info,
                    title: "Plain info".into(),
                    ..Notice::default()
                },
                cx,
            );
            a.notify(
                Notice {
                    level: Level::Info,
                    title: "Export ready".into(),
                    body: Some("Saved to disk".into()),
                    action: Some(("Open".into(), ToastAction::Command("panel.events".into()))),
                    ..Notice::default()
                },
                cx,
            );
        });
        activity.read_with(cx, |a, _| {
            assert_eq!(a.log.len(), 1);
            assert_eq!(a.log[0].level, Level::Info);
            assert_eq!(a.log[0].text, "Export ready\nSaved to disk");
        });
    }

    #[gpui::test]
    fn dropping_a_running_op_ends_it_and_cancels_the_work(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        let ended = Rc::new(RefCell::new(vec![]));
        let seen = ended.clone();
        let _sub = cx.update(|cx| {
            cx.subscribe(&activity, move |_, e: &OpEnded, _| {
                seen.borrow_mut().push(e.repo.clone())
            })
        });
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let task = activity.update(cx, |a, cx| {
            a.run_op(
                "/r",
                "Fetch",
                move |core, id, _| {
                    core.op(id, |cancel| {
                        let _ = started_tx.send(());
                        while !cancel.load(Ordering::SeqCst) {
                            std::thread::yield_now();
                        }
                        let _ = done_tx.send(());
                    })
                },
                cx,
            )
        });
        started_rx.recv().unwrap();
        assert_eq!(
            activity.read_with(cx, |a, _| (a.ops.len(), a.op_scopes.len())),
            (1, 1)
        );
        drop(task);
        cx.run_until_parked();
        assert!(activity.read_with(cx, |a, _| a.ops.is_empty() && a.op_scopes.is_empty()));
        assert_eq!(*ended.borrow(), ["/r"]);
        done_rx
            .recv_timeout(detached_core::testutil::scaled(Duration::from_secs(5)))
            .unwrap();
    }

    #[gpui::test]
    fn dropping_an_unpolled_op_inside_update_ends_it(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        activity.update(cx, |a, cx| {
            drop(a.run_op("/r", "Fetch", |_, _, _| {}, cx));
        });
        cx.run_until_parked();
        assert!(activity.read_with(cx, |a, _| a.ops.is_empty() && a.op_scopes.is_empty()));
    }

    #[gpui::test]
    fn toast_ticks_notify_only_notice_ticks_until_expiry(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        let activity_hits = Rc::new(Cell::new(0usize));
        let tick_hits = Rc::new(Cell::new(0usize));
        let a_hits = activity_hits.clone();
        let t_hits = tick_hits.clone();
        let _subs = cx.update(|cx| {
            (
                cx.observe(&activity, move |_, _| a_hits.set(a_hits.get() + 1)),
                cx.observe(&Activity::notice_ticks(cx), move |_, _| {
                    t_hits.set(t_hits.get() + 1)
                }),
            )
        });
        let id = activity.update(cx, |a, cx| {
            a.notify(
                Notice {
                    level: Level::Info,
                    title: "Tick".into(),
                    duration_ms: Some(1_000),
                    ..Notice::default()
                },
                cx,
            )
        });
        cx.run_until_parked();
        activity_hits.set(0);
        tick_hits.set(0);

        cx.executor().advance_clock(Duration::from_millis(750));
        assert_eq!(activity_hits.get(), 0);
        assert_eq!(tick_hits.get(), 3);
        assert_eq!(
            activity.read_with(cx, |a, _| a.remaining(id)),
            Some((250, 1_000))
        );

        cx.executor().advance_clock(Duration::from_millis(250));
        assert_eq!(activity_hits.get(), 1);
        assert!(activity.read_with(cx, |a, _| a.notices.is_empty() && a.notice_timer.is_none()));
    }

    #[gpui::test]
    fn notices_cap_at_50_dropping_the_oldest(cx: &mut TestAppContext) {
        let (_dir, activity) = boot(cx);
        let first = activity.update(cx, |a, cx| {
            let first = a.notify(
                Notice {
                    level: Level::Info,
                    title: "notice 0".into(),
                    duration_ms: Some(6_000),
                    ..Notice::default()
                },
                cx,
            );
            a.set_paused(first, true, cx);
            for i in 1..(NOTICES + 5) {
                a.notify(
                    Notice {
                        level: Level::Error,
                        title: format!("notice {i}"),
                        ..Notice::default()
                    },
                    cx,
                );
            }
            first
        });
        activity.read_with(cx, |a, _| {
            assert_eq!(a.notices.len(), NOTICES);
            assert_eq!(a.notices[0].title, "notice 5");
            assert_eq!(
                a.notices[NOTICES - 1].title,
                format!("notice {}", NOTICES + 4)
            );
            assert_eq!(a.remaining(first), None);
            assert!(!a.paused.contains(&first));
            assert!(a.notice_timer.is_none());
            assert_eq!(a.log.len(), NOTICES + 4);
        });
    }
}
