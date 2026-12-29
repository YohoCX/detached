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

fn write_council_finding(
    core: &detached_core::state::AppState,
    repo: &std::path::Path,
    subject_repo: &str,
    task: &str,
    round: &str,
    session: Option<&str>,
) {
    use detached_core::council::record::{End, Event, Record, SCHEMA, Started, Subject};
    use detached_core::council::run;
    use detached_core::git::runner::{Kind, out};
    use detached_core::host::{Class, Finding, Severity};

    let sha = out(&core.env(), repo, &["rev-parse", "HEAD"], Kind::Read)
        .unwrap()
        .trim()
        .to_owned();
    let dir = run::dir(core, repo, task, round).unwrap();
    let rec = Record::create(&dir).unwrap();
    let started = Started {
        subject: Subject {
            repo: subject_repo.into(),
            branch: "retry".into(),
            remote: false,
            base: "main".into(),
            base_sha: sha.clone(),
            head_sha: sha,
            of: Default::default(),
        },
        mode: "review".into(),
        trusted: true,
        seats: vec![],
        prompts: std::collections::BTreeMap::new(),
        cli: None,
        schema: SCHEMA,
        limits: vec![],
        priors: vec![],
        untrusted: false,
        budget: None,
        codex: false,
        ask: None,
        depth: Default::default(),
        lenses: vec![],
        session: session.map(str::to_owned),
        who: Default::default(),
    };
    rec.append(1, &Event::RunStarted(Box::new(started)))
        .unwrap();
    rec.append(
        2,
        &Event::Finding {
            participant: "f1".into(),
            id: "f1".into(),
            finding: Finding {
                severity: Severity::Major,
                class: Class::Correctness,
                title: "Bug".into(),
                body: "Details".into(),
                fix: None,
                file: "f".into(),
                line: 1,
                end_line: None,
                quote: "base".into(),
                lenses: vec!["bugs".into()],
            },
            unverified: None,
        },
    )
    .unwrap();
    rec.append(3, &Event::RunEnded(End::Done { gate: None }))
        .unwrap();
}

#[gpui::test]
fn shared_repo_council_refreshes_across_workspaces_and_keeps_mission_owner(
    cx: &mut TestAppContext,
) {
    use detached_core::git::testutil::Sandbox;
    use detached_core::sessions;

    let sb = Sandbox::new();
    let repo_path = sb.clone_pair("api");
    let repo = repo_path.display().to_string();
    let ws_a = sb.state.save_workspace("Alpha".into(), None).unwrap();
    let ws_b = sb.state.save_workspace("Beta".into(), None).unwrap();
    for ws in [&ws_a, &ws_b] {
        sb.state.add_folder(Some(ws.clone()), repo.clone()).unwrap();
    }
    let (first_ws, second_ws) = if ws_a < ws_b {
        (ws_a, ws_b)
    } else {
        (ws_b, ws_a)
    };
    let wt = sb.path("retry").display().to_string();
    sb.git(&repo_path, &["worktree", "add", "-qb", "retry", &wt]);
    let set = sessions::adopt(&sb.state, &second_ws, "Retry", &[wt]).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    let core = Arc::new(state);

    cx.update(|cx| crate::init(core.clone(), cx));
    wait_until(cx, |cx| {
        crate::settings::loaded(cx)
            && !rescanning(cx)
            && waiting::Waiting::get(cx).rounds(&repo, cx).is_some()
    });
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(second_ws.clone(), cx)));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(&second_ws) && !rescanning(cx)
    });

    write_council_finding(&core, &repo_path, &repo, "t1", "r1", Some(&set.id));
    let first_rounds = cx.update(|cx| {
        crate::council::refresh(cx, &repo);
        crate::council::rounds_in(
            cx,
            crate::calls::Scope::local(first_ws.clone()),
            &repo,
            false,
        )
    });
    assert!(
        cx.read(|cx| first_rounds.read(cx).loading()),
        "refresh in the second workspace did not invalidate Waiting's rounds"
    );

    let second_scope = ScopeId::local(second_ws.clone());
    wait_until(cx, |cx| {
        waiting::Waiting::get(cx).has_council(&second_scope, &repo, "t1", "r1")
    });
    let counts = cx.read(|cx| waiting::session_wait_counts(&second_scope, cx));
    assert_eq!(counts.get(&set.id).copied(), Some(1));

    let remote_scope = ScopeId {
        machine: crate::calls::Machine::Host("h".into()),
        workspace: second_ws,
    };
    cx.update(|cx| {
        let mut transcripts = crate::session::Transcripts::default();
        let snap = waiting::capture(&second_scope, &mut transcripts, cx);
        waiting::project(&remote_scope, snap, cx).unwrap();
    });
    let mirrored: Vec<Vec<String>> = cx.read(|cx| {
        waiting::Waiting::get(cx)
            .entries()
            .filter(|e| {
                e.scope.as_ref() == Some(&remote_scope)
                    && matches!(&e.kind, waiting::Kind::Council { task, round, .. } if task == "t1" && round == "r1")
            })
            .map(|e| e.worksets.clone())
            .collect()
    });
    assert_eq!(
        mirrored,
        vec![vec![set.id.clone()]],
        "waiting::capture attributed mission Council to the wrong workset"
    );
    assert_eq!(
        cx.read(|cx| waiting::session_wait_counts(&remote_scope, cx)),
        counts
    );
}

#[cfg(unix)]
#[gpui::test]
fn council_owner_findings_and_has_council_match_alias_across_workspaces(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;

    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "real"]);
    let real_path = sb.path("real");
    sb.commit(&real_path, "f", "base\n", "initial");
    let canonical = std::fs::canonicalize(&real_path)
        .unwrap()
        .display()
        .to_string();
    let alias_path = sb.path("alias");
    std::os::unix::fs::symlink(&real_path, &alias_path).unwrap();
    let alias = alias_path.display().to_string();

    let ws1 = sb.state.save_workspace("First".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws1.clone()), alias.clone())
        .unwrap();
    let ws2 = sb.state.save_workspace("Other".into(), None).unwrap();
    write_council_finding(&sb.state, &real_path, &canonical, "t1", "r1", None);
    let Sandbox { dir: _dir, state } = sb;

    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| {
        crate::settings::loaded(cx)
            && !rescanning(cx)
            && waiting::Waiting::get(cx).rounds(&alias, cx).is_some()
    });
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(ws2.clone(), cx)));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(&ws2) && !rescanning(cx)
    });

    let ws1_scope = ScopeId::local(ws1);
    let rounds = cx.update(|cx| {
        refs(cx, &ws1_scope, &alias);
        crate::council::rounds_in(
            cx,
            crate::calls::Scope::local(ws1_scope.workspace.clone()),
            &alias,
            false,
        )
    });
    wait_until(cx, |cx| !rounds.read(cx).loading());
    cx.run_until_parked();
    assert!(
        cx.read(|cx| waiting::Waiting::get(cx).has_council(&ws1_scope, &alias, "t1", "r1")),
        "owner_findings missed symlink alias while another workspace was active"
    );
    assert!(
        cx.read(|cx| waiting::Waiting::get(cx).has_council(&ws1_scope, &canonical, "t1", "r1")),
        "has_council failed to match canonical path for symlink checkout"
    );
}

#[gpui::test]
fn jira_account_and_transition_invalidate_other_workspaces(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;
    use detached_core::jira::{JiraAccountInput, JiraFlavor};
    use detached_forge_fake::Forge;

    use crate::calls::{JiraEdit, Scope};
    use crate::resource::Interest;

    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let ws_a = sb.state.save_workspace("Alpha".into(), None).unwrap();
    let ws_b = sb.state.save_workspace("Beta".into(), None).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| crate::settings::loaded(cx) && !rescanning(cx));

    let scope_a = Scope::local(ws_a);
    let scope_b = Scope::local(ws_b);
    let sources_b = cx.update(|cx| Interest::new(crate::jira::sources(cx, scope_b.clone()), cx));
    wait_until(cx, |cx| sources_b.read(cx).value.is_some());
    assert!(cx.read(|cx| sources_b.read(cx).value.as_ref().unwrap().is_empty()));

    let saved = cx.read(|cx| {
        scope_a.save_jira_account(
            cx,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
    });
    let account = cx.foreground_executor().block_test(saved).unwrap();
    wait_until(cx, |cx| {
        sources_b
            .read(cx)
            .value
            .as_ref()
            .is_some_and(|list| list.len() == 1)
    });

    let issue_b = cx.update(|cx| {
        Interest::new(
            crate::jira::issue(cx, scope_b.clone(), None, "DET-101".into()),
            cx,
        )
    });
    wait_until(cx, |cx| issue_b.read(cx).value.is_some());
    let detail = cx.read(|cx| issue_b.read(cx).value.clone().unwrap());
    assert_eq!(detail.issue.status, "In Progress");
    let to_review = detail
        .transitions
        .iter()
        .find(|t| t.name == "In Review")
        .unwrap()
        .id
        .clone();
    let moved = cx.read(|cx| {
        scope_a.edit_jira(
            cx,
            JiraEdit::Transition {
                source: None,
                key: "DET-101".into(),
                to: to_review,
            },
        )
    });
    cx.foreground_executor().block_test(moved).unwrap();
    wait_until(cx, |cx| {
        issue_b
            .read(cx)
            .value
            .as_ref()
            .is_some_and(|d| d.issue.status == "In Review")
    });

    let removed = cx.read(|cx| scope_a.edit_jira(cx, JiraEdit::RemoveAccount(account.id)));
    cx.foreground_executor().block_test(removed).unwrap();
    wait_until(cx, |cx| {
        sources_b.read(cx).value.as_ref().is_some_and(Vec::is_empty)
    });
}

fn install_secret_tracker(
    sb: &detached_core::git::testutil::Sandbox,
    scope: &detached_core::plugins::Scope,
    id: &str,
    prefix: &str,
) {
    use detached_core::plugins;

    let exe = detached_core::testutil::fake_tracker();
    let bin = detached_core::os::canonical(exe.parent().unwrap()).unwrap();
    let name = exe.file_name().unwrap().to_str().unwrap();
    let old = sb.state.env().path.clone();
    if !std::env::split_paths(&old).any(|p| p == bin) {
        sb.state.env.write().unwrap().path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
                .unwrap()
                .into_string()
                .unwrap();
    }
    let dir = sb.path(&format!("plugin-{id}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        format!(
            "detached = 2\nid = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\n\n\
             [[secrets]]\nname = \"TOKEN\"\ntitle = \"Token\"\nrequired = true\n\n\
             [tracker]\nrun = [\"{name}\", \"--prefix\", \"{prefix}\", \"--tag\", \"{id}\"]\n"
        ),
    )
    .unwrap();
    let installed = plugins::install(&sb.state, &dir, scope).unwrap();
    plugins::set_on(&sb.state, &installed, true).unwrap();
    plugins::accept(&sb.state, &installed).unwrap();
}

#[track_caller]
fn wait_tracker_ready(
    app: &mut TestAppContext,
    issue: &crate::resource::Interest<crate::calls::JiraIssueDetail>,
    projects: &crate::resource::Interest<
        std::collections::BTreeMap<String, detached_core::tracker::TrackerSource>,
    >,
    want: (&str, &detached_core::tracker::TrackerSource),
    remote: Option<&Entity<crate::remote::Remote>>,
) {
    crate::wait_on(
        app,
        Duration::from_secs(30),
        |cx| {
            let (i, p) = (issue.read(cx), projects.read(cx));
            let matched = p.value.as_ref().and_then(|m| m.get(want.0)) == Some(want.1);
            (
                i.value.is_some(),
                matched,
                i.error.clone(),
                i.loads(),
                i.loading(),
                p.value.clone(),
                p.error.clone(),
                p.loads(),
                p.loading(),
                remote.map(|r| r.read(cx).state().clone()),
            )
        },
        |(ok, matched, ..)| *ok && *matched,
    );
}

#[gpui::test]
fn saving_plugin_secrets_invalidates_local_and_remote_tracker_resources(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;
    use detached_core::plugins;
    use detached_core::tracker::TrackerSource;

    use crate::calls::Scope;
    use crate::remote::{LinkState, Remote};
    use crate::resource::Interest;

    let _client = crate::boot(cx);
    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Work".into(), None).unwrap();
    let global_scope = plugins::Scope::Global;
    let ws_scope = plugins::Scope::Workspace(ws.clone());
    install_secret_tracker(&sb, &global_scope, "global-sec", "DET");
    install_secret_tracker(&sb, &ws_scope, "ws-sec", "OPS");

    let Sandbox { dir: _host, state } = sb;
    let mut host = cx.new_app();
    host.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(&mut host, |cx| {
        crate::settings::loaded(cx) && !rescanning(cx)
    });

    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);

    let host_scope = Scope::local(ws.clone());
    let remote_scope = cx.read(|cx| remote.read(cx).scope().clone());
    let src = |scope, id: &str| TrackerSource::Plugin {
        scope,
        id: id.into(),
    };
    let (global_src, ws_src) = (
        src(global_scope.clone(), "global-sec"),
        src(ws_scope.clone(), "ws-sec"),
    );
    let watch = |cx: &mut App, scope: &Scope| {
        let g = crate::jira::issue(cx, scope.clone(), Some(global_src.clone()), "DET-1".into());
        let w = crate::jira::issue(cx, scope.clone(), Some(ws_src.clone()), "OPS-1".into());
        let p = crate::jira::projects(cx, scope.clone());
        (
            Interest::new(g, cx),
            Interest::new(w, cx),
            Interest::new(p, cx),
        )
    };
    let (host_issue, host_ws_issue, host_projects) = host.update(|cx| watch(cx, &host_scope));
    let (remote_issue, remote_ws_issue, remote_projects) = cx.update(|cx| watch(cx, &remote_scope));
    let needs_token = |issue: &Interest<crate::calls::JiraIssueDetail>, cx: &App| {
        issue
            .read(cx)
            .error
            .as_deref()
            .is_some_and(|e| e.contains("TOKEN"))
    };
    let empty_projects =
        |projects: &Interest<std::collections::BTreeMap<String, TrackerSource>>, cx: &App| {
            projects
                .read(cx)
                .value
                .as_ref()
                .is_some_and(std::collections::BTreeMap::is_empty)
        };
    wait_until(&mut host, |cx| {
        needs_token(&host_issue, cx)
            && needs_token(&host_ws_issue, cx)
            && empty_projects(&host_projects, cx)
    });
    wait_until(cx, |cx| {
        needs_token(&remote_issue, cx)
            && needs_token(&remote_ws_issue, cx)
            && empty_projects(&remote_projects, cx)
    });

    let save = |host: &mut TestAppContext, scope, id: &str, secret: &str| {
        let vars = vec![("TOKEN".into(), Some(secret.into()))];
        let task = host.read(|cx| host_scope.save_plugin_secrets(cx, scope, id.into(), vars));
        host.foreground_executor().block_test(task).unwrap();
    };
    save(&mut host, global_scope, "global-sec", "top-secret");
    wait_tracker_ready(
        &mut host,
        &host_issue,
        &host_projects,
        ("DET", &global_src),
        None,
    );
    wait_tracker_ready(
        cx,
        &remote_issue,
        &remote_projects,
        ("DET", &global_src),
        Some(&remote),
    );

    save(&mut host, ws_scope, "ws-sec", "ws-secret");
    wait_tracker_ready(
        &mut host,
        &host_ws_issue,
        &host_projects,
        ("OPS", &ws_src),
        None,
    );
    wait_tracker_ready(
        cx,
        &remote_ws_issue,
        &remote_projects,
        ("OPS", &ws_src),
        Some(&remote),
    );
}

fn forge_host_repo() -> (
    detached_core::git::testutil::Sandbox,
    detached_forge_fake::Forge,
    String,
    String,
    String,
    String,
) {
    use detached_core::api;
    use detached_core::git::testutil::Sandbox;
    use detached_forge_fake::{
        Forge, Kind, Mr, MrState, Pipeline as FakePipeline, Project, Seed, Status,
    };

    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let repo_path = sb.path("repos/app");
    let wt_path = sb.path("repos/wt");
    std::fs::create_dir_all(&repo_path).unwrap();
    sb.git(&repo_path, &["init", "-q"]);
    sb.commit(&repo_path, "f", "x\n", "initial");
    let sha = sb.git(&repo_path, &["rev-parse", "HEAD"]);
    sb.git(
        &repo_path,
        &[
            "remote",
            "add",
            "origin",
            &format!("{}/group/app.git", forge.gitlab()),
        ],
    );
    sb.git(
        &repo_path,
        &["worktree", "add", "-qb", "wt", wt_path.to_str().unwrap()],
    );
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: Kind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![Mr {
                number: 1,
                title: "Add feature".into(),
                description: String::new(),
                author: "tester".into(),
                state: MrState::Open,
                draft: false,
                source_branch: "feature".into(),
                target_branch: "main".into(),
                base_sha: sha.clone(),
                head_sha: sha.clone(),
                source: None,
            }],
            pipelines: vec![FakePipeline {
                id: 20,
                r#ref: "feature".into(),
                sha,
                status: Status::Success,
                jobs: vec![],
                source: None,
            }],
            issues: vec![],
            git: None,
        }],
    });
    api::add_folder(&sb.state, None, sb.path("repos").display().to_string()).unwrap();
    let home = sb.state.get_settings().workspaces[0].id.clone();
    let other = sb.state.save_workspace("Other".into(), None).unwrap();
    (
        sb,
        forge,
        home,
        other,
        repo_path.display().to_string(),
        wt_path.display().to_string(),
    )
}

#[gpui::test]
fn host_account_and_check_edits_invalidate_subscribed_remote_workspace(cx: &mut TestAppContext) {
    use detached_core::git::testutil::Sandbox;
    use detached_core::processes::gate;
    use detached_core::settings::repo_defaults::{CheckSpec, DefaultEdit};
    use detached_core::types::{AccountInput, MrAction, MrFilter, Provider};

    use crate::calls::{ForgeEdit, Scope, SettingsEdit};
    use crate::forge::Listed;
    use crate::remote::{LinkState, Remote};
    use crate::resource::Interest;

    let _client = crate::boot(cx);
    let (sb, forge, home, other, repo, wt) = forge_host_repo();
    let Sandbox { dir: _host, state } = sb;
    let mut host = cx.new_app();
    host.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(&mut host, |cx| {
        crate::settings::loaded(cx) && !rescanning(cx)
    });
    host.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx)));
    wait_until(&mut host, |cx| {
        Workspace::get(cx).id() == Some(other.as_str()) && !rescanning(cx)
    });

    let remote = host
        .read(|server| cx.update(|cx| Remote::loopback("host".into(), home.clone(), server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let remote_scope = cx.read(|cx| remote.read(cx).scope().clone());
    let (local_home, host_home, host_other) = (
        ScopeId::local(home.clone()),
        Scope::local(home.clone()),
        Scope::local(other),
    );

    let (mrs, pipes, defs) = cx.update(|cx| {
        let m = crate::forge::mrs(cx, remote_scope.clone(), &repo, MrFilter::Open);
        let p = crate::forge::pipelines(cx, remote_scope.clone(), &repo, None, true);
        let d = crate::proc::definitions_in(cx, remote_scope.clone(), &repo);
        (
            Interest::new(m, cx),
            Interest::new(p, cx),
            Interest::new(d, cx),
        )
    });
    let has_mr =
        |cx: &App| matches!(mrs.read(cx).value.as_ref(), Some(Listed::Mrs(l)) if l.len() == 1);
    let has_setup = |cx: &App| matches!(mrs.read(cx).value, Some(Listed::Setup(_)));
    let has_pipe = |cx: &App| pipes.read(cx).value.as_ref().is_some_and(|l| l.len() == 1);
    wait_until(cx, |cx| {
        has_setup(cx)
            && pipes.read(cx).error.is_some()
            && defs.read(cx).value.as_ref().is_some_and(Vec::is_empty)
    });
    wait_until(&mut host, |cx| {
        held_watches(&local_home, cx).contains(&WatchPath::Repo(repo.clone()))
    });

    let edit = |host: &mut TestAppContext, change| {
        let task = host.read(|cx| host_other.edit_settings(cx, change));
        host.foreground_executor().block_test(task).unwrap()
    };
    let account = |label: &str| {
        SettingsEdit::SaveAccount(AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            base_url: forge.gitlab(),
            username: "tester".into(),
            label: label.into(),
            token: Some("gitlab-token".into()),
        })
    };

    let first = edit(&mut host, account("First")).unwrap();
    wait_until(cx, |cx| has_mr(cx) && has_pipe(cx));

    // A forge mutation on a sibling worktree refreshes the main repo's remote MR view.
    let detail = cx.update(|cx| Interest::new(crate::forge::mr(cx, remote_scope, &repo, 1), cx));
    wait_until(cx, |cx| detail.read(cx).value.is_some());
    let project = cx.read(|cx| {
        detail
            .read(cx)
            .value
            .as_ref()
            .unwrap()
            .mr
            .target_project
            .clone()
    });
    let action = MrAction::Comment {
        body: "from wt".into(),
    };
    let edited = host.read(|cx| {
        host_home.edit_forge(
            cx,
            wt,
            ForgeEdit::Review {
                project,
                number: 1,
                action,
            },
        )
    });
    host.foreground_executor().block_test(edited).unwrap();
    wait_until(cx, |cx| {
        detail
            .read(cx)
            .value
            .as_ref()
            .is_some_and(|d| d.threads.iter().any(|t| t.notes[0].body == "from wt"))
    });

    let second = edit(&mut host, account("Second")).unwrap();
    wait_until(cx, |cx| has_setup(cx) && pipes.read(cx).error.is_some());

    let pick = SettingsEdit::RepoAccount {
        repo: repo.clone(),
        account: Some(first.id.clone()),
    };
    edit(&mut host, pick);
    wait_until(cx, |cx| has_mr(cx) && has_pipe(cx));

    let spec = CheckSpec {
        command: "cargo test".into(),
        ..Default::default()
    };
    edit(
        &mut host,
        SettingsEdit::RepoDefault {
            workspace: home,
            edit: DefaultEdit::Check(Some(spec)),
        },
    );
    wait_until(cx, |cx| {
        defs.read(cx).value.as_ref().is_some_and(|all| {
            all.iter().any(|e| {
                e.name == gate::NAME && e.def.as_ref().is_ok_and(|d| d.command == "cargo test")
            })
        })
    });

    for id in [first.id, second.id] {
        edit(&mut host, SettingsEdit::RemoveAccount(id));
    }
    wait_until(cx, has_setup);
}
