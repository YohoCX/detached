use std::sync::Arc;

use detached_core::adapters::Provider;
use detached_core::backend::{Kind, Mode, Spec, StopReason};
use detached_core::chat_settings::Preset;
use detached_core::host::Act;
use detached_core::plugins::PluginFilter;
use detached_core::run_record::TurnOutcome;
use detached_core::sessions::tasks::StepReport;
use detached_core::sessions::tasks::{List, Task as Entry, tree};
use detached_core::state::AppState;
use futures::channel::oneshot;
use gpui::{App, AsyncApp};

use super::super::access::Step;
use super::super::{End, Item, Session, State, Worker, limits, work};
use super::run::{Open, Run};
use crate::settings::Settings;
use crate::{blocking, inbox};

const GO_ON: &str = "Go on with the task from where you stopped.";
const REPORT: &str = "Commit on the same branch and leave the worktree clean. When the task is done, \
    call report_step with the full commit SHA and a summary; when you cannot go on without a \
    decision, call ask_lead. Then end your turn.";

/// How a turn of the worker ended.
pub(super) enum Turn {
    Reported(StepReport),
    Asked(String),
    Limited(Option<u64>),
    Failed(String),
    /// Another turn would not help.
    Hopeless(String),
    /// The owner stopped it.
    Halted,
}

/// The agent a task runs on: its own, the lead's, or the one new chats start with.
fn provider_of(core: &AppState, list: &List, task: &Entry) -> String {
    let own = task.agent.provider.clone();
    own.or_else(|| Some(list.lead.as_ref()?.provider.clone()))
        .unwrap_or_else(|| Preset::read(&core.get_settings()).provider)
}

/// The agent a task runs on and its model by its full name.
pub(super) fn runs_on(core: &AppState, list: &List, task: &Entry) -> (String, Option<String>) {
    let provider = provider_of(core, list, task);
    let preset = Preset::read(&core.get_settings());
    let model = model_of(list, task, &provider, &preset);
    let model = preset.resolve(&provider, model.as_deref()).map(Into::into);
    (provider, model)
}

/// The model a task asks for: its own, the lead's when the agent is the same, else the preset's.
pub(super) fn model_of(
    list: &List,
    task: &Entry,
    provider: &str,
    preset: &Preset,
) -> Option<String> {
    let lead = list.lead.as_ref().filter(|l| l.provider == provider);
    let usual = || match lead {
        Some(lead) => lead.model.clone(),
        None => preset.providers.get(provider)?.model.clone(),
    };
    task.agent.model.clone().or_else(usual)
}

fn spec(list: &List, task: &Entry, tree: &str, cx: &App) -> Result<Spec, String> {
    let core = crate::core(cx);
    let id = provider_of(core, list, task);
    let provider: &'static Provider = work::provider(&id, cx)?;
    let lead = list.lead.as_ref().filter(|l| l.provider == id);
    let preset = Preset::read(Settings::get(cx));
    let mut spec = Spec::new(provider, tree, Kind::Chat);
    spec.model = model_of(list, task, &id, &preset);
    let effort = task.agent.effort.clone();
    spec.effort = effort.or_else(|| match lead {
        Some(lead) => lead.effort.clone(),
        None => preset.providers.get(&id)?.effort.clone(),
    });
    spec.validate_choices = true;
    spec.mode = Mode::Full.as_str().into();
    spec.local_git = true;
    Ok(spec)
}

impl Run {
    pub(super) async fn work(&self, cx: &mut AsyncApp, open: &Open) -> Turn {
        self.worked(cx, open).await.unwrap_or_else(Turn::Failed)
    }

    async fn worked(&self, cx: &mut AsyncApp, open: &Open) -> Result<Turn, String> {
        let Open { list, task, run } = open;
        let past = run.worker.clone();
        let ready = cx.update(|cx| {
            let core = crate::core(cx).clone();
            let (owner, run) = (self.owner.clone(), run.clone());
            let brief = past.is_none().then(|| (list.clone(), task.clone()));
            blocking::run(cx, move || {
                let (repo, own, trusted) =
                    tree::checkout(&core, (&owner.0, &owner.1), &run.home, &run.tree)?;
                let brief = brief.map(|(list, task)| tree::brief(&core, &list, &task));
                Ok::<_, detached_core::error::Error>((repo, own.key, trusted, brief))
            })
        });
        let (checkout, trust, trusted, brief) = ready.await.map_err(|e| e.to_string())?;
        if !trusted {
            return Ok(Turn::Hopeless(format!(
                "The agent settings of {} are not trusted yet: open a chat there and accept them.",
                checkout.name
            )));
        }
        let prompt = brief.unwrap_or_else(|| {
            let said = match run.notes.is_empty() {
                true => GO_ON.into(),
                false => run.notes.join("\n\n"),
            };
            format!("{said}\n\n{REPORT}")
        });
        let (closed, exit) = oneshot::channel::<()>();
        let worker = cx.update(|cx| {
            let mut spec = match work::policy(cx).and_then(|_| spec(list, task, &run.tree, cx)) {
                Ok(spec) => spec,
                Err(why) => return Err(why),
            };
            spec.exit_guard = Some(Arc::new(closed));
            let plugins =
                (list.lead.as_ref()).map_or_else(PluginFilter::default, |l| l.plugins.clone());
            let step = Step {
                trust,
                home: run.home.clone(),
            };
            let worker = work::Live::open(
                spec,
                past.clone(),
                checkout,
                self.owner.clone(),
                Worker::Step(step),
                plugins,
                cx,
            );
            self.control(cx).worker = Some(worker.session.downgrade());
            Ok(worker)
        });
        let mut worker = match worker {
            Ok(worker) => worker,
            Err(why) => return Ok(Turn::Hopeless(why)),
        };
        let turn = self.converse(cx, &mut worker, open, prompt).await;
        cx.update(|cx| worker.session.update(cx, Session::end));
        // The backend holds the guard until its process exits.
        _ = exit.await;
        cx.update(|cx| self.control(cx).worker = None);
        turn
    }

    async fn converse(
        &self,
        cx: &mut AsyncApp,
        worker: &mut work::Live,
        open: &Open,
        prompt: String,
    ) -> Result<Turn, String> {
        let past = open.run.worker.as_ref();
        let id = match worker.ready(cx).await {
            Ok(id) => id,
            Err(why) if past.is_some() => {
                let saved = self.save(cx, |_, run| run.worker = None);
                saved.await.map_err(|e| e.to_string())?;
                return Err(format!("The last worker could not go on: {why}"));
            }
            Err(why) => return Err(why),
        };
        if past.is_none()
            && let Some(lead) = &open.list.lead
        {
            // Only the list's first worker turns wake on, so the owner's off sticks.
            let first = open.list.tasks.iter().all(|t| t.by.is_none());
            let joined = cx.update(|cx| inbox::join_worker(cx, lead.id.clone(), id.clone(), first));
            joined.await.map_err(|e| e.to_string())?;
        }
        let notes = open.run.notes.len();
        let saved = self.save(cx, move |task, run| {
            (task.by, task.why) = (Some(id.clone()), None);
            (run.worker, run.reported) = (Some(id), None);
            run.notes.drain(..notes.min(run.notes.len()));
        });
        if !saved.await.map_err(|e| e.to_string())? {
            return Ok(Turn::Halted);
        }
        cx.update(|cx| {
            let s = worker.session.read(cx);
            if s.state != State::Idle {
                return Err("The worker closed before it received its brief.".to_string());
            }
            worker.begin(prompt, None, cx);
            Ok(())
        })?;
        worker.finish(cx).await;
        let reset = cx.update(|cx| {
            let s = worker.session.read(cx);
            let failure = s.failure.as_ref().filter(|f| limits::limited(f))?;
            Some(limits::reset_after(s, failure, cx))
        });
        if let Some(reset) = reset {
            return Ok(Turn::Limited(reset.await));
        }
        Ok(cx.update(|cx| {
            let halted = self.control(cx).halted;
            ended(worker.session.read(cx), halted)
        }))
    }
}

fn ended(s: &Session, halted: bool) -> Turn {
    if halted {
        return Turn::Halted;
    }
    // The end over changed settings cancels the turn too.
    if s.state == State::Ended(End::Trust) {
        return Turn::Hopeless(
            "Its worker changed the agent settings of the repository, and a person has to accept \
             them."
                .into(),
        );
    }
    if s.cancelled {
        return Turn::Halted;
    }
    let ended = Some(TurnOutcome::Stopped(StopReason::EndTurn));
    if s.state != State::Idle || s.last_run().map(|t| t.outcome) != ended {
        return Turn::Failed(work::report(s));
    }
    let said = s.items.iter().rev().find_map(|item| match item {
        Item::Act(Act::ReportStep(report)) => Some(Turn::Reported(report.clone())),
        Item::Act(Act::AskLead(ask)) => Some(Turn::Asked(ask.question.trim().into())),
        _ => None,
    });
    said.unwrap_or_else(|| {
        Turn::Failed("You ended your turn without report_step or ask_lead.".into())
    })
}
