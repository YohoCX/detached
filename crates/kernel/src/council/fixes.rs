//! A Fix as it runs: its branch and managed worktree made off the main thread, its session in
//! orchestrator mode, and its re-check once its turn ends with commits.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use detached_core::backend::{Kind, Spec};
use detached_core::council::fix;
use detached_core::council::record::{self, Event, State};
use detached_core::council::run::{self, Preview, Start};
use detached_core::error::{Error, Result};
use detached_core::state::{AppState, Cancel};
use futures::channel::oneshot;
use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use serde::{Deserialize, Serialize};

use super::live;
use crate::activity::Activity;
use crate::blocking;
use crate::calls::{FindingRef, FixAction, ScopeId};
use crate::chat;
use crate::host::Identity;
use crate::session::{self, Item, Seat, Session, Told};
use crate::workspace::Workspace;

type Progress<'a> = &'a (dyn Fn(&str) + Sync);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Phase {
    Making,
    Working,
    /// Its re-check runs.
    Checking,
    Ended(String),
    Failed(String),
}

impl Phase {
    pub fn active(&self) -> bool {
        matches!(self, Self::Making | Self::Working | Self::Checking)
    }
}

pub struct Fix {
    pub repo: String,
    pub task: String,
    pub run: String,
    pub finding: String,
    pub phase: Phase,
    pub session: Option<Entity<Session>>,
    /// The role that raised the finding, seated in the re-check.
    role: String,
    base: String,
    branch: String,
    pub(super) scope: ScopeId,
    exit: Option<oneshot::Receiver<()>>,
    _watch: Option<Subscription>,
    tasks: Vec<Task<()>>,
}

#[derive(Default)]
pub(crate) struct Fixes {
    runs: Vec<Entity<Fix>>,
    busy: HashSet<FindingRef>,
}

impl Global for Fixes {}

/// Those of every workspace, here and on hosts.
pub(crate) fn everywhere(cx: &App) -> impl Iterator<Item = &Entity<Fix>> {
    cx.try_global::<Fixes>().into_iter().flat_map(|f| &f.runs)
}

pub fn all(cx: &App) -> impl Iterator<Item = Entity<Fix>> + '_ {
    everywhere(cx)
        .filter(|f| {
            let active = Workspace::get(cx).scope().id();
            let scope = &f.read(cx).scope;
            scope == active || (scope.is_local() && active.is_local())
        })
        .cloned()
}

pub fn all_in<'a>(scope: &'a ScopeId, cx: &'a App) -> impl Iterator<Item = Entity<Fix>> + 'a {
    cx.try_global::<Fixes>()
        .into_iter()
        .flat_map(|f| &f.runs)
        .filter(move |f| &f.read(cx).scope == scope)
        .cloned()
}

pub fn observe_runs<V: 'static>(cx: &mut Context<V>) -> Subscription {
    cx.observe_global::<Fixes>(|_, cx| cx.notify())
}

pub fn observe_all<V: 'static>(
    cx: &mut Context<V>,
    mut on_change: impl FnMut(&mut V, &mut Context<V>) + 'static,
) -> Subscription {
    cx.observe_global::<Fixes>(move |this, cx| on_change(this, cx))
}

pub fn find(cx: &App, ids: [&str; 4]) -> Option<Entity<Fix>> {
    find_in(Workspace::get(cx).scope().id(), &FindingRef::from(ids), cx)
}

pub fn find_in(scope: &ScopeId, id: &FindingRef, cx: &App) -> Option<Entity<Fix>> {
    cx.try_global::<Fixes>()?
        .runs
        .iter()
        .find(|f| {
            let f = f.read(cx);
            f.scope == *scope && f.matches(id)
        })
        .cloned()
}

pub(crate) fn busy(id: &FindingRef, cx: &App) -> bool {
    cx.try_global::<Fixes>().is_some_and(|fixes| {
        fixes.busy.contains(id)
            || fixes.runs.iter().any(|f| {
                let f = f.read(cx);
                f.scope.is_local() && f.matches(id) && f.phase.active()
            })
    })
}

pub(crate) fn sessions<'a>(
    scope: &'a ScopeId,
    cx: &'a App,
) -> impl Iterator<Item = &'a Entity<Session>> {
    cx.try_global::<Fixes>()
        .into_iter()
        .flat_map(|fixes| &fixes.runs)
        .map(|f| f.read(cx))
        .filter(move |f| f.scope == *scope)
        .filter_map(|f| f.session.as_ref())
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct View {
    id: FindingRef,
    phase: Phase,
    session: Option<session::Snapshot>,
}

pub(crate) type Snapshot = Vec<View>;

pub(crate) fn capture(
    scope: &ScopeId,
    transcripts: &mut session::Transcripts,
    cx: &App,
) -> Snapshot {
    cx.try_global::<Fixes>()
        .into_iter()
        .flat_map(|fixes| &fixes.runs)
        .map(|f| f.read(cx))
        .filter(|f| f.scope == *scope)
        .map(|f| View {
            id: [f.repo.as_str(), &f.task, &f.run, &f.finding].into(),
            phase: f.phase.clone(),
            session: f
                .session
                .as_ref()
                .map(|s| transcripts.capture("fix", s.read(cx), cx)),
        })
        .collect()
}

pub(crate) fn project(scope: &ScopeId, snapshot: Snapshot, cx: &mut App) -> Result<()> {
    let old = cx
        .try_global::<Fixes>()
        .into_iter()
        .flat_map(|fixes| &fixes.runs)
        .filter(|f| f.read(cx).scope == *scope)
        .cloned()
        .collect::<Vec<_>>();
    let told = |runs: &[Entity<Fix>], cx: &App| -> Vec<_> {
        let summary = |f: &Fix| f.session.as_ref().map(|s| s.read(cx).summary());
        let runs = runs.iter().map(|run| (run, run.read(cx)));
        runs.map(|(run, f)| (run.entity_id(), f.phase.clone(), summary(f)))
            .collect()
    };
    let before = told(&old, cx);
    let mut runs = Vec::new();
    for View { id, phase, session } in snapshot {
        let existing = old.iter().find(|f| f.read(cx).matches(&id));
        let prior = existing.and_then(|f| f.read(cx).session.clone());
        let session = session
            .map(|s| s.project(scope, prior.as_ref(), cx))
            .transpose()?;
        let f = existing
            .cloned()
            .unwrap_or_else(|| cx.new(|_| Fix::new(scope.clone(), id, phase.clone())));
        f.update(cx, |f, cx| {
            if f.phase != phase || f.session != session {
                f.phase = phase;
                f.session = session;
                cx.notify();
            }
        });
        runs.push(f);
    }
    if told(&runs, cx) == before {
        return Ok(());
    }
    let fixes = cx.default_global::<Fixes>();
    fixes.runs.retain(|f| !old.contains(f));
    fixes.runs.extend(runs);
    Ok(())
}

fn load(core: &AppState, id: &FindingRef) -> Result<State> {
    let dir = run::dir(core, Path::new(&id.repo), &id.task, &id.run)?;
    Ok(State::replay(&record::read(&dir)?))
}

pub(crate) fn preview_in(
    scope: ScopeId,
    id: FindingRef,
    cx: &mut App,
) -> Task<Result<(Preview, String)>> {
    let repo = id.repo.clone();
    Activity::global(cx).update(cx, |a, cx| {
        a.run_op_in(
            scope,
            &repo,
            "Preview Fix",
            move |core, op, _| {
                core.op(op, |cancel| {
                    let s = load(core, &id)?;
                    let (subject, finding) = subject_and_finding(&s, &id)?;
                    fix::preview(core, subject, &finding, &subject.head_sha, cancel)
                })
            },
            cx,
        )
    })
}

fn subject_and_finding<'a>(
    s: &'a State,
    id: &FindingRef,
) -> Result<(&'a record::Subject, detached_core::host::Finding)> {
    s.started
        .as_ref()
        .filter(|s| s.subject.repo == id.repo)
        .zip(s.found(&id.finding).filter(|f| record::verified(f)))
        .map(|(s, f)| {
            let body = f.told();
            (
                &s.subject,
                detached_core::host::Finding {
                    body,
                    ..f.finding.clone()
                },
            )
        })
        .ok_or_else(|| Error::Other("The verified finding is unavailable".into()))
}

fn start(
    scope: ScopeId,
    id: FindingRef,
    pv: Preview,
    brief: String,
    role: String,
    cx: &mut App,
) -> Task<Result<()>> {
    let repo = id.repo.clone();
    let f = owner(&scope, &id, Phase::Making, cx);
    f.update(cx, |f, cx| {
        f.phase = Phase::Making;
        f.base = pv.subject.head_sha.clone();
        f.role = role;
        cx.notify();
    });
    let made = Activity::global(cx).update(cx, |a, cx| {
        a.run_op_in(
            scope.clone(),
            &repo,
            "Make the Fix's worktree",
            move |core, op, progress| {
                core.op(op, |c| {
                    fix::make(core, &pv, [&id.run, &id.finding], c, progress)
                })
            },
            cx,
        )
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = async {
                let m = made.await?;
                let recorded = f.update(cx, |f, cx| {
                    let e = Event::Fix {
                        finding: f.finding.clone(),
                        branch: m.branch.clone(),
                        tree: m.tree.display().to_string(),
                        base: f.base.clone(),
                    };
                    live::append_in(&scope, f.ids(), cx, move |_, _| Ok(e))
                });
                if let Err(error) = recorded.await {
                    let core = cx.update(|cx| crate::core(cx).clone());
                    let cleanup = cx
                        .update(|cx| {
                            blocking::run(cx, move || {
                                fix::abandon(
                                    &core,
                                    [Path::new(&repo), &m.tree],
                                    &m.branch,
                                    &Cancel::default(),
                                    &|_| {},
                                )
                            })
                        })
                        .await;
                    return match cleanup {
                        Ok(()) => Err(error),
                        Err(cleanup) => {
                            Err(Error::Other(format!("{error}. Discard failed: {cleanup}")))
                        }
                    };
                }
                f.update(cx, |f, cx| f.made(m, brief, cx));
                Ok::<_, Error>(())
            }
            .await;
            cx.update(crate::invalidate::rescan);
            if let Err(e) = &result {
                f.update(cx, |f, cx| f.failed(e.to_string(), cx));
            }
            result
        },
    )
}

fn owner(scope: &ScopeId, id: &FindingRef, phase: Phase, cx: &mut App) -> Entity<Fix> {
    if let Some(f) = find_in(scope, id, cx) {
        return f;
    }
    let f = cx.new(|_| Fix::new(scope.clone(), id.clone(), phase));
    cx.default_global::<Fixes>().runs.push(f.clone());
    let repo = id.repo.clone();
    cx.observe(&f, move |_, cx| {
        cx.global_mut::<Fixes>();
        crate::waiting::fix_changed(cx, &repo);
    })
    .detach();
    f
}

impl Fix {
    fn new(scope: ScopeId, id: FindingRef, phase: Phase) -> Self {
        Self {
            repo: id.repo,
            task: id.task,
            run: id.run,
            finding: id.finding,
            phase,
            scope,
            session: None,
            exit: None,
            role: String::new(),
            base: String::new(),
            branch: String::new(),
            _watch: None,
            tasks: vec![],
        }
    }

    fn matches(&self, id: &FindingRef) -> bool {
        self.repo == id.repo
            && self.task == id.task
            && self.run == id.run
            && self.finding == id.finding
    }

    fn ids(&self) -> [&str; 3] {
        [&self.repo, &self.task, &self.run]
    }

    fn made(&mut self, m: fix::Made, brief: String, cx: &mut Context<Self>) {
        self.branch = m.branch.clone();
        let Some(provider) = chat::default_provider_in(&self.scope, cx) else {
            return self.failed("Turn an agent on in Installed agents".into(), cx);
        };
        let tree = m.tree.display().to_string();
        let mut spec = Spec::new(provider, &tree, Kind::Chat);
        spec.mode = detached_core::backend::Mode::Full.as_str().into();
        let seat = Seat {
            who: Identity::fix(),
            accept: Some(self.repo.clone()),
        };
        let (guard, exit) = oneshot::channel();
        spec.exit_guard = Some(Arc::new(guard));
        self.exit = Some(exit);
        let s = Session::open_council(spec, None, seat, &self.scope, cx);
        s.update(cx, |s, cx| s.prompt(brief, cx));
        let mut told = Told::default();
        self._watch = Some(cx.observe(&s, move |f, s, cx| {
            if told.news(s.read(cx)) {
                cx.global_mut::<Fixes>();
            }
            f.watch(s, cx)
        }));
        (self.session, self.phase) = (Some(s), Phase::Working);
        cx.notify();
    }

    fn failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.close(cx);
        self.phase = Phase::Failed(why);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self._watch = None;
        if let Some(s) = self.session.take() {
            s.update(cx, |s, cx| s.end(cx));
        }
    }

    fn recheck(&mut self, cx: &mut Context<Self>) -> Task<Result<()>> {
        let start = Start {
            repo: self.repo.clone(),
            branch: self.branch.clone(),
            base: self.base.clone(),
            mode: "recheck".into(),
            roles: vec![self.role.clone()],
            ..Start::default()
        };
        let p = live::start_in(self.scope.clone(), start, cx);
        let event = Event::Recheck {
            finding: self.finding.clone(),
            run: p.read(cx).run.clone(),
        };
        let recorded = live::append_in(&self.scope, self.ids(), cx, move |_, _| Ok(event));
        self.phase = Phase::Checking;
        self._watch = Some(cx.observe(&p, |f, p, cx| {
            let p = p.read(cx);
            if matches!(p.phase, live::Phase::Ended | live::Phase::Failed(_)) {
                f._watch = None;
                f.phase = Phase::Ended("Its re-check ended".into());
                cx.notify();
            }
        }));
        cx.notify();
        crate::spawn_entity_or(
            cx,
            || Err(crate::app_closed()),
            async move |this, cx| {
                let result = recorded.await;
                if let Err(error) = &result {
                    p.update(cx, |p, cx| p.cancel(cx));
                    this.update(cx, |f, cx| f.failed(error.to_string(), cx))
                        .ok();
                }
                result
            },
        )
    }

    /// Its one turn ended: clean commits go to re-check; a cut-off Fix waits for the person.
    fn watch(&mut self, s: Entity<Session>, cx: &mut Context<Self>) {
        let s = s.read(cx);
        let ended = matches!(s.state, session::State::Ended(_))
            || s.items.iter().any(|i| matches!(i, Item::End { .. }));
        if self.phase != Phase::Working || !ended {
            return;
        }
        let reason = s.end_reason();
        let said = s.items.iter().rev().find_map(|i| match i {
            Item::Text(t) if !t.trim().is_empty() => Some(t.trim().to_owned()),
            _ => None,
        });
        self.close(cx);
        let core = crate::core(cx).clone();
        let (repo, base, branch) = (self.repo.clone(), self.base.clone(), self.branch.clone());
        let exit = self.exit.take();
        self.phase = Phase::Checking;
        cx.notify();
        self.tasks
            .push(crate::spawn_entity(cx, async move |this, cx| {
                if let Some(exit) = exit {
                    _ = exit.await;
                }
                let commits = cx
                    .update(|cx| {
                        blocking::run(cx, move || {
                            fix::commits(&core.env(), Path::new(&repo), &base, &branch)
                        })
                    })
                    .await;
                this.update(cx, |f: &mut Fix, cx| match commits {
                    Ok(c) if !c.is_empty() => match reason {
                        Some(why) => {
                            f.phase = Phase::Failed(format!("cut off: {why}"));
                            super::refresh_in(cx, &f.scope, &f.repo);
                            cx.notify();
                        }
                        None => f.recheck(cx).detach(),
                    },
                    Ok(_) => {
                        f.phase = match reason {
                            Some(why) => Phase::Failed(format!("cut off: {why}")),
                            None => {
                                Phase::Ended(said.unwrap_or_else(|| "It made no commits".into()))
                            }
                        };
                        super::refresh_in(cx, &f.scope, &f.repo);
                        cx.notify();
                    }
                    Err(e) => f.failed(e.to_string(), cx),
                })
                .ok();
            }));
    }
}

pub(crate) fn action(
    scope: ScopeId,
    id: FindingRef,
    action: FixAction,
    cx: &mut App,
) -> Task<Result<()>> {
    let active = cx
        .try_global::<Fixes>()
        .into_iter()
        .flat_map(|fixes| &fixes.runs)
        .find(|f| {
            let f = f.read(cx);
            f.scope.is_local() && f.matches(&id) && f.phase.active()
        })
        .cloned();
    let may_discard = matches!(action, FixAction::Discard { .. })
        && active
            .as_ref()
            .is_some_and(|f| f.read(cx).phase == Phase::Working);
    if (active.is_some() && !may_discard) || !cx.default_global::<Fixes>().busy.insert(id.clone()) {
        return Task::ready(Err(Error::Other("The Fix is already working".into())));
    }
    crate::waiting::fix_changed(cx, &id.repo);
    let core = crate::core(cx).clone();
    let read = blocking::run(cx, {
        let id = id.clone();
        move || load(&core, &id)
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = async {
                let s = read.await?;
                let (subject, _) = subject_and_finding(&s, &id)?;
                let kept = s.fixes.get(&id.finding).filter(|f| !f.discarded);
                let done = match action {
                    FixAction::Start { mut preview, brief } if kept.is_none() => {
                        if preview.subject.repo != subject.repo {
                            return Err(stale());
                        }
                        preview.subject = record::Subject {
                            head_sha: preview.subject.head_sha,
                            ..subject.clone()
                        };
                        let role = s.role_of(&id.finding);
                        cx.update(|cx| start(scope.clone(), id.clone(), *preview, brief, role, cx))
                    }
                    FixAction::Trust => cx.update(|cx| {
                        let core = crate::core(cx).clone();
                        let repo = id.repo.clone();
                        blocking::run(cx, move || {
                            detached_core::council::marks::mark_repo(&core, &repo)
                        })
                    }),
                    FixAction::Merge {
                        branch,
                        head,
                        force,
                    } if kept.is_some_and(|f| f.branch == branch && !f.merged) => {
                        let subject = subject.clone();
                        let [_, task, run] = id.ids().map(str::to_owned);
                        let finding = id.finding.clone();
                        cx.update(|cx| {
                            change(&scope, &id, "Merge the Fix", cx, move |core, cancel, _| {
                                if !force
                                    && fix::checked_at(
                                        core,
                                        Path::new(&subject.repo),
                                        [&task, &run, &finding],
                                        &head,
                                    ) != Some(true)
                                {
                                    return Err(Error::Other(
                                        "The Fix has not passed its re-check at this commit".into(),
                                    ));
                                }
                                detached_core::git::worktree::cancelled(cancel)?;
                                fix::merge_reviewed(core, &subject, &branch, &head)?;
                                Ok(Event::FixMerged { finding })
                            })
                        })
                    }
                    FixAction::Discard { branch } => {
                        let f = kept.filter(|f| f.branch == branch).ok_or_else(stale)?;
                        if let Some(active) = active {
                            let exit = active.update(cx, |f, cx| {
                                if f.phase == Phase::Checking {
                                    return Err(Error::Other("The Fix is already working".into()));
                                }
                                f.close(cx);
                                f.phase = Phase::Ended("Stopped".into());
                                cx.notify();
                                Ok(f.exit.take())
                            })?;
                            if let Some(exit) = exit {
                                _ = exit.await;
                            }
                        }
                        let (repo, tree, finding) =
                            (id.repo.clone(), f.tree.clone(), id.finding.clone());
                        let done = cx.update(|cx| {
                            change(
                                &scope,
                                &id,
                                "Discard the Fix",
                                cx,
                                move |core, cancel, progress| {
                                    fix::discard_reviewed(
                                        core,
                                        [Path::new(&repo), Path::new(&tree)],
                                        &branch,
                                        cancel,
                                        progress,
                                    )?;
                                    Ok(Event::FixDiscarded { finding })
                                },
                            )
                        });
                        let result = done.await;
                        cx.update(crate::invalidate::rescan);
                        return result;
                    }
                    FixAction::Recheck { branch } => {
                        let f = kept
                            .filter(|f| f.branch == branch && !f.merged)
                            .ok_or_else(stale)?;
                        cx.update(|cx| {
                            owner(&scope, &id, Phase::Checking, cx).update(cx, |this, cx| {
                                this.branch = branch;
                                this.base.clone_from(&f.base);
                                this.role = s.role_of(&id.finding);
                                this.recheck(cx)
                            })
                        })
                    }
                    _ => return Err(stale()),
                };
                done.await
            }
            .await;
            cx.update(|cx| {
                cx.global_mut::<Fixes>().busy.remove(&id);
                if result.is_err() {
                    crate::waiting::fix_changed(cx, &id.repo);
                } else {
                    super::refresh_in(cx, &scope, &id.repo);
                    let places = crate::waiting::Waiting::get(cx).places(&id.repo).to_vec();
                    for (workspace, _) in places {
                        if workspace != scope.workspace {
                            super::refresh_in(cx, &ScopeId::local(workspace), &id.repo);
                        }
                    }
                }
            });
            result
        },
    )
}

fn change(
    scope: &ScopeId,
    id: &FindingRef,
    label: &str,
    cx: &mut App,
    op: impl FnOnce(&AppState, &Cancel, Progress) -> Result<Event> + Send + 'static,
) -> Task<Result<()>> {
    let done = Activity::global(cx).update(cx, |a, cx| {
        a.run_op_in(
            scope.clone(),
            &id.repo,
            label,
            move |core, id, progress| core.op(id, |cancel| op(core, cancel, progress)),
            cx,
        )
    });
    let scope = scope.clone();
    let id = id.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let event = done.await?;
            let recorded =
                cx.update(|cx| live::append_in(&scope, id.ids(), cx, move |_, _| Ok(event)));
            recorded.await
        },
    )
}

fn stale() -> Error {
    Error::Other("The Fix changed. Review it again.".into())
}
