use std::sync::atomic::Ordering;

use detached_core::backend::{Answer, Reply, Tool};
use detached_core::error::{Error, Result as CoreResult};
use detached_core::host::AssembleAct;
use detached_core::run_record::Scope;
use detached_core::sessions::{self, Assembly, Stage, Workset};
use futures::channel::oneshot;
use gpui::{App, Entity, Task};
use serde_json::{Value, json};

use crate::activity::Activity;
use crate::blocking::QueryId;
use crate::calls::{Scope as CallScope, ScopeId};
use crate::session::Session;

use super::publish;

pub const KIND: &str = "assemble";
const CANCELLED: &str = "The turn ended or was stopped before assembly began.";

pub(crate) fn start(
    cx: &mut App,
    me: Entity<Session>,
    ws: String,
    id: String,
    act: AssembleAct,
) -> Task<Result<Value, String>> {
    let Some(at) = me.read(cx).turn_at() else {
        return Task::ready(Err(CANCELLED.into()));
    };
    let scope = CallScope::local(ws);
    if act.repos.is_empty() {
        let repos = scope.assembly_repositories(cx);
        return cx.spawn(async move |_| {
            let repos = repos.await.map_err(|e| e.to_string())?;
            let repos: Vec<_> = repos
                .iter()
                .map(|r| json!({"name": r.name, "repo": r.path}))
                .collect();
            Ok(json!({"repos": repos}))
        });
    }
    let preview = scope.preview_assembly(cx, id.clone(), act.clone());
    let gate = move |s: &Session| {
        if !s.same_turn(Some(at)) {
            Err(CANCELLED.to_string())
        } else if s.assembling() {
            Err("This session already has an assembly in progress.".into())
        } else {
            Ok(())
        }
    };
    crate::spawn_or(
        cx,
        || Err(CANCELLED.into()),
        async move |cx| {
            let plan = preview.await.map_err(|e| e.to_string())?;
            let (said, answer) = oneshot::channel();
            cx.update(|cx| {
                gate(me.read(cx))?;
                let tool = card(&plan, act.scope);
                let reply = Reply::new(move |a| _ = said.send(a));
                me.update(cx, |s, cx| s.ask_action(tool, None, reply, cx));
                Ok::<_, String>(())
            })?;
            match answer.await {
                Ok(Answer::Allow) => {}
                Ok(Answer::Reject) => return Err("Declined by the user.".into()),
                _ => return Err(CANCELLED.into()),
            }
            let repos: Vec<_> = plan
                .worktrees
                .iter()
                .map(|r| r.request.repo.clone())
                .collect();
            let (op, done) = cx.update(|cx| {
                gate(me.read(cx))?;
                let paths = plan.worktrees.iter().map(|r| r.path.clone()).collect();
                let (op, done) = run(scope.id().clone(), id, act, plan, cx);
                let cancel = QueryId::registered(op, cx);
                me.update(cx, |s, _| s.start_assembly(cancel, paths));
                Ok::<_, String>((op, done))
            })?;
            let outcome = done.await;
            let (result, cancelled, notes) = match outcome {
                Ok((set, cancelled, notes)) => (Ok(set), cancelled, notes),
                Err(e) => (Err(e), false, vec![]),
            };
            let worktrees: Vec<_> = result
                .as_ref()
                .into_iter()
                .flat_map(|set| &set.members)
                .filter(|m| repos.contains(&m.repo))
                .collect();
            let count = worktrees.iter().filter(|m| m.stage == Stage::Ready).count();
            let message = format!("{count} of {} worktrees ready", repos.len());
            let error = match &result {
                Err(e) => Some(e.to_string()),
                Ok(_) => worktrees.iter().find_map(|m| m.error.clone()),
            };
            cx.update(|cx| {
                me.update(cx, |s, cx| {
                    s.finish_assembly(
                        op,
                        at,
                        !cancelled && error.is_none() && count == repos.len(),
                    );
                    if let Some(error) = error {
                        s.fail(format!("{message}. {error}"));
                    } else {
                        s.note(format!("{message}."));
                    }
                    for note in notes {
                        s.note(note);
                    }
                    cx.notify();
                });
                publish(scope.id(), result.as_ref().ok(), cx);
            });
            let set = result.as_ref().map_err(|e| e.to_string())?;
            let worktrees: Vec<_> = worktrees
                .iter()
                .map(|m| {
                    json!({"repo": m.repo, "path": m.path, "branch": m.branch,
                "state": m.state, "error": m.error})
                })
                .collect();
            Ok(json!({"session": set.id, "worktrees": worktrees}))
        },
    )
}

pub(crate) fn apply(
    scope: ScopeId,
    id: String,
    act: AssembleAct,
    approved: Assembly,
    cx: &mut App,
) -> (u64, Task<CoreResult<Workset>>) {
    let (op, done) = run(scope.clone(), id, act, approved, cx);
    let done = crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = done.await.map(|(set, _, _)| set);
            cx.update(|cx| publish(&scope, result.as_ref().ok(), cx));
            result
        },
    );
    (op, done)
}

type Assembled = (Workset, bool, Vec<String>);

fn run(
    scope: ScopeId,
    id: String,
    act: AssembleAct,
    approved: Assembly,
    cx: &mut App,
) -> (u64, Task<CoreResult<Assembled>>) {
    let Some(row) = approved.worktrees.first() else {
        return (
            0,
            Task::ready(Err(Error::Other("Select at least one repository".into()))),
        );
    };
    let repo = row.request.repo.clone();
    let ws = scope.workspace.clone();
    Activity::global(cx).update(cx, |a, cx| {
        let task = a.run_op_in(
            scope.clone(),
            &repo,
            "Assemble session",
            move |core, op, progress| {
                core.op(op, |cancel| {
                    let set =
                        sessions::assemble(core, &ws, &id, &act, &approved, cancel, progress)?;
                    let added: Vec<_> = approved
                        .worktrees
                        .iter()
                        .filter(|w| !w.decision.starts_with("Starts again"))
                        .map(|w| w.request.repo.clone())
                        .collect();
                    let notes = sessions::fetch_warnings(core, &set, &added);
                    Ok((set, cancel.load(Ordering::SeqCst), notes))
                })
            },
            cx,
        );
        (a.ops.last().map_or(0, |op| op.id), task)
    })
}

fn card(plan: &Assembly, scope: Option<Scope>) -> Tool {
    let mut lines = vec![format!("Shared branch {}", plan.branch)];
    for row in &plan.worktrees {
        lines.extend([
            format!("{} · {}", row.name, row.request.repo),
            format!("{} · {}", row.request.branch, row.decision),
            row.path.clone(),
        ]);
        if !row.copies.is_empty() {
            lines.push(format!("Copy {}", row.copies.join(", ")));
        }
        if let Some(install) = &row.install {
            lines.push(format!("Run {install}"));
        }
    }
    Tool {
        id: KIND.into(),
        kind: Some(KIND.into()),
        title: Some(plan.name.clone()),
        input: Some(json!({"worktrees": lines, "scope": scope})),
        ..Default::default()
    }
}
