use std::collections::HashMap;
use std::time::Duration;

use detached_core::adapters::{self, PROVIDERS};
use detached_core::backend::{Kind, Spec};
use detached_core::chat_settings::Preset;
use detached_core::error::Error;
use detached_core::sessions::acceptance::draft::{self, Staged};
use detached_core::sessions::acceptance::{self, Action, Outcome, Row, Selection};
use detached_core::sessions::{Job, Workset, chat_owner};
use gpui::{App, AppContext, Entity, Global};

use crate::activity::{Activity, Level, Notice};
use crate::resource::{self, Input, On, Policy, Resource};
use crate::workspace::Workspace;
use crate::{blocking, invalidate, session};

pub fn preview(cx: &mut App, workspace: &str, set: &Workset) -> Entity<Resource<Vec<Row>>> {
    let key = format!("acceptance\0{workspace}\0{}\0{:?}", set.id, set.members);
    resource::get(cx, key, || {
        let (workspace, id) = (workspace.to_owned(), set.id.clone());
        let mut result = Resource::new(
            Policy {
                fresh_for: Some(Duration::ZERO),
                poll: Some((Duration::from_secs(5), |_| true)),
            },
            move |cx| {
                let w = Workspace::get(cx);
                let set = (w.id() == Some(workspace.as_str()))
                    .then(|| w.sessions().iter().find(|s| s.id == id).cloned())
                    .flatten();
                let core = crate::core(cx).clone();
                move || Ok(set.map_or_else(Vec::new, |s| acceptance::review(&core, &s)))
            },
        );
        for m in &set.members {
            result = result
                .on(On::Status(m.repo.clone()))
                .on(On::Status(m.path.clone()));
        }
        result
    })
}

#[derive(Default)]
pub struct Run {
    pub running: bool,
    pub results: Vec<(Selection, Action, Outcome)>,
    pub drafts: HashMap<String, Draft>,
}

pub enum Draft {
    Running(u64),
    Ready(draft::Message),
}

#[derive(Default)]
struct Runs(HashMap<(String, String), Entity<Run>>);

impl Global for Runs {}

pub fn run(cx: &mut App, workspace: &str, id: &str) -> Entity<Run> {
    let key = (workspace.to_owned(), id.to_owned());
    if let Some(run) = cx.default_global::<Runs>().0.get(&key) {
        return run.clone();
    }
    let run = cx.new(|_| Run::default());
    cx.global_mut::<Runs>().0.insert(key, run.clone());
    run
}

pub fn start_draft(
    cx: &mut App,
    workspace: String,
    id: String,
    selection: Selection,
    staged: Staged,
) {
    let run = run(cx, &workspace, &id);
    let checkout = selection.checkout;
    if matches!(run.read(cx).drafts.get(&checkout), Some(Draft::Running(_))) {
        return;
    }
    let core = crate::core(cx).clone();
    let op = core.ops.id();
    run.update(cx, |r, cx| {
        r.drafts.insert(checkout.clone(), Draft::Running(op));
        cx.notify();
    });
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
    cx.spawn(async move |cx| {
        let result = done.await;
        cx.update(|cx| {
            run.update(cx, |r, cx| {
                if !matches!(r.drafts.get(&checkout), Some(Draft::Running(id)) if *id == op) {
                    return;
                }
                match result {
                    Ok(message) => {
                        r.drafts.insert(checkout, Draft::Ready(message));
                    }
                    Err(error) => {
                        r.drafts.remove(&checkout);
                        if !matches!(error, Error::Cancelled) {
                            Activity::global(cx).update(cx, |a, cx| {
                                a.say(format!("Draft commit message: {error}"), true, cx)
                            });
                        }
                    }
                }
                cx.notify();
            });
        });
    })
    .detach();
}

pub fn cancel_draft(cx: &mut App, run: &Entity<Run>, checkout: &str) {
    run.update(cx, |r, cx| {
        if let Some(Draft::Running(op)) = r.drafts.get(checkout) {
            Activity::cancel_op(*op, cx);
            r.drafts.remove(checkout);
            cx.notify();
        }
    });
}

fn busy(cx: &App, workspace: &str, id: &str, rows: &[Selection]) -> bool {
    session::all(cx).any(|session| {
        let s = session.read(cx);
        (matches!(s.state, session::State::Starting | session::State::Running)
            || !s.tasks.is_empty())
            && (chat_owner(crate::core(cx), &s.spec.repo) == Some((workspace, id))
                || rows
                    .iter()
                    .any(|r| s.spec.repo == r.checkout || s.spec.extra_dirs.contains(&r.checkout)))
    })
}

pub fn start(cx: &mut App, workspace: String, id: String, rows: Vec<Selection>, action: Action) {
    let run = run(cx, &workspace, &id);
    if rows.is_empty() || run.read(cx).running {
        return;
    }
    if busy(cx, &workspace, &id, &rows) {
        Activity::global(cx).update(cx, |a, cx| {
            a.say("Wait for the session's agents to finish.", false, cx)
        });
        return;
    }
    run.update(cx, |r, cx| {
        r.running = true;
        cx.notify();
    });
    let label = match action {
        Action::Check => "Run check",
        Action::Merge => "Accept session",
        Action::Publish { .. } => "Push & open MR set",
    };
    let checkout = rows[0].checkout.clone();
    let done = Activity::global(cx).update(cx, |a, cx| {
        a.run_op(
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
                            let outcome = acceptance::apply(core, job, &row, &action);
                            (row, action.clone(), outcome)
                        })
                        .collect::<Vec<_>>()
                })
            },
            cx,
        )
    });
    cx.spawn(async move |cx| {
        let results = done.await;
        cx.update(|cx| {
            for (row, action, outcome) in &results {
                invalidate::status(cx, &row.checkout).detach();
                if *action == Action::Merge {
                    invalidate::status(cx, &row.repo).detach();
                    if let Some(target) = row.target_checkout().filter(|p| *p != row.repo.as_str())
                    {
                        invalidate::status(cx, target).detach();
                    }
                }
                if matches!(outcome, Outcome::Published(_)) {
                    resource::input(cx, Input::On(On::MrRemote(row.checkout.clone())));
                }
                if let Outcome::Failed(e) | Outcome::Published(Err(e)) = outcome {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.notify(
                            Notice {
                                level: Level::Error,
                                title: format!(
                                    "{label} — {}",
                                    Workspace::get(cx).name_of(&row.repo)
                                ),
                                body: Some(e.clone()),
                                repo: Some(row.checkout.clone()),
                                ..Notice::default()
                            },
                            cx,
                        )
                    });
                }
            }
            run.update(cx, |r, cx| {
                for (row, action, outcome) in results {
                    r.results.retain(|(old, kind, _)| {
                        old.checkout != row.checkout
                            || std::mem::discriminant(kind) != std::mem::discriminant(&action)
                    });
                    r.results.push((row, action, outcome));
                }
                r.running = false;
                cx.notify();
            });
        });
    })
    .detach();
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
    use crate::resource::Interest;
    use crate::{blocking, wait_until};

    #[gpui::test]
    fn cancelling_a_draft_cancels_only_its_operation(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        cx.update(|cx| {
            let run = run(cx, "workspace", "session");
            let core = crate::core(cx).clone();
            let (api, web) = (core.ops.id(), core.ops.id());
            run.update(cx, |r, _| {
                r.drafts.insert("api".into(), Draft::Running(api));
                r.drafts.insert("web".into(), Draft::Running(web));
            });
            cancel_draft(cx, &run, "api");
            assert!(core.ops.start(api).load(Ordering::SeqCst));
            assert!(!core.ops.start(web).load(Ordering::SeqCst));
            assert!(!run.read(cx).drafts.contains_key("api"));
            assert!(
                matches!(run.read(cx).drafts.get("web"), Some(Draft::Running(id)) if *id == web)
            );
        });
    }

    #[gpui::test]
    fn keeps_a_success_and_a_failure_when_one_target_changes_after_review(cx: &mut TestAppContext) {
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
        let (resource, interest) = cx.update(|cx| {
            let resource = preview(cx, &ws, &set);
            let interest = Interest::new(resource.clone(), cx);
            (resource, interest)
        });
        wait_until(cx, |cx| {
            interest.loaded(cx).and_then(|r| r.value.as_ref()).is_some()
        });
        let rows = cx.update(|cx| {
            let rows = resource.read(cx).value.as_ref().unwrap();
            assert_eq!(rows.iter().filter(|r| r.can_merge()).count(), 2);
            rows.iter().map(|r| r.selection().unwrap()).collect()
        });
        fs::write(repos[1].join("draft"), "keep").unwrap();
        let result = cx.update(|cx| {
            let result = run(cx, &ws, &set.id);
            start(cx, ws, set.id, rows, Action::Merge);
            result
        });
        wait_until(cx, |cx| !result.read(cx).running);
        cx.update(|cx| {
            let r = result.read(cx);
            assert_eq!(r.results.len(), 2);
            assert!(
                r.results
                    .iter()
                    .any(|(s, _, o)| s.repo == repos[0].to_str().unwrap()
                        && matches!(o, Outcome::Merged))
            );
            assert!(
                r.results
                    .iter()
                    .any(|(s, _, o)| s.repo == repos[1].to_str().unwrap()
                        && matches!(o, Outcome::Failed(_)))
            );
        });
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
}
