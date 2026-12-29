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
            [On::Status, On::Head, On::Refs, On::Fetched, On::MrRemote].map(|on| on(p.clone()))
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
    pub results: Vec<(Selection, Action, Outcome)>,
    #[serde(default)]
    pub drafts: HashMap<String, Draft>,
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
        r.drafts.insert(checkout.clone(), Draft::Running(op));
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
                            r.drafts.insert(checkout, Draft::Ready(message));
                        }
                        Err(error) => {
                            r.drafts.remove(&checkout);
                            cx.notify();
                            return Err(error);
                        }
                    }
                    cx.notify();
                    Ok(())
                });
                cx.global_mut::<Runs>();
                result
            })
        },
    )
}

pub(crate) fn cancel_draft(cx: &mut App, scope: &ScopeId, id: &str, checkout: &str, op: u64) {
    run(cx, scope, id).update(cx, |r, cx| {
        if matches!(r.drafts.get(checkout), Some(Draft::Running(current)) if *current == op) {
            Activity::cancel_op(op, cx);
            r.drafts.remove(checkout);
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
    if busy(cx, &workspace, &id, &rows) {
        return Task::ready(Err(Error::Other(
            "Wait for the mission's agents to finish.".into(),
        )));
    }
    run.update(cx, |r, cx| {
        r.running = true;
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
    if matches!(outcome, Some(Outcome::Published(_))) {
        invalidate::publish(cx, scope, [On::Mrs(row.checkout.clone())].into());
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
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use detached_core::git::testutil::Sandbox;
    use detached_core::sessions;
    use gpui::TestAppContext;

    use super::*;
    use crate::remote::{LinkState, Remote};
    use crate::resource::Interest;
    use crate::{blocking, wait_until};

    #[gpui::test]
    fn cancelling_a_draft_cancels_only_its_operation(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let (run, core, api, web, cancel) = cx.update(|cx| {
            let scope = Scope::local("workspace".into());
            let run = run(cx, scope.id(), "session");
            let core = crate::core(cx).clone();
            let (api, web) = (core.ops.id(), core.ops.id());
            run.update(cx, |r, _| {
                r.drafts.insert("api".into(), Draft::Running(api));
                r.drafts.insert("web".into(), Draft::Running(web));
            });
            cancel_draft(cx, scope.id(), "session", "api", web);
            assert!(
                matches!(run.read(cx).drafts.get("api"), Some(Draft::Running(id)) if *id == api)
            );
            let cancel = scope.cancel_commit_draft(cx, "session".into(), "api".into(), api);
            (run, core, api, web, cancel)
        });
        cx.foreground_executor().block_test(cancel).unwrap();
        cx.read(|cx| {
            assert!(core.ops.start(api).load(Ordering::SeqCst));
            assert!(!core.ops.start(web).load(Ordering::SeqCst));
            assert!(!run.read(cx).drafts.contains_key("api"));
            assert!(
                matches!(run.read(cx).drafts.get("web"), Some(Draft::Running(id)) if *id == web)
            );
        });
    }

    fn drain_watch(cx: &mut TestAppContext, dir: &std::path::Path) {
        use std::sync::atomic::AtomicUsize;

        let seen = Arc::new(AtomicUsize::new(0));
        let count = seen.clone();
        let hit = move |_: &mut App| _ = count.fetch_add(1, Ordering::SeqCst);
        cx.update(|cx| invalidate::watch_dir(dir, hit, cx));
        wait_until(cx, |cx| {
            invalidate::watching(cx) && seen.load(Ordering::SeqCst) >= 1
        });
        let before = seen.load(Ordering::SeqCst);
        fs::write(dir.join("ready"), "").unwrap();
        crate::wait_watched(cx, |_| seen.load(Ordering::SeqCst) > before);
    }

    #[gpui::test]
    fn the_preview_reloads_on_base_head_and_check_events_and_never_polls(cx: &mut TestAppContext) {
        use detached_core::processes::{self, Agents, Definition, gate};
        use detached_core::state::Cancel;

        let sb = Sandbox::new();
        let sentinel = sb.path("sentinel");
        fs::create_dir_all(&sentinel).unwrap();
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        let repo = sb.clone_pair("api").canonicalize().unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        detached_core::council::marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        let tree = sb.path("api-worktree");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
        );
        sb.commit(&tree, "work", "work", "work");
        let def = Definition {
            name: gate::NAME.into(),
            command: "exit 0".into(),
            agents: Agents::Start,
            ..Default::default()
        };
        processes::save(&sb.state, &tree, &def).unwrap();
        let checkout = tree.display().to_string();
        let set =
            sessions::adopt(&sb.state, &ws, "Topic", std::slice::from_ref(&checkout)).unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| {
            !invalidate::rescanning(cx)
                && Workspace::get(cx).sessions().iter().any(|s| s.id == set.id)
        });
        cx.update(invalidate::watch);
        wait_until(cx, invalidate::watching);
        let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
        let interest = cx.update(|cx| Interest::new(preview(cx, scope.clone(), &set), cx));
        // The settled row's commit, merge and gate.
        let row = |cx: &App| {
            let r = interest.read(cx);
            let row = r.value.as_ref()?.first().filter(|_| !r.loading())?;
            Some(format!("{:?}", (&row.commit, &row.merge, &row.gate)))
        };
        let gate = |cx: &App| {
            let r = interest.read(cx);
            r.value.as_ref()?.first().map(|r| format!("{:?}", r.gate))
        };
        let settled = |cx: &App| {
            !invalidate::rescanning(cx)
                && invalidate::watching(cx)
                && !invalidate::status_loading(cx, &checkout)
                && !invalidate::status_loading(cx, repo.to_str().unwrap())
                && row(cx).is_some()
        };
        wait_until(cx, settled);
        drain_watch(cx, &sentinel);
        wait_until(cx, settled);
        cx.run_until_parked();
        wait_until(cx, settled);
        assert_eq!(cx.read(gate), Some("Ok(Needed)".into()));
        let first = cx.read(row).unwrap();

        let loads = cx.read(|cx| interest.read(cx).loads());
        cx.executor().advance_clock(Duration::from_secs(30));
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| interest.read(cx).loads()),
            loads,
            "no events, no reload"
        );
        cx.update(invalidate::activated);
        wait_until(cx, settled);
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| interest.read(cx).loads()),
            loads,
            "activation without changes does not reload"
        );
        for (minutes, more) in [(1, 0), (10, 2)] {
            cx.update(invalidate::deactivated);
            cx.executor()
                .advance_clock(Duration::from_secs(minutes * 60));
            cx.update(invalidate::activated);
            wait_until(cx, settled);
            cx.run_until_parked();
            wait_until(cx, settled);
            assert_eq!(
                cx.read(|cx| interest.read(cx).loads()),
                loads + more,
                "a long absence alone reloads what is watched, once per repo"
            );
        }

        let git = |dir: &std::path::Path, args: &[&str]| {
            // A CI runner has no git identity.
            let id = ["-c", "user.name=T", "-c", "user.email=t@t"];
            let out = std::process::Command::new("git")
                .current_dir(dir)
                .args(id.iter().chain(args))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&tree, &["commit", "-qm", "more", "--allow-empty"]);
        crate::wait_watched(cx, |cx| row(cx).is_some_and(|r| r != first));
        let moved = cx.read(row).unwrap();

        git(&repo, &["commit", "-qm", "base", "--allow-empty"]);
        crate::wait_watched(cx, |cx| row(cx).is_some_and(|r| r != moved));

        let head = cx.read(|cx| {
            let c = &interest.read(cx).value.as_ref().unwrap()[0].commit;
            c.as_ref()
                .map(|c| (c.branch.clone(), c.sha.clone()))
                .unwrap()
        });
        let core = cx.read(|cx| crate::core(cx).clone());
        let run = cx.update(|cx| {
            let tree = tree.clone();
            blocking::run(cx, move || {
                gate::run_on(&core, &tree, &head.0, &head.1, &Cancel::default())
            })
        });
        assert_eq!(
            cx.foreground_executor().block_test(run).unwrap().exit_code,
            Some(0)
        );
        cx.run_until_parked();
        assert_eq!(cx.read(gate), Some("Ok(Needed)".into()));
        cx.update(|cx| invalidate::checked(cx, scope.id(), &checkout));
        wait_until(cx, |cx| {
            row(cx).is_some() && gate(cx) == Some("Ok(Passed)".into())
        });
    }

    #[gpui::test]
    fn host_review_keeps_partial_results_and_refuses_a_concurrent_batch(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        let repos = ["api", "web"].map(|name| sb.clone_pair(name).canonicalize().unwrap());
        let checkouts = repos.each_ref().map(|repo| {
            sb.state
                .add_folder(Some(ws.clone()), repo.display().to_string())
                .unwrap();
            let name = repo.file_name().unwrap().to_str().unwrap();
            let checkout = sb.path(&format!("{name}-worktree"));
            sb.git(
                repo,
                &[
                    "worktree",
                    "add",
                    "-qb",
                    "topic",
                    checkout.to_str().unwrap(),
                ],
            );
            sb.commit(&checkout, "work", name, "work");
            checkout.display().to_string()
        });
        let set = sessions::adopt(&sb.state, &ws, "Topic", &checkouts).unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| {
            !invalidate::rescanning(cx)
                && Workspace::get(cx).sessions().iter().any(|s| s.id == set.id)
        });
        let mut client = cx.new_app();
        let _local = crate::boot(&mut client);
        let remote = cx.read(|server| {
            client.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx))
        });
        wait_until(&mut client, |cx| {
            remote.read(cx).state() == &LinkState::Online
        });
        let scope = client.read(|cx| remote.read(cx).scope().clone());
        let interest = client.update(|cx| {
            let resource = preview(cx, scope.clone(), &set);
            Interest::new(resource, cx)
        });
        wait_until(&mut client, |cx| {
            interest.loaded(cx).and_then(|r| r.value.as_ref()).is_some()
        });
        let rows: Vec<_> = client.read(|cx| {
            let rows = interest.read(cx).value.as_ref().unwrap();
            assert_eq!(rows.iter().filter(|r| r.can_merge()).count(), 2);
            rows.iter().map(|r| r.selection().unwrap()).collect()
        });
        fs::write(repos[1].join("draft"), "keep").unwrap();
        let lock = cx.read(|cx| crate::core(cx).locks.get(&repos[0]));
        let guard = lock.lock().unwrap();
        let result = client.update(|cx| run(cx, scope.id(), &set.id));
        let submit =
            |cx: &App| scope.accept_session(cx, set.id.clone(), rows.clone(), Action::Merge);
        let pending = client.read(submit);
        wait_until(&mut client, |cx| result.read(cx).running);
        let executor = client.foreground_executor().clone();
        assert!(
            executor
                .block_test(client.read(submit))
                .unwrap_err()
                .to_string()
                .contains("The last step still runs")
        );
        drop(guard);
        executor.block_test(pending).unwrap();
        wait_until(&mut client, |cx| {
            !result.read(cx).running && result.read(cx).results.len() == 2
        });
        let host_result = cx.update(|cx| run(cx, &ScopeId::local(ws), &set.id));
        let results = client.read(|cx| result.read(cx).results.clone());
        assert_eq!(results, cx.read(|cx| host_result.read(cx).results.clone()));
        assert!(matches!(results[0].2, Outcome::Merged));
        assert!(matches!(results[1].2, Outcome::Failed(_)));
        let task = cx.update(|cx| {
            let core = crate::core(cx).clone();
            blocking::run(cx, move || {
                let read = |i: usize, r: &str| {
                    detached_core::api::range_log(&core, repos[i].to_str().unwrap(), r, "HEAD")
                        .unwrap()
                        .len()
                };
                (read(0, "origin/main"), read(1, "origin/main"))
            })
        });
        assert_eq!(cx.foreground_executor().block_test(task), (1, 0));
    }

    #[test]
    fn run_failures_clear_when_state_moves_or_action_succeeds() {
        use detached_core::processes::Unusable;
        use detached_core::sessions::ComparisonBase;
        use detached_core::sessions::acceptance::{Commit, Merge};

        let make = |sha: &str, gate| Row {
            repo: "/r/api".into(),
            checkout: "/wt/api".into(),
            base: ComparisonBase::Selected {
                reference: "main".into(),
                sha: Ok("base".into()),
            },
            commit: Ok(Commit {
                branch: "topic".into(),
                sha: sha.into(),
                ahead: Ok(1),
                clean: true,
            }),
            gate,
            target: Ok("main".into()),
            behind: Some(Ok(0)),
            merge: Ok(Merge::Rebase {
                head: "main1".into(),
                tree: None,
            }),
            staged: Ok(None),
            merged: false,
            loose: false,
        };
        let failed = |s: &str| Outcome::Failed(s.into());
        let mut run = Run::default();
        let row = make("a1", Ok(gate::Status::Passed));
        let sel = row.selection().unwrap();
        run.record(sel.clone(), Action::Rebase, failed("conflict"));
        assert_eq!(run.failure(Some(&[row])), Some("conflict"));
        let failed_on = |run: &Run, sha, gate| run.failure(Some(&[make(sha, gate)])).is_some();
        assert!(!failed_on(&run, "a1", Err(Unusable::NotAccepted)));
        assert!(!failed_on(&run, "a2", Ok(gate::Status::Passed)));
        run.record(sel.clone(), Action::Merge, Outcome::Merged);
        assert!(!failed_on(&run, "a1", Ok(gate::Status::Passed)));

        let need = make("a1", Ok(gate::Status::Needed));
        run.record(sel.clone(), Action::Check, failed("dirty"));
        assert_eq!(run.check_failure(&need), Some("dirty"));
        assert_eq!(run.failure(Some(&[need])), Some("dirty"));
        let same = make("a1", Ok(gate::Status::Passed));
        assert_eq!(run.check_failure(&same), None);
        let publish = Action::Publish {
            title: "t".into(),
            text: String::new(),
            draft: false,
        };
        run.record(sel, publish, failed("mr failed"));
        assert_eq!(run.failure(Some(&[same])), None);
    }
}
