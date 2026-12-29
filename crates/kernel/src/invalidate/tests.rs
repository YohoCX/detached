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
