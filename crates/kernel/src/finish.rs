//! An agent finishes its mission.

use detached_core::asks::{Danger, Row};
use detached_core::backend::{Answer as ReplyAnswer, Reply, Tool};
use detached_core::error;
use detached_core::host::FinishSessionAct;
use detached_core::sessions::finish::{self as log, Summary};
use detached_core::sessions::{self, FinishOutcome};
use detached_core::state::AppState;
use futures::channel::oneshot;
use gpui::{App, Entity, Task};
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

/// Ends the mission of `me`, which its owner asked for: the worktrees go, the branches stay.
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
                                noted(core, &ws, &id, &act, || {
                                    sessions::finish_session(
                                        core, &ws, &id, act.force, cancel, progress,
                                    )
                                })
                            })
                        },
                        cx,
                    )
                }))
            })?;
            let (outcome, summary) = match op_task.await {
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
                    Some(&summary),
                    cx,
                );
                me.update(cx, |s, cx| s.end_after_turn(cx));
                workset::publish(&scope, Some(&outcome.set), cx);
                close_chats(&scope, &id, &me, cx);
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

/// Closes the chats of the mission `id`; that of `me` once its turn is over.
fn close_chats(scope: &ScopeId, id: &str, me: &Entity<Session>, cx: &mut App) {
    let ended = matches!(me.read(cx).state, State::Ended(_));
    let chats: Vec<_> = chat::all(scope, cx)
        .filter(|c| c.read(cx).owned_by(&scope.workspace, id))
        .cloned()
        .collect();
    for c in chats {
        if ended || !c.read(cx).sessions.contains(me) {
            chat::close(&c, cx);
            continue;
        }
        let weak = c.downgrade();
        cx.observe(me, move |s, cx| {
            if matches!(s.read(cx).state, State::Ended(_))
                && let Some(c) = weak.upgrade()
            {
                chat::close(&c, cx);
                crate::session::history_changed(cx);
            }
        })
        .detach();
    }
    crate::session::history_changed(cx);
}

/// Runs `finish` and records it in History once it succeeds.
fn noted(
    core: &AppState,
    ws: &str,
    id: &str,
    act: &FinishSessionAct,
    finish: impl FnOnce() -> error::Result<FinishOutcome>,
) -> error::Result<(FinishOutcome, Summary)> {
    let draft = log::draft(core, ws, id)?;
    let or = |said: &String, draft: String| if said.is_empty() { draft } else { said.clone() };
    let summary = Summary {
        goal: or(&act.goal, draft.goal),
        outcome: act.result.clone(),
        checks: act.checks.clone(),
        remaining: or(&act.remaining, draft.remaining),
    };
    let outcome = finish()?;
    if let Err(e) = log::complete(core, ws, id, outcome.set.name.clone(), summary.clone()) {
        detached_core::logger::warn("finish", format!("Could not record finish for {id}: {e}"));
    }
    Ok((outcome, summary))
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

#[cfg(test)]
mod tests {
    use detached_core::api;
    use detached_core::git::testutil::Sandbox;
    use detached_core::sessions::finish::{Edit, Job, Target};
    use detached_core::state::Cancel;

    use super::*;

    #[test]
    fn agent_finish_replaces_stale_record_and_succeeds_if_recording_fails() {
        let sb = Sandbox::new();
        let repo = sb.path("repo");
        std::fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "f", "x\n", "initial");
        let (ws, _) = api::add_folder_in(&sb.state, None, repo.display().to_string()).unwrap();

        let (_, set) = sessions::new_mission(&sb.state, Some(&ws)).unwrap();
        log::edit(
            &sb.state,
            &ws,
            Edit::Begin {
                target: Target::Session(set.id.clone()),
                summary: Summary {
                    goal: "Old goal".into(),
                    outcome: "Old outcome".into(),
                    checks: String::new(),
                    remaining: "Old left".into(),
                },
                jobs: vec![
                    Job::Tabs {
                        session: set.id.clone(),
                    },
                    Job::Archive {
                        session: set.id.clone(),
                        name: set.name.clone(),
                    },
                ],
            },
        )
        .unwrap();

        let act = FinishSessionAct {
            goal: "Agent goal".into(),
            result: "Shipped".into(),
            checks: "cargo test".into(),
            remaining: "None".into(),
            force: false,
        };
        assert!(
            noted(&sb.state, &ws, &set.id, &act, || {
                Err(error::Error::Other("dirty".into()))
            })
            .is_err()
        );
        let before = log::list(&sb.state, &ws).unwrap();
        assert_eq!(before.len(), 1);
        assert!(before[0].completed.is_none());
        assert_eq!(before[0].summary.goal, "Old goal");

        let (_, summary) = noted(&sb.state, &ws, &set.id, &act, || {
            sessions::finish_session(&sb.state, &ws, &set.id, false, &Cancel::default(), &|_| {})
        })
        .unwrap();
        assert_eq!(summary.goal, "Agent goal");
        assert_eq!(summary.outcome, "Shipped");
        assert_eq!(summary.checks, "cargo test");
        assert_eq!(summary.remaining, "None");
        let records = log::list(&sb.state, &ws).unwrap();
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record.target, Target::Session(set.id.clone()));
        assert!(record.completed.is_some());
        assert_eq!(record.summary.goal, "Agent goal");
        assert_eq!(record.summary.outcome, "Shipped");

        let (_, set2) = sessions::new_mission(&sb.state, Some(&ws)).unwrap();
        let history = sb
            .state
            .data_dir
            .join("workspaces")
            .join(&ws)
            .join("work-history.json");
        let (outcome, summary2) = noted(&sb.state, &ws, &set2.id, &act, || {
            let out = sessions::finish_session(
                &sb.state,
                &ws,
                &set2.id,
                false,
                &Cancel::default(),
                &|_| {},
            )?;
            std::fs::remove_file(&history)?;
            std::fs::create_dir(&history)?;
            std::fs::write(history.join("block"), "x")?;
            Ok(out)
        })
        .unwrap();
        assert!(outcome.set.archived.is_some());
        assert_eq!(summary2.goal, "Agent goal");
    }
}
