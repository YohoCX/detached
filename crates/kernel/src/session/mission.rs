use detached_core::backend::{self, Answer, Reply, Tool};
use detached_core::host::Act;
use detached_core::sessions::mission::{self, Proposal};
use futures::channel::oneshot;
use gpui::{App, Entity, Task};
use serde_json::{Value, json};

use super::Session;
use crate::calls::ScopeId;
use crate::resource::On;
use crate::{blocking, invalidate};

pub(super) fn propose(
    cx: &mut App,
    session: Entity<Session>,
    proposal: Proposal,
) -> Task<Result<Value, String>> {
    let run = session.read(cx);
    let (Some(owner), Some(turn)) = (run.who.workset.clone(), run.turn_at()) else {
        return Task::ready(Err("Open the mission conversation first.".into()));
    };
    let core = crate::core(cx).clone();
    let request = proposal.request_approval;
    let writing = blocking::run(cx, {
        let owner = owner.clone();
        let core = core.clone();
        move || {
            for worker in &proposal.brief.workers {
                if let Some(repo) = worker.repo.as_deref() {
                    detached_core::knowledge::require_writable(&core, std::path::Path::new(repo))?;
                }
            }
            for plan in &proposal.brief.loops {
                detached_core::knowledge::require_writable(
                    &core,
                    std::path::Path::new(&plan.repo),
                )?;
            }
            mission::propose(&core, &owner, proposal.brief)
        }
    });
    crate::spawn_or(
        cx,
        || Err("The mission approval ended.".into()),
        async move |cx| {
            let saved = writing.await.map_err(|error| error.to_string())?;
            let scope = ScopeId::local(owner.0.clone());
            cx.update(|cx| invalidate::publish(cx, &scope, [On::Mission].into()));
            if !request || saved.approved() {
                return Ok(
                    json!({"mission": saved, "stage": saved.stage(), "nextStep": saved.next_step()}),
                );
            }
            saved.readiness().map_err(|error| error.to_string())?;
            let decision = backend::random();
            let answer = cx.update(|cx| {
                session.update(cx, |run, cx| {
                    if !run.same_turn(Some(turn)) {
                        return Err("The conversation changed before approval.".to_string());
                    }
                    let (send, receive) = oneshot::channel();
                    let tool = Tool {
                        id: decision.clone(),
                        kind: Some("mission".into()),
                        title: Some(format!(
                            "Approve mission scope, version {}?",
                            saved.revision
                        )),
                        input: Some(json!({"revision": saved.revision, "brief": saved.brief})),
                        ..Tool::default()
                    };
                    run.ask_action(
                        tool,
                        None,
                        Reply::new(move |reply| {
                            let _ = send.send((reply, detached_core::os::now()));
                        }),
                        cx,
                    );
                    Ok(receive)
                })
            })?;
            let (answer, at) = answer.await.map_err(|_| "The mission approval ended.")?;
            if !matches!(answer, Answer::Allow) {
                return Err("The owner did not approve this scope.".into());
            }
            let revision = saved.revision;
            let committed = cx.update(|cx| {
                if !session.read(cx).same_turn(Some(turn)) {
                    return Err(
                        "The conversation changed before the mission scope was recorded."
                            .to_string(),
                    );
                }
                Ok(blocking::run(cx, move || {
                    mission::approve(&core, &owner, revision, decision, at)
                }))
            })?;
            let saved = committed.await.map_err(|e| e.to_string())?;
            cx.update(|cx| invalidate::publish(cx, &scope, [On::Mission].into()));
            Ok(json!({"mission": saved, "stage": saved.stage(), "nextStep": saved.next_step()}))
        },
    )
}

fn mission_owner(run: &Session) -> Option<(String, String)> {
    run.who
        .workset
        .as_ref()
        .filter(|_| run.who.can.contains(&"mission"))
        .cloned()
}

pub(super) enum Launch {
    Started(Value),
    Start {
        revision: Option<u64>,
        receipt: Option<mission::LaunchReceipt>,
    },
}

/// Repeating a launch returns its first result.
pub(super) fn reserve(run: &Session, action: Act, cx: &App) -> Task<Result<Launch, String>> {
    let Some(owner) = mission_owner(run) else {
        return Task::ready(Ok(Launch::Start {
            revision: None,
            receipt: None,
        }));
    };
    let core = crate::core(cx).clone();
    blocking::run(cx, move || {
        let revision = mission::get(&core, &owner)
            .map_err(|e| e.to_string())?
            .revision;
        match mission::reserve_launch(&core, &owner, revision, &action) {
            Ok(mission::Launch::Started(result)) => Ok(Launch::Started(result)),
            Ok(mission::Launch::Reserved(receipt)) => Ok(Launch::Start {
                revision: Some(revision),
                receipt: Some(receipt),
            }),
            Err(error) => Err(error.to_string()),
        }
    })
}
