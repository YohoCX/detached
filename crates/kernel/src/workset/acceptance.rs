use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use detached_core::adapters::{self, PROVIDERS};
use detached_core::backend::{Kind, Spec};
use detached_core::chat_settings::Preset;
use detached_core::error::{Error, Result};
use detached_core::processes::gate;
use detached_core::sessions::acceptance::draft::{self, Staged};
use detached_core::sessions::acceptance::{self, Action, Outcome, Row, Selection};
use detached_core::sessions::{Job, Workset, chat_owner};
use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};

use crate::activity::{Activity, Level, Notice};
use crate::calls::{Scope, ScopeId};
use crate::resource::{self, On, Policy, Resource};
use crate::workspace::Workspace;
use crate::{blocking, invalidate, session};

fn preview_key(set: &Workset) -> String {
    format!("acceptance\0{}\0{:?}", set.id, set.members)
}

/// A complete preview for these members, kept through reloads, none during acceptance operations.
pub fn loaded_preview<'a>(cx: &'a App, set: &Workset) -> Option<&'a [Row]> {
    let scope = Workspace::get(cx).scope();
    let running = cx
        .try_global::<Runs>()
        .and_then(|runs| runs.0.get(&(scope.id().clone(), set.id.clone())))
        .is_some_and(|run| run.read(cx).running);
    if running || !scope.is_connected() {
        return None;
    }
    let resource = resource::find_named::<Vec<Row>>(cx, scope.id(), &preview_key(set))?;
    let preview = resource.read(cx);
    let rows = preview.value.as_deref()?;
    (preview.error.is_none()
        && rows.len() == set.members.len()
        && rows
            .iter()
            .zip(&set.members)
            .all(|(r, m)| r.repo == m.repo && r.checkout == m.path))
    .then_some(rows)
}

pub fn preview(cx: &mut App, scope: Scope, set: &Workset) -> Entity<Resource<Vec<Row>>> {
    let on = set
        .members
        .iter()
        .flat_map(|m| [&m.repo, &m.path])
        .flat_map(|p| {
            [
                On::Status,
                On::Head,
                On::Refs,
                On::Fetched,
                On::MrRemote,
                On::ProcessDefinitions,
            ]
            .map(|on| on(p.clone()))
        })
        .collect();
    let fresh_for = (!scope.id().is_local()).then_some(Duration::from_secs(30));
    let id = set.id.clone();
    resource::named_for_view(
        cx,
        scope,
        preview_key(set),
        Policy {
            fresh_for,
            poll: None,
        },
        on,
        move |scope, cx| scope.preview_acceptance(cx, id.clone()),
    )
}

#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Run {
    pub running: bool,
    /// Checkouts whose repository check is running in this acceptance op.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checking: Vec<String>,
    pub results: Vec<(Selection, Action, Outcome)>,
    #[serde(default)]
    pub drafts: HashMap<String, Draft>,
    /// The messages that are written again, for when no new one comes.
    #[serde(skip)]
    replaced: HashMap<String, draft::Message>,
    /// How many have ended; an older machine does not count them.
    #[serde(default)]
    pub ended: u64,
}

impl Run {
    fn put_back(&mut self, checkout: &str) {
        match self.replaced.remove(checkout) {
            Some(was) => _ = self.drafts.insert(checkout.into(), Draft::Ready(was)),
            None => _ = self.drafts.remove(checkout),
        }
    }
}

fn applies(sel: &Selection, action: &Action, row: &Row) -> bool {
    match action {
        Action::Check => {
            matches!(row.gate, Ok(gate::Status::Needed))
                && row.commit.as_ref().is_ok_and(|c| c.sha == sel.commit.sha)
        }
        Action::Merge => row.can_merge() && row.selection().as_ref() == Some(sel),
        Action::Rebase => row.can_rebase() && row.selection().as_ref() == Some(sel),
        Action::Push | Action::Publish { .. } => false,
    }
}

impl Run {
    pub fn is_checking(&self, checkout: &str) -> bool {
        self.running && self.checking.iter().any(|c| c == checkout)
    }

    /// Last failed `Action::Check` error for `row`, if it still applies.
    pub fn check_failure(&self, row: &Row) -> Option<&str> {
        self.results.iter().rev().find_map(|(sel, action, out)| {
            let Outcome::Failed(why) = out else {
                return None;
            };
            (matches!(action, Action::Check)
                && sel.checkout == row.checkout
                && applies(sel, action, row))
            .then_some(why.as_str())
        })
    }

    /// Last failure in `results` that still applies to the current preview `rows`.
    pub fn failure(&self, rows: Option<&[Row]>) -> Option<&str> {
        let rows = rows?;
        self.results.iter().rev().find_map(|(sel, action, out)| {
            let Outcome::Failed(why) = out else {
                return None;
            };
            let row = rows.iter().find(|r| r.checkout == sel.checkout)?;
            applies(sel, action, row).then_some(why.as_str())
        })
    }

    fn record(&mut self, row: Selection, action: Action, outcome: Outcome) {
        let ok = !matches!(
            outcome,
            Outcome::Failed(_)
                | Outcome::Checked { passed: false, .. }
                | Outcome::Published(Err(_))
        );
        self.results.retain(|(old, kind, prev)| {
            old.checkout != row.checkout
                || (std::mem::discriminant(kind) != std::mem::discriminant(&action)
                    && old.commit.sha == row.commit.sha
                    && !(ok && matches!(prev, Outcome::Failed(_))))
        });
        self.results.push((row, action, outcome));
    }
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Draft {
    Running(u64),
    Ready(draft::Message),
}

#[derive(Default)]
pub(crate) struct Runs(HashMap<(ScopeId, String), Entity<Run>>);

impl Global for Runs {}

pub fn observe_all<T: 'static>(
    cx: &mut Context<T>,
    mut on_change: impl FnMut(&mut T, &mut Context<T>) + 'static,
) -> Subscription {
    cx.observe_global::<Runs>(move |this, cx| on_change(this, cx))
}

pub fn run(cx: &mut App, scope: &ScopeId, id: &str) -> Entity<Run> {
    let key = (scope.clone(), id.to_owned());
    if let Some(run) = cx.try_global::<Runs>().and_then(|runs| runs.0.get(&key)) {
        return run.clone();
    }
    let run = cx.new(|_| Run::default());
    cx.default_global::<Runs>().0.insert(key, run.clone());
    run
}

/// The run of session `id`, if one was ever started or watched.
pub fn peek<'a>(cx: &'a App, scope: &ScopeId, id: &str) -> Option<&'a Run> {
    let runs = cx.try_global::<Runs>()?;
    let run = runs.0.get(&(scope.clone(), id.to_owned()))?;
    Some(run.read(cx))
}

pub(crate) type Snapshot = BTreeMap<String, Run>;

pub(crate) fn capture(scope: &ScopeId, cx: &App) -> Snapshot {
    cx.try_global::<Runs>()
        .into_iter()
        .flat_map(|runs| &runs.0)
        .filter(|((id, _), _)| id == scope)
        .map(|((_, id), run)| (id.clone(), run.read(cx).clone()))
        .collect()
}

pub(crate) fn project(scope: &ScopeId, mut snapshot: Snapshot, cx: &mut App) {
    for id in capture(scope, cx).into_keys() {
        snapshot.entry(id).or_default();
    }
    let mut changed = false;
    for (id, state) in snapshot {
        run(cx, scope, &id).update(cx, |run, cx| {
            if *run != state {
                *run = state;
                changed = true;
                cx.notify();
            }
        });
    }
    if changed {
        cx.global_mut::<Runs>();
    }
}

pub(crate) fn start_draft(
    cx: &mut App,
    scope: ScopeId,
    id: String,
    selection: Selection,
    staged: Staged,
) -> Task<Result<()>> {
    let run = run(cx, &scope, &id);
    let checkout = selection.checkout;
    if matches!(run.read(cx).drafts.get(&checkout), Some(Draft::Running(_))) {
        return Task::ready(Err(Error::Other(
            "A draft is already running for this checkout.".into(),
        )));
    }
    let core = crate::core(cx).clone();
    let op = core.ops.id();
    run.update(cx, |r, cx| {
        let was = r.drafts.insert(checkout.clone(), Draft::Running(op));
        if let Some(Draft::Ready(message)) = was {
            r.replaced.insert(checkout.clone(), message);
        }
        cx.notify();
    });
    cx.global_mut::<Runs>();
    let workspace = scope.workspace;
    let path = checkout.clone();
    let done = blocking::run(cx, move || {
        core.op(op, |cancel| {
            let settings = core.get_settings();
            let agents: adapters::Config = settings.block(adapters::BLOCK).unwrap_or_default();
            let preset = Preset::read(&settings);
            let providers = || PROVIDERS.into_iter().filter(|p| agents.shows(p));
            let provider = providers()
                .find(|p| p.id == preset.provider)
                .or_else(|| providers().next())
                .ok_or_else(|| Error::Other("Enable an agent to draft commit messages.".into()))?;
            let mut spec = Spec::new(provider, "", Kind::Draft);
            if let Some(choices) = preset.providers.get(provider.id) {
                spec.model.clone_from(&choices.model);
                spec.effort.clone_from(&choices.effort);
                spec.validate_choices = true;
            }
            let job = Job {
                ws: &workspace,
                id: &id,
                repo: &selection.repo,
                cancel,
                progress: &|_| {},
            };
            draft::generate(
                &core,
                job,
                &path,
                staged,
                session::backend_for(&core, provider),
                spec,
            )
        })
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = done.await;
            cx.update(|cx| {
                let result = run.update(cx, |r, cx| {
                    if !matches!(r.drafts.get(&checkout), Some(Draft::Running(id)) if *id == op) {
                        return Ok(());
                    }
                    match result {
                        Ok(message) => {
                            r.replaced.remove(&checkout);
                            r.drafts.insert(checkout, Draft::Ready(message));
                        }
                        Err(error) => {
                            r.put_back(&checkout);
                            cx.notify();
                            return Err(error);
                        }
                    }
                    cx.notify();
                    Ok(())
                });
                cx.global_mut::<Runs>();
                crate::usage::recorded(cx);
                result
            })
        },
    )
}

pub(crate) fn cancel_draft(cx: &mut App, scope: &ScopeId, id: &str, checkout: &str, op: u64) {
    run(cx, scope, id).update(cx, |r, cx| {
        if matches!(r.drafts.get(checkout), Some(Draft::Running(current)) if *current == op) {
            Activity::cancel_op(op, cx);
            r.put_back(checkout);
            cx.notify();
        }
    });
    cx.global_mut::<Runs>();
}

fn busy(cx: &App, workspace: &str, id: &str, rows: &[Selection]) -> bool {
    session::all(cx).any(|session| {
        let s = session.read(cx);
        !s.is_mirror()
            && (matches!(s.state, session::State::Starting | session::State::Running)
                || !s.tasks.is_empty())
            && (chat_owner(crate::core(cx), &s.spec.repo) == Some((workspace, id))
                || rows
                    .iter()
                    .any(|r| s.spec.repo == r.checkout || s.spec.extra_dirs.contains(&r.checkout)))
    })
}

fn held(cx: &App, ws: &str, id: &str, rows: &[Selection], action: &Action) -> Option<String> {
    if busy(cx, ws, id, rows) {
        return Some("Wait for the mission's agents to finish.".into());
    }
    // A rebase under a task would have it bring the old commits in again.
    let task = session::plan::at_work(cx, id, None).filter(|_| matches!(action, Action::Rebase))?;
    Some(format!(
        "A worker is on the task \"{task}\". Let it end first."
    ))
}

pub(crate) fn start(
    cx: &mut App,
    scope: ScopeId,
    id: String,
    rows: Vec<Selection>,
    action: Action,
) -> Task<Result<()>> {
    let workspace = scope.workspace.clone();
    let unique = rows.iter().map(|row| &row.repo).collect::<BTreeSet<_>>();
    if rows.is_empty() || unique.len() != rows.len() {
        return Task::ready(Err(Error::Other(
            "Select each repository to review once.".into(),
        )));
    }
    let run = run(cx, &scope, &id);
    if run.read(cx).running {
        return Task::ready(Err(Error::Other("The last step still runs.".into())));
    }
    if let Some(why) = held(cx, &workspace, &id, &rows, &action) {
        return Task::ready(Err(Error::Other(why)));
    }
    run.update(cx, |r, cx| {
        r.running = true;
        r.checking = match action {
            Action::Check => rows.iter().map(|row| row.checkout.clone()).collect(),
            _ => vec![],
        };
        cx.notify();
    });
    cx.global_mut::<Runs>();
    let (label, failed) = match action {
        Action::Check => ("Run check", Some("Could not run the check of")),
        Action::Merge => ("Merge", Some("Could not merge")),
        Action::Rebase => ("Rebase and merge", Some("Could not rebase and merge")),
        // The form that opens them says what went wrong.
        Action::Publish { .. } => ("Open merge requests", None),
        Action::Push => ("Push", Some("Could not push")),
    };
    let checkout = rows[0].checkout.clone();
    let done = Activity::global(cx).update(cx, |a, cx| {
        a.run_op_in(
            scope.clone(),
            &checkout,
            label,
            move |core, op, progress| {
                core.op(op, |cancel| {
                    rows.into_iter()
                        .map(|row| {
                            progress(&row.checkout);
                            let job = Job {
                                ws: &workspace,
                                id: &id,
                                repo: &row.repo,
                                cancel,
                                progress,
                            };
                            let outcome = match acceptance::apply_row(core, job, &row, &action) {
                                Ok(out) => Some(out),
                                Err(Error::Cancelled) => None,
                                Err(e) => Some(Outcome::Failed(e.to_string())),
                            };
                            (row, action.clone(), outcome)
                        })
                        .collect::<Vec<_>>()
                })
            },
            cx,
        )
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let results = done.await;
            cx.update(|cx| {
                for (row, action, outcome) in &results {
                    after_row(cx, &scope, failed, row, action, outcome.as_ref());
                }
                run.update(cx, |r, cx| {
                    for (row, action, outcome) in results {
                        if let Some(outcome) = outcome {
                            r.record(row, action, outcome);
                        }
                    }
                    r.running = false;
                    r.checking.clear();
                    r.ended += 1;
                    cx.notify();
                });
                cx.global_mut::<Runs>();
            });
            Ok(())
        },
    )
}

fn after_row(
    cx: &mut App,
    scope: &ScopeId,
    failed: Option<&str>,
    row: &Selection,
    action: &Action,
    outcome: Option<&Outcome>,
) {
    invalidate::status_in(cx, scope, &row.checkout).detach();
    if matches!(action, Action::Check) {
        invalidate::checked(cx, scope, &row.checkout);
    }
    if matches!(action, Action::Merge | Action::Rebase | Action::Push) {
        invalidate::status_in(cx, scope, &row.repo).detach();
        if let Some(target) = row.target_checkout().filter(|p| *p != row.repo.as_str()) {
            invalidate::status_in(cx, scope, target).detach();
        }
    }
    if let Some(Outcome::Published(Ok(mr))) = outcome {
        crate::hooks::mr_opened(&scope.workspace, &row.checkout, mr, cx);
    }
    if matches!(outcome, Some(Outcome::Published(_) | Outcome::Pushed)) {
        invalidate::forge(cx, scope, &row.checkout, On::Mrs);
    }
    if matches!(outcome, Some(Outcome::Pushed)) {
        invalidate::forge(cx, scope, &row.checkout, On::Pipelines);
    }
    if let (Some(failed), Some(Outcome::Failed(e))) = (failed, outcome) {
        let name = Workspace::get(cx).name_of_in(scope, &row.repo);
        let title = format!("{failed} {name}");
        Activity::global(cx).update(cx, |a, cx| {
            a.notify_with_details(
                Notice {
                    level: Level::Error,
                    title,
                    body: Some(detached_core::git::error_summary(e)),
                    ..Notice::default()
                },
                Some(e.clone()),
                cx,
            )
        });
    }
}

#[cfg(test)]
mod tests;
