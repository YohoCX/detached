//! The owner's Stop on a conversation and its group.

use detached_core::inbox::ObservedStop;
use gpui::{App, Entity, EntityId};

use super::{Messages, workers, write};
use crate::calls::ScopeId;
use crate::session::{self, Session, State};

/// The other sessions in `scope` that stop together with `id`: every active worker in its group,
/// and any other grouped session (such as its lead) whose turn is running.
fn companions(
    cx: &App,
    scope: &ScopeId,
    id: &str,
    exclude: Option<EntityId>,
) -> Vec<Entity<Session>> {
    let members = Messages::in_scope(scope, cx)
        .and_then(|messages| messages.group(id))
        .map(|group| group.members.clone())
        .unwrap_or_default();
    if members.is_empty() {
        return vec![];
    }
    let candidates: Vec<Entity<Session>> = if scope.is_local() {
        session::all(cx).collect()
    } else {
        let chats = crate::chat::all(scope, cx).flat_map(|chat| chat.read(cx).sessions.clone());
        workers(scope, cx).chain(chats).collect()
    };
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for agent in candidates {
        if exclude == Some(agent.entity_id()) || seen.contains(&agent.entity_id()) {
            continue;
        }
        seen.push(agent.entity_id());
        let run = agent.read(cx);
        let Some(mate) = run.id.as_deref() else {
            continue;
        };
        if run.workspace() != scope || mate == id || !members.iter().any(|m| m == mate) {
            continue;
        }
        let active = if run.is_worker() {
            !matches!(run.state, State::Ended(_)) || run.busy()
        } else {
            run.busy()
        };
        if active {
            out.push(agent);
        }
    }
    out
}

/// The conversations of the agents that a Stop on `session` ends with it.
pub fn stops_with(cx: &App, session: &Session) -> Vec<String> {
    let Some(id) = session.id.as_deref() else {
        return vec![];
    };
    let mut rows: Vec<_> = companions(cx, session.workspace(), id, None)
        .into_iter()
        .filter_map(|agent| agent.read(cx).id.clone())
        .collect();
    rows.sort();
    rows.dedup();
    rows
}

pub(super) const FINISH_WORK: &str = "Finish work";

pub(crate) fn stop_for_finish(cx: &mut App, entity: &Entity<Session>) {
    let id = entity.read(cx).id.clone();
    if let Some(id) = id.clone() {
        let at = detached_core::os::now();
        write(
            cx,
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
            },
            None,
        )
        .detach();
    }
    session::plan::halt(cx, id.as_slice(), &[entity.entity_id()]);
    entity.update(cx, |run, cx| run.cancel_and_end(cx));
}

/// The owner's Stop on `s`: every running turn of its group ends, and none is woken before a user
/// turn.
pub fn stop(cx: &mut App, s: &Entity<Session>) {
    let mut all = vec![s.clone()];
    let mut ids = vec![];
    let scope = s.read(cx).workspace().clone();
    let id = s
        .read(cx)
        .id
        .clone()
        .or_else(|| session::plan::lead_of(cx, s.entity_id()));
    if let Some(id) = id {
        let mates = Messages::global(cx).update(cx, |m, _| {
            let key = m.circle(&id);
            m.woken.entry(key).or_default().stopped = true;
            m.local.group(&id).map_or(vec![], |g| g.members.clone())
        });
        all.extend(companions(cx, &scope, &id, Some(s.entity_id())));
        ids = mates;
        ids.push(id);
    }
    session::plan::halt(cx, &ids, &[s.entity_id()]);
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
