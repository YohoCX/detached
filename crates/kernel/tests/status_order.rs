//! A status load begun before `invalidate::status` is dropped, held open by filling core's pool
//! of threads; in a binary of its own, since the pool is the process's.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Barrier, RwLock, mpsc};
use std::time::Duration;

use detached_core::git::runner::{Kind, out};
use detached_core::git::testutil::Sandbox;
use detached_core::testutil::scaled;
use detached_kernel::repo::Repo;
use detached_kernel::settings::Settings;
use detached_kernel::workspace::{Event, Workspace};
use detached_kernel::{blocking, invalidate, wait_until};
use gpui::{App, TestAppContext};

#[gpui::test]
fn a_status_load_begun_before_invalidate_cannot_overwrite_a_newer_one(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.path("repos/a");
    std::fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q"]);
    sb.commit(&repo, "f", "x\n", "initial");
    let repos = sb.path("repos");
    let Sandbox { dir: _dir, state } = sb;
    state.add_folder(None, repos.display().to_string()).unwrap();
    let env = state.env();
    let core = Arc::new(state);
    cx.update(|cx| detached_kernel::init(core, cx));
    wait_until(cx, |cx| {
        let loaded = Workspace::get(cx)
            .repos()
            .first()
            .and_then(|r| Repo::get(cx, &r.path))
            .and_then(|r| r.status())
            .is_some();
        loaded && !invalidate::rescanning(cx) && !Settings::get(cx).workspaces.is_empty()
    });
    let path = cx.read(|cx| Workspace::get(cx).repos()[0].path.clone());
    let branch = |cx: &App| {
        Repo::get(cx, &path)
            .unwrap()
            .status()
            .unwrap()
            .branch
            .clone()
    };
    assert_eq!(cx.read(branch).as_deref(), Some("main"));
    wait_until(cx, |cx| !invalidate::status_loading(cx, &path));

    // Hold every pool thread so the stale load cannot finish before its marker is queued.
    let ready = Arc::new(Barrier::new(blocking::THREADS + 1));
    let (go_one, wait_one) = mpsc::channel::<()>();
    let rest = Arc::new(RwLock::new(()));
    let hold_rest = rest.write().unwrap();
    let mut blocked = Vec::with_capacity(blocking::THREADS);
    {
        let ready = ready.clone();
        blocked.push(cx.update(|cx| {
            blocking::run(cx, move || {
                ready.wait();
                wait_one.recv().unwrap();
            })
        }));
    }
    for _ in 1..blocking::THREADS {
        let (ready, rest) = (ready.clone(), rest.clone());
        blocked.push(cx.update(|cx| {
            blocking::run(cx, move || {
                ready.wait();
                drop(rest.read().unwrap());
            })
        }));
    }
    ready.wait();

    let seen = Rc::new(RefCell::new(Vec::new()));
    let observations = seen.clone();
    let status_path = path.clone();
    let repo_entity = cx.read(|cx| Workspace::get(cx).repo(&path).unwrap().clone());
    let _repo_sub = cx.update(|cx| {
        cx.observe(&repo_entity, move |r, cx| {
            let loading = invalidate::status_loading(cx, &status_path);
            let branch = r.read(cx).status().and_then(|s| s.branch.clone());
            observations.borrow_mut().push((loading, branch));
        })
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let publications = events.clone();
    let workspace = cx.read(Workspace::global);
    let _ws_sub = cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &Event, cx| {
            if let Event::Status(repo) = event {
                let branch = Repo::get(cx, repo)
                    .and_then(|repo| repo.status())
                    .and_then(|status| status.branch.clone());
                publications.borrow_mut().push((repo.clone(), branch));
            }
        })
    });

    let git = |args: &[&str]| out(&env, Path::new(&path), args, Kind::Write).unwrap();
    git(&["switch", "-qc", "old"]);
    let stale = cx.update(|cx| invalidate::status(cx, &path));
    cx.run_until_parked();
    let (ran, load_done) = mpsc::channel();
    let _marker = cx.update(|cx| blocking::run(cx, move || ran.send(()).unwrap()));
    go_one.send(()).unwrap();
    load_done
        .recv_timeout(scaled(Duration::from_secs(30)))
        .expect("the stale load ran");

    git(&["switch", "-q", "main"]);
    let fresh = cx.update(|cx| invalidate::status(cx, &path));
    drop(hold_rest);
    cx.foreground_executor().block_test(stale);
    assert_eq!(cx.read(branch).as_deref(), Some("main"));
    cx.foreground_executor().block_test(fresh);
    cx.run_until_parked();

    let seen = seen.borrow();
    let mut loading: Vec<_> = seen.iter().map(|(loading, _)| *loading).collect();
    loading.dedup();
    assert_eq!(loading, [true, false]);
    assert!(
        seen.iter()
            .all(|(_, branch)| branch.as_deref() == Some("main")),
        "a repository observer saw a stale branch: {seen:?}"
    );
    assert_eq!(*events.borrow(), [(path, Some("main".to_string()))]);
    drop(blocked);
}
