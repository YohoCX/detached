//! Fetch, pull and prune, with per-repository outcomes.

use std::{collections::HashMap, fmt::Display};

use detached_core::error::{Error, Result as CoreResult};
use detached_core::git::error_summary;
use detached_core::types::{PullResult, RepoStatus};
use futures::{FutureExt, StreamExt, stream};
use gpui_kit::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Subscription,
    Task, Window, div, prelude::FluentBuilder,
};

use super::State;
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{Scope, ScopeId, SyncOp};
use kernel::repo::{Outcome, Repo};
use kernel::workspace::Workspace;
use kit::basis::{Icon, row};
use kit::controls::{Button, button, icon_button};
use kit::tokens::space;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Fetch,
    Pull,
}

/// Runs `f` over `items`, at most `limit` at once; the results come in input order.
async fn pool<T, R, F: Future<Output = R>>(
    items: Vec<T>,
    limit: usize,
    mut f: impl FnMut(T) -> F,
) -> Vec<R> {
    // Unordered, so a slow repo does not hold back the ones after it.
    let mut out: Vec<(usize, R)> = stream::iter(items.into_iter().enumerate())
        .map(|(i, item)| f(item).map(move |r| (i, r)))
        .buffer_unordered(limit)
        .collect()
        .await;
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, r)| r).collect()
}

/// A fetch's result is None.
fn describe(r: Option<&PullResult>) -> String {
    match r {
        None => "Fetched".into(),
        Some(PullResult::UpToDate) => "Up to date".into(),
        Some(PullResult::FastForwarded { from, to }) => format!(
            "Fast-forwarded {}..{}",
            kit::fmt::short_sha(from, 7),
            kit::fmt::short_sha(to, 7)
        ),
        Some(PullResult::Diverged { ahead, behind }) => {
            format!("Diverged (↑{ahead} ↓{behind}), not updated")
        }
        Some(PullResult::NoUpstream) => "No upstream".into(),
    }
}

/// Only a diverged pull or an error fails; No upstream is fine.
fn outcome<E: Display>(r: Result<Option<PullResult>, E>) -> Outcome {
    match r {
        Ok(r) => Outcome {
            ok: !matches!(r, Some(PullResult::Diverged { .. })),
            text: describe(r.as_ref()),
        },
        Err(e) => Outcome {
            ok: false,
            text: e.to_string(),
        },
    }
}

/// Fetches or pulls every repo, four at a time; `on_done` gets each outcome as its repo finishes.
async fn sync_all<E: Display, F: Future<Output = Result<Option<PullResult>, E>>>(
    repos: Vec<String>,
    run: impl Fn(String) -> F,
    on_done: impl Fn(&str, &Outcome),
) -> Vec<(String, Outcome)> {
    let on_done = &on_done;
    pool(repos, 4, |repo| {
        let done = run(repo.clone());
        async move {
            let o = outcome(done.await);
            on_done(&repo, &o);
            (repo, o)
        }
    })
    .await
}

fn run(
    scope: &Scope,
    kind: Kind,
    repo: String,
    expected: Option<RepoStatus>,
    cx: &mut App,
) -> Task<CoreResult<Option<PullResult>>> {
    let op = match (kind, expected) {
        (Kind::Fetch, _) => SyncOp::Fetch,
        (Kind::Pull, None) => SyncOp::Pull,
        (Kind::Pull, Some(status)) => SyncOp::PullConfirmed(Box::new(status)),
    };
    scope.sync(cx, repo, op)
}

fn show_outcome(scope: &ScopeId, repo: &str, o: &Outcome, cx: &mut App) {
    let mut outcome = o.clone();
    if !outcome.ok {
        outcome.text = error_summary(&outcome.text);
    }
    Repo::update_in(cx, scope, repo, |r, cx| r.set_outcome(outcome, cx));
}

fn failure(operation: &str, name: &str, error: String, cx: &mut App) {
    let summary = error_summary(&error);
    let notice = Notice {
        level: Level::Error,
        title: format!("{operation} failed for {name}: {summary}"),
        ..Notice::default()
    };
    Activity::global(cx).update(cx, |a, cx| {
        a.notify_with_details(notice, (summary != error).then_some(error), cx);
    });
}

pub fn sync_one(kind: Kind, repo: String, cx: &mut App) {
    sync_one_in(Workspace::get(cx).scope().clone(), kind, repo, cx);
}

pub(super) fn sync_one_in(scope: Scope, kind: Kind, repo: String, cx: &mut App) {
    sync(scope, kind, repo, cx);
}

fn sync(scope: Scope, kind: Kind, repo: String, cx: &mut App) {
    let name = super::feedback_name(Workspace::get(cx), scope.id(), &repo).to_owned();
    let done = run(&scope, kind, repo.clone(), None, cx);
    kernel::spawn(cx, async move |cx| {
        let o = outcome(done.await);
        cx.update(|cx| {
            show_outcome(scope.id(), &repo, &o, cx);
            if o.ok {
                kernel::activity::say(format!("{name}: {}", o.text), false, cx);
            } else {
                let operation = match kind {
                    Kind::Fetch => "Fetch",
                    Kind::Pull => "Pull",
                };
                failure(operation, &name, o.text, cx);
            }
        });
    })
    .detach();
}

pub fn sync_repos(kind: Kind, window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let repos = w.session_repos().iter().map(|r| r.path.clone()).collect();
    let target = w.session_name().to_string();
    preview_batch(w.scope().clone(), kind, repos, target, window, cx);
}

pub(super) fn sync_repos_in(scope: Scope, kind: Kind, repos: Vec<String>, cx: &mut App) {
    sync_batch(scope, kind, repos, None, cx);
}

fn sync_batch(
    scope: Scope,
    kind: Kind,
    repos: Vec<String>,
    expected: Option<HashMap<String, RepoStatus>>,
    cx: &mut App,
) {
    let state = State::global(cx);
    if state.read(cx).sync.contains_key(scope.id()) {
        return;
    }
    let total = repos.len();
    if scope.id().is_local() {
        kernel::autofetch::set_manual_batch(true, cx);
    }
    state.update(cx, |s, cx| {
        s.sync.insert(
            scope.id().clone(),
            Bulk {
                kind,
                done: 0,
                total,
            },
        );
        cx.notify();
    });
    kernel::spawn(cx, async move |cx| {
        let cx = &*cx;
        let on_done = |repo: &str, o: &Outcome| {
            cx.update(|cx| {
                show_outcome(scope.id(), repo, o, cx);
                state.update(cx, |s, cx| {
                    if let Some(b) = s.sync.get_mut(scope.id()) {
                        b.done += 1;
                    }
                    cx.notify();
                });
            })
        };
        let run_repo = |repo: String| {
            let status = expected
                .as_ref()
                .and_then(|statuses| statuses.get(&repo))
                .cloned();
            if expected.is_some() && status.is_none() {
                return Task::ready(Err(Error::Other(
                    "Status unavailable. Review the checkout before pulling again.".into(),
                )));
            }
            cx.update(|cx| run(&scope, kind, repo, status, cx))
        };
        let results = sync_all(repos, run_repo, on_done).await;
        cx.update(|cx| {
            let local_running = state.update(cx, |s, cx| {
                s.sync.remove(scope.id());
                cx.notify();
                s.sync.keys().any(ScopeId::is_local)
            });
            if scope.id().is_local() {
                kernel::autofetch::set_manual_batch(local_running, cx);
            }
            let failed: Vec<_> = results.iter().filter(|(_, o)| !o.ok).collect();
            let verb = match kind {
                Kind::Fetch => "Fetched",
                Kind::Pull => "Pulled",
            };
            let n = results.len();
            let said = format!("{verb} {} of {n} repositories", n - failed.len());
            if failed.is_empty() {
                kernel::activity::say(said, false, cx);
                return;
            }
            let w = Workspace::get(cx);
            let mut summaries = Vec::new();
            let mut details = Vec::new();
            for (repo, o) in failed {
                let name = super::feedback_name(w, scope.id(), repo);
                let summary = error_summary(&o.text);
                summaries.push(format!("{name}: {summary}"));
                if summary != o.text {
                    details.push(format!("{name}: {}", o.text));
                }
            }
            let notice = Notice {
                level: Level::Error,
                title: said,
                body: Some(summaries.join("\n")),
                ..Notice::default()
            };
            Activity::global(cx).update(cx, |a, cx| {
                a.notify_with_details(
                    notice,
                    (!details.is_empty()).then(|| details.join("\n")),
                    cx,
                );
            });
        });
    })
    .detach();
}

pub fn prune(repo: String, cx: &mut App) {
    prune_in(Workspace::get(cx).scope().clone(), repo, cx);
}

pub(super) fn prune_in(scope: Scope, repo: String, cx: &mut App) {
    let name = super::feedback_name(Workspace::get(cx), scope.id(), &repo).to_owned();
    let done = scope.sync(cx, repo, SyncOp::Prune);
    kernel::spawn(cx, async move |cx| {
        let pruned = done.await;
        cx.update(|cx| match pruned {
            Ok(_) => {
                kernel::activity::say(format!("{name}: pruned stale remote branches"), false, cx)
            }
            Err(e) => failure("Prune", &name, e.to_string(), cx),
        });
    })
    .detach();
}

pub fn prune_repos(cx: &mut App) {
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let repos = w.session_repos().iter().filter(|r| !r.read_only);
    let repos = repos.map(|r| r.path.clone()).collect();
    prune_repos_in(scope, repos, cx);
}

pub(super) fn prune_repos_in(scope: Scope, repos: Vec<String>, cx: &mut App) {
    if repos.is_empty() {
        return;
    }
    kernel::spawn(cx, async move |cx| {
        let cx = &*cx;
        let results = pool(repos, 4, |repo| {
            let done = cx.update(|cx| scope.sync(cx, repo.clone(), SyncOp::Prune));
            async move { (repo, done.await) }
        })
        .await;
        cx.update(|cx| {
            let failed: Vec<_> = results
                .iter()
                .filter_map(|(r, res)| Some((r, res.as_ref().err()?)))
                .collect();
            let n = results.len();
            let said = format!("Pruned {} of {n} repositories", n - failed.len());
            if failed.is_empty() {
                kernel::activity::say(said, false, cx);
                return;
            }
            let w = Workspace::get(cx);
            let mut summaries = Vec::new();
            let mut details = Vec::new();
            for (repo, err) in failed {
                let name = super::feedback_name(w, scope.id(), repo);
                let text = err.to_string();
                let summary = error_summary(&text);
                summaries.push(format!("{name}: {summary}"));
                if summary != text {
                    details.push(format!("{name}: {text}"));
                }
            }
            let notice = Notice {
                level: Level::Error,
                title: said,
                body: Some(summaries.join("\n")),
                ..Notice::default()
            };
            Activity::global(cx).update(cx, |a, cx| {
                a.notify_with_details(
                    notice,
                    (!details.is_empty()).then(|| details.join("\n")),
                    cx,
                );
            });
        });
    })
    .detach();
}

pub(super) fn preview_batch(
    scope: Scope,
    kind: Kind,
    repos: Vec<String>,
    target: String,
    window: &mut Window,
    cx: &mut App,
) {
    if repos.is_empty() || State::global(cx).read(cx).sync.contains_key(scope.id()) {
        return;
    }
    if kind == Kind::Fetch {
        sync_repos_in(scope, kind, repos, cx);
        return;
    }
    let mut expected = HashMap::new();
    let w = Workspace::get(cx);
    let preview = repos
        .iter()
        .map(|repo| {
            let status = Repo::get_in(cx, scope.id(), repo).and_then(Repo::status);
            if let Some(status) = status {
                expected.insert(repo.clone(), status.clone());
            }
            let detail = match status {
                None => "Status unavailable".into(),
                Some(s) if s.in_progress.is_some() => "Operation in progress".into(),
                Some(s) if s.upstream.is_none() => "No upstream".into(),
                Some(s) if s.upstream_gone => "Upstream is gone".into(),
                Some(s) if s.ahead > 0 && s.behind > 0 => "Diverged".into(),
                Some(s) if s.behind == 1 => "1 commit behind".into(),
                Some(s) if s.behind > 1 => format!("{} commits behind", s.behind),
                _ => "Up to date".into(),
            };
            format!("{} · {detail}", w.name_of_in(scope.id(), repo))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let count = repos.len();
    let noun = if count == 1 {
        "repository"
    } else {
        "repositories"
    };
    let title = format!("Pull {count} {noun} in {target}?");
    let prompt = window.prompt(
        gpui_kit::PromptLevel::Info,
        &title,
        Some(&preview),
        &["Pull", "Cancel"],
        cx,
    );
    crate::spawn_window(window, cx, async move |cx| {
        if matches!(prompt.await, Ok(0)) {
            let _ = cx.update(|_, cx| sync_batch(scope, kind, repos, Some(expected), cx));
        }
    })
    .detach();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bulk {
    pub kind: Kind,
    pub done: usize,
    pub total: usize,
}

/// Sync buttons for the current session.
pub fn sync_buttons(cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let (workspace, state) = (Workspace::global(cx), State::global(cx));
        let _subscriptions = vec![
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.observe(&state, |_, _, cx| cx.notify()),
        ];
        SyncButtons { _subscriptions }
    })
    .into()
}

/// Pulls the repositories in `behind`, and says how far it is.
pub(super) fn pull_button(
    id: &'static str,
    word: &'static str,
    behind: Vec<String>,
    cx: &mut App,
) -> Button {
    let scope = Workspace::get(cx).scope().clone();
    let running = State::global(cx).read(cx).sync.get(scope.id()).copied();
    let pulling = running.filter(|b| b.kind == Kind::Pull);
    let label = match pulling {
        Some(b) => format!("Pulling {} of {}", b.done, b.total),
        None => word.into(),
    };
    let count = behind.len();
    button(id, label)
        .icon(Icon::Pull)
        .when(pulling.is_none() && count > 0, |b| {
            b.aside(count.to_string())
        })
        .busy(pulling.is_some())
        .disabled(running.is_some() || count == 0)
        .tip(kit::fmt::count(
            count,
            "repository has commits to pull",
            "repositories have commits to pull",
        ))
        .on_click(move |_, _, cx| sync_repos_in(scope.clone(), Kind::Pull, behind.clone(), cx))
}

struct SyncButtons {
    _subscriptions: Vec<Subscription>,
}

impl Render for SyncButtons {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = State::global(cx);
        let w = Workspace::get(cx);
        let bulk = state.read(cx).sync.get(w.scope().id()).copied();
        let count = w.session_repos().len();
        if count == 0 {
            return div().into_any_element();
        }
        let target = w.session_name().to_owned();
        let repos = kit::fmt::count(count, "repository", "repositories");
        let button = |kind, id: &'static str, icon: Icon, verb: &str| {
            let progress = bulk.filter(|b| b.kind == kind);
            let title = match progress {
                Some(b) => format!("{verb}: {} of {} repositories", b.done, b.total),
                None => format!("{verb} {repos} in {target}"),
            };
            let label = match progress {
                Some(b) => format!("{}/{}", b.done, b.total),
                None if kind == Kind::Pull => "Pull…".into(),
                None => verb.into(),
            };
            icon_button(id, icon, label)
                .tip(title)
                .busy(progress.is_some())
                .disabled(bulk.is_some() && progress.is_none())
                .on_click(move |_, w, cx| sync_repos(kind, w, cx))
        };
        row()
            .flex_none()
            .gap(space::XS)
            .child(button(Kind::Fetch, "sync.fetch", Icon::Fetch, "Fetch"))
            .child(button(Kind::Pull, "sync.pull", Icon::Pull, "Pull"))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::task::Poll;

    use futures::executor::block_on;
    use futures::future::poll_fn;

    use super::*;

    /// Pending once, so the pool starts others meanwhile.
    async fn tick() {
        let mut ready = false;
        poll_fn(|cx| {
            if std::mem::replace(&mut ready, true) {
                return Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            Poll::Pending
        })
        .await
    }

    #[test]
    fn the_pool_runs_at_most_limit_at_once_and_keeps_input_order() {
        let (active, peak) = (Cell::new(0), Cell::new(0));
        let out = block_on(pool((0..10).collect(), 4, |i| {
            let (active, peak) = (&active, &peak);
            async move {
                active.set(active.get() + 1);
                peak.set(peak.get().max(active.get()));
                tick().await;
                active.set(active.get() - 1);
                if i == 3 { Err("boom") } else { Ok(i * 2) }
            }
        }));
        assert_eq!(peak.get(), 4);
        assert_eq!(out[3], Err("boom"));
        let ok: Vec<_> = out.into_iter().filter_map(Result::ok).collect();
        assert_eq!(ok, [0, 2, 4, 8, 10, 12, 14, 16, 18]);
    }

    #[test]
    fn the_pool_handles_an_empty_list() {
        let out = block_on(pool(Vec::<u8>::new(), 4, |_| async { 1 }));
        assert!(out.is_empty());
    }

    #[test]
    fn sync_all_reports_every_repo_and_one_failure_does_not_stop_the_rest() {
        let ff = PullResult::FastForwarded {
            from: "1111111aaaa".into(),
            to: "2222222bbbb".into(),
        };
        let results = [
            ("a", Ok(PullResult::UpToDate)),
            ("b", Ok(ff)),
            ("c", Err("fatal: could not read from remote")),
            (
                "d",
                Ok(PullResult::Diverged {
                    ahead: 1,
                    behind: 2,
                }),
            ),
            ("e", Ok(PullResult::NoUpstream)),
            ("f", Ok(PullResult::UpToDate)),
        ];
        let (active, peak, done) = (Cell::new(0), Cell::new(0), RefCell::new(vec![]));
        let repos = results.iter().map(|(r, _)| r.to_string()).collect();
        let out = block_on(sync_all(
            repos,
            |repo| {
                let (active, peak) = (&active, &peak);
                let r = results.iter().find(|(r, _)| *r == repo).unwrap().1.clone();
                async move {
                    active.set(active.get() + 1);
                    peak.set(peak.get().max(active.get()));
                    tick().await;
                    active.set(active.get() - 1);
                    r.map(Some)
                }
            },
            |repo, _| done.borrow_mut().push(repo.to_string()),
        ));
        assert!(peak.get() <= 4);
        let o = |repo: &str, ok, text: &str| {
            let text = text.into();
            (repo.to_string(), Outcome { ok, text })
        };
        assert_eq!(
            out,
            [
                o("a", true, "Up to date"),
                o("b", true, "Fast-forwarded 1111111..2222222"),
                o("c", false, "fatal: could not read from remote"),
                o("d", false, "Diverged (↑1 ↓2), not updated"),
                o("e", true, "No upstream"),
                o("f", true, "Up to date"),
            ]
        );
        assert_eq!(done.borrow().len(), 6);
    }

    #[test]
    fn a_fetch_is_reported_as_fetched() {
        let fetch = |_| async { Ok::<_, &str>(None) };
        let out = block_on(sync_all(vec!["a".into()], fetch, |_, _| {}));
        let fetched = Outcome {
            ok: true,
            text: "Fetched".into(),
        };
        assert_eq!(out, [("a".to_string(), fetched)]);
    }
}
