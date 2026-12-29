use std::sync::Arc;

use detached_core::watch::Batch;
use gpui::TestAppContext;

use super::watching::changed;
use super::*;
use crate::activity::Level;
use crate::wait_until;

#[cfg(unix)]
#[gpui::test]
fn waiting_and_council_share_rounds_for_a_checkout_alias(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;
    use futures::channel::mpsc;

    use super::watching::Watched;

    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "repo"]);
    sb.commit(&sb.path("repo"), "f", "base\n", "initial");
    let alias = sb.path("alias");
    std::os::unix::fs::symlink(sb.path("repo"), &alias).unwrap();
    let alias = alias.display().to_string();
    sb.state.add_folder(None, alias.clone()).unwrap();
    let other = sb.state.save_workspace("Other".into(), None).unwrap();
    cx.update(|cx| crate::init(Arc::new(sb.state), cx));
    wait_until(cx, |cx| crate::settings::loaded(cx) && !rescanning(cx));
    let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());
    let rounds = cx.update(|cx| crate::council::rounds(cx, &alias));
    wait_until(cx, |cx| {
        waiting::Waiting::get(cx).rounds(&alias, cx).is_some()
    });
    cx.read(|cx| {
        let indexed = waiting::Waiting::get(cx).rounds(&alias, cx).unwrap();
        assert!(std::ptr::eq(
            indexed,
            rounds.read(cx).value.as_ref().unwrap()
        ));
    });
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx)));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(&other) && !rescanning(cx)
    });
    let path = cx.read(|cx| Workspace::get(cx).path_key_in(&scope, &alias).to_owned());
    cx.read(|cx| {
        let watched = Watched::new(cx);
        assert!(watched.targets[&path].contains(&(scope.clone(), alias.clone())));
        assert!(watched.worktrees.is_empty());
    });
    let (tx, mut updates) = mpsc::unbounded();
    let _client = cx.update(|cx| {
        let client = watch_client(scope.clone(), move |on| _ = tx.unbounded_send(on), cx);
        assert!(held_watches(&scope, cx).is_empty());
        refs(cx, &scope, &alias);
        assert!(rounds.read(cx).loading());
        client
    });
    assert!(updates.try_recv().unwrap() == On::Refs(path));
}

#[cfg(unix)]
#[gpui::test]
fn host_edits_reload_two_clients_and_closing_one_preserves_the_other_watch(
    cx: &mut TestAppContext,
) {
    use detached_core::git::testutil::Sandbox;

    use crate::remote::{LinkState, Remote};
    use crate::resource::{Interest, Policy};

    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "repo"]);
    let path = sb.path("repo");
    sb.commit(&path, "f", "base\n", "initial");
    let repo = path.display().to_string();
    let file = path.join("f");
    sb.state.add_folder(None, repo.clone()).unwrap();
    let other = sb.state.save_workspace("Other".into(), None).unwrap();
    let mut host = cx.new_app();
    host.update(|cx| crate::init(Arc::new(sb.state), cx));
    wait_until(&mut host, |cx| {
        crate::settings::loaded(cx) && !rescanning(cx)
    });
    let local = host.read(|cx| Workspace::get(cx).local_id().clone());
    host.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx));
    });
    wait_until(&mut host, |cx| {
        Workspace::get(cx).local_id().workspace == other && !rescanning(cx)
    });
    let _first_dir = crate::boot(cx);
    let mut second = cx.new_app();
    let _second_dir = crate::boot(&mut second);
    let connect = |host: &TestAppContext, app: &mut TestAppContext| {
        let remote = host.read(|server| {
            app.update(|cx| Remote::loopback("host".into(), local.workspace.clone(), server, cx))
        });
        wait_until(app, |cx| remote.read(cx).state() == &LinkState::Online);
        remote
    };
    let first = connect(&host, cx);
    let last = connect(&host, &mut second);
    let file_interest = cx.update(|cx| {
        let scope = first.read(cx).scope().clone();
        let repo = repo.clone();
        let r = resource::named(
            cx,
            scope,
            "file counts".into(),
            Policy {
                fresh_for: None,
                poll: None,
            },
            vec![On::File(file.display().to_string())],
            move |scope, cx| scope.compare_line_counts(cx, repo.clone(), None),
        );
        Interest::new(r, cx)
    });
    let repo_interest = second.update(|cx| {
        let scope = last.read(cx).scope().id().clone();
        Workspace::global(cx).update(cx, |w, cx| w.switch_scope(&scope, cx));
        let r = crate::repo::compare_line_counts(cx, &repo, None);
        Interest::new(r, cx)
    });
    let repo_watch = WatchPath::Repo(repo.clone());
    let file_watch = WatchPath::File(file.display().to_string());
    let _shared_repo = cx.update(|cx| {
        let scope = first.read(cx).scope().id().clone();
        hold(scope, [repo_watch.clone()].into(), cx)
    });
    wait_until(&mut host, |cx| {
        held_watches(&local, cx) == [repo_watch.clone(), file_watch.clone()].into() && watching(cx)
    });
    std::fs::write(&file, "base\none\n").unwrap();
    let lines = |i: &Interest<detached_core::types::WorkingLineCounts>, cx: &App| {
        i.read(cx)
            .value
            .as_ref()
            .and_then(|counts| counts.get("f"))
            .copied()
            .flatten()
    };
    crate::wait_watched(cx, |cx| lines(&file_interest, cx) == Some((1, 0)));
    crate::wait_watched(&mut second, |cx| lines(&repo_interest, cx) == Some((1, 0)));

    drop(first);
    cx.update(|_| {});
    wait_until(&mut host, |cx| {
        held_watches(&local, cx) == [repo_watch.clone()].into() && watching(cx)
    });
    let mirrored_status = |cx: &App| Repo::get(cx, &repo).and_then(|r| r.status.clone());
    crate::wait_on(
        &mut second,
        std::time::Duration::from_secs(30),
        |cx| {
            (
                mirrored_status(cx),
                host.read(|cx| Repo::get_in(cx, &local, &repo).and_then(|r| r.status.clone())),
            )
        },
        |(status, _)| {
            status
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .is_some_and(|s| s.changes.len() == 1)
        },
    );
    let before = second.read(mirrored_status);
    std::fs::write(&file, "base\none\ntwo\n").unwrap();
    crate::wait_watched(&mut second, |cx| lines(&repo_interest, cx) == Some((2, 0)));
    assert_eq!(second.read(mirrored_status), before);
    assert_eq!(cx.read(|cx| lines(&file_interest, cx)), Some((1, 0)));

    let first = connect(&host, cx);
    wait_until(cx, |cx| lines(&file_interest, cx) == Some((2, 0)));
    wait_until(&mut host, |cx| {
        held_watches(&local, cx).contains(&file_watch) && watching(cx)
    });
    drop(first);
    cx.update(|_| {});
    drop(last);
    second.update(|_| {});
    crate::wait_on(
        &mut host,
        std::time::Duration::from_secs(30),
        |cx| (held_watches(&local, cx), watching(cx)),
        |(paths, ready)| paths.is_empty() && *ready,
    );
    host.read(|cx| {
        let watch = cx.global::<Watch>().applied.as_ref().unwrap();
        assert!(watch.worktrees.is_empty());
    });
}

#[gpui::test]
fn a_refused_watch_raises_one_warning(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    cx.update(|cx| {
        watch(cx);
        for _ in 0..2 {
            changed(
                cx,
                Batch {
                    errors: ["watch refused for settings".into()].into(),
                    ..Batch::default()
                },
            );
        }
        let notices = &Activity::global(cx).read(cx).notices;
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].level, Level::Warn);
        assert_eq!(notices[0].title, "File watching is incomplete");
        assert_eq!(
            notices[0].body.as_deref(),
            Some("watch refused for settings")
        );
    });
}

#[gpui::test]
fn activation_loads_the_statuses_loaded_before_the_window_went_away_and_a_rescan_all(
    cx: &mut TestAppContext,
) {
    let sb = detached_core::git::testutil::Sandbox::new();
    let repo = sb.path("ws/a");
    std::fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q"]);
    let detached_core::git::testutil::Sandbox { dir: _dir, state } = sb;
    state
        .add_folder(None, repo.parent().unwrap().display().to_string())
        .unwrap();
    cx.update(|cx| crate::init(std::sync::Arc::new(state), cx));
    wait_until(cx, |cx| {
        !rescanning(cx) && cx.try_global::<Loaded>().is_some()
    });
    let loads = std::rc::Rc::new(std::cell::Cell::new(0));
    let n = loads.clone();
    let _s = cx.update(|cx| {
        cx.subscribe(&Workspace::global(cx), move |_, e, _| {
            if matches!(e, crate::workspace::Event::Status(_)) {
                n.set(n.get() + 1)
            }
        })
    });
    let run = |cx: &mut TestAppContext, f: fn(&mut App)| {
        cx.update(f);
        wait_until(cx, |cx| !rescanning(cx));
        loads.get()
    };
    assert_eq!(run(cx, activated), 0);
    cx.update(deactivated);
    assert_eq!(run(cx, activated), 1);
    assert_eq!(run(cx, activated), 1);
    cx.update(deactivated);
    let repo = cx.read(|cx| Workspace::get(cx).repos()[0].path.clone());
    let load = cx.update(|cx| status(cx, &repo));
    cx.foreground_executor().block_test(load);
    assert_eq!(run(cx, activated), 3, "a load while away counts as old");
    assert_eq!(run(cx, rescan), 4);
}

#[gpui::test]
fn a_long_absence_reloads_watched_statuses_once_and_a_short_one_leaves_them_to_the_watcher(
    cx: &mut TestAppContext,
) {
    let sb = detached_core::git::testutil::Sandbox::new();
    let path = sb.path("ws/a");
    std::fs::create_dir_all(&path).unwrap();
    sb.git(&path, &["init", "-q"]);
    sb.commit(&path, "f", "base\n", "initial");
    let file = path.join("f").display().to_string();
    let wt = sb.path("wt").display().to_string();
    sb.git(&path, &["worktree", "add", "-qb", "topic", &wt]);
    let detached_core::git::testutil::Sandbox { dir: _dir, state } = sb;
    state
        .add_folder(None, path.parent().unwrap().display().to_string())
        .unwrap();
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| {
        !rescanning(cx) && cx.try_global::<Loaded>().is_some()
    });
    let (scope, repo) = cx.read(|cx| {
        let w = Workspace::get(cx);
        (w.scope().clone(), w.repos()[0].path.clone())
    });
    let (_repo_watch, _file_interest, file_res) = cx.update(|cx| {
        watch(cx);
        let repo_watch = hold(
            scope.id().clone(),
            [WatchPath::Repo(repo.clone()), WatchPath::Repo(wt.clone())].into(),
            cx,
        );
        let r = resource::named(
            cx,
            scope,
            "watch-file-test".into(),
            crate::resource::Policy {
                fresh_for: None,
                poll: None,
            },
            vec![On::File(file)],
            |_, _| Task::ready(Ok(())),
        );
        let held = crate::resource::Interest::new(r.clone(), cx);
        (repo_watch, held, r)
    });
    wait_until(cx, |cx| {
        watching(cx)
            && !rescanning(cx)
            && !status_loading(cx, &repo)
            && !status_loading(cx, &wt)
            && !file_res.read(cx).loading()
    });
    cx.run_until_parked();
    let file_before = cx.read(|cx| file_res.read(cx).loads());
    let status_loads = std::rc::Rc::new(RefCell::new(Vec::<String>::new()));
    let seen_status = status_loads.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&Workspace::global(cx), move |_, e, _| {
            if let crate::workspace::Event::Status(p) = e {
                seen_status.borrow_mut().push(p.clone());
            }
        })
    });

    for away in [false, true] {
        if away {
            cx.update(deactivated);
        }
        cx.update(activated);
        wait_until(cx, |cx| {
            !rescanning(cx)
                && watching(cx)
                && !status_loading(cx, &repo)
                && !status_loading(cx, &wt)
        });
        cx.run_until_parked();
        assert!(status_loads.borrow().is_empty());
        assert_eq!(cx.read(|cx| file_res.read(cx).loads()), file_before);
    }

    cx.update(deactivated);
    cx.executor().advance_clock(SHORT);
    cx.update(activated);
    wait_until(cx, |cx| {
        !rescanning(cx) && watching(cx) && !status_loading(cx, &repo) && !status_loading(cx, &wt)
    });
    cx.run_until_parked();
    let mut got = status_loads.borrow().clone();
    got.sort();
    let mut want = vec![repo, wt];
    want.sort();
    assert_eq!(got, want);
    assert_eq!(cx.read(|cx| file_res.read(cx).loads()), file_before);
}

#[gpui::test]
fn rescans_called_before_a_pass_starts_fold_into_it(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    cx.update(|cx| {
        (0..3).for_each(|_| rescan(cx));
        let r = cx.global::<Rescan>();
        assert!(r.running && r.again);
    });
    wait_until(cx, |cx| !rescanning(cx));
    assert!(!cx.read(|cx| cx.global::<Rescan>().again));
}

#[gpui::test]
fn older_status_loads_are_rejected_and_other_repos_stay_independent(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let scope = ScopeId::local("workspace".into());
        let a1 = bump_status(cx, &scope, "/a");
        let b1 = bump_status(cx, &scope, "/b");
        let a2 = bump_status(cx, &scope, "/a");
        assert!(!accept_status(cx, &scope, "/a", a1));
        assert!(accept_status(cx, &scope, "/a", a2));
        assert!(accept_status(cx, &scope, "/b", b1));
        // An alias resolving to the canonical key supersedes older loads on it.
        let alias = bump_status(cx, &scope, "/alias");
        assert!(accept_status(cx, &scope, "/b", alias));
        assert!(!accept_status(cx, &scope, "/b", b1));
    });
}

#[gpui::test]
fn watch_dir_notifies_on_edits(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = crate::boot(cx);
    let watched = dir.path().join("themes");
    std::fs::create_dir_all(&watched).unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let count = hits.clone();
    cx.update(|cx| {
        watch_dir(
            &watched,
            move |_| _ = count.fetch_add(1, Ordering::SeqCst),
            cx,
        );
        watch(cx);
    });
    wait_until(cx, watching);
    // What came before it was watched is told once.
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    std::fs::write(watched.join("a.json"), "{}").unwrap();
    crate::wait_watched(cx, |_| hits.load(Ordering::SeqCst) >= 2);
}

#[gpui::test]
fn a_repo_is_read_once_it_is_watched_though_more_is_wanted_by_then(cx: &mut TestAppContext) {
    let sb = detached_core::git::testutil::Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "away"]);
    let repo = sb.path("away").display().to_string();
    let file = sb.path("notes").display().to_string();
    let detached_core::git::testutil::Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    cx.update(watch);
    wait_until(cx, |cx| !rescanning(cx) && watching(cx));
    let scope = cx.read(|cx| Workspace::get(cx).scope().id().clone());
    let wants = [WatchPath::Repo(repo.clone()), WatchPath::File(file)];
    let _held = wants.map(|want| cx.update(|cx| hold(scope.clone(), [want].into(), cx)));
    let read = (scope, repo);
    wait_until(cx, |cx| {
        watching(cx)
            && cx
                .try_global::<Loaded>()
                .is_some_and(|l| l.0.contains_key(&read))
    });
}

#[gpui::test]
fn ref_only_interests_do_not_watch_worktrees(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;

    use super::watching::Watched;
    use crate::resource::{Interest, Policy};

    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "repo"]);
    let path = sb.path("repo");
    sb.commit(&path, "f", "base\n", "initial");
    let repo = path.display().to_string();
    sb.state.add_folder(None, repo.clone()).unwrap();
    let other = sb.state.save_workspace("Other".into(), None).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| crate::settings::loaded(cx) && !rescanning(cx));
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx)));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(&other) && !rescanning(cx)
    });
    let _held = cx.update(|cx| {
        let on = vec![
            On::Head(repo.clone()),
            On::Fetched(repo.clone()),
            On::MrRemote(repo.clone()),
            On::Mrs(repo.clone()),
            On::Pipelines(repo.clone()),
            On::ProcessDefinitions(repo.clone()),
        ];
        let r = resource::named(
            cx,
            scope,
            "ref-only".into(),
            Policy {
                fresh_for: None,
                poll: None,
            },
            on,
            |_, _| Task::ready(Ok(())),
        );
        Interest::new(r, cx)
    });
    cx.read(|cx| {
        let watched = Watched::new(cx);
        assert!(watched.worktrees.is_empty(), "{:?}", watched.worktrees);
    });
}

#[test]
fn find_reads_each_repos_worktrees_once_without_rev_parse() {
    use detached_core::git::testutil::Sandbox;
    use detached_core::sessions::{adopt, archive};

    let sb = Sandbox::new();
    let ws1 = sb.state.save_workspace("Office".into(), None).unwrap();
    let ws2 = sb.state.save_workspace("Home".into(), None).unwrap();
    let api = sb.clone_pair("api");
    let web = sb.clone_pair("web");
    sb.state
        .add_folder(Some(ws1.clone()), api.display().to_string())
        .unwrap();
    sb.state
        .add_folder(Some(ws2.clone()), web.display().to_string())
        .unwrap();
    let make = |ws: &str, repo: &Path, name: &str| {
        let tree = sb.path(name);
        let at = tree.display().to_string();
        sb.git(repo, &["worktree", "add", "-qb", name, &at]);
        adopt(&sb.state, ws, name, &[at]).unwrap()
    };
    let _a1 = make(&ws1, &api, "a1");
    let a2 = make(&ws1, &api, "a2");
    archive(&sb.state, &ws1, &a2.id).unwrap();
    let _w1 = make(&ws2, &web, "w1");

    let trace = sb.path("git.trace");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("GIT_TRACE".into(), trace.display().to_string()));
    let (found, _) = find(&sb.state, vec![]);
    assert_eq!(found.workspaces.len(), 2);
    let ran: Vec<_> = std::fs::read_to_string(&trace)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
        .collect();
    let worktrees = ran.iter().filter(|c| c.starts_with("git worktree")).count();
    let rev_parses = ran
        .iter()
        .filter(|c| c.starts_with("git rev-parse"))
        .count();
    assert!(
        worktrees <= 2,
        "{worktrees} worktree calls:\n{}",
        ran.join("\n")
    );
    assert_eq!(rev_parses, 0, "rev-parse calls:\n{}", ran.join("\n"));
}

#[gpui::test]
fn switching_workspace_does_not_wait_for_in_flight_status_loads(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;

    let sb = Sandbox::new();
    let a = sb.clone_pair("a");
    let b = sb.clone_pair("b");
    let c = sb.clone_pair("c");
    let first = sb.state.save_workspace("First".into(), None).unwrap();
    let second = sb.state.save_workspace("Second".into(), None).unwrap();
    sb.state
        .add_folder(Some(first.clone()), a.display().to_string())
        .unwrap();
    sb.state
        .add_folder(Some(second.clone()), b.display().to_string())
        .unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| {
        !rescanning(cx) && Workspace::get(cx).id() == Some(first.as_str())
    });

    let blocker_key = cx.read(|cx| {
        let w = Workspace::get(cx);
        let scope = w.local_id().clone();
        let path = w.repos()[0].path.clone();
        (scope.clone(), w.path_key_in(&scope, &path).to_owned())
    });
    let (hold_tx, _hold_rx) = oneshot::channel();
    cx.update(|cx| {
        cx.default_global::<Loading>()
            .waiters
            .insert(blocker_key.clone(), vec![hold_tx]);
        rescan(cx);
    });
    wait_until(cx, |cx| {
        cx.try_global::<Loading>()
            .and_then(|l| l.waiters.get(&blocker_key))
            .is_some_and(|w| w.len() >= 2)
    });

    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(second.clone(), cx)));
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| Workspace::get(cx).id().map(str::to_owned)),
        Some(second),
        "already-listed workspace should switch immediately"
    );

    let third = cx.read(|cx| {
        let core = crate::core(cx);
        let id = core.save_workspace("Third".into(), None).unwrap();
        core.add_folder(Some(id.clone()), c.display().to_string())
            .unwrap();
        id
    });
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(third.clone(), cx)));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(third.as_str()) && !rescanning(cx)
    });
    assert_eq!(
        cx.read(|cx| Workspace::get(cx).repos()[0].name.clone()),
        "c"
    );

    cx.update(|cx| {
        cx.default_global::<Loading>().waiters.remove(&blocker_key);
    });
}

#[gpui::test]
fn waiting_shares_rounds_across_worktrees_and_evicts_on_removal(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;
    use detached_core::sessions::{adopt, archive};

    use super::watching::Watched;

    let sb = Sandbox::new();
    let api = sb.clone_pair("api");
    let wt_str = sb.path("wt").display().to_string();
    sb.git(&api, &["worktree", "add", "-qb", "topic", &wt_str]);
    let ws1 = sb.state.save_workspace("One".into(), None).unwrap();
    let ws2 = sb.state.save_workspace("Two".into(), None).unwrap();
    let empty = sb.state.save_workspace("Empty".into(), None).unwrap();
    for ws in [&ws1, &ws2] {
        sb.state
            .add_folder(Some(ws.clone()), api.display().to_string())
            .unwrap();
    }
    let set = adopt(&sb.state, &ws1, "Topic", std::slice::from_ref(&wt_str)).unwrap();
    let wt_path = set.members[0].path.clone();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| !rescanning(cx));
    let api_path = cx.read(|cx| {
        Workspace::get(cx).repos_in(&ScopeId::local(ws1.clone()))[0]
            .path
            .clone()
    });
    wait_until(cx, |cx| {
        waiting::Waiting::get(cx).rounds(&api_path, cx).is_some()
            && waiting::Waiting::get(cx).rounds(&wt_path, cx).is_some()
    });

    let (owner_ws, other_ws, api_key, wt_key) = cx.read(|cx| {
        let (w, waiting) = (Workspace::get(cx), waiting::Waiting::get(cx));
        assert!(std::ptr::eq(
            waiting.rounds(&api_path, cx).unwrap(),
            waiting.rounds(&wt_path, cx).unwrap(),
        ));
        let owner = waiting.places(&api_path)[0].0.clone();
        let other = if owner == ws1 { &ws2 } else { &ws1 }.clone();
        let api_key = w.path_key_in(&ScopeId::local(owner.clone()), &api_path);
        let wt_key = w.path_key_in(&ScopeId::local(ws1.clone()), &wt_path);
        (owner, other, api_key.to_owned(), wt_key.to_owned())
    });
    let (owner_scope, wt_scope) = (ScopeId::local(owner_ws), ScopeId::local(ws1.clone()));
    let find = |scope: &ScopeId, key: &str, cx: &App| {
        resource::find_named::<crate::council::Rounds>(cx, scope, &format!("council.false\0{key}"))
    };
    assert!(cx.read(|cx| find(&wt_scope, &wt_key, cx).is_none()));
    let api_rounds = cx
        .read(|cx| find(&owner_scope, &api_key, cx))
        .expect("waiting holds rounds for shared repo");

    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(other_ws.clone(), cx)));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(other_ws.as_str())
            && !rescanning(cx)
            && !api_rounds.read(cx).loading()
    });
    let before = cx.read(|cx| api_rounds.read(cx).loads());
    cx.update(deactivated);
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.update(activated);
    wait_until(cx, |cx| !rescanning(cx) && !api_rounds.read(cx).loading());
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| api_rounds.read(cx).loads()), before);

    cx.update(|cx| crate::council::refresh(cx, &api_path));
    wait_until(cx, |cx| !api_rounds.read(cx).loading());
    cx.run_until_parked();
    assert!(cx.read(|cx| api_rounds.read(cx).loads()) > before);

    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(empty.clone(), cx)));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(empty.as_str()) && !rescanning(cx)
    });
    cx.read(|cx| {
        let watched = Watched::new(cx);
        assert!(watched.targets.contains_key(&api_key) && !watched.targets.contains_key(&wt_key));
    });

    cx.read(|cx| archive(crate::core(cx), &ws1, &set.id).unwrap());
    cx.update(rescan);
    wait_until(cx, |cx| !rescanning(cx));
    cx.read(|cx| {
        let w = waiting::Waiting::get(cx);
        assert!(w.rounds(&wt_path, cx).is_none() && w.rounds(&api_path, cx).is_some());
    });

    drop(api_rounds);
    cx.read(|cx| {
        let core = crate::core(cx);
        core.remove_workspace(ws1.clone()).unwrap();
        core.remove_workspace(ws2.clone()).unwrap();
    });
    cx.update(rescan);
    wait_until(cx, |cx| !rescanning(cx));
    cx.update(|_| {});
    assert!(cx.read(|cx| find(&owner_scope, &api_key, cx).is_none()));
}

#[gpui::test]
fn an_unchanged_status_refresh_does_not_reload_branches_or_docs(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;

    use crate::resource::Interest;

    let sb = Sandbox::new();
    let repo_dir = sb.clone_pair("api");
    std::fs::create_dir_all(repo_dir.join("docs")).unwrap();
    std::fs::write(
        repo_dir.join("docs/INDEX.md"),
        "- docs/a.md — f — read when changing f.\n",
    )
    .unwrap();
    std::fs::write(repo_dir.join("docs/a.md"), "# a\n").unwrap();
    sb.git(&repo_dir, &["add", "docs"]);
    sb.git(&repo_dir, &["commit", "-qm", "docs"]);
    let repo = repo_dir.display().to_string();
    sb.state.add_folder(None, repo.clone()).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| {
        !rescanning(cx) && Repo::get(cx, &repo).is_some_and(|r| r.status().is_some())
    });

    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let branches = cx.update(|cx| Interest::new(crate::repo::branches(cx, &scope, &repo), cx));
    let docs = cx.update(|cx| Interest::new(crate::docs::get(cx, scope.clone(), &repo), cx));
    let settled = |cx: &App| {
        !branches.read(cx).loading()
            && branches.read(cx).value.is_some()
            && !docs.read(cx).loading()
            && docs.read(cx).value.is_some()
    };
    wait_until(cx, settled);
    cx.run_until_parked();
    wait_until(cx, settled);

    let (b0, d0) = cx.read(|cx| (branches.read(cx).loads(), docs.read(cx).loads()));
    let task = cx.update(|cx| status(cx, &repo));
    cx.foreground_executor().block_test(task);
    cx.run_until_parked();
    wait_until(cx, settled);
    assert_eq!(cx.read(|cx| branches.read(cx).loads()), b0);
    assert_eq!(cx.read(|cx| docs.read(cx).loads()), d0);

    std::fs::write(repo_dir.join("f"), "edited\n").unwrap();
    let task = cx.update(|cx| status(cx, &repo));
    cx.foreground_executor().block_test(task);
    cx.run_until_parked();
    wait_until(cx, settled);
    assert_eq!(cx.read(|cx| branches.read(cx).loads()), b0);
    assert_eq!(cx.read(|cx| docs.read(cx).loads()), d0 + 1);

    cx.update(|cx| refs(cx, scope.id(), &repo));
    wait_until(cx, settled);
    assert_eq!(cx.read(|cx| branches.read(cx).loads()), b0 + 1);
}

fn boot_cloud(
    cx: &mut TestAppContext,
    token: &str,
) -> (
    tempfile::TempDir,
    detached_forge_fake::Forge,
    String,
    detached_core::tracker::TrackerSource,
) {
    use detached_core::git::testutil::Sandbox;
    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
    use detached_core::tracker::TrackerSource;
    use detached_forge_fake::Forge;

    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let cloud = jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Cloud".into(),
            token: Some(token.into()),
        },
    )
    .unwrap();
    let src = TrackerSource::Jira {
        account_id: cloud.id.clone(),
    };
    let Sandbox { dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, crate::settings::loaded);
    (dir, forge, cloud.id, src)
}

#[gpui::test]
fn projects_survive_failure_and_transitions_and_boards_avoid_extra_requests(
    cx: &mut TestAppContext,
) {
    use crate::calls::{JiraRead, JiraView};
    use crate::resource::Interest;

    let (_dir, forge, id, src) = boot_cloud(cx, "wrong-token");
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let projects = cx.update(|cx| Interest::new(crate::jira::projects(cx, scope.clone()), cx));
    wait_until(cx, |cx| !projects.read(cx).loading());
    assert!(cx.read(|cx| projects.read(cx).error.is_some() && projects.read(cx).value.is_none()));

    let set_token = |cx: &mut TestAppContext, token: &str| {
        cx.read(|cx| crate::core(cx).tokens.set(&id, token).unwrap());
    };
    set_token(cx, "jira-cloud-token");
    cx.update(activated);
    wait_until(cx, |cx| {
        !projects.read(cx).loading() && projects.read(cx).value.is_some()
    });
    assert_eq!(
        cx.read(|cx| projects
            .read(cx)
            .value
            .as_ref()
            .and_then(|m| m.get("DET"))
            .cloned()),
        Some(src.clone())
    );

    set_token(cx, "wrong-token");
    cx.update(|cx| projects.refresh(cx));
    wait_until(cx, |cx| !projects.read(cx).loading());
    assert_eq!(
        cx.read(|cx| projects
            .read(cx)
            .value
            .as_ref()
            .and_then(|m| m.get("DET"))
            .cloned()),
        Some(src.clone())
    );
    assert!(cx.read(|cx| projects.read(cx).error.is_some()));
    set_token(cx, "jira-cloud-token");

    let before = forge.requests().len();
    let trs = cx.read(|cx| {
        scope.jira_read(
            cx,
            JiraRead::Transitions {
                source: Some(src.clone()),
                key: "DET-101".into(),
            },
            |v| match v {
                JiraView::Transitions(t) => Some(t),
                _ => None,
            },
        )
    });
    assert!(!cx.foreground_executor().block_test(trs).unwrap().is_empty());
    assert!(
        !forge.requests()[before..]
            .iter()
            .any(|r| r.path == "/jira-cloud/rest/api/3/issue/DET-101"),
        "JiraRead::Transitions must not fetch full issue"
    );

    let before = forge.requests().len();
    let q = r#"{ trackerSearch(query: "project = DET") { key transitions { id name } } }"#;
    let task = cx.update(|cx| crate::host::query(cx, &crate::host::Identity::owner(), q));
    cx.executor().allow_parking();
    let res = cx.foreground_executor().block_test(task).unwrap();
    let hits = res["data"]["trackerSearch"].as_array().unwrap();
    assert!(!hits[0]["transitions"].as_array().unwrap().is_empty());
    assert!(
        !forge.requests()[before..].iter().any(|r| {
            r.path.starts_with("/jira-cloud/rest/api/3/issue/") && !r.path.ends_with("/transitions")
        }),
        "GraphQL transitions must not fetch full issues"
    );

    let before = forge.requests().len();
    for _ in 0..2 {
        let task = cx.read(|cx| {
            scope.jira_read(
                cx,
                JiraRead::Boards {
                    source: Some(src.clone()),
                    project: None,
                },
                |v| match v {
                    JiraView::Boards(b) => Some(b),
                    _ => None,
                },
            )
        });
        assert_eq!(
            cx.foreground_executor()
                .block_test(task)
                .unwrap()
                .me
                .as_deref(),
            Some("Jane Dev")
        );
    }
    let myself = forge.requests()[before..]
        .iter()
        .filter(|r| r.path == "/jira-cloud/rest/api/3/myself")
        .count();
    assert!(myself <= 1, "Boards called /myself {myself} times");
}

#[gpui::test]
fn a_transition_reloads_only_the_issue_search_and_board(cx: &mut TestAppContext) {
    use detached_core::jira::{JiraAccountInput, JiraFlavor};

    use crate::calls::JiraEdit;
    use crate::jira as kj;
    use crate::resource::Interest;

    let (_dir, forge, id, src) = boot_cloud(cx, "jira-cloud-token");
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let (sources, projects, boards, search, det101, det102) = cx.update(|cx| {
        let s = Some(src.clone());
        (
            Interest::new(kj::sources(cx, scope.clone()), cx),
            Interest::new(kj::projects(cx, scope.clone()), cx),
            Interest::new(kj::boards(cx, scope.clone(), s.clone()), cx),
            Interest::new(
                kj::search(cx, scope.clone(), s.clone(), String::new(), None),
                cx,
            ),
            Interest::new(
                kj::issue(cx, scope.clone(), s.clone(), "DET-101".into()),
                cx,
            ),
            Interest::new(kj::issue(cx, scope.clone(), s, "DET-102".into()), cx),
        )
    });
    wait_until(cx, |cx| boards.read(cx).value.is_some());
    let first = cx.read(|cx| boards.read(cx).value.as_ref().unwrap().boards[0].clone());
    let board = cx.update(|cx| {
        let res = kj::board_data(
            cx,
            scope.clone(),
            Some(src.clone()),
            Some(first),
            String::new(),
        );
        Interest::new(res, cx)
    });
    let settled = |cx: &App| {
        [
            sources.read(cx).loading(),
            projects.read(cx).loading(),
            boards.read(cx).loading(),
            search.read(cx).loading(),
            det101.read(cx).loading(),
            det102.read(cx).loading(),
            board.read(cx).loading(),
        ]
        .into_iter()
        .all(|l| !l)
            && board.read(cx).value.is_some()
            && det101.read(cx).value.is_some()
            && det102.read(cx).value.is_some()
    };
    wait_until(cx, settled);

    let counts = |cx: &App| {
        [
            sources.read(cx).loads(),
            projects.read(cx).loads(),
            boards.read(cx).loads(),
            search.read(cx).loads(),
            det101.read(cx).loads(),
            det102.read(cx).loads(),
            board.read(cx).loads(),
        ]
    };
    let [s0, p0, bs0, q0, i101, i102, bd0] = cx.read(counts);
    let to = cx.read(|cx| {
        let detail = det101.read(cx).value.as_ref().unwrap();
        detail
            .transitions
            .iter()
            .find(|t| t.name == "In Review")
            .unwrap()
            .id
            .clone()
    });
    let moved = cx.read(|cx| {
        scope.edit_jira(
            cx,
            JiraEdit::Transition {
                source: Some(src.clone()),
                key: "DET-101".into(),
                to,
            },
        )
    });
    cx.foreground_executor().block_test(moved).unwrap();
    wait_until(cx, |cx| {
        settled(cx)
            && det101
                .read(cx)
                .value
                .as_ref()
                .is_some_and(|d| d.issue.status == "In Review")
            && board.read(cx).value.as_ref().is_some_and(|b| {
                b.issues
                    .iter()
                    .any(|i| i.key == "DET-101" && i.status == "In Review")
            })
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read(counts),
        [s0, p0, bs0, q0 + 1, i101 + 1, i102, bd0 + 1]
    );

    let saved = cx.read(|cx| {
        let input = JiraAccountInput {
            id: Some(id),
            flavor: JiraFlavor::Cloud,
            base_url: forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Cloud Renamed".into(),
            token: None,
        };
        scope.save_jira_account(cx, input)
    });
    cx.foreground_executor().block_test(saved).unwrap();
    wait_until(cx, |cx| {
        settled(cx) && sources.read(cx).loads() > s0 && projects.read(cx).loads() > p0
    });
    assert!(cx.read(|cx| boards.read(cx).loads()) > bs0);
}

#[gpui::test]
fn startup_and_mission_switch_read_each_repos_status_once_with_watcher(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;
    use detached_core::sessions;

    use crate::repo::Repo;

    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let api = sb.clone_pair("api");
    let api_str = api.display().to_string();
    sb.state
        .add_folder(Some(ws.clone()), api_str.clone())
        .unwrap();
    let wt = sb.path("topic");
    let wt_str = wt.display().to_string();
    sb.git(&api, &["worktree", "add", "-qb", "topic", &wt_str]);
    let set = sessions::adopt(&sb.state, &ws, "Topic", std::slice::from_ref(&wt_str)).unwrap();
    let trace = sb.path("git.trace");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("GIT_TRACE".into(), trace.display().to_string()));
    let read = || -> Vec<String> {
        std::fs::read_to_string(&trace)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
            .collect()
    };

    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| {
        crate::init(Arc::new(state), cx);
        watch(cx);
    });
    let ready = |cx: &App, path: &str| {
        !rescanning(cx)
            && watching(cx)
            && !status_loading(cx, path)
            && Repo::get(cx, path).and_then(Repo::status).is_some()
            && crate::blocking::idle(cx)
    };
    wait_until(cx, |cx| ready(cx, &api_str));
    cx.run_until_parked();
    wait_until(cx, |cx| ready(cx, &api_str));
    let startup = read();
    let expected = cx.read(|cx| Workspace::get(cx).repos().len());
    assert_eq!(expected, 2);
    let startup_statuses = startup
        .iter()
        .filter(|c| c.starts_with("git status"))
        .count();
    assert_eq!(
        startup_statuses,
        expected,
        "startup ran git status {startup_statuses} times for {expected} repos:\n{}",
        startup.join("\n")
    );

    let before = startup.len();
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch_session(&set.id, cx)));
    wait_until(cx, |cx| ready(cx, &wt_str));
    cx.run_until_parked();
    wait_until(cx, |cx| ready(cx, &wt_str));
    let switched = read().split_off(before);
    let switch_statuses = switched
        .iter()
        .filter(|c| c.starts_with("git status"))
        .count();
    assert_eq!(
        switch_statuses,
        1,
        "mission switch ran git status {switch_statuses} times:\n{}",
        switched.join("\n")
    );
}
