//! A status load begun before `invalidate::status` is dropped, held open by filling core's pool
//! of threads; in a binary of its own, since the pool is the process's.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Barrier, RwLock, mpsc};
use std::time::{Duration, Instant};

use detached_core::git::runner::{Kind, out};
use detached_core::git::testutil::Sandbox;
use detached_core::testutil::scaled;
use detached_kernel::repo::Repo;
use detached_kernel::settings::Settings;
use detached_kernel::workspace::{Event, Workspace};
use detached_kernel::{blocking, invalidate};
use gpui::{App, TestAppContext};

fn wait_until(cx: &mut TestAppContext, done: impl Fn(&App) -> bool) {
    cx.executor().allow_parking();
    let start = Instant::now();
    while !cx.read(&done) {
        assert!(
            start.elapsed() < scaled(Duration::from_secs(30)),
            "timed out"
        );
        let tick = cx.executor().timer(Duration::from_millis(10));
        cx.foreground_executor().block_test(tick);
    }
}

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
    let seen = Rc::new(RefCell::new(Vec::new()));
    let branches = seen.clone();
    let repo_entity = cx.read(|cx| Workspace::get(cx).repo(&path).unwrap().clone());
    let _repo_sub = cx.update(|cx| {
        cx.observe(&repo_entity, move |r, cx| {
            let branch = r.read(cx).status().and_then(|s| s.branch.clone());
            branches.borrow_mut().push(branch);
        })
    });
    let events = Rc::new(Cell::new(0usize));
    let count = events.clone();
    let workspace = cx.read(Workspace::global);
    let _ws_sub = cx.update(|cx| {
        cx.subscribe(&workspace, move |_, e: &Event, _| {
            if matches!(e, Event::Status(_)) {
                count.set(count.get() + 1);
            }
        })
    });

    let fresh = cx.update(|cx| invalidate::status(cx, &path));
    drop(hold_rest);
    cx.foreground_executor().block_test(stale);
    assert_eq!(cx.read(branch).as_deref(), Some("main"));
    cx.foreground_executor().block_test(fresh);
    cx.run_until_parked();

    assert_eq!(*seen.borrow(), [Some("main".to_string())]);
    assert_eq!(events.get(), 1);
    drop(blocked);
}
