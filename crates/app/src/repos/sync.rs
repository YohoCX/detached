//! Fetch, pull and prune, with per-repository outcomes.

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::Ordering;

use detached_core::error::{Error, Result as CoreResult};
use detached_core::git::error_summary;
use detached_core::state::Cancel;
use detached_core::types::{PullResult, RepoInfo};
use futures::{FutureExt, StreamExt, stream};
use gpui_kit::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Subscription,
    Task, Window, div, prelude::FluentBuilder,
};

use super::{GlobalState, State};
use kernel::activity::{Activity, Level, Notice, Op};
use kernel::calls::{Scope, ScopeId, SyncOp};
use kernel::workspace::Workspace;
use kit::basis::{Icon, row};
use kit::controls::{Button, button, icon_button};
use kit::tokens::space;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Fetch,
    Pull,
    Prune,
}

impl Kind {
    fn op(self) -> SyncOp {
        match self {
            Self::Fetch => SyncOp::Fetch,
            Self::Pull => SyncOp::Pull,
            Self::Prune => SyncOp::Prune,
        }
    }
}

/// One checkout per repository family, preferring main repositories over linked worktrees.
pub(super) fn families<'a>(
    w: kernel::workspace::View<'a>,
    repos: impl IntoIterator<Item = &'a RepoInfo>,
) -> Vec<String> {
    let (mains, linked): (Vec<_>, Vec<_>) =
        repos.into_iter().partition(|r| r.worktree_of.is_none());
    let mut seen = BTreeSet::new();
    mains
        .into_iter()
        .chain(linked)
        .filter(|r| seen.insert(w.path_key(r.worktree_of.as_deref().unwrap_or(&r.path))))
        .map(|r| r.path.clone())
        .collect()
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

#[derive(Clone, Debug, PartialEq)]
struct Outcome {
    ok: bool,
    text: String,
}

/// Only a diverged pull or an error fails; No upstream is fine, Cancelled is None.
fn outcome(r: CoreResult<Option<PullResult>>) -> Option<Outcome> {
    match r {
        Ok(r) => Some(Outcome {
            ok: !matches!(r, Some(PullResult::Diverged { .. })),
            text: describe(r.as_ref()),
        }),
        Err(Error::Cancelled) => None,
        Err(e) => Some(Outcome {
            ok: false,
            text: e.to_string(),
        }),
    }
}

/// Syncs every repo, four at a time; `on_done` gets each outcome as its repo finishes.
async fn sync_all<F: Future<Output = CoreResult<Option<PullResult>>>>(
    repos: Vec<String>,
    cancel: &Cancel,
    run: impl Fn(String) -> F,
    on_done: impl Fn(&str, Option<&Outcome>),
) -> Vec<(String, Option<Outcome>)> {
    let on_done = &on_done;
    pool(repos, 4, |repo| {
        let done = (!cancel.load(Ordering::SeqCst)).then(|| run(repo.clone()));
        async move {
            let r = match done {
                Some(done) => done.await,
                None => Err(Error::Cancelled),
            };
            let o = outcome(r);
            on_done(&repo, o.as_ref());
            (repo, o)
        }
    })
    .await
}

fn run(
    scope: &Scope,
    kind: Kind,
    repo: String,
    cx: &mut App,
) -> Task<CoreResult<Option<PullResult>>> {
    scope.sync(cx, repo, kind.op())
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

fn report_batch(verb: &str, out: &[(String, Option<Outcome>)], scope: &ScopeId, cx: &mut App) {
    let total = out.len();
    let stopped = out.iter().filter(|(_, o)| o.is_none()).count();
    let failed: Vec<_> = out
        .iter()
        .filter_map(|(repo, o)| {
            let o = o.as_ref()?;
            (!o.ok).then_some((repo.as_str(), o.text.as_str()))
        })
        .collect();
    let ok = total - stopped - failed.len();
    let said = match stopped {
        0 => format!("{verb} {ok} of {total} repositories"),
        n => format!("{verb} {ok} of {total} repositories, {n} stopped"),
    };
    if failed.is_empty() {
        kernel::activity::say(said, false, cx);
        return;
    }
    let w = Workspace::get(cx);
    let mut summaries = Vec::new();
    let mut details = Vec::new();
    for (repo, text) in failed {
        let name = w.name_of_in(scope, repo);
        let summary = error_summary(text);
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
}

fn sync(scope: Scope, kind: Kind, repo: String, cx: &mut App) {
    let name = Workspace::get(cx).name_of_in(scope.id(), &repo).to_owned();
    let done = run(&scope, kind, repo, cx);
    kernel::spawn(cx, async move |cx| {
        let Some(o) = outcome(done.await) else {
            return;
        };
        cx.update(|cx| {
            if o.ok {
                if kind == Kind::Fetch {
                    State::note_fetched(scope.id(), cx);
                }
                kernel::activity::say(format!("{name}: {}", o.text), false, cx);
            } else {
                failure(kind.op().label(), &name, o.text, cx);
            }
        });
    })
    .detach();
}

pub fn sync_repos(kind: Kind, cx: &mut App) {
    let w = Workspace::get(cx);
    let repos = match kind {
        Kind::Pull => w.session_repos().iter().map(|r| r.path.clone()).collect(),
        Kind::Fetch | Kind::Prune => families(w, w.session_repos()),
    };
    sync_repos_in(w.scope().clone(), kind, repos, cx);
}

/// Stops the bulk sync that `op` belongs to; returns false when `op` is a single operation.
pub(crate) fn stop_sync(scope: &Scope, op: &Op, cx: &mut App) -> bool {
    let Some(state) = cx.try_global::<GlobalState>().map(|g| g.0.clone()) else {
        return false;
    };
    let belongs = state.read(cx).sync.get(scope.id()).is_some_and(|bulk| {
        let owns = op.label == bulk.kind.op().label() && bulk.repos.contains(&op.repo);
        if owns {
            bulk.cancel.store(true, Ordering::SeqCst);
        }
        owns
    });
    if belongs {
        cancel_matching(scope, cx);
    }
    belongs
}

fn cancel_matching(scope: &Scope, cx: &mut App) {
    let Some(state) = cx.try_global::<GlobalState>().map(|g| g.0.clone()) else {
        return;
    };
    let ids: Vec<u64> = state.update(cx, |s, cx| {
        let Some(bulk) = s.sync.get_mut(scope.id()) else {
            return vec![];
        };
        if !bulk.cancel.load(Ordering::SeqCst) {
            return vec![];
        }
        let label = bulk.kind.op().label();
        Activity::global(cx)
            .read(cx)
            .ops_in(scope.id())
            .filter(|op| op.label == label && bulk.repos.contains(&op.repo))
            .map(|op| op.id)
            .filter(|id| bulk.stopped.insert(*id))
            .collect()
    });
    for id in ids {
        Activity::cancel_in(scope, id, cx);
    }
}

pub(super) fn sync_repos_in(scope: Scope, kind: Kind, repos: Vec<String>, cx: &mut App) {
    let state = State::global(cx);
    if repos.is_empty() {
        return;
    }
    if let Some(runs) = state.read(cx).sync.get(scope.id()) {
        let what = match runs.kind {
            Kind::Fetch => "Fetch all is still running",
            Kind::Pull => "Pull all is still running",
            Kind::Prune => "Prune all is still running",
        };
        return kernel::activity::say(what, false, cx);
    }
    let total = repos.len();
    let cancel = Cancel::default();
    let repo_set: HashSet<String> = repos.iter().cloned().collect();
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
                cancel: cancel.clone(),
                repos: repo_set,
                stopped: HashSet::new(),
            },
        );
        cx.notify();
    });
    let watch_scope = scope.clone();
    let watch = cx.observe(&Activity::global(cx), move |_, cx| {
        cancel_matching(&watch_scope, cx);
    });
    kernel::spawn(cx, async move |cx| {
        let cx = &*cx;
        let on_done = |_: &str, _: Option<&Outcome>| {
            cx.update(|cx| {
                state.update(cx, |s, cx| {
                    if let Some(b) = s.sync.get_mut(scope.id()) {
                        b.done += 1;
                    }
                    cx.notify();
                });
            })
        };
        let run_repo = |repo: String| cx.update(|cx| run(&scope, kind, repo, cx));
        let results = sync_all(repos, &cancel, run_repo, on_done).await;
        drop(watch);
        cx.update(|cx| {
            let local_running = state.update(cx, |s, cx| {
                s.sync.remove(scope.id());
                if kind == Kind::Fetch
                    && results
                        .iter()
                        .any(|(_, o)| o.as_ref().is_some_and(|o| o.ok))
                {
                    *s.fetched.entry(scope.id().clone()).or_default() += 1;
                }
                cx.notify();
                s.sync.keys().any(ScopeId::is_local)
            });
            if scope.id().is_local() {
                kernel::autofetch::set_manual_batch(local_running, cx);
            }
            let verb = match kind {
                Kind::Fetch => "Fetched",
                Kind::Pull => "Pulled",
                Kind::Prune => "Pruned",
            };
            report_batch(verb, &results, scope.id(), cx);
        });
    })
    .detach();
}

pub fn prune(repo: String, cx: &mut App) {
    prune_in(Workspace::get(cx).scope().clone(), repo, cx);
}

pub(super) fn prune_in(scope: Scope, repo: String, cx: &mut App) {
    if !super::writable_in(scope.id(), &repo, cx) {
        return;
    }
    let name = Workspace::get(cx).name_of_in(scope.id(), &repo).to_owned();
    let done = scope.sync(cx, repo, SyncOp::Prune);
    kernel::spawn(cx, async move |cx| {
        let pruned = done.await;
        cx.update(|cx| match pruned {
            Ok(_) => {
                kernel::activity::say(format!("{name}: pruned stale remote branches"), false, cx)
            }
            Err(Error::Cancelled) => {}
            Err(e) => failure("Prune", &name, e.to_string(), cx),
        });
    })
    .detach();
}

pub fn prune_repos(cx: &mut App) {
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let repos = families(w, w.session_repos().iter().filter(|r| !r.read_only));
    prune_repos_in(scope, repos, cx);
}

pub(super) fn prune_repos_in(scope: Scope, repos: Vec<String>, cx: &mut App) {
    sync_repos_in(scope, Kind::Prune, repos, cx);
}

#[derive(Clone, Debug)]
pub struct Bulk {
    pub kind: Kind,
    pub done: usize,
    pub total: usize,
    cancel: Cancel,
    repos: HashSet<String>,
    stopped: HashSet<u64>,
}

impl Bulk {
    pub(super) fn progress(&self) -> (Kind, usize, usize) {
        (self.kind, self.done, self.total)
    }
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
    let state = State::global(cx);
    let running = state.read(cx).sync.get(scope.id()).map(Bulk::progress);
    let pulling = running.filter(|(kind, _, _)| *kind == Kind::Pull);
    let label = match pulling {
        Some((_, done, total)) => format!("Pulling {done} of {total}"),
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
        let bulk = state.read(cx).sync.get(w.scope().id()).map(Bulk::progress);
        let count = w.session_repos().len();
        if count == 0 {
            return div().into_any_element();
        }
        let target = w.session_name().to_owned();
        let repos = kit::fmt::count(count, "repository", "repositories");
        let button = |kind, id: &'static str, icon: Icon, verb: &str| {
            let progress = bulk.filter(|(k, _, _)| *k == kind);
            let title = match progress {
                Some((_, done, total)) => format!("{verb}: {done} of {total} repositories"),
                None => format!("{verb} {repos} in {target}"),
            };
            let label = match progress {
                Some((_, done, total)) => format!("{done}/{total}"),
                None => verb.into(),
            };
            icon_button(id, icon, label)
                .tip(title)
                .busy(progress.is_some())
                .disabled(bulk.is_some() && progress.is_none())
                .on_click(move |_, _, cx| sync_repos(kind, cx))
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
        let result_of = |repo: &str| match repo {
            "a" | "f" => Ok(Some(PullResult::UpToDate)),
            "b" => Ok(Some(PullResult::FastForwarded {
                from: "1111111aaaa".into(),
                to: "2222222bbbb".into(),
            })),
            "c" => Err(Error::Other("fatal: could not read from remote".into())),
            "d" => Ok(Some(PullResult::Diverged {
                ahead: 1,
                behind: 2,
            })),
            "e" => Ok(Some(PullResult::NoUpstream)),
            _ => Err(Error::Cancelled),
        };
        let (active, peak, done) = (Cell::new(0), Cell::new(0), RefCell::new(vec![]));
        let repos = ["a", "b", "c", "d", "e", "f", "g"]
            .map(String::from)
            .to_vec();
        let out = block_on(sync_all(
            repos,
            &Cancel::default(),
            |repo| {
                let (active, peak) = (&active, &peak);
                let r = result_of(&repo);
                async move {
                    active.set(active.get() + 1);
                    peak.set(peak.get().max(active.get()));
                    tick().await;
                    active.set(active.get() - 1);
                    r
                }
            },
            |repo, _| done.borrow_mut().push(repo.to_string()),
        ));
        assert!(peak.get() <= 4);
        let o = |repo: &str, ok, text: &str| {
            let text = text.into();
            (repo.to_string(), Some(Outcome { ok, text }))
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
                ("g".to_string(), None),
            ]
        );
        assert_eq!(done.borrow().len(), 7);
    }

    #[test]
    fn a_fetch_is_reported_as_fetched() {
        let fetch = |_| async { Ok(None) };
        let cancel = Cancel::default();
        let out = block_on(sync_all(vec!["a".into()], &cancel, fetch, |_, _| {}));
        let fetched = Some(Outcome {
            ok: true,
            text: "Fetched".into(),
        });
        assert_eq!(out, [("a".to_string(), fetched)]);
    }

    #[test]
    fn cancelling_sync_all_starts_no_further_repos() {
        let cancel = Cancel::default();
        let started = RefCell::new(Vec::new());
        let repos: Vec<String> = (1..=8).map(|i| format!("r{i}")).collect();
        let out = block_on(sync_all(
            repos,
            &cancel,
            |repo| {
                started.borrow_mut().push(repo);
                async {
                    tick().await;
                    Err(Error::Cancelled)
                }
            },
            |_, _| cancel.store(true, Ordering::SeqCst),
        ));
        assert_eq!(*started.borrow(), ["r1", "r2", "r3", "r4"]);
        assert_eq!(out.len(), 8);
        assert!(out.iter().all(|(_, o)| o.is_none()));
    }
}
