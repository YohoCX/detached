//! The owner's Stop on a conversation and its group.

use detached_core::inbox::ObservedStop;
use gpui::{App, Entity};

use super::{Messages, workers, write};
use crate::session::{self, Session, State};

/// What a Stop on `session` ends, a line each.
pub fn stop_preview(cx: &App, session: &Session) -> Vec<String> {
    let Some(id) = session.id.as_deref() else {
        return vec![];
    };
    let members = Messages::in_scope(session.workspace(), cx)
        .and_then(|messages| messages.group(id))
        .map(|group| group.members.clone())
        .unwrap_or_default();
    let included = |worker: &str| worker == id || members.iter().any(|member| member == worker);
    let mut rows: Vec<_> = workers(session.workspace(), cx)
        .filter_map(|agent| {
            let agent = agent.read(cx);
            let worker = agent.id.as_deref()?;
            (agent.workspace() == session.workspace()
                && agent.is_worker()
                && included(worker)
                && !matches!(agent.state, State::Ended(_)))
            .then(|| format!("Worker {worker} · {}", agent.spec.repo))
        })
        .collect();
    rows.extend(
        session::plan_loop::plans(session.workspace(), cx)
            .filter(|plan| {
                included(&plan.conductor) || plan.step.worker.as_deref().is_some_and(included)
            })
            .map(|plan| {
                format!(
                    "Plan step {} · {} · {} · {:?}",
                    plan.step.index + 1,
                    plan.step.item,
                    plan.repo,
                    plan.state
                )
            }),
    );
    rows.sort();
    rows.dedup();
    rows
}

pub(super) const FINISH_WORK: &str = "Finish work";

pub(crate) fn stop_for_finish(cx: &mut App, entity: &Entity<Session>) {
    let id = entity.read(cx).id.clone();
    if let Some(id) = id {
        let at = detached_core::os::now();
        write(
            cx,
            {
                let id = id.clone();
                move |saved| {
                    let Some(dispatch) = saved.dispatches.get_mut(&id) else {
                        return Ok(false);
                    };
                    if dispatch.stop.is_some() {
                        return Ok(false);
                    }
                    dispatch.stop = Some(ObservedStop {
                        initiator: FINISH_WORK.into(),
                        at,
                    });
                    Ok(true)
                }
            },
            None,
        )
        .detach();
        session::plan::halt(cx, std::slice::from_ref(&id));
        for worker in session::plan_loop::stop(cx, &[id]) {
            if worker != *entity {
                worker.update(cx, |run, cx| run.cancel_and_end(cx));
            }
        }
    }
    entity.update(cx, |run, cx| run.cancel_and_end(cx));
}

/// The owner's Stop on `s`: every running turn of its group ends, and none is woken before a user
/// turn.
pub fn stop(cx: &mut App, s: &Entity<Session>) {
    let mut all = vec![s.clone()];
    if let Some(id) = s.read(cx).id.clone() {
        let mates = Messages::global(cx).update(cx, |m, _| {
            let key = m.circle(&id);
            m.woken.entry(key).or_default().stopped = true;
            m.local.group(&id).map_or(vec![], |g| g.members.clone())
        });
        all.extend(session::all(cx).filter(|mate| {
            let run = mate.read(cx);
            mate != s
                && run.id.as_ref().is_some_and(|id| mates.contains(id))
                && (!matches!(run.state, State::Ended(_)) || run.busy())
        }));
        let mut stopped = mates;
        stopped.push(id);
        session::plan::halt(cx, &stopped);
        for worker in session::plan_loop::stop(cx, &stopped) {
            if !all.contains(&worker) {
                all.push(worker);
            }
        }
    }
    let stopped: Vec<_> = all
        .iter()
        .filter_map(|worker| worker.read(cx).id.clone())
        .collect();
    let initiator = s
        .read(cx)
        .id
        .clone()
        .unwrap_or_else(|| s.read(cx).entry_id().to_string());
    let at = detached_core::os::now();
    write(
        cx,
        move |saved| {
            let mut changed = false;
            for worker in stopped {
                if let Some(dispatch) = saved.dispatches.get_mut(&worker)
                    && dispatch.stop.is_none()
                {
                    dispatch.stop = Some(ObservedStop {
                        initiator: initiator.clone(),
                        at,
                    });
                    changed = true;
                }
            }
            Ok(changed)
        },
        None,
    )
    .detach();
    for s in all {
        s.update(cx, |s, cx| {
            if s.can_stop_tasks() && !s.is_worker() {
                s.cancel(cx);
            } else {
                if s.state == State::Starting {
                    s.cancel(cx);
                }
                s.cancel_and_end(cx);
            }
        });
    }
}
