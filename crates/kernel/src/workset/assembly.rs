use detached_core::backend::{Answer, Reply, Tool};
use detached_core::host::AssembleAct;
use detached_core::run_record::Scope;
use detached_core::sessions::{self, Assembly, Stage};
use futures::channel::oneshot;
use gpui::{App, Entity, Task};
use serde_json::{Value, json};

use crate::activity::Activity;
use crate::blocking::{self, QueryId};
use crate::session::Session;
use crate::workspace::Workspace;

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
    let core = crate::core(cx).clone();
    if act.repos.is_empty() {
        return blocking::run(cx, move || {
            sessions::assembly_repositories(&core, &ws)
                .map(|repos| {
                    let repos: Vec<_> = repos
                        .iter()
                        .map(|r| json!({"name": r.name, "repo": r.path}))
                        .collect();
                    json!({"repos": repos})
                })
                .map_err(|e| e.to_string())
        });
    }
    let preview = {
        let (ws, id, act) = (ws.clone(), id.clone(), act.clone());
        blocking::run(cx, move || {
            sessions::preview_assembly(&core, &ws, &id, &act)
        })
    };
    let gate = move |s: &Session| {
        if !s.same_turn(Some(at)) {
            Err(CANCELLED.to_string())
        } else if s.assembly.is_some() {
            Err("This session already has an assembly in progress.".into())
        } else {
            Ok(())
        }
    };
    cx.spawn(async move |cx| {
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
        let done = cx.update(|cx| {
            gate(me.read(cx))?;
            let (ws, id) = (ws.clone(), id.clone());
            let (op, done) = Activity::global(cx).update(cx, |a, cx| {
                let task = a.run_op(
                    &repos[0],
                    "Assemble session",
                    move |core, op, progress| {
                        core.op(op, |cancel| {
                            sessions::assemble(core, &ws, &id, &act, &plan, cancel, progress)
                        })
                    },
                    cx,
                );
                (a.ops.last().map_or(0, |op| op.id), task)
            });
            let cancel = QueryId::registered(op, cx);
            me.update(cx, |s, _| s.assembly = Some(cancel));
            Ok::<_, String>(done)
        })?;
        let result = done.await;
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
            if let Ok(set) = &result
                && set.visible()
            {
                Workspace::global(cx)
                    .update(cx, |w, cx| w.session_saved(&ws, set.clone(), false, cx));
            }
            crate::invalidate::rescan(cx);
            me.update(cx, |s, cx| {
                s.assembly = None;
                if let Some(error) = error {
                    s.fail(format!("{message}. {error}"));
                } else {
                    s.note(format!("{message}."));
                }
                cx.notify();
            });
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
