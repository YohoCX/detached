use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::error::Result;
use detached_core::git::pull::{self, auto_fetch_period};
use detached_core::{api, settings::repo_defaults::Resolver};
use futures::{StreamExt, stream};
use gpui::{App, Global, Task};

use crate::activity::Activity;
use crate::blocking::{self, QueryId};
use crate::calls::{ScopeId, SyncOp};
use crate::repo::Repo;
use crate::settings::Settings;
use crate::workspace::{View, Workspace};

#[derive(Default)]
struct AutoFetch {
    seconds: u32,
    timer: Option<Task<()>>,
    /// One for each workspace that is open.
    batches: HashMap<ScopeId, Task<()>>,
    manual_batch: bool,
}

impl Global for AutoFetch {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(AutoFetch::default());
    cx.observe(&Settings::global(cx), |_, cx| {
        let seconds = auto_fetch_period(Settings::get(cx));
        if cx.global::<AutoFetch>().seconds == seconds {
            return;
        }
        let timer = (seconds > 0).then(|| {
            crate::spawn(cx, async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(seconds.into()))
                        .await;
                    cx.update(tick);
                }
            })
        });
        let state = cx.global_mut::<AutoFetch>();
        state.seconds = seconds;
        state.timer = timer;
        if seconds == 0 {
            state.batches.clear();
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        let state = cx.global_mut::<AutoFetch>();
        state.timer = None;
        state.batches.clear();
        std::future::ready(())
    })
    .detach();
}

pub(crate) fn cancel(scope: &ScopeId, cx: &mut App) {
    if cx.has_global::<AutoFetch>() {
        cx.global_mut::<AutoFetch>().batches.remove(scope);
    }
}

pub fn set_manual_batch(running: bool, cx: &mut App) {
    cx.global_mut::<AutoFetch>().manual_batch = running;
}

fn manual_busy(cx: &App) -> bool {
    let syncs = [SyncOp::Fetch, SyncOp::Pull, SyncOp::Prune].map(SyncOp::label);
    cx.global::<AutoFetch>().manual_batch
        || Activity::global(cx)
            .read(cx)
            .ops
            .iter()
            .any(|op| syncs.contains(&op.label.as_str()))
}

fn tick(cx: &mut App) {
    if manual_busy(cx) {
        return;
    }
    for scope in open(cx) {
        if !cx.global::<AutoFetch>().batches.contains_key(&scope) {
            fetch(scope, cx);
        }
    }
}

/// The local workspaces that other computers look at, and those of the windows that are not
/// leaving them.
fn open(cx: &App) -> HashSet<ScopeId> {
    let mut open = crate::remote::subscribed(cx);
    let here = Workspace::all(cx).filter(|w| !w.switching());
    open.extend(here.map(View::local_id).cloned());
    open.retain(|id| !id.workspace.is_empty());
    open
}

fn fetch(scope: ScopeId, cx: &mut App) {
    let w = Workspace::get(cx);
    let (mains, linked): (Vec<_>, Vec<_>) = w
        .repos_in(&scope)
        .iter()
        .partition(|r| r.worktree_of.is_none());
    let mut seen = HashSet::new();
    let resolver = Resolver::new(Settings::get(cx), &scope.workspace);
    let repos: Vec<_> = mains
        .into_iter()
        .chain(linked)
        .filter(|r| {
            let main = r.worktree_of.as_deref().unwrap_or(&r.path);
            resolver.of(main).fetch.value
        })
        .filter(|r| seen.insert(w.path_key_in(&scope, r.worktree_of.as_deref().unwrap_or(&r.path))))
        .map(|r| r.path.clone())
        .collect();
    if repos.is_empty() {
        return;
    }
    let id = scope.clone();
    let batch = crate::spawn(cx, async move |cx| {
        stream::iter(repos)
            .map(|repo| {
                let scope = &scope;
                let cx = &*cx;
                async move {
                    let job = cx.update(|cx| {
                        let mut repos = Workspace::get(cx).repos_in(scope).iter();
                        if !open(cx).contains(scope)
                            || !repos.any(|r| r.path == repo)
                            || manual_busy(cx)
                            || cx.global::<AutoFetch>().seconds == 0
                        {
                            return None;
                        }
                        let query = QueryId::new(cx);
                        let id = query.id;
                        let core = crate::core(cx).clone();
                        let path = repo.clone();
                        let job = blocking::run(cx, move || api::auto_fetch(&core, &path, id));
                        Some((query, job))
                    });
                    if let Some((_query, job)) = job {
                        let result = job.await;
                        cx.update(|cx| finish(scope, &repo, result, cx));
                    }
                }
            })
            .buffer_unordered(4)
            .for_each(|()| std::future::ready(()))
            .await;
        cx.update(|cx| cancel(&scope, cx));
    });
    cx.global_mut::<AutoFetch>().batches.insert(id, batch);
}

fn finish(scope: &ScopeId, repo: &str, result: Result<Option<pull::AutoFetch>>, cx: &mut App) {
    let (moved, result) = match result {
        Ok(None) => return,
        Ok(Some(fetch)) => (fetch.moved, fetch.result),
        Err(e) => (false, Err(e)),
    };
    let error = result.err().map(|e| format!("Auto-fetch: {e}"));
    Repo::update_in(cx, scope, repo, |r, cx| r.record_auto_fetch(error, cx));
    if !moved {
        return;
    }
    let w = Workspace::get(cx);
    let family = w.listed_repos_in(scope).find(|r| r.path == repo);
    let key = w.path_key_in(
        scope,
        family
            .and_then(|r| r.worktree_of.as_deref())
            .unwrap_or(repo),
    );
    let paths: Vec<_> = w
        .listed_repos_in(scope)
        .filter(|r| w.path_key_in(scope, r.worktree_of.as_deref().unwrap_or(&r.path)) == key)
        .map(|r| r.path.clone())
        .collect();
    for path in paths {
        crate::invalidate::fetched(cx, scope, &path);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use detached_core::error::Result;
    use detached_core::git::testutil::Sandbox;
    use detached_core::settings;
    use detached_core::settings::repo_defaults::{self, ExceptionEdit};
    use detached_core::state::AppState;
    use gpui::TestAppContext;

    use super::*;
    use crate::resource::{self, Interest, On, Policy};
    use crate::wait_until;

    fn set_seconds(core: &AppState, seconds: u32) -> Result<settings::Settings> {
        core.set_block("git", serde_json::json!({"autoFetchSeconds": seconds}))
    }

    fn advance(cx: &TestAppContext, seconds: u64) {
        cx.executor().advance_clock(Duration::from_secs(seconds));
        cx.run_until_parked();
    }

    fn silent_remote() -> (String, Arc<AtomicBool>, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/r.git", listener.local_addr().unwrap());
        let connected = Arc::new(AtomicBool::new(false));
        let closed = Arc::new(AtomicBool::new(false));
        let (c, d) = (connected.clone(), closed.clone());
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                c.store(true, Ordering::SeqCst);
                let mut buf = [0u8; 64];
                while matches!(stream.read(&mut buf), Ok(n) if n > 0) {}
                d.store(true, Ordering::SeqCst);
            }
        });
        (url, connected, closed)
    }

    #[gpui::test]
    fn a_busy_tick_skips_and_auto_fetch_updates_the_current_workspace_quietly(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        let editor = sb.clone_pair("editor");
        let path = work.display().to_string();
        sb.state.add_folder(None, path.clone()).unwrap();
        let id = sb.state.save_workspace("Other".into(), None).unwrap();
        sb.state
            .add_folder(Some(id.clone()), other.display().to_string())
            .unwrap();
        sb.commit(&editor, "f", "remote", "remote");
        sb.git(&editor, &["push", "-q"]);

        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| {
            !crate::invalidate::rescanning(cx) && crate::settings::loaded(cx)
        });
        let fetched = cx.update(|cx| {
            let scope = Workspace::get(cx).scope().clone();
            let repo = path.clone();
            let resource = resource::named(
                cx,
                scope,
                "fetch status".into(),
                Policy {
                    fresh_for: None,
                    poll: None,
                },
                vec![On::Fetched(path.clone())],
                move |scope, cx| scope.status(cx, repo.clone()),
            );
            Interest::new(resource, cx)
        });
        let behind = |cx: &App| Repo::get(cx, &path)?.status().map(|s| s.behind);
        assert_eq!(cx.read(behind), Some(0));
        cx.update(|cx| set_manual_batch(true, cx));
        advance(cx, 300);
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batches.is_empty()));
        assert_eq!(cx.read(behind), Some(0));
        cx.update(|cx| set_manual_batch(false, cx));
        let prune = cx.update(|cx| {
            Activity::global(cx).update(cx, |a, cx| {
                a.run_op(
                    &path,
                    "Prune",
                    |core, id, _| {
                        core.op(id, |c| {
                            while !c.load(Ordering::SeqCst) {
                                std::thread::yield_now();
                            }
                        })
                    },
                    cx,
                )
            })
        });
        assert!(cx.read(manual_busy));
        advance(cx, 300);
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batches.is_empty()));
        drop(prune);
        cx.run_until_parked();
        assert!(!cx.read(manual_busy));
        advance(cx, 299);
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batches.is_empty()));
        advance(cx, 1);
        wait_until(cx, |cx| behind(cx) == Some(1));
        wait_until(cx, |cx| {
            fetched
                .read(cx)
                .value
                .as_ref()
                .is_some_and(|s| s.behind == 1)
        });

        let idle = |cx: &App| cx.global::<AutoFetch>().batches.is_empty();
        wait_until(cx, idle);
        cx.run_until_parked();
        let loads = cx.read(|cx| fetched.read(cx).loads());
        advance(cx, 300);
        assert!(!cx.read(idle));
        wait_until(cx, idle);
        cx.run_until_parked();
        assert!(!cx.read(|cx| crate::invalidate::status_loading(cx, &path)));
        assert_eq!(
            cx.read(|cx| fetched.read(cx).loads()),
            loads,
            "nothing came"
        );
        assert_eq!(
            api::repo_status(&state, other.to_str().unwrap())
                .unwrap()
                .behind,
            0
        );
        cx.read(|cx| {
            let a = Activity::global(cx).read(cx);
            assert!(a.ops.is_empty() && a.notices.is_empty());
        });

        let mut client = cx.new_app();
        let _dir = crate::boot(&mut client);
        let _looks = cx.read(|host| {
            client.update(|cx| crate::remote::Remote::loopback("host".into(), id, host, cx))
        });
        wait_until(cx, |cx| open(cx).len() == 2);
        cx.run_until_parked();
        advance(cx, 300);
        wait_until(cx, |_| {
            api::repo_status(&state, other.to_str().unwrap()).is_ok_and(|s| s.behind == 1)
        });
    }

    #[gpui::test]
    fn only_the_repository_that_was_turned_on_is_fetched(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let missing = sb.path("missing.git").display().to_string();
        let [on, off] = ["on", "off"].map(|name| {
            let repo = sb.clone_pair(name);
            sb.git(&repo, &["remote", "set-url", "origin", &missing]);
            let path = repo.display().to_string();
            sb.state.add_folder(None, path.clone()).unwrap();
            path
        });
        set_seconds(&sb.state, 0).unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let edit = ExceptionEdit::Fetch(Some(true));
        repo_defaults::edit_exception(&sb.state, &ws, &on, edit).unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| {
            !crate::invalidate::rescanning(cx) && crate::settings::loaded(cx)
        });
        let failed =
            |cx: &App, path: &str| Repo::get(cx, path).is_some_and(|r| r.last_sync.is_some());
        advance(cx, 300);
        wait_until(cx, |cx| failed(cx, &on));
        assert!(!cx.read(|cx| failed(cx, &off)));
    }

    #[gpui::test]
    fn an_enabled_interval_reports_a_repo_error_and_success_clears_it(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let path = work.display().to_string();
        sb.state.add_folder(None, path.clone()).unwrap();
        set_seconds(&sb.state, 0).unwrap();
        let missing = sb.path("missing.git");
        sb.git(
            &work,
            &["remote", "set-url", "origin", missing.to_str().unwrap()],
        );
        let Sandbox { dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| {
            !crate::invalidate::rescanning(cx) && crate::settings::loaded(cx)
        });
        let failed = |cx: &App| Repo::get(cx, &path).is_some_and(|r| r.last_sync.is_some());
        advance(cx, 600);
        assert!(!cx.read(failed));
        let save = cx.update(|cx| blocking::run(cx, move || set_seconds(&state, 2)));
        cx.foreground_executor().block_test(save).unwrap();
        wait_until(cx, |cx| cx.global::<AutoFetch>().seconds == 2);
        advance(cx, 2);
        wait_until(cx, failed);
        let core = cx.read(|cx| crate::core(cx).clone());
        let remote = dir.path().join("origin.git");
        let args = ["remote", "set-url", "origin", remote.to_str().unwrap()];
        detached_core::git::runner::out(
            &core.env(),
            &work,
            &args,
            detached_core::git::runner::Kind::Write,
        )
        .unwrap();
        advance(cx, 2);
        wait_until(cx, |cx| !failed(cx));
        cx.read(|cx| assert!(Activity::global(cx).read(cx).notices.is_empty()));
    }

    #[gpui::test]
    fn disabling_or_switching_workspaces_cancels_an_in_flight_batch(cx: &mut TestAppContext) {
        let (url1, conn1, closed1) = silent_remote();
        let (url2, conn2, closed2) = silent_remote();
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        let (path, other_path) = (work.display().to_string(), other.display().to_string());
        for (repo, url) in [(&work, url1.as_str()), (&other, url2.as_str())] {
            sb.git(repo, &["remote", "set-url", "origin", url]);
            sb.git(repo, &["config", "remote.origin.proxy", ""]);
        }
        sb.state.add_folder(None, path.clone()).unwrap();
        let other_id = sb.state.save_workspace("Other".into(), None).unwrap();
        sb.state
            .add_folder(Some(other_id.clone()), other_path.clone())
            .unwrap();

        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| {
            !crate::invalidate::rescanning(cx) && crate::settings::loaded(cx)
        });
        let orig_repo = cx.read(|cx| Workspace::get(cx).repo(&path).unwrap().clone());
        advance(cx, 300);
        wait_until(cx, |_| conn1.load(Ordering::SeqCst));

        cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.switch(other_id.clone(), cx));
        });
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batches.is_empty()));
        wait_until(cx, |_| closed1.load(Ordering::SeqCst));
        wait_until(cx, |cx| {
            !crate::invalidate::rescanning(cx)
                && Workspace::get(cx).local_id().workspace == other_id
        });
        assert!(orig_repo.read_with(cx, |r, _| r.last_sync.is_none()));

        advance(cx, 300);
        wait_until(cx, |_| conn2.load(Ordering::SeqCst));
        let save = cx.update(|cx| blocking::run(cx, move || set_seconds(&state, 0)));
        cx.foreground_executor().block_test(save).unwrap();
        wait_until(cx, |cx| cx.global::<AutoFetch>().seconds == 0);
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batches.is_empty()));
        wait_until(cx, |_| closed2.load(Ordering::SeqCst));
        assert!(
            cx.read(|cx| { Repo::get(cx, &other_path).is_some_and(|r| r.last_sync.is_none()) })
        );
    }

    #[gpui::test]
    fn manual_sync_and_auto_fetch_share_last_sync_and_status_clears_divergence(
        cx: &mut TestAppContext,
    ) {
        use detached_core::types::PullResult;

        use crate::repo::SyncError;

        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let editor = sb.clone_pair("editor");
        let path = work.display().to_string();
        sb.state.add_folder(None, path.clone()).unwrap();
        set_seconds(&sb.state, 2).unwrap();
        let missing = sb.path("missing.git");
        sb.git(
            &work,
            &["remote", "set-url", "origin", missing.to_str().unwrap()],
        );
        let Sandbox { dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| {
            !crate::invalidate::rescanning(cx) && crate::settings::loaded(cx)
        });
        let git = |repo: &std::path::Path, args: &[&str]| {
            detached_core::git::runner::out(
                &state.env(),
                repo,
                args,
                detached_core::git::runner::Kind::Write,
            )
            .unwrap()
        };
        let origin = dir.path().join("origin.git");
        let sync_err = |cx: &App| Repo::get(cx, &path).and_then(|r| r.last_sync.clone());

        // Auto-fetch fails, then a manual fetch clears it.
        advance(cx, 2);
        wait_until(cx, |cx| {
            matches!(sync_err(cx), Some(SyncError::AutoFetch(_)))
        });
        git(
            &work,
            &["remote", "set-url", "origin", origin.to_str().unwrap()],
        );
        let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
        let fetch = cx.read(|cx| scope.sync(cx, path.clone(), SyncOp::Fetch));
        cx.foreground_executor().block_test(fetch).unwrap();
        assert_eq!(cx.read(sync_err), None);

        // Manual fetch fails, then auto-fetch clears it silently.
        git(
            &work,
            &["remote", "set-url", "origin", missing.to_str().unwrap()],
        );
        let fetch = cx.read(|cx| scope.sync(cx, path.clone(), SyncOp::Fetch));
        assert!(cx.foreground_executor().block_test(fetch).is_err());
        assert!(matches!(cx.read(sync_err), Some(SyncError::Failed(_))));
        git(
            &work,
            &["remote", "set-url", "origin", origin.to_str().unwrap()],
        );
        advance(cx, 2);
        wait_until(cx, |cx| sync_err(cx).is_none());
        cx.read(|cx| assert!(Activity::global(cx).read(cx).notices.is_empty()));

        // Stop auto-fetch, then diverge and verify status refresh clears Diverged once fixed.
        let stop = {
            let state = state.clone();
            cx.update(|cx| blocking::run(cx, move || set_seconds(&state, 0)))
        };
        cx.foreground_executor().block_test(stop).unwrap();
        wait_until(cx, |cx| cx.global::<AutoFetch>().seconds == 0);
        std::fs::write(work.join("local.txt"), "local\n").unwrap();
        git(&work, &["add", "local.txt"]);
        git(&work, &["commit", "-qm", "local"]);
        std::fs::write(editor.join("remote.txt"), "remote\n").unwrap();
        git(&editor, &["add", "remote.txt"]);
        git(&editor, &["commit", "-qm", "remote"]);
        git(&editor, &["push", "-q"]);
        let pull = cx.read(|cx| scope.sync(cx, path.clone(), SyncOp::Pull));
        assert!(matches!(
            cx.foreground_executor().block_test(pull).unwrap(),
            Some(PullResult::Diverged {
                ahead: 1,
                behind: 1
            })
        ));
        assert!(matches!(cx.read(sync_err), Some(SyncError::Diverged(_))));
        let refresh = cx.update(|cx| crate::invalidate::status(cx, &path));
        cx.foreground_executor().block_test(refresh);
        assert!(matches!(cx.read(sync_err), Some(SyncError::Diverged(_))));

        git(&work, &["reset", "--hard", "origin/main"]);
        let refresh = cx.update(|cx| crate::invalidate::status(cx, &path));
        cx.foreground_executor().block_test(refresh);
        assert_eq!(cx.read(sync_err), None);
    }
}
