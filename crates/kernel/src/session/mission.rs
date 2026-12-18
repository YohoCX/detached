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
                    run.ask_user(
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

/// An approved brief authorizes only its recorded worker and plan requests.
pub(super) fn authorize(run: &Session, act: &Act, cx: &App) -> Result<Option<u64>, String> {
    let Some(owner) = run
        .who
        .workset
        .as_ref()
        .filter(|_| run.who.can.contains(&"mission"))
    else {
        return Ok(None);
    };
    let current = mission::get(crate::core(cx), owner).map_err(|e| e.to_string())?;
    current.readiness().map_err(|e| e.to_string())?;
    if !current.approved() {
        return Err(current.next_step());
    }
    let allowed = match act {
        Act::Work(work) => current.brief.workers.iter().any(|approved| {
            let approved_repo = approved.repo.clone().or_else(|| {
                run.who
                    .resolve_repo(run.workspace(), Some(&run.repos(cx)), None, cx)
                    .ok()
                    .map(|r| r.path)
            });
            approved_repo == work.repo
                && approved.brief == work.brief
                && approved.scope == work.scope
                && approved.agent == work.agent
                && approved.plugins == work.plugins
        }),
        Act::Loop(plan) => current.brief.loops.iter().any(|approved| {
            approved.repo == plan.repo
                && approved.branch == plan.branch
                && approved.steps == plan.steps
                && approved.budget == plan.budget
                && approved.agent == plan.agent
                && approved.plugins == plan.plugins
        }),
        _ => false,
    };
    if !allowed {
        return Err("This assignment differs from the owner's approved scope. Record the proposed assignment and obtain approval before launching.".into());
    }
    Ok(Some(current.revision))
}

pub(super) enum Launch {
    Started(Value),
    Start(Option<mission::LaunchReceipt>),
}

pub(super) fn reserve(
    cx: &App,
    owner: (String, String),
    revision: Option<u64>,
    action: Act,
) -> Task<Result<Launch, String>> {
    let Some(revision) = revision else {
        return Task::ready(Ok(Launch::Start(None)));
    };
    let core = crate::core(cx).clone();
    blocking::run(cx, move || {
        match mission::reserve_launch(&core, &owner, revision, &action) {
            Ok(mission::Launch::Started(result)) => Ok(Launch::Started(result)),
            Ok(mission::Launch::Reserved(receipt)) => Ok(Launch::Start(Some(receipt))),
            Err(error) => Err(error.to_string()),
        }
    })
}
