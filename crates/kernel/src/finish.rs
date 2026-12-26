//! A conductor's proposal to finish its session, queued for the Finish work form of the desktop
//! that has its workspace open. Showing the form on a remote client through a host is not done: a
//! host without a window answers the agent at once.

use detached_core::asks::{Danger, Row};
use detached_core::backend::{Answer as ReplyAnswer, Reply, Tool};
use detached_core::host::{FinishAct, FinishSessionAct};
use detached_core::sessions::{self, finish::Summary};
use futures::channel::oneshot;
use gpui::{App, BorrowAppContext, Entity, Global, Subscription, Task, WeakEntity};
use serde_json::{Value, json};

use crate::activity::Activity;
use crate::blocking;
use crate::calls::ScopeId;
use crate::chat;
use crate::session::{Session, State};
use crate::workset::{self, Except};
use crate::workspace::Workspace;

pub const KIND: &str = "finish_session";
const CANCELLED: &str = "The turn ended or was stopped before the session finished.";

/// `Ok` once the owner starts Finish; an unsent drop means the owner declined or cancelled.
pub type Answer = Result<(), String>;

pub struct Proposal {
    pub workspace: String,
    pub session: String,
    pub summary: Summary,
    pub done: oneshot::Sender<Answer>,
    from: WeakEntity<Session>,
}

#[derive(Default)]
struct Queue(Vec<Proposal>);

impl Global for Queue {}

struct Watched;

impl Global for Watched {}

pub(crate) fn propose(
    cx: &mut App,
    from: WeakEntity<Session>,
    workspace: String,
    session: String,
    act: FinishAct,
) -> oneshot::Receiver<Answer> {
    let (done, answer) = oneshot::channel();
    if !cx.has_global::<Watched>() {
        _ = done.send(Err(NO_FORM.into()));
        return answer;
    }
    let summary = Summary {
        goal: act.goal,
        outcome: act.result,
        checks: act.checks,
        remaining: act.remaining,
    };
    cx.update_default_global(|queue: &mut Queue, _| {
        queue.0.push(Proposal {
            workspace,
            session,
            summary,
            done,
            from,
        })
    });
    answer
}

pub const NO_FORM: &str = "The Finish work form can only be shown in a session open on a desktop. \
    Report your summary and leave finishing to the owner.";

/// The queued proposals of `workspace`, or of all when it is `None`; those whose session ended are dropped.
pub fn take(cx: &mut App, workspace: Option<&str>) -> Vec<Proposal> {
    let Some(queue) = cx.try_global::<Queue>() else {
        return vec![];
    };
    let mine = |p: &Proposal| workspace.is_none_or(|w| p.workspace == w);
    let live: Vec<bool> = queue.0.iter().map(|p| alive(p, cx)).collect();
    if !queue.0.iter().zip(&live).any(|(p, live)| mine(p) || !live) {
        return vec![];
    }
    cx.update_default_global(|queue: &mut Queue, _| {
        let all = std::mem::take(&mut queue.0);
        let (taken, kept): (Vec<_>, Vec<_>) = all
            .into_iter()
            .zip(live)
            .filter(|(_, live)| *live)
            .map(|(p, _)| p)
            .partition(|p| mine(p));
        queue.0 = kept;
        taken
    })
}

fn alive(p: &Proposal, cx: &App) -> bool {
    p.from
        .upgrade()
        .is_some_and(|s| !matches!(s.read(cx).state, State::Ended(_)))
}

/// The app watches the queue; without it a proposal is refused at once.
pub fn observe(cx: &mut App, mut changed: impl FnMut(&mut App) + 'static) -> Subscription {
    cx.set_global(Watched);
    cx.observe_global::<Queue>(move |cx| changed(cx))
}

pub(crate) fn finish_session(
    cx: &mut App,
    me: Entity<Session>,
    ws: String,
    id: String,
    act: FinishSessionAct,
) -> Task<Result<Value, String>> {
    let Some(at) = me.read(cx).turn_at() else {
        return Task::ready(Err(CANCELLED.into()));
    };
    let scope = ScopeId::local(ws.clone());
    let me_id = me.entity_id();
    let check_scope = scope.clone();
    let check_id = id.clone();
    let check = move |cx: &App,
                      me: &Entity<Session>,
                      fallback: Option<&sessions::Workset>|
          -> Result<String, String> {
        if !me.read(cx).same_turn(Some(at)) {
            return Err(CANCELLED.into());
        }
        let set = Workspace::get(cx)
            .sessions_in(&check_scope)
            .iter()
            .find(|s| s.id == check_id)
            .or(fallback);
        if let Some(set) = set {
            if set.archived.is_some() {
                return Err("This session is already archived.".into());
            }
            if let Some(reason) = workset::blocker(&check_scope, set, None, Except::Turn(me_id), cx)
            {
                return Err(format!("Refused: {reason}"));
            }
            return Ok(set
                .members
                .first()
                .map_or_else(String::new, |m| m.repo.clone()));
        }
        Ok(String::new())
    };
    if let Err(e) = check(cx, &me, None) {
        return Task::ready(Err(e));
    }
    let core = crate::core(cx).clone();
    let (ws_pre, id_pre) = (ws.clone(), id.clone());
    let preview = blocking::run(cx, move || {
        sessions::finish_preview(&core, &ws_pre, &id_pre, act.force)
    });
    crate::spawn_or(
        cx,
        || Err(CANCELLED.into()),
        async move |cx| {
            let plan = preview.await.map_err(|e| e.to_string())?;
            let (said, answer) = oneshot::channel();
            cx.update(|cx| {
                check(cx, &me, Some(&plan.set))?;
                let tool = card(&plan, act.force);
                let reply = Reply::new(move |a| _ = said.send(a));
                me.update(cx, |s, cx| {
                    if act.force {
                        s.ask_owner(tool, unsaved(), reply, cx);
                    } else {
                        s.ask_action(tool, None, reply, cx);
                    }
                });
                Ok::<_, String>(())
            })?;
            match answer.await {
                Ok(ReplyAnswer::Allow) => {}
                Ok(ReplyAnswer::Reject) => return Err("Declined by the user.".into()),
                _ => return Err(CANCELLED.into()),
            }
            let op_task = cx.update(|cx| {
                let repo = check(cx, &me, Some(&plan.set))?;
                me.update(cx, |s, _| s.set_finishing(true));
                let (ws, id, scope) = (ws.clone(), id.clone(), scope.clone());
                Ok::<_, String>(Activity::global(cx).update(cx, |a, cx| {
                    a.run_op_in(
                        scope,
                        &repo,
                        &format!("Finish session {}", plan.set.name),
                        move |core, op, progress| {
                            core.op(op, |cancel| {
                                sessions::finish_session(
                                    core, &ws, &id, act.force, cancel, progress,
                                )
                            })
                        },
                        cx,
                    )
                }))
            })?;
            let outcome = match op_task.await {
                Ok(outcome) => outcome,
                Err(e) => {
                    cx.update(|cx| {
                        me.update(cx, |s, _| s.set_finishing(false));
                        crate::invalidate::rescan(cx);
                    });
                    return Err(e.to_string());
                }
            };
            cx.update(|cx| {
                let repo = outcome.set.members.first().map(|m| m.repo.as_str());
                let session_id = me.read(cx).id.clone();
                crate::hooks::session_finished(
                    &ws,
                    repo,
                    session_id.as_deref(),
                    Some(&outcome.set.id),
                    Some("finished"),
                    None,
                    cx,
                );
                me.update(cx, |s, cx| s.end_after_turn(cx));
                workset::publish(&scope, Some(&outcome.set), cx);
                let ended = matches!(me.read(cx).state, State::Ended(_));
                let chats: Vec<_> = chat::all(&scope, cx)
                    .filter(|c| c.read(cx).owned_by(&ws, &id))
                    .cloned()
                    .collect();
                for c in chats {
                    if !ended && c.read(cx).sessions.iter().any(|s| s.entity_id() == me_id) {
                        let weak = c.downgrade();
                        cx.observe(&me, move |s, cx| {
                            if matches!(s.read(cx).state, State::Ended(_))
                                && let Some(c) = weak.upgrade()
                            {
                                chat::close(&c, cx);
                                crate::session::history_changed(cx);
                            }
                        })
                        .detach();
                    } else {
                        chat::close(&c, cx);
                    }
                }
                crate::session::history_changed(cx);
            });
            Ok(json!({
                "session": outcome.set.id,
                "archived": true,
                "removed": outcome.removed,
                "alreadyGone": outcome.already_gone,
            }))
        },
    )
}

fn unsaved() -> Danger {
    let why = "It drops work that is saved nowhere else";
    Danger::new(Row::Lost, "finish missions with unsaved work", why)
}

fn card(plan: &sessions::FinishPreview, force: bool) -> Tool {
    let mut lines = Vec::new();
    for (path, clean) in &plan.worktrees {
        let note = if *clean {
            "clean"
        } else {
            "uncommitted or ignored files will be discarded"
        };
        lines.push(format!("Remove {path} ({note})"));
    }
    for path in &plan.already_gone {
        lines.push(format!("Already removed {path}"));
    }
    lines.push(format!("Archive session {}", plan.set.name));
    Tool {
        id: KIND.into(),
        kind: Some(KIND.into()),
        title: Some(plan.set.name.clone()),
        input: Some(json!({"actions": lines, "force": force})),
        ..Default::default()
    }
}
