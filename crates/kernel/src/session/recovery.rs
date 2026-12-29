use std::mem::take;
use std::time::Duration;

use detached_core::api;
use detached_core::backend::{self, Prompt};
use detached_core::error::{Error, Result};
use detached_core::logger::Level;
use gpui::{App, Context, Entity, EntityId, Task, WeakEntity};

use super::{Back, CONTINUE, End, Item, RestoreAction, Session, Sessions, State, Wake};
use crate::{blocking, clock};

const TRUST_CHANGED: &str = "The repo's agent settings changed, so the session ended. A new one \
    loads them only once you trust them.";

/// Restarts after crashes within `RESTART_WINDOW`; past them the session stays ended.
const RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(10 * 60);
/// The waits before the retries of a turn that failed on a passing API error.
pub(super) const RETRY_AFTER: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_secs(120),
    Duration::from_secs(600),
];

const RESTORE_STALE: &str =
    "The files changed since that list, so nothing was done. Check the new one.";

const ALREADY_OPEN: &str = "This conversation is already open in another session.";

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Retry {
    /// In ms since the epoch.
    pub(crate) due: u64,
    /// The turn was a wake's.
    pub(crate) wake: bool,
}

pub(super) fn drop_from_all(cx: &mut App, id: EntityId) {
    cx.global_mut::<Sessions>()
        .all
        .retain(|s| s.entity_id() != id && s.upgrade().is_some());
}

pub(super) fn drop_ended_for(cx: &mut App, id: &str, keep: EntityId) {
    let stale: Vec<EntityId> = cx
        .global::<Sessions>()
        .all
        .iter()
        .filter_map(WeakEntity::upgrade)
        .filter(|s| {
            let run = s.read(cx);
            s.entity_id() != keep
                && run.id.as_deref() == Some(id)
                && matches!(run.state, State::Ended(_))
        })
        .map(|s| s.entity_id())
        .collect();
    if !stale.is_empty() {
        cx.global_mut::<Sessions>()
            .all
            .retain(|s| !stale.contains(&s.entity_id()) && s.upgrade().is_some());
    }
}

pub(crate) fn wake_target(cx: &App, id: &str) -> Option<Entity<Session>> {
    let mut starting = None;
    let mut ended: Option<Entity<Session>> = None;
    for s in super::all(cx) {
        let run = s.read(cx);
        if run.id.as_deref() != Some(id) || run.is_mirror() || run.is_worker() {
            continue;
        }
        match run.state {
            State::Idle | State::Running => return Some(s),
            State::Starting => {
                starting.get_or_insert(s);
            }
            State::Ended(_) => {
                let better = ended.as_ref().is_none_or(|prev| {
                    let prev = prev.read(cx);
                    run.wakeable_end()
                        || run.state == State::Ended(End::Trust) && !prev.wakeable_end()
                        || !prev.wakeable_end() && prev.state != State::Ended(End::Trust)
                });
                if better {
                    ended = Some(s);
                }
            }
        }
    }
    starting.or(ended)
}

impl Session {
    pub(super) fn reject_duplicate(&mut self, cx: &mut Context<Self>) {
        self.id = None;
        self.fail(ALREADY_OPEN.into());
        self.close(End::Failed(ALREADY_OPEN.into()), cx);
    }
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        self.hidden = !visible;
        self.arm_hibernation(cx);
    }

    /// Takes the restart asked for once the session is free, else hibernates a hidden one later.
    pub(super) fn arm_hibernation(&mut self, cx: &mut Context<Self>) {
        if self.renew_if_free(cx) {
            return;
        }
        if !self.hidden || self.state != State::Idle || self.id.is_none() || !self.quiet() {
            self.hibernation = None;
        } else if self.hibernation.is_none() {
            self.hibernation = Some(crate::spawn_entity(cx, async |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(30 * 60))
                    .await;
                this.update(cx, |s, cx| s.close(End::Hibernated, cx)).ok();
            }));
        }
    }

    pub fn wake_requested(&self) -> bool {
        self.wakeable_end() && self.wake_due.is_some() && self.restart_at.is_none()
    }

    pub(super) fn wakeable_end(&self) -> bool {
        matches!(
            self.state,
            State::Ended(End::Hibernated | End::Failed(_) | End::Crashed(_))
        ) || (self.state == State::Ended(End::Trust) && self.trust_wake)
    }

    fn clear_recovery(&mut self, reason: &str) {
        self.restart_at = None;
        self.restart_at_ms = None;
        self.assembly_resume = None;
        self.resume = false;
        self.resume_at = None;
        self.resume_wakes = false;
        self.retry_at = None;
        self.trust_wake = false;
        if let Some(why) = self.wake_due.take() {
            super::wakes::log_wake(self.id.as_deref(), why, "dropped", reason);
        }
        self.return_queue();
    }

    /// Goes on from the ended `previous`: a wake it got meanwhile, its restarts, what waits in it
    /// and, when it was to restart, its cut turn.
    pub fn take_over(&mut self, previous: &Entity<Self>, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        drop_from_all(cx, previous.entity_id());
        self.given = previous.update(cx, |s, _| s.given.take());
        if matches!(self.state, State::Ended(_)) {
            previous.update(cx, |s, cx| {
                s.clear_recovery("take_over ended");
                cx.notify();
            });
            return;
        }
        previous.update(cx, |s, cx| {
            if s.wakeable_end() {
                self.wake_due = s.wake_due.take();
            }
            self.restarts = take(&mut s.restarts);
            self.out_until = s.out_until.take();
            self.renewal = take(&mut s.renewal);
            self.removed = take(&mut s.removed);
            if self.renewal.fresh.is_none() {
                (self.usage, self.parts) = (s.usage, s.parts.clone());
            }
            if self.renewal.replaces {
                self.rules = take(&mut s.rules);
            }
            self.queue.append(&mut s.queue);
            self.editing = s.editing.take();
            if s.restart_at.take().is_some() || self.renewal.replaces || s.is_passive() {
                s.restart_at_ms = None;
                self.resume = take(&mut s.resume);
                self.retries = take(&mut s.retries);
                self.assembly_resume = s.assembly_resume.take();
                self.resume_at = s.resume_at.take();
                self.resume_wakes = take(&mut s.resume_wakes);
                self.retry_at = s.retry_at.take();
                if self.wake_due.is_none() {
                    self.wake_due = s.wake_due.take();
                }
            }
            cx.notify();
        });
        if let Some(at) = self.out_until {
            self.limit_out(at, cx);
        }
    }

    /// A turn begins, so nothing before it is waited for.
    pub(super) fn forget_waits(&mut self) {
        (self.resume_at, self.retry_at, self.out_until) = (None, None, None);
        self.resume_wakes = false;
    }

    /// Goes on with the turn once the limit resets at `at`.
    pub(super) fn wait_for_reset(&mut self, at: u64, retry_wake: bool, cx: &mut Context<Self>) {
        self.unwake();
        (self.resume_at, self.resume_wakes) = (Some(at), retry_wake);
        self.task(cx, async move |this, cx| {
            clock::until(at, cx).await;
            this.update(cx, |s, cx| {
                if s.resume_at == Some(at) && s.can_wait() {
                    s.try_now(cx);
                }
            })
            .ok();
        });
    }

    /// Tries a turn that failed on a passing API error again after a growing wait: the wake of a
    /// woken turn, else a go-on. An owner's prompt in the meantime replaces it.
    pub(super) fn retry_later(&mut self, wake: bool, cx: &mut Context<Self>) {
        let delay = RETRY_AFTER[self.retries];
        self.retries += 1;
        let due = clock::now(cx) + delay.as_millis() as u64;
        self.wait_to_retry(Retry { due, wake }, cx);
    }

    pub(super) fn wait_to_retry(&mut self, retry: Retry, cx: &mut Context<Self>) {
        self.retry_at = Some(retry);
        let said = format!(
            "{}'s servers did not answer. The turn is tried again at {}.",
            self.spec.provider.short_name,
            detached_core::limits::reset_time(retry.due)
        );
        self.tell(Level::Warn, &said);
        self.note(said);
        self.task(cx, async move |this, cx| {
            clock::until(retry.due, cx).await;
            this.update(cx, |s, cx| {
                if s.waits_to_retry() && s.retry_at == Some(retry) {
                    s.try_now(cx);
                }
            })
            .ok();
        });
        cx.notify();
    }

    /// Whether a failed turn waits to be tried again by itself.
    pub fn waits_to_retry(&self) -> bool {
        self.retry_at.is_some() && self.state == State::Idle
    }

    /// Goes on after a wait: with the wake that failed, else with the turn.
    pub(super) fn take_up(&mut self, wake: bool, cx: &mut Context<Self>) {
        if wake {
            self.next_turn(cx);
            self.arm_hibernation(cx);
        } else {
            self.go_on(cx);
        }
        cx.notify();
    }

    /// Starts a turn by itself to go on after a crash or a limit's reset.
    pub(super) fn go_on(&mut self, cx: &mut Context<Self>) {
        self.push_item(Item::User(CONTINUE.into()));
        self.begin(Prompt::from(CONTINUE).into(), cx);
    }

    /// After a crash in Auto or Full, a chat or worker gets a new session on its conversation
    /// after a backoff, up to `RESTARTS` times in `RESTART_WINDOW`.
    pub(super) fn restart_later(&mut self, cx: &mut Context<Self>) {
        if !self.unattended() || self.id.is_none() || self.cancelled || self.ending.is_some() {
            return;
        }
        let now_ms = clock::now(cx);
        let window_ms = RESTART_WINDOW.as_millis() as u64;
        self.restarts
            .retain(|at| now_ms.saturating_sub(*at) < window_ms);
        if self.restarts.len() >= RESTARTS {
            let said = format!(
                "The agent exited {RESTARTS} times in {} minutes, so it stays stopped.",
                RESTART_WINDOW.as_secs() / 60
            );
            self.tell(Level::Warn, &said);
            return self.note(said);
        }
        if self.state == State::Running && self.woken {
            self.refund_wake(cx);
            self.wake_due = self.wake_due.max(Some(Wake::Message));
        }
        let cut = (self.state == State::Running && !self.woken)
            || (self.retry_at.is_some() && self.wake_due.is_none());
        self.restarts.push(now_ms);
        let delay = Duration::from_secs(5 << (self.restarts.len() - 1));
        let now = cx.background_executor().now();
        self.restart_at = Some(now + delay);
        self.restart_at_ms = Some(now_ms + delay.as_millis() as u64);
        self.resume = cut;
        self.tell(
            Level::Info,
            &format!("its agent starts again in {} s", delay.as_secs()),
        );
        self.note("The agent exited and starts again by itself.".into());
        self.task(cx, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        });
    }

    /// Pending crash restart to keep over an app restart: `(at, resume, restarts, wake)`.
    pub(crate) fn crash_restart(&self) -> Option<(u64, bool, Vec<u64>, bool)> {
        let at = self
            .restart_at_ms
            .filter(|_| self.assembly_resume.is_none())?;
        Some((
            at,
            self.resume,
            self.restarts.clone(),
            self.wake_due.is_some(),
        ))
    }

    /// Restores a crash restart kept over an app restart; true when its wait is already over.
    pub(crate) fn restore_crash_restart(
        &mut self,
        at: u64,
        resume: bool,
        wake: bool,
        mut restarts: Vec<u64>,
        cx: &mut Context<Self>,
    ) -> bool {
        let now_ms = clock::now(cx);
        let window_ms = RESTART_WINDOW.as_millis() as u64;
        restarts.retain(|t| now_ms.saturating_sub(*t) < window_ms);
        if restarts.is_empty() {
            restarts.push(now_ms);
        }
        if restarts.len() > RESTARTS {
            return false;
        }
        self.restarts = restarts;
        self.resume = resume && !wake;
        if wake {
            self.wake_due.get_or_insert(Wake::Message);
        }
        self.restart_at_ms = Some(at);
        let left = at.saturating_sub(now_ms);
        let now = cx.background_executor().now();
        if left == 0 {
            self.restart_at = Some(now);
            return true;
        }
        self.restart_at = Some(now + Duration::from_millis(left));
        self.note("The agent exited and starts again by itself.".into());
        self.task(cx, async move |this, cx| {
            clock::until(at, cx).await;
            this.update(cx, |s, cx| {
                if s.restart_at_ms == Some(at) {
                    s.restart_at = Some(cx.background_executor().now());
                    cx.notify();
                }
            })
            .ok();
        });
        false
    }

    /// Ends the session and the CLI it ran on.
    pub fn end(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        self.close(End::Closed, cx);
    }

    /// Cancels the running turn and ends the session once the turn has listed its changes; at
    /// once when idle. What has not gone out comes back to its writer.
    pub fn cancel_and_end(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        if self.is_worker() && (self.recovering() || self.state == State::Starting) {
            self.cancelled = true;
        }
        self.gives_back = true;
        self.wind_up(End::Closed, cx);
    }

    pub(crate) fn set_finishing(&mut self, finishing: bool) {
        self.finishing = finishing;
        if !finishing {
            let _ = self.changed.unbounded_send(());
        }
    }

    pub(crate) fn end_after_turn(&mut self, cx: &mut Context<Self>) {
        self.finishing = false;
        if self.state == State::Running {
            self.ending = Some(End::Closed);
        } else {
            self.close(End::Closed, cx);
        }
    }

    pub(crate) fn wind_up(&mut self, end: End, cx: &mut Context<Self>) {
        if self.state == State::Running {
            self.ending = Some(end);
            self.cancel(cx);
        } else {
            self.close(end, cx);
        }
    }

    pub(super) fn close(&mut self, end: End, cx: &mut Context<Self>) {
        if matches!(self.state, State::Ended(_)) {
            if self.restart_at.is_some() {
                self.clear_recovery("session closed");
                cx.notify();
            }
            return;
        }
        if self.state == State::Starting && self.version.is_some() {
            // An opened backend can replay before startup finishes.
            self.items
                .retain(|i| matches!(i, Item::Note(_) | Item::Error(_)));
            self.tools.clear();
            self.prompt_rows.clear();
            self.whole = 0;
        }
        if end == End::Trust && self.assembly_resume.is_none() {
            let note = if self.spec.session_chat {
                "The session's checkouts or agent settings changed. The next turn will reopen the chat."
            } else {
                TRUST_CHANGED
            };
            self.note(note.into());
        }
        if let Some(pending) = &mut self.steering {
            pending.return_on_rejection = true;
        }
        if self.cancelled || matches!(end, End::Closed | End::Trust) {
            self.given = None;
        }
        self.cancel_plugins();
        self.drop_replies(cx);
        self.assembly = None;
        drop(self.spec.exit_guard.take());
        self.wake_pending = false;
        self.trust_wake = false;
        if !self.renewal.replaces {
            self.retry_at = None;
        }
        if self.restart_at.is_none() {
            self.restart_at_ms = None;
            self.assembly_resume = None;
            if let Some(why) = self.wake_due.take() {
                super::wakes::log_wake(self.id.as_deref(), why, "dropped", "session closed");
            }
            self.resume_at = None;
            self.resume_wakes = false;
            self.resume = false;
        }
        if let Some(o) = self.open.take()
            && self.turn.is_some()
        {
            o.cancel();
        }
        match end {
            End::Trust if self.assembly_resume.is_some() => {}
            End::Closed | End::Trust if self.gives_back => self.return_queue(),
            End::Closed | End::Trust => {
                if self.unsent.is_none() {
                    self.unsent = self.queue.pop_front();
                }
            }
            _ if self.restart_at.is_some() || self.renewal.replaces => {}
            _ => self.return_queue(),
        }
        self.interrupt_run(cx);
        self._watch = None;
        let finishing = self.finishing;
        self.ending = None;
        self.finishing = false;
        self.tasks.clear();
        self.hibernation = None;
        let reason = match &end {
            End::Closed => Some("closed"),
            End::Failed(_) => Some("failed"),
            End::Crashed(_) => Some("crashed"),
            _ => None,
        };
        self.state = State::Ended(end);
        if self.workspace.is_local()
            && self.who.council.is_none()
            && !finishing
            && let Some(reason) = reason
        {
            crate::hooks::session_finished(
                &self.workspace.workspace,
                Some(&self.spec.repo),
                self.id.as_deref(),
                self.who.workset.as_ref().map(|(_, id)| id.as_str()),
                Some(reason),
                None,
                cx,
            );
        }
        cx.notify();
    }

    /// Files are being put back, or it is looked up which.
    pub(super) fn restores(&self) -> bool {
        let working = |i: &Item| {
            matches!(
                i,
                Item::Changes {
                    back: Back::Working,
                    ..
                }
            )
        };
        self.items.iter().any(working)
    }

    /// Lists what going back to before the turn of the `Changes` at `item` would change, or what
    /// undoing its restore would.
    pub fn restore(
        &mut self,
        id: &str,
        action: RestoreAction,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let stale =
            || Error::Other("The restore preview changed. Review the current preview.".into());
        if self.is_mirror() || self.busy() {
            return Task::ready(Err(stale()));
        }
        if self.restores() {
            let why = "Files are still being put back. Try again in a moment.";
            return Task::ready(Err(Error::Other(why.into())));
        }
        let Some(Item::Changes {
            repo,
            start,
            end,
            back,
            ..
        }) = self
            .items
            .iter_mut()
            .find(|i| matches!(i, Item::Changes { id: at, .. } if at == id))
        else {
            return Task::ready(Err(stale()));
        };
        let (to, end, undoes, approved) = match (&action, &*back) {
            (RestoreAction::Plan, Back::Idle | Back::Failed(_)) => {
                (start.clone(), end.clone(), false, None)
            }
            (RestoreAction::Plan, Back::Done { undo, after }) => {
                (undo.clone(), after.clone(), true, None)
            }
            (
                RestoreAction::Confirm(expected) | RestoreAction::Cancel(expected),
                Back::Planned { id, plan, undoes },
            ) if expected == id => (
                plan.to.clone(),
                plan.end.clone(),
                *undoes,
                Some(plan.clone()),
            ),
            _ => return Task::ready(Err(stale())),
        };
        let restored = undoes.then(|| Back::Done {
            undo: to.clone(),
            after: end.clone(),
        });
        if matches!(action, RestoreAction::Cancel(_)) {
            *back = restored.unwrap_or(Back::Idle);
            cx.notify();
            return Task::ready(Ok(()));
        }
        *back = Back::Working;
        let (core, repo) = (crate::core(cx).clone(), repo.clone());
        let confirmed = approved.is_some();
        let done = blocking::run(cx, move || -> Result<Back> {
            if let Some(plan) = approved
                && let Some(after) = api::restore(&core, &repo, &plan)?
            {
                return Ok(Back::Done {
                    undo: plan.undo,
                    after,
                });
            }
            let plan = api::plan_restore(&core, &repo, &to, &end)?;
            Ok(Back::Planned {
                id: backend::random(),
                plan,
                undoes,
            })
        });
        let id = id.to_owned();
        cx.notify();
        crate::spawn_entity_or(
            cx,
            || Err(crate::app_closed()),
            async move |this, cx| {
                let done = done.await;
                let result = match &done {
                    Ok(Back::Planned { .. }) if confirmed => {
                        Err(Error::Other(RESTORE_STALE.into()))
                    }
                    Err(e) => Err(Error::Other(e.to_string())),
                    _ => Ok(()),
                };
                this.update(cx, |s, cx| {
                    if confirmed && matches!(done, Ok(Back::Planned { .. })) {
                        s.note(RESTORE_STALE.into());
                    }
                    if let Some(Item::Changes { back, repo, .. }) = s
                        .items
                        .iter_mut()
                        .find(|i| matches!(i, Item::Changes { id: at, .. } if at == &id))
                    {
                        if let Ok(Back::Done { after, .. }) = &done
                            && let Some((_, snap)) =
                                s.last_snapshots.iter_mut().find(|(r, _)| r == repo)
                        {
                            snap.clone_from(after);
                        }
                        *back = match done {
                            Ok(Back::Done { .. }) if undoes => Back::Idle,
                            Ok(done) => done,
                            Err(e) => restored.unwrap_or(Back::Failed(e.to_string())),
                        };
                        crate::invalidate::status_in(cx, &s.workspace, repo).detach();
                    }
                    if s.state == State::Idle && (!s.queue.is_empty() || s.wake_due.is_some()) {
                        s.next_turn(cx);
                    }
                    cx.notify();
                })
                .ok();
                result
            },
        )
    }
}
