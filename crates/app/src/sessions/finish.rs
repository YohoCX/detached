//! Review a selected work area's open items before finishing and archiving its sessions.

use std::collections::BTreeSet;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::host::Op;
use detached_core::sessions::{
    MAIN,
    finish::{Edit, Job, Outcome, Record, Summary, Target},
};
use futures::channel::oneshot;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, App, AppContext, AsyncWindowContext, Context, Entity, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use kernel::calls::{EditSession, Scope};
use kernel::session;
use kernel::workspace::Workspace;

use crate::dock::{self, DocTab};
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer};
use ui::page::{button, error, muted, primary};
use ui::{self, space, text};

pub(crate) fn open(session: Option<String>, window: &mut Window, cx: &mut App) {
    let target = session.map_or(Target::Workspace, Target::Session);
    show(Some(target), None, window, cx);
}

pub(crate) fn history(window: &mut Window, cx: &mut App) {
    show(None, None, window, cx);
}

/// Opens each conductor's proposal once its workspace is open; with no window they are refused.
pub(crate) fn watch(cx: &mut App) {
    let show_waiting = |cx: &mut App| {
        let window = cx.active_window().or_else(|| cx.windows().first().copied());
        let open = Workspace::get(cx).id().map(str::to_owned);
        let proposals = match (&window, &open) {
            (None, _) => kernel::finish::take(cx, None),
            (_, Some(open)) => kernel::finish::take(cx, Some(open)),
            _ => return,
        };
        for proposal in proposals {
            let Some(window) = window else {
                let _ = proposal.done.send(Err(kernel::finish::NO_FORM.into()));
                continue;
            };
            window
                .update(cx, |_, window, cx| {
                    let target = Target::Session(proposal.session);
                    show(
                        Some(target),
                        Some((proposal.summary, proposal.done)),
                        window,
                        cx,
                    );
                })
                .ok();
        }
    };
    // The workspace exists once a session proposes, not yet when features register.
    let mut watching = false;
    kernel::finish::observe(cx, move |cx| {
        if !std::mem::replace(&mut watching, true) {
            cx.observe(&Workspace::global(cx), move |_, cx| show_waiting(cx))
                .detach();
        }
        show_waiting(cx);
    })
    .detach();
}

fn show(
    target: Option<Target>,
    proposal: Option<(Summary, oneshot::Sender<kernel::finish::Answer>)>,
    window: &mut Window,
    cx: &mut App,
) {
    let workspace = Workspace::get(cx);
    let scope = workspace.scope().clone();
    let name = workspace
        .name(cx)
        .map(str::to_owned)
        .unwrap_or_else(|| scope.id().workspace.clone());
    let view = cx.new(|cx| {
        let (proposed, done) = proposal.unzip();
        let mut sheet = Sheet {
            scope,
            workspace: name,
            target,
            summary: FIELDS
                .map(|label| cx.new(|cx| InputState::new(window, cx).placeholder(label))),
            history: None,
            done,
            busy: false,
            waiting: false,
            error: None,
            _wait: None,
            _fill: None,
            _task: None,
            _workspace: Workspace::observe(cx, |_: &mut Sheet, cx| cx.notify()),
        };
        sheet.read(cx);
        sheet.fill(proposed, window, cx);
        sheet
    });
    let shown = view.clone();
    let layer = Layer::new(
        "work.finish",
        "Finish work",
        Kind::sheet(px(620.)),
        move |_, _| shown.clone().into_any_element(),
    )
    .fixed()
    .watch(&view);
    if crate::shell::overlay_active(window, cx).is_some() {
        crate::shell::replace_overlay(layer, window, cx);
    } else {
        crate::shell::open_overlay(layer, window, cx);
    }
}

const FIELDS: [&str; 4] = [
    "Goal",
    "Actual result",
    "Checks and outcomes",
    "Remaining work",
];

struct Sheet {
    scope: Scope,
    workspace: String,
    target: Option<Target>,
    summary: [Entity<InputState>; 4],
    history: Option<Vec<Record>>,
    done: Option<oneshot::Sender<kernel::finish::Answer>>,
    busy: bool,
    waiting: bool,
    error: Option<String>,
    _wait: Option<Task<()>>,
    _fill: Option<Task<()>>,
    _task: Option<Task<()>>,
    _workspace: Subscription,
}

struct Preview {
    jobs: Vec<Job>,
    checkouts: Vec<String>,
    steps: Vec<String>,
    title: String,
}

fn tab_id(tab: &DocTab) -> String {
    serde_json::to_string(&tab.doc).unwrap_or_default()
}

fn selected(target: &Target, session: &str) -> bool {
    match target {
        Target::Workspace => true,
        Target::Session(id) => id == session,
    }
}

fn agents(scope: &kernel::calls::ScopeId, cx: &App) -> Vec<Entity<session::Session>> {
    let mut seen = std::collections::HashSet::new();
    kernel::inbox::workers(scope, cx)
        .chain(kernel::chat::all(scope, cx).flat_map(|chat| chat.read(cx).sessions.iter().cloned()))
        .filter(|entity| seen.insert(entity.entity_id()))
        .collect()
}

fn preview(scope: &Scope, workspace_name: &str, target: &Target, cx: &App) -> Preview {
    let workspace = Workspace::get(cx);
    let sets = workspace.sessions_in(scope.id());
    let title = match target {
        Target::Workspace => format!("Workspace {workspace_name}"),
        Target::Session(id) => sets.iter().find(|set| set.id == *id).map_or_else(
            || format!("Session {id}"),
            |set| format!("Session {}", set.name),
        ),
    };
    let sets: Vec<_> = sets
        .iter()
        .filter(|set| set.visible() && selected(target, &set.id))
        .collect();
    let mut repos = BTreeSet::new();
    let mut checkouts = Vec::new();
    let mut sessions = BTreeSet::new();
    for set in &sets {
        sessions.insert(set.id.clone());
        for member in &set.members {
            repos.insert(member.path.clone());
            let state = if member.state.is_gone() {
                "Worktree removed"
            } else {
                member.state.label()
            };
            checkouts.push((
                member.path.clone(),
                format!("{} · {} · {state}", set.name, member.path),
                member.state.usable(),
            ));
        }
    }
    if *target == Target::Workspace {
        sessions.insert(MAIN.into());
        for repo in workspace.repos_in(scope.id()) {
            if repos.insert(repo.path.clone()) {
                checkouts.push((repo.path.clone(), repo.path.clone(), true));
            }
        }
    }
    let checkouts = checkouts
        .into_iter()
        .map(|(path, detail, usable)| {
            if !usable {
                return detail;
            }
            let status = kernel::repo::Repo::get_in(cx, scope.id(), &path).and_then(|r| r.status());
            match status {
                Some(status) => format!("{detail} · {} changed file(s)", status.changes.len()),
                None => format!("{detail} · Git status unavailable"),
            }
        })
        .collect();
    let tabs = dock::tabs_in(scope.id(), cx);
    let drafts = tabs.iter().filter_map(|tab| {
        let tab = tab.read(cx);
        let session = tab.session.as_ref().filter(|id| selected(target, id))?;
        if !tab.unsaved(cx) {
            return None;
        }
        Some(Job::Draft {
            session: session.clone(),
            doc: tab_id(tab),
            title: tab.title(cx).to_string(),
        })
    });
    let agents = agents(scope.id(), cx).into_iter().filter_map(|entity| {
        let run = entity.read(cx);
        let id = run.who.workset.as_ref().map_or(MAIN, |(_, id)| id.as_str());
        let plan_active = session::plan_loop::plans(scope.id(), cx).any(|p| {
            run.id.as_ref() == Some(&p.conductor)
                && !matches!(p.state, session::plan_loop::StepState::Stopping)
        });
        if run.workspace() != scope.id() || !selected(target, id) || !(run.busy() || plan_active) {
            return None;
        }
        let name = format!(
            "{} · {}",
            run.spec.provider.name,
            crate::util::short_path(&run.spec.repo, None)
        );
        Some(Job::Agent {
            session: id.to_string(),
            entry: run.entry_id().to_string(),
            name,
        })
    });
    let processes = kernel::proc::all_in(cx, scope.id())
        .iter()
        .filter_map(|process| {
            let process = process.read(cx);
            (process.running() && repos.contains(&process.repo)).then(|| Job::Process {
                repo: process.repo.clone(),
                name: process.name.clone(),
            })
        });
    let archives = sets.into_iter().map(|set| Job::Archive {
        session: set.id.clone(),
        name: set.name.clone(),
    });
    let close = sessions.into_iter().map(|session| Job::Tabs { session });
    let steps = session::plan_loop::plans(scope.id(), cx)
        .filter(|plan| {
            selected(target, &plan.workset)
                && !matches!(plan.state, session::plan_loop::StepState::Stopping)
        })
        .map(|plan| {
            format!(
                "Plan step {} · {} · {:?}",
                plan.step.index + 1,
                crate::util::short_text_paths(&plan.step.item, Some(&plan.repo), Some(64)),
                plan.state
            )
        })
        .collect();
    Preview {
        jobs: drafts
            .chain(agents)
            .chain(processes)
            .chain(archives)
            .chain(close)
            .collect(),
        checkouts,
        steps,
        title,
    }
}

fn label(job: &Job) -> String {
    match job {
        Job::Draft { title, .. } => format!("Unsaved file · {title}"),
        Job::Agent { name, .. } => format!("Active agent · {name}"),
        Job::Process { repo, name } => {
            format!("Process {name} · {}", crate::util::short_path(repo, None))
        }
        Job::Archive { name, .. } => format!("Archive session {name}"),
        Job::Tabs { session } => format!("Close tabs · {session}"),
    }
}

fn last_pending(history: &[Record], target: &Target) -> Option<Record> {
    history
        .iter()
        .rev()
        .find(|r| r.completed.is_none() && &r.target == target)
        .cloned()
}

impl Sheet {
    fn remember(&mut self, record: &Record, cx: &mut Context<Self>) {
        let history = self.history.get_or_insert_with(Vec::new);
        history.retain(|r| r.id != record.id);
        history.push(record.clone());
        cx.notify();
    }

    /// Starts the form with the agent's words, and its empty fields with the mission's brief and open items.
    fn fill(&mut self, proposed: Option<Summary>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Target::Session(id)) = self.target.clone() else {
            return;
        };
        let draft = self.scope.finish_draft(cx, id);
        let proposed = proposed.unwrap_or_default();
        self._fill = Some(cx.spawn_in(window, async move |this, cx| {
            let draft = draft.await.unwrap_or_default();
            let texts = [
                (proposed.goal, draft.goal),
                (proposed.outcome, draft.outcome),
                (proposed.checks, draft.checks),
                (proposed.remaining, draft.remaining),
            ]
            .map(|(said, drafted)| if said.is_empty() { drafted } else { said });
            let _ = this.update_in(cx, |sheet, window, cx| {
                for (field, text) in sheet.summary.iter().zip(texts) {
                    if field.read(cx).value().is_empty() {
                        field.update(cx, |input, cx| input.set_value(text, window, cx));
                    }
                }
            });
        }));
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let task = self.scope.work_history(cx);
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |sheet, cx| {
                match result {
                    Ok(history) => {
                        sheet.history = Some(history);
                        sheet.error = None;
                    }
                    Err(error) => sheet.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn wait_for_work(&mut self, cx: &mut Context<Self>) {
        let (Some(target), scope) = (self.target.clone(), self.scope.clone()) else {
            return;
        };
        let workspace = self.workspace.clone();
        self.waiting = true;
        self._wait = Some(cx.spawn(async move |this, cx| {
            loop {
                let active = cx.update(|cx| {
                    let plan = preview(&scope, &workspace, &target, cx);
                    !plan.steps.is_empty()
                        || plan
                            .jobs
                            .iter()
                            .any(|job| matches!(job, Job::Agent { .. } | Job::Process { .. }))
                });
                if this
                    .update(cx, |sheet, cx| {
                        sheet.waiting = active;
                        cx.notify();
                    })
                    .is_err()
                    || !active
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }));
        cx.notify();
    }

    fn run(
        &mut self,
        target: Target,
        jobs: Vec<Job>,
        saved: Option<Record>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let scope = self.scope.clone();
        let [goal, outcome, checks, remaining] = self
            .summary
            .each_ref()
            .map(|field| field.read(cx).value().trim().to_string());
        let summary = Summary {
            goal,
            outcome,
            checks,
            remaining,
        };
        self.busy = true;
        self.waiting = false;
        self._wait = None;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let mut record = match saved {
                    Some(saved) => {
                        // An acknowledgement can be lost after the host persisted a step.
                        cx.update(|_, cx| scope.work_history(cx))
                            .map_err(|_| Error::Cancelled)?
                            .await?
                            .into_iter()
                            .find(|r| r.id == saved.id)
                            .ok_or_else(|| Error::Other("This finish operation is no longer in work history.".into()))?
                    }
                    None => {
                        cx.update(|_, cx| {
                            scope.edit_finish(
                                cx,
                                Edit::Begin {
                                    target,
                                    summary,
                                    jobs,
                                },
                            )
                        })
                        .map_err(|_| Error::Cancelled)?
                        .await?
                    }
                };
                let _ = this.update(cx, |sheet, cx| {
                    sheet.remember(&record, cx);
                    // The agent waits on this call, so it hears the owner's yes before its own stop.
                    if let Some(done) = sheet.done.take() {
                        let _ = done.send(Ok(()));
                    }
                });
                if record.completed.is_some() {
                    return Ok(());
                }
                let roster = record.jobs.clone();
                let unlisted = cx.update(|_, cx| {
                    preview(&scope, "", &record.target, cx).jobs.into_iter()
                        .find(|job| matches!(job, Job::Agent { .. } | Job::Process { .. })
                            && !roster.iter().any(|recorded| recorded.key() == job.key()))
                        .map(|job| label(&job))
                }).map_err(|_| Error::Cancelled)?;
                if let Some(unlisted) = unlisted {
                    return Err(Error::Other(format!("New active work appeared after the preview: {unlisted}. Wait for it before resuming.")));
                }
                for job in roster {
                    let key = job.key();
                    if matches!(record.results.get(&key), Some(Outcome::Confirmed(_))) {
                        continue;
                    }
                    let outcome = execute(&scope, &record, job, cx)
                        .await
                        .map_or_else(|e| Outcome::Failed(e.to_string()), Outcome::Confirmed);
                    let failed = match &outcome {
                        Outcome::Failed(why) => Some(why.clone()),
                        _ => None,
                    };
                    record = cx
                        .update(|_, cx| {
                            scope.edit_finish(
                                cx,
                                Edit::Record {
                                    id: record.id.clone(),
                                    key,
                                    outcome,
                                },
                            )
                        })
                        .map_err(|_| Error::Cancelled)?
                        .await?;
                    let _ = this.update(cx, |sheet, cx| sheet.remember(&record, cx));
                    if let Some(error) = failed {
                        return Err(Error::Other(error));
                    }
                }
                Ok::<_, Error>(())
            }
            .await;
            let _ = this.update(cx, |sheet, cx| {
                sheet.busy = false;
                sheet.error = result.err().map(|e| e.to_string());
                if sheet.error.is_none() {
                    sheet.target = None;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

async fn execute(
    scope: &Scope,
    record: &Record,
    job: Job,
    cx: &mut AsyncWindowContext,
) -> Result<String> {
    match job {
        Job::Draft { session, doc, .. } => {
            let draft = cx
                .update(|_, cx| {
                    let tab = dock::tabs_in(scope.id(), cx).into_iter().find(|tab| {
                        let tab = tab.read(cx);
                        tab.session.as_ref() == Some(&session)
                            && tab_id(tab) == doc
                            && tab.unsaved(cx)
                    });
                    tab.map(|tab| {
                        tab.read(cx).draft(cx).ok_or_else(|| {
                            Error::Other("Return to this tab and save it before continuing.".into())
                        })
                    })
                    .transpose()
                })
                .map_err(|_| Error::Cancelled)??;
            if let Some((key, draft)) = draft {
                cx.update(|_, cx| {
                    let data = kernel::core(cx).data_dir.clone();
                    kernel::blocking::run(cx, move || key.save(&data, &draft))
                })
                .map_err(|_| Error::Cancelled)?
                .await?;
                return Ok("Draft saved".into());
            }
            Ok("No unsaved draft remains in this tab".into())
        }
        Job::Agent { session, entry, .. } => {
            let running = cx
                .update(|_, cx| {
                    agents(scope.id(), cx).into_iter().any(|a| {
                        let a = a.read(cx);
                        a.workspace() == scope.id()
                            && a.entry_id() == entry
                            && (a.busy()
                                || a.id.as_ref().is_some_and(|id| {
                                    session::plan_loop::plans(scope.id(), cx)
                                        .any(|p| &p.conductor == id)
                                }))
                    })
                })
                .map_err(|_| Error::Cancelled)?;
            if !running {
                return Ok("Already idle".into());
            }
            cx.update(|_, cx| scope.stop_finish_agent(cx, session, entry.clone()))
                .map_err(|_| Error::Cancelled)?
                .await?;
            // Give the observed run time to acknowledge the stop before archiving.
            for _ in 0..20 {
                let busy = cx
                    .update(|_, cx| {
                        agents(scope.id(), cx).into_iter().any(|a| {
                            let a = a.read(cx);
                            a.workspace() == scope.id() && a.entry_id() == entry && a.busy()
                        })
                    })
                    .map_err(|_| Error::Cancelled)?;
                if !busy {
                    return Ok(detached_core::sessions::finish::AGENT_STOPPED_BY_OWNER.into());
                }
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
            }
            Err(Error::Other(
                "Stop requested. Resume when the agent is idle.".into(),
            ))
        }
        Job::Process { repo, name } => {
            let running = cx
                .update(|_, cx| {
                    kernel::proc::get_in(cx, scope.id(), &repo, &name)
                        .is_some_and(|p| p.read(cx).running())
                })
                .map_err(|_| Error::Cancelled)?;
            if !running {
                return Ok("Already stopped".into());
            }
            cx.update(|_, cx| {
                scope.edit_process(cx, repo, kernel::proc::Edit::Control { name, op: Op::Stop })
            })
            .map_err(|_| Error::Cancelled)?
            .await?;
            Ok("Stopped".into())
        }
        Job::Archive { session, .. } => {
            ensure_current_drafts(scope, &session, record, cx).await?;
            let archived = cx
                .update(|_, cx| {
                    Workspace::get(cx)
                        .sessions_in(scope.id())
                        .iter()
                        .any(|set| set.id == session && set.archived.is_some())
                })
                .map_err(|_| Error::Cancelled)?;
            if !archived {
                cx.update(|_, cx| scope.edit_session(cx, EditSession::Archive(session)))
                    .map_err(|_| Error::Cancelled)?
                    .await?;
            }
            Ok("Archived".into())
        }
        Job::Tabs { session } => {
            ensure_current_drafts(scope, &session, record, cx).await?;
            cx.update(|window, cx| {
                let tabs = dock::tabs_in(scope.id(), cx);
                for tab in tabs {
                    if tab.read(cx).session.as_ref() == Some(&session) {
                        dock::remove_doc(tab, window, cx);
                    }
                }
            })
            .map_err(|_| Error::Cancelled)?;
            Ok("Tabs closed".into())
        }
    }
}

async fn ensure_current_drafts(
    scope: &Scope,
    session: &str,
    record: &Record,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    // Save drafts again if they were edited since the earlier step. Unlisted files need an explicit save.
    let saves = cx
        .update(|_, cx| {
            let tabs = dock::tabs_in(scope.id(), cx);
            let mut saves = Vec::new();
            for tab in tabs {
                let tab = tab.read(cx);
                if tab.session.as_deref() != Some(session) || !tab.unsaved(cx) {
                    continue;
                }
                let key = format!("draft:{session}:{}", tab_id(tab));
                if !matches!(record.results.get(&key), Some(Outcome::Confirmed(_))) {
                    return Err(Error::Other(format!(
                        "{} has new unsaved changes. Save it before resuming.",
                        tab.title(cx)
                    )));
                }
                let Some(draft) = tab.draft(cx) else {
                    return Err(Error::Other(format!(
                        "Save {} before closing it.",
                        tab.title(cx)
                    )));
                };
                saves.push(draft);
            }
            Ok(saves)
        })
        .map_err(|_| Error::Cancelled)??;
    if !saves.is_empty() {
        cx.update(|_, cx| {
            let data = kernel::core(cx).data_dir.clone();
            kernel::blocking::run(cx, move || {
                for (key, draft) in saves {
                    key.save(&data, &draft)?;
                }
                Ok::<_, Error>(())
            })
        })
        .map_err(|_| Error::Cancelled)?
        .await?;
    }
    Ok(())
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = ui::theme(cx);
        let mut out = div().flex().flex_col().gap(space::MD).p(space::LG);
        if let Some(why) = &self.error {
            out = out.child(error("work.finish.error", why.clone(), cx));
        }
        let Some(history) = &self.history else {
            out = out.child(if self.error.is_some() {
                button("work.finish.reload", "Retry", true, cx, |sheet, _, cx| {
                    sheet.read(cx)
                })
                .into_any_element()
            } else {
                muted("Reading work history…", cx).into_any_element()
            });
            return ui::pinned(out, None, cx)
                .id("work.finish.sheet")
                .test_support();
        };
        let mut footer = None;
        if let Some(target) = &self.target {
            let plan = preview(&self.scope, &self.workspace, target, cx);
            let pending = last_pending(history, target);
            let active = !plan.steps.is_empty()
                || plan
                    .jobs
                    .iter()
                    .any(|job| matches!(job, Job::Agent { .. } | Job::Process { .. }));
            let target = target.clone();
            let roster = pending
                .as_ref()
                .map_or(plan.jobs.as_slice(), |record| record.jobs.as_slice());
            let objects: Vec<AnyElement> = roster
                .iter()
                .enumerate()
                .map(|(i, job)| {
                    let detail = pending
                        .as_ref()
                        .and_then(|record| record.results.get(&job.key()));
                    let result = match detail {
                        Some(Outcome::Confirmed(done)) => format!(" · {done}"),
                        Some(Outcome::Failed(why)) => format!(" · {why}"),
                        None => String::new(),
                    };
                    ui::page::labeled(("work.finish.job", i), format!("{}{result}", label(job)))
                        .text_size(text::small())
                        .into_any_element()
                })
                .collect();
            out = out
                .child(
                    ui::page::labeled("work.finish.title", format!("Finish {}", plan.title))
                        .text_size(text::heading()),
                )
                .children(objects)
                .children(plan.steps.iter().map(|step| muted(step.clone(), cx)))
                .when(self.waiting, |out| {
                    out.child(muted("Waiting for the listed work to become idle…", cx))
                })
                .when(!plan.checkouts.is_empty(), |out| {
                    out.child(div().child("Working copies")).children(
                        plan.checkouts.iter().enumerate().map(|(i, detail)| {
                            ui::page::labeled(("work.finish.checkout", i), detail.clone())
                                .text_size(text::small())
                                .text_color(t.muted)
                        }),
                    )
                })
                .when(pending.is_none(), |out| {
                    out.children(self.summary.iter().zip(FIELDS).enumerate().map(
                        |(i, (field, label))| {
                            div().flex().flex_col().gap(space::XS).child(label).child(
                                ui::input(field, cx)
                                    .id(("work.finish.summary", i))
                                    .aria_label(label),
                            )
                        },
                    ))
                });
            footer = Some(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space::SM)
                    .px(space::LG)
                    .py(space::MD)
                    .child(button(
                        "work.finish.back",
                        "Return to work",
                        !self.busy,
                        cx,
                        |_, w, cx| crate::shell::close_overlay(w, cx),
                    ))
                    .children(active.then(|| {
                        button(
                            "work.finish.wait",
                            "Wait for active work",
                            !self.busy && !self.waiting,
                            cx,
                            |p, _, cx| p.wait_for_work(cx),
                        )
                    }))
                    .child(primary(
                        "work.finish.start",
                        if self.busy {
                            "Finishing…"
                        } else if pending.is_some() {
                            "Resume finish"
                        } else if active {
                            "Stop listed work and finish"
                        } else {
                            "Save and finish"
                        },
                        !self.busy,
                        cx,
                        move |sheet, w, cx| {
                            sheet.run(target.clone(), plan.jobs.clone(), pending.clone(), w, cx)
                        },
                    ))
                    .into_any_element(),
            );
        } else {
            out = out.child(
                div()
                    .text_size(text::heading())
                    .child(format!("Work history · {}", self.workspace)),
            );
            for record in history.iter().rev() {
                let outcome = if record.completed.is_some() {
                    if record.stopped_work {
                        "Finished after stopping active work"
                    } else {
                        "Finished"
                    }
                } else {
                    "Partial result"
                };
                let target = record.target.clone();
                let detail = div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .p(space::MD)
                    .bg(t.header_bg)
                    .child(format!(
                        "{outcome} · {}",
                        crate::util::age(crate::util::now() - record.at)
                    ))
                    .children(
                        [
                            ("Goal", &record.summary.goal),
                            ("Result", &record.summary.outcome),
                            ("Checks", &record.summary.checks),
                            ("Remaining", &record.summary.remaining),
                        ]
                        .into_iter()
                        .map(|(label, text)| {
                            muted(
                                format!(
                                    "{label} · {}",
                                    if text.is_empty() {
                                        "Unknown"
                                    } else {
                                        text.as_str()
                                    }
                                ),
                                cx,
                            )
                        }),
                    )
                    .children(record.jobs.iter().enumerate().map(|(i, job)| {
                        let result = match record.results.get(&job.key()) {
                            Some(Outcome::Confirmed(result)) => result.as_str(),
                            Some(Outcome::Failed(result)) => result.as_str(),
                            None => "Pending",
                        };
                        ui::page::labeled(
                            format!("work.history.job.{}.{i}", record.id),
                            format!("{} · {result}", label(job)),
                        )
                        .text_size(text::small())
                    }))
                    .when(record.completed.is_none(), |d| {
                        d.child(button(
                            format!("work.history.resume.{}", record.id),
                            "Resume",
                            !self.busy,
                            cx,
                            move |sheet, _, cx| {
                                sheet.target = Some(target.clone());
                                cx.notify();
                            },
                        ))
                    })
                    .children(record.jobs.iter().filter_map(|job| {
                        let Job::Archive { session, name } = job else {
                            return None;
                        };
                        let session = session.clone();
                        Some(
                            ui::quiet_button_capped(
                                format!("work.history.archive.{session}"),
                                format!("Open {name} in archive"),
                                ui::theme::control::modal_button_max(),
                                cx,
                            )
                            .self_start()
                            .test_support()
                            .on_hint_click(cx.listener(
                                move |sheet, _, window, cx| {
                                    if Workspace::get(cx).scope().id() == sheet.scope.id() {
                                        crate::shell::close_overlay(window, cx);
                                        super::archive::open_session(&session, window, cx);
                                    }
                                },
                            )),
                        )
                    }));
                out = out.child(detail);
            }
            if history.is_empty() {
                out = out.child(muted("No finished work recorded.", cx));
            }
        }
        ui::pinned(out, footer, cx)
            .id("work.finish.sheet")
            .test_support()
    }
}
