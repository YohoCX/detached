use std::path::Path;

use detached_core::adapters::{self, CouncilStart};
use detached_core::backend::{Answer, Kind, Model, Reply, Spec, StopReason, Tool};
use detached_core::error::Error;
use detached_core::host::{Act, WorkAct};
use detached_core::run_record;
use detached_core::sessions;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{App, Entity, Task};
use serde_json::{Value, json};

use super::{End, Item, Session, State};
use crate::activity::Activity;
use crate::blocking;
use crate::inbox;
use crate::settings::Settings;

pub const KIND: &str = "work";
const CANCELLED: &str = "The turn ended or was stopped before the worker started.";

pub(super) fn start(cx: &mut App, me: Entity<Session>, act: WorkAct) -> Task<Result<Value, String>> {
    let s = me.read(cx);
    let (Some(at), Some(conductor), Some(owner)) =
        (s.turn_at(), s.id.clone(), s.who.workset.clone())
    else {
        return Task::ready(Err(CANCELLED.into()));
    };
    let policy = move |me: &Entity<Session>, cx: &App| {
        if !me.read(cx).same_turn(Some(at)) {
            return Err(CANCELLED.to_string());
        }
        let config: adapters::Config = Settings::get(cx).block(adapters::BLOCK).unwrap_or_default();
        match config.council {
            CouncilStart::Never => {
                Err("The user does not let agents start workers (Settings › Agents).".into())
            }
            other => Ok(other),
        }
    };
    if let Err(e) = policy(&me, cx) {
        return Task::ready(Err(e));
    }
    if act.brief.trim().is_empty() {
        return Task::ready(Err("Give the worker a brief.".into()));
    }
    let mut spec = Spec::new(s.spec.provider, &act.repo, Kind::Chat);
    spec.model = s.option("model").map(String::from);
    spec.effort = s.option("effort").map(String::from);
    spec.validate_choices = true;
    let model = s
        .turn
        .as_ref()
        .filter(|turn| turn.model_choice == spec.model)
        .and_then(|turn| turn.metrics.model.clone())
        .or_else(|| {
            let id = spec.model.as_deref().filter(|id| !id.is_empty())?;
            let resolved = Model::find(&s.models, id).and_then(|m| m.resolved.as_deref());
            Some(resolved.unwrap_or(id).into())
        });
    let checkout = {
        let core = crate::core(cx).clone();
        let (ws, id) = owner.clone();
        let repo = act.repo.clone();
        let (scope, provider, effort) = (act.scope, spec.provider.id, spec.effort.clone());
        blocking::run(cx, move || {
            let checkout = sessions::worker_checkout(&core, &ws, &id, &repo)?;
            let estimate = scope
                .zip(model)
                .map(|(scope, model)| {
                    let effort = effort.as_deref().filter(|s| !s.is_empty());
                    run_record::Store::open(&core, Path::new(&repo))?
                        .estimate(scope, provider, &model, effort)
                })
                .transpose();
            Ok::<_, Error>((checkout, estimate))
        })
    };
    cx.spawn(async move |cx| {
        let (checkout, estimate) = checkout.await.map_err(|e| e.to_string())?;
        let estimate = estimate.unwrap_or_else(|e| {
            cx.update(|cx| {
                Activity::global(cx).update(cx, |a, cx| {
                    a.say(format!("Could not read the worker estimate: {e}"), true, cx);
                });
            });
            None
        });
        let answer = cx.update(|cx| {
            if policy(&me, cx)? != CouncilStart::Ask {
                return Ok::<_, String>(None);
            }
            let mut input = json!({"checkout": act.repo, "brief": act.brief});
            if let Some(scope) = act.scope {
                input["scope"] = json!(scope);
                input["estimate"] = json!(estimate);
            }
            let tool = Tool {
                id: KIND.into(),
                kind: Some(KIND.into()),
                title: Some(format!("Start a worker in {}", act.repo)),
                input: Some(input),
                ..Default::default()
            };
            let (said, answer) = oneshot::channel();
            let reply = Reply::new(move |a| _ = said.send(a));
            me.update(cx, |s, cx| s.ask_action(tool, None, reply, cx));
            Ok(Some(answer))
        })?;
        if let Some(answer) = answer {
            match answer.await {
                Ok(Answer::Allow) => {}
                Ok(Answer::Reject) => return Err("Declined by the user.".into()),
                _ => return Err(CANCELLED.into()),
            }
        }
        let (worker, mut updates, watch) = cx.update(|cx| {
            policy(&me, cx)?;
            let worker = Session::open_with(
                spec,
                None,
                None,
                Some(vec![checkout]),
                Some(owner),
                true,
                cx,
            );
            let (changed, updates) = mpsc::unbounded();
            let watch = cx.observe(&worker, move |_, _| _ = changed.unbounded_send(()));
            Ok::<_, String>((worker, updates, watch))
        })?;
        while cx.update(|cx| worker.read(cx).state == State::Starting) {
            let _ = updates.next().await;
        }
        let id = cx.update(|cx| {
            let s = worker.read(cx);
            match &s.state {
                State::Idle => s
                    .id
                    .clone()
                    .ok_or_else(|| "The worker opened without a conversation id.".into()),
                State::Ended(End::Failed(why) | End::Crashed(why)) => Err(why.clone()),
                _ => Err("The worker closed before it received its brief.".into()),
            }
        })?;
        if id == conductor {
            return Err("The provider reopened the conductor instead of starting a worker.".into());
        }
        let joined = cx.update(|cx| {
            policy(&me, cx)?;
            Ok::<_, String>(inbox::join_worker(cx, conductor.clone(), id.clone()))
        })?;
        joined.await.map_err(|e| e.to_string())?;
        cx.update(|cx| {
            let ready = policy(&me, cx).and_then(|_| match worker.read(cx).state {
                State::Idle => Ok(()),
                _ => Err("The worker closed before it received its brief.".into()),
            });
            if let Err(e) = ready {
                inbox::forget(cx, id).detach();
                return Err(e);
            }
            let prompt = format!(
                "{}\n\nCarry out this brief in the current worktree. End your turn with a report of \
                 what changed, what you checked, and any blockers. Detached saves your final reply \
                 for the conductor.",
                act.brief
            );
            worker.update(cx, |s, cx| {
                s.worker_scope = act.scope;
                s.items.push(Item::User(prompt.clone()));
                s.begin(prompt.into(), cx);
            });
            let mut result = json!({"worker": id, "repo": act.repo});
            if act.scope.is_some() {
                result["estimate"] = json!(estimate);
            }
            me.update(cx, |s, cx| s.acted(Act::Work(act), cx));
            cx.spawn(async move |cx| {
                let _watch = watch;
                while cx.update(|cx| worker.read(cx).busy()) {
                    let _ = updates.next().await;
                }
                let saved = cx.update(|cx| {
                    inbox::report(cx, &id, &conductor, report(worker.read(cx)))
                });
                let saved = saved.await;
                cx.update(|cx| {
                    worker.update(cx, Session::end);
                    if let Err(e) = saved {
                        Activity::global(cx).update(cx, |a, cx| {
                            a.say(format!("Could not save the worker's report: {e}"), true, cx);
                        });
                    }
                });
            })
            .detach();
            Ok(result)
        })
    })
}

fn report(s: &Session) -> String {
    let complete = s
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            Item::End { stop, .. } => Some(*stop == Some(StopReason::EndTurn)),
            _ => None,
        })
        .unwrap_or(false);
    let reply = s
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            Item::Text(text) if complete && !text.trim().is_empty() => Some(text.clone()),
            Item::Error(why) if !complete => Some(why.clone()),
            _ => None,
        });
    match (complete, &s.state) {
        (false, State::Ended(End::Trust)) => {
            "The worker closed when its checkout or trust changed.".into()
        }
        (false, _) if s.cancelled => "The worker stopped before it completed.".into(),
        _ => reply.unwrap_or_else(|| "The worker ended without a final report.".into()),
    }
}
