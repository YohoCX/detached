use std::{collections::HashSet, time::Duration};

use detached_core::{api, error::Error, git::pull::auto_fetch_seconds};
use futures::{StreamExt, stream};
use gpui::{App, Global, Task};

use crate::activity::Activity;
use crate::blocking::{self, QueryId};
use crate::calls::ScopeId;
use crate::repo::Repo;
use crate::settings::Settings;
use crate::workspace::Workspace;

#[derive(Default)]
struct AutoFetch {
    seconds: u32,
    timer: Option<Task<()>>,
    batch: Option<(String, Task<()>)>,
    manual_batch: bool,
}

impl Global for AutoFetch {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(AutoFetch::default());
    cx.observe(&Settings::global(cx), |_, cx| {
        let seconds = auto_fetch_seconds(Settings::get(cx));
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
            state.batch = None;
        }
    })
    .detach();
    cx.observe(&Workspace::global(cx), |w, cx| {
        let (current, wanted) = {
            let w = w.read(cx);
            (w.local_id().workspace.clone(), w.wanted())
        };
        let state = cx.global_mut::<AutoFetch>();
        if let Some((ws, _)) = &state.batch
            && (*ws != current || wanted.as_deref() != Some(ws.as_str()))
        {
            state.batch = None;
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        let state = cx.global_mut::<AutoFetch>();
        state.timer = None;
        state.batch = None;
        std::future::ready(())
    })
    .detach();
}

pub(crate) fn cancel_except(workspace: &str, cx: &mut App) {
    if cx.try_global::<AutoFetch>().is_some_and(|s| {
        s.batch
            .as_ref()
            .is_some_and(|(ws, _)| ws.as_str() != workspace)
    }) {
        cx.global_mut::<AutoFetch>().batch = None;
    }
}

pub fn set_manual_batch(running: bool, cx: &mut App) {
    cx.global_mut::<AutoFetch>().manual_batch = running;
}

fn manual_busy(cx: &App) -> bool {
    cx.global::<AutoFetch>().manual_batch
        || Activity::global(cx)
            .read(cx)
            .ops
            .iter()
            .any(|op| matches!(op.label.as_str(), "Fetch" | "Pull" | "Prune"))
}

fn tick(cx: &mut App) {
    let w = Workspace::get(cx);
    let scope = w.local_id();
    if scope.workspace.is_empty()
        || w.wanted().as_ref() != Some(&scope.workspace)
        || manual_busy(cx)
        || cx.global::<AutoFetch>().batch.is_some()
    {
        return;
    }
    let scope = scope.clone();
    let batch_ws = scope.workspace.clone();
    let (mains, linked): (Vec<_>, Vec<_>) = w
        .local_repos()
        .iter()
        .partition(|r| r.worktree_of.is_none());
    let mut seen = HashSet::new();
    let repos: Vec<_> = mains
        .into_iter()
        .chain(linked)
        .filter(|r| seen.insert(w.path_key_in(&scope, r.worktree_of.as_deref().unwrap_or(&r.path))))
        .map(|r| r.path.clone())
        .collect();
    if repos.is_empty() {
        return;
    }
    let batch = crate::spawn(cx, async move |cx| {
        stream::iter(repos)
            .map(|repo| {
                let scope = &scope;
                let cx = &*cx;
                async move {
                    let job = cx.update(|cx| {
                        let w = Workspace::get(cx);
                        if w.local_id() != scope
                            || w.wanted().as_ref() != Some(&scope.workspace)
                            || !w.local_repos().iter().any(|r| r.path == repo)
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
        cx.update(|cx| cx.global_mut::<AutoFetch>().batch = None);
    });
    cx.global_mut::<AutoFetch>().batch = Some((batch_ws, batch));
}

fn finish(scope: &ScopeId, repo: &str, result: detached_core::error::Result<bool>, cx: &mut App) {
    if matches!(result, Ok(false) | Err(Error::Cancelled)) {
        return;
    }
    let error = result.err().map(|e| format!("Auto-fetch: {e}"));
    Repo::update_in(cx, scope, repo, |r, cx| {
        if r.auto_fetch_error != error {
            r.auto_fetch_error = error;
            cx.notify();
        }
    });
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

    use detached_core::git::{pull::set_auto_fetch_seconds, testutil::Sandbox};
    use gpui::TestAppContext;

    use super::*;
    use crate::resource::{self, Interest, On, Policy};
    use crate::wait_until;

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
            .add_folder(Some(id), other.display().to_string())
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
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batch.is_none()));
        assert_eq!(cx.read(behind), Some(0));
        cx.update(|cx| set_manual_batch(false, cx));
        advance(cx, 299);
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batch.is_none()));
        advance(cx, 1);
        wait_until(cx, |cx| behind(cx) == Some(1));
        wait_until(cx, |cx| {
            fetched
                .read(cx)
                .value
                .as_ref()
                .is_some_and(|s| s.behind == 1)
        });
        assert_eq!(
            api::repo_status(&state, other.to_str().unwrap())
                .unwrap()
                .behind,
            0
        );
        cx.read(|cx| {
            let a = Activity::global(cx).read(cx);
            assert!(a.ops.is_empty() && a.notices.is_empty() && a.message.is_none());
        });
    }

    #[gpui::test]
    fn an_enabled_interval_reports_a_repo_error_and_success_clears_it(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let path = work.display().to_string();
        sb.state.add_folder(None, path.clone()).unwrap();
        set_auto_fetch_seconds(&sb.state, 0).unwrap();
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
        let failed = |cx: &App| Repo::get(cx, &path).is_some_and(|r| r.auto_fetch_error.is_some());
        advance(cx, 600);
        assert!(!cx.read(failed));
        let save = cx.update(|cx| blocking::run(cx, move || set_auto_fetch_seconds(&state, 2)));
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
    fn disabling_auto_fetch_cancels_an_in_flight_batch(cx: &mut TestAppContext) {
        let (url, connected, closed) = silent_remote();
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let path = work.display().to_string();
        sb.git(&work, &["remote", "set-url", "origin", &url]);
        sb.git(&work, &["config", "remote.origin.proxy", ""]);
        sb.state.add_folder(None, path.clone()).unwrap();

        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| {
            !crate::invalidate::rescanning(cx) && crate::settings::loaded(cx)
        });
        advance(cx, 300);
        wait_until(cx, |_| connected.load(Ordering::SeqCst));
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batch.is_some()));

        let save = cx.update(|cx| blocking::run(cx, move || set_auto_fetch_seconds(&state, 0)));
        cx.foreground_executor().block_test(save).unwrap();
        wait_until(cx, |cx| cx.global::<AutoFetch>().seconds == 0);
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batch.is_none()));
        wait_until(cx, |_| closed.load(Ordering::SeqCst));
        assert!(cx.read(|cx| Repo::get(cx, &path).is_some_and(|r| r.auto_fetch_error.is_none())));
    }

    #[gpui::test]
    fn switching_workspaces_cancels_an_in_flight_batch(cx: &mut TestAppContext) {
        let (url, connected, closed) = silent_remote();
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        let path = work.display().to_string();
        sb.git(&work, &["remote", "set-url", "origin", &url]);
        sb.git(&work, &["config", "remote.origin.proxy", ""]);
        sb.state.add_folder(None, path.clone()).unwrap();
        let other_id = sb.state.save_workspace("Other".into(), None).unwrap();
        sb.state
            .add_folder(Some(other_id.clone()), other.display().to_string())
            .unwrap();

        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state, cx));
        wait_until(cx, |cx| {
            !crate::invalidate::rescanning(cx) && crate::settings::loaded(cx)
        });
        let orig_repo = cx.read(|cx| Workspace::get(cx).repo(&path).unwrap().clone());
        advance(cx, 300);
        wait_until(cx, |_| connected.load(Ordering::SeqCst));
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batch.is_some()));

        cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.switch(other_id.clone(), cx));
        });
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batch.is_none()));
        wait_until(cx, |_| closed.load(Ordering::SeqCst));
        wait_until(cx, |cx| {
            !crate::invalidate::rescanning(cx)
                && Workspace::get(cx).local_id().workspace == other_id
        });
        assert!(orig_repo.read_with(cx, |r, _| r.auto_fetch_error.is_none()));
    }

    #[gpui::test]
    fn prune_counts_as_busy_and_dropping_an_op_resumes_auto_fetch(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let editor = sb.clone_pair("editor");
        let path = work.display().to_string();
        sb.state.add_folder(None, path.clone()).unwrap();
        sb.commit(&editor, "f", "remote", "remote");
        sb.git(&editor, &["push", "-q"]);

        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state, cx));
        wait_until(cx, |cx| {
            !crate::invalidate::rescanning(cx) && crate::settings::loaded(cx)
        });
        let behind = |cx: &App| Repo::get(cx, &path)?.status().map(|s| s.behind);
        assert_eq!(cx.read(behind), Some(0));

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let prune = cx.update(|cx| {
            Activity::global(cx).update(cx, |a, cx| {
                a.run_op(
                    &path,
                    "Prune",
                    move |core, id, _| {
                        core.op(id, |cancel| {
                            let _ = started_tx.send(());
                            while !cancel.load(Ordering::SeqCst) {
                                std::thread::yield_now();
                            }
                            let _ = done_tx.send(());
                        })
                    },
                    cx,
                )
            })
        });
        started_rx.recv().unwrap();
        assert!(cx.read(manual_busy));
        advance(cx, 300);
        assert!(cx.read(|cx| cx.global::<AutoFetch>().batch.is_none()));
        assert_eq!(cx.read(behind), Some(0));

        drop(prune);
        cx.run_until_parked();
        done_rx
            .recv_timeout(detached_core::testutil::scaled(Duration::from_secs(5)))
            .unwrap();
        assert!(!cx.read(manual_busy));
        advance(cx, 300);
        wait_until(cx, |cx| behind(cx) == Some(1));
    }
}
