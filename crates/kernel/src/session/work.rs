use std::path::Path;

use detached_core::adapters::{self, CouncilStart};
use detached_core::backend::{AgentChoice, Answer, Kind, Model, Reply, Spec, StopReason, Tool};
use detached_core::error::Error;
use detached_core::host::{Act, WorkAct};
use detached_core::inbox::{Dispatch, GitSnapshot, ObservedActivity, WorkerOutcome};
use detached_core::plugins::PluginFilter;
use detached_core::run_record::{self, Scope};
use detached_core::sessions;
use detached_core::types::RepoInfo;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{App, AsyncApp, Entity, Subscription, Task};
use serde_json::{Value, json};

use super::{End, Item, OpenOpts, Session, State, Worker};
use crate::activity::Activity;
use crate::calls::ScopeId;
use crate::resource::On;
use crate::settings::Settings;
use crate::{blocking, inbox, invalidate};

pub const KIND: &str = "work";
const MAX_WORKERS: usize = 6;
const CANCELLED: &str = "The turn ended or was stopped before the worker started.";

pub(super) fn policy(cx: &App) -> Result<CouncilStart, String> {
    let config: adapters::Config = Settings::get(cx).block(adapters::BLOCK).unwrap_or_default();
    match config.council {
        CouncilStart::Never => {
            Err("The user does not let agents start workers (Settings › Agents).".into())
        }
        other => Ok(other),
    }
}

/// The worker's spec: `agent`'s choices, the rest from the conductor's chat. Another provider
/// starts on its own default model and effort.
pub(super) fn spec(s: &Session, repo: &str, agent: &AgentChoice, cx: &App) -> Result<Spec, String> {
    let provider = match agent.provider.as_deref() {
        None => s.spec.provider,
        Some(id) => *adapters::PROVIDERS
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| format!("No provider {id}."))?,
    };
    let config: adapters::Config = Settings::get(cx).block(adapters::BLOCK).unwrap_or_default();
    if !config.shows(provider) {
        return Err(format!("{} is off in Settings › Agents.", provider.name));
    }
    let own = |id| (provider.id == s.spec.provider.id).then(|| s.option(id).map(String::from));
    let mut spec = Spec::new(provider, repo, Kind::Chat);
    spec.model = agent.model.clone().or_else(|| own("model").flatten());
    if let Some(mode) = s.option("mode").filter(|_| s.free()) {
        spec.mode = mode.into();
    }
    spec.effort = agent.effort.clone().or_else(|| own("effort").flatten());
    spec.validate_choices = true;
    Ok(spec)
}

pub(super) struct Live {
    pub session: Entity<Session>,
    updates: mpsc::UnboundedReceiver<()>,
    _watch: Subscription,
}

impl Live {
    pub(super) fn open(
        spec: Spec,
        past: Option<String>,
        checkout: RepoInfo,
        owner: (String, String),
        kind: Worker,
        plugins: PluginFilter,
        cx: &mut App,
    ) -> Self {
        let session = Session::open_with(
            spec,
            past,
            OpenOpts {
                repos: Some(vec![checkout]),
                workset: Some(owner),
                worker: Some(kind),
                plugins,
                ..OpenOpts::default()
            },
            cx,
        );
        Self::watch(session, cx)
    }

    fn watch(session: Entity<Session>, cx: &mut App) -> Self {
        let (changed, updates) = mpsc::unbounded();
        let watch = cx.observe(&session, move |_, _| _ = changed.unbounded_send(()));
        Self {
            session,
            updates,
            _watch: watch,
        }
    }

    /// A new session on the crashed worker's conversation, which goes on with its turn.
    fn restart(&mut self, cx: &mut App) {
        let previous = self.session.clone();
        let s = previous.read(cx);
        let (spec, id, worker, plugins) = (
            s.spec.clone(),
            s.id.clone(),
            s.worker.clone(),
            s.plugin_filter(),
        );
        let (repos, owner) = (
            s.who.repos_in(s.workspace(), cx).to_vec(),
            s.who.workset.clone(),
        );
        let session = Session::open_with(
            spec,
            id,
            OpenOpts {
                repos: Some(repos),
                workset: owner,
                worker,
                plugins,
                ..OpenOpts::default()
            },
            cx,
        );
        session.update(cx, |s, cx| s.take_over(&previous, cx));
        *self = Self::watch(session, cx);
    }

    pub(super) async fn ready(&mut self, cx: &mut AsyncApp) -> Result<String, String> {
        while cx.update(|cx| self.session.read(cx).state == State::Starting) {
            let _ = self.updates.next().await;
        }
        cx.update(|cx| {
            let s = self.session.read(cx);
            match &s.state {
                State::Idle => {
                    s.id.clone()
                        .ok_or_else(|| "The worker opened without a conversation id.".into())
                }
                State::Ended(End::Failed(why) | End::Crashed(why)) => Err(why.clone()),
                _ => Err("The worker closed before it received its brief.".into()),
            }
        })
    }

    pub(super) fn begin(&self, prompt: String, scope: Option<Scope>, cx: &mut App) {
        self.session.update(cx, |s, cx| {
            s.worker_scope = scope;
            s.items.push(Item::User(prompt.clone()));
            s.begin(detached_core::backend::Prompt::from(prompt).into(), cx);
        });
        inbox::changed(cx);
    }

    pub(super) async fn finish(&mut self, cx: &mut AsyncApp) {
        let mut last = None;
        loop {
            while cx.update(|cx| {
                let s = self.session.read(cx);
                s.busy() && !s.restart_due(cx)
            }) {
                let _ = self.updates.next().await;
                let activity = cx.update(|cx| {
                    let session = self.session.read(cx);
                    let worker = session.id.as_deref()?;
                    let title = last_action(session)?;
                    if last.as_ref() == Some(&title) || inbox::dispatch_info(cx, worker).is_none() {
                        return None;
                    }
                    last = Some(title.clone());
                    Some(inbox::record_activity(cx, worker.into(), title))
                });
                if let Some(activity) = activity {
                    activity.detach();
                }
            }
            if !cx.update(|cx| self.session.read(cx).restart_due(cx)) {
                break;
            }
            cx.update(|cx| self.restart(cx));
        }
        cx.update(inbox::changed);
    }
}

pub(super) fn start(
    cx: &mut App,
    me: Entity<Session>,
    mut act: WorkAct,
) -> Task<Result<Value, String>> {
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
        self::policy(cx)
    };
    if let Err(e) = policy(&me, cx) {
        return Task::ready(Err(e));
    }
    if act.brief.trim().is_empty() {
        return Task::ready(Err("Give the worker a brief.".into()));
    }
    let repo = match s
        .who
        .resolve_repo(s.workspace(), Some(&s.repos(cx)), act.repo.as_deref(), cx)
    {
        Ok(r) if r.read_only => {
            return Task::ready(Err(format!(
                "{} is a read-only knowledge base repository.",
                r.name
            )));
        }
        Ok(r) => r.path,
        Err(e) => return Task::ready(Err(e)),
    };
    act.repo = Some(repo.clone());
    let operation = Act::Work(act.clone());
    let mission_revision = match super::mission::authorize(s, &operation, cx) {
        Ok(revision) => revision,
        Err(error) => return Task::ready(Err(error)),
    };
    let asked = match spec(s, &repo, &act.agent, cx) {
        Ok(spec) => spec,
        Err(e) => return Task::ready(Err(e)),
    };
    let same_provider = asked.provider.id == s.spec.provider.id;
    let model = s
        .turn
        .as_ref()
        .filter(|turn| same_provider && turn.model_choice == asked.model)
        .and_then(|turn| turn.metrics.model.clone())
        .or_else(|| {
            let id = asked.model.as_deref().filter(|id| !id.is_empty())?;
            if !same_provider {
                return Some(id.into());
            }
            let resolved = Model::find(&s.models, id).and_then(|m| m.resolved.as_deref());
            Some(resolved.unwrap_or(id).into())
        });
    let reservation = super::mission::reserve(cx, owner.clone(), mission_revision, operation);
    crate::spawn_or(
        cx,
        || Err("The session closed.".into()),
        async move |cx| {
            let receipt = match reservation.await? {
                super::mission::Launch::Started(result) => return Ok(result),
                super::mission::Launch::Start(receipt) => receipt,
            };
            cx.update(|cx| check_worker_cap(cx))?;
            let checkout = cx.update(|cx| {
                let core = crate::core(cx).clone();
                let (ws, id) = owner.clone();
                let repo = repo.clone();
                let (scope, provider, effort) =
                    (act.scope, asked.provider.id, asked.effort.clone());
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
            });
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
                check_plan(cx, &repo)?;
                if policy(&me, cx)? != CouncilStart::Ask {
                    return Ok::<_, String>(None);
                }
                let mut input = json!({"checkout": repo, "brief": act.brief});
                if !act.agent.is_empty() {
                    input["agent"] = json!(act.agent);
                }
                if let Some(scope) = act.scope {
                    input["scope"] = json!(scope);
                    input["estimate"] = json!(estimate);
                }
                if let Some(plugins) = &act.plugins {
                    input["plugins"] = json!(plugins);
                }
                let tool = Tool {
                    id: KIND.into(),
                    kind: Some(KIND.into()),
                    title: Some(format!("Start a worker in {repo}")),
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
            let baseline = cx
                .update(|cx| {
                    let core = crate::core(cx).clone();
                    let path = repo.clone();
                    blocking::run(cx, move || GitSnapshot::capture(&core, Path::new(&path)))
                })
                .await;
            let workspace = owner.0.clone();
            let mut worker = cx.update(|cx| {
                policy(&me, cx)?;
                check_plan(cx, &repo)?;
                check_worker_cap(cx)?;
                if super::mission::authorize(me.read(cx), &Act::Work(act.clone()), cx)?
                    != mission_revision
                {
                    return Err("The mission scope changed before the worker opened.".into());
                }
                let spec = spec(me.read(cx), &repo, &act.agent, cx)?;
                let plugins = me.read(cx).worker_plugins(act.plugins.as_deref());
                Ok::<_, String>(Live::open(
                    spec,
                    None,
                    checkout,
                    owner,
                    Worker::Brief,
                    plugins,
                    cx,
                ))
            })?;
            let id = worker.ready(cx).await?;
            if id == conductor {
                return Err(
                    "The provider reopened the conductor instead of starting a worker.".into(),
                );
            }
            let (joined, dispatch) = cx.update(|cx| {
                policy(&me, cx)?;
                let dispatch = Dispatch {
                    conductor: conductor.clone(),
                    checkout: repo.clone(),
                    brief: act.brief.clone(),
                    revision: mission_revision,
                    started_at: Some(detached_core::os::now()),
                    baseline: Some(baseline),
                    ..Dispatch::default()
                };
                Ok::<_, String>((inbox::dispatch(cx, id.clone(), dispatch.clone()), dispatch))
            })?;
            joined.await.map_err(|e| e.to_string())?;
            cx.update(|cx| {
            let ready = policy(&me, cx).and_then(|_| {
                if super::mission::authorize(me.read(cx), &Act::Work(act.clone()), cx)?
                    != mission_revision
                {
                    return Err("The mission scope changed before the worker started.".into());
                }
                match worker.session.read(cx).state {
                    State::Idle => Ok(()),
                    _ => Err("The worker closed before it received its brief.".into()),
                }
            });
            if let Err(e) = ready {
                inbox::forget(cx, id).detach();
                return Err(e);
            }
            let prompt = format!(
                "{}\n\nCarry out this brief in the current worktree. End your turn with a report of \
                 what changed, what you checked, and any blockers. Detached saves your final reply \
                 for the conductor. Run every command in the foreground and wait for it; give a \
                 long command a long timeout instead of sending it to the background. Ending your \
                 turn ends your work and kills what still runs, so never end it to wait for \
                 something.",
                act.brief
            );
            let mut result = json!({"worker": id, "repo": repo});
            if act.scope.is_some() {
                result["estimate"] = json!(estimate);
            }
            if let Some(receipt) = receipt {
                if let Err(error) = receipt.save(result.clone()) {
                    inbox::forget(cx, id).detach();
                    return Err(error.to_string());
                }
                invalidate::publish(cx, &ScopeId::local(workspace), [On::Mission].into());
            }
            worker.begin(prompt, act.scope, cx);
            me.update(cx, |s, cx| s.acted(Act::Work(act), cx));
            crate::spawn(cx, async move |cx| {
                worker.finish(cx).await;
                let (done, outcome, last) = cx.update(|cx| {
                    let session = worker.session.read(cx);
                    (report(session), session.worker_outcome(), last_action(session))
                });
                let mut dispatch = cx.update(|cx| inbox::dispatch_info(cx, &id)).unwrap_or(dispatch);
                let at = detached_core::os::now();
                if let Some(title) = last
                    && dispatch.activity.as_ref().is_none_or(|old| old.title != title)
                {
                    dispatch.activity = Some(ObservedActivity { title, at });
                }
                let done = if matches!(outcome, WorkerOutcome::Cancelled) && dispatch.stop.is_none() {
                    format!("{done} Stop initiator: unknown.")
                } else { done };
                let text = cx.update(|cx| {
                    let core = crate::core(cx).clone();
                    let id = id.clone();
                    blocking::run(cx, move || dispatch.report(&core, &id, &done, at, false))
                }).await;
                inbox::save_report(cx, &id, &conductor, text, outcome).await;
                cx.update(|cx| worker.session.update(cx, Session::end));
            })
            .detach();
            Ok(result)
        })
        },
    )
}

fn check_plan(cx: &App, repo: &str) -> Result<(), String> {
    super::plan_loop::holder(cx, repo).map_or(Ok(()), Err)
}

fn check_worker_cap(cx: &App) -> Result<(), String> {
    let live = super::all(cx)
        .filter(|s| {
            let s = s.read(cx);
            s.worker.is_some() && (!matches!(s.state, State::Ended(_)) || s.busy())
        })
        .count();
    if live >= MAX_WORKERS {
        return Err(format!(
            "At most {MAX_WORKERS} workers can run at once ({live} live). \
             Wait for a worker report and retry."
        ));
    }
    Ok(())
}

fn last_action(session: &Session) -> Option<String> {
    session
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            Item::Tool(tool) | Item::Ask { tool, .. } => {
                let title = tool.title.as_deref().or(tool.kind.as_deref())?;
                Some(format!(
                    "{title} · {}",
                    tool.status.as_deref().unwrap_or("status unknown")
                ))
            }
            Item::Act(act) => Some(act.name().into()),
            Item::Error(error) => Some(error.clone()),
            _ => None,
        })
        .map(|title| title.chars().take(600).collect())
}

pub(super) fn report(s: &Session) -> String {
    let complete = s
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            Item::End { stop, .. } => Some(*stop == Some(StopReason::EndTurn)),
            _ => None,
        })
        .unwrap_or(false);
    let reply = s.items.iter().rev().find_map(|item| match item {
        Item::Text(text) if complete && !text.trim().is_empty() => Some(text.clone()),
        Item::Error(why) if !complete => Some(why.clone()),
        _ => None,
    });
    match (complete, &s.state) {
        (false, State::Ended(End::Trust)) => {
            "The worker closed when its checkout or trust changed.".into()
        }
        (false, _) if s.cancelled => reply.map_or_else(
            || "The worker stopped before it completed.".into(),
            |why| format!("The worker stopped before it completed. Last reported error: {why}"),
        ),
        _ => reply.unwrap_or_else(|| "The worker ended without a final report.".into()),
    }
}
