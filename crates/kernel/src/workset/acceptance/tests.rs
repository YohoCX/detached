use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use detached_core::git::testutil::Sandbox;
use detached_core::sessions;
use gpui::TestAppContext;

use super::*;
use crate::remote::{LinkState, Remote};
use crate::resource::Interest;
use crate::{blocking, wait_until};

#[gpui::test]
fn cancelling_a_draft_cancels_only_its_operation(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let (run, core, api, web, cancel) = cx.update(|cx| {
        let scope = Scope::local("workspace".into());
        let run = run(cx, scope.id(), "session");
        let core = crate::core(cx).clone();
        let (api, web) = (core.ops.id(), core.ops.id());
        run.update(cx, |r, _| {
            r.drafts.insert("api".into(), Draft::Running(api));
            r.drafts.insert("web".into(), Draft::Running(web));
        });
        cancel_draft(cx, scope.id(), "session", "api", web);
        assert!(matches!(run.read(cx).drafts.get("api"), Some(Draft::Running(id)) if *id == api));
        let cancel = scope.cancel_commit_draft(cx, "session".into(), "api".into(), api);
        (run, core, api, web, cancel)
    });
    cx.foreground_executor().block_test(cancel).unwrap();
    cx.read(|cx| {
        assert!(core.ops.start(api).load(Ordering::SeqCst));
        assert!(!core.ops.start(web).load(Ordering::SeqCst));
        assert!(!run.read(cx).drafts.contains_key("api"));
        assert!(matches!(run.read(cx).drafts.get("web"), Some(Draft::Running(id)) if *id == web));
    });
}

fn drain_watch(cx: &mut TestAppContext, dir: &std::path::Path) {
    use std::sync::atomic::AtomicUsize;

    let seen = Arc::new(AtomicUsize::new(0));
    let count = seen.clone();
    let hit = move |_: &mut App| _ = count.fetch_add(1, Ordering::SeqCst);
    cx.update(|cx| invalidate::watch_dir(dir, hit, cx));
    wait_until(cx, |cx| {
        invalidate::watching(cx) && seen.load(Ordering::SeqCst) >= 1
    });
    let before = seen.load(Ordering::SeqCst);
    fs::write(dir.join("ready"), "").unwrap();
    crate::wait_watched(cx, |_| seen.load(Ordering::SeqCst) > before);
}

#[test]
fn a_message_written_again_stands_until_the_new_one_comes() {
    let was: draft::Message = serde_json::from_value(serde_json::json!({
        "staged": { "tree": "1", "head": "2" }, "text": "Mend it", "stale": true,
    }))
    .unwrap();
    let mut run = Run::default();
    run.drafts.insert("api".into(), Draft::Running(1));
    run.replaced.insert("api".into(), was.clone());
    run.put_back("api");
    assert!(run.drafts.get("api") == Some(&Draft::Ready(was)));
    run.drafts.insert("web".into(), Draft::Running(2));
    run.put_back("web");
    assert!(!run.drafts.contains_key("web"));
}

#[gpui::test]
fn the_preview_reloads_on_base_head_and_check_events_and_never_polls(cx: &mut TestAppContext) {
    use detached_core::processes::{self, Agents, Definition, gate};
    use detached_core::state::Cancel;

    let sb = Sandbox::new();
    let sentinel = sb.path("sentinel");
    fs::create_dir_all(&sentinel).unwrap();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let repo = sb.clone_pair("api").canonicalize().unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    detached_core::council::marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
    let tree = sb.path("api-worktree");
    sb.git(
        &repo,
        &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
    );
    sb.commit(&tree, "work", "work", "work");
    let def = Definition {
        name: gate::NAME.into(),
        command: "exit 0".into(),
        agents: Agents::Start,
        ..Default::default()
    };
    processes::save(&sb.state, &tree, &def).unwrap();
    let checkout = tree.display().to_string();
    let set = sessions::adopt(&sb.state, &ws, "Topic", std::slice::from_ref(&checkout)).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| {
        !invalidate::rescanning(cx) && Workspace::get(cx).sessions().iter().any(|s| s.id == set.id)
    });
    cx.update(invalidate::watch);
    wait_until(cx, invalidate::watching);
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let interest = cx.update(|cx| Interest::new(preview(cx, scope.clone(), &set), cx));
    // The settled row's commit, merge and gate.
    let row = |cx: &App| {
        let r = interest.read(cx);
        let row = r.value.as_ref()?.first().filter(|_| !r.loading())?;
        Some(format!("{:?}", (&row.commit, &row.merge, &row.gate)))
    };
    let gate = |cx: &App| {
        let r = interest.read(cx);
        r.value.as_ref()?.first().map(|r| format!("{:?}", r.gate))
    };
    let settled = |cx: &App| {
        !invalidate::rescanning(cx)
            && invalidate::watching(cx)
            && !invalidate::status_loading(cx, &checkout)
            && !invalidate::status_loading(cx, repo.to_str().unwrap())
            && row(cx).is_some()
    };
    wait_until(cx, settled);
    drain_watch(cx, &sentinel);
    wait_until(cx, settled);
    cx.run_until_parked();
    wait_until(cx, settled);
    assert_eq!(cx.read(gate), Some("Ok(Needed)".into()));
    let first = cx.read(row).unwrap();

    let loads = cx.read(|cx| interest.read(cx).loads());
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| interest.read(cx).loads()),
        loads,
        "no events, no reload"
    );
    cx.update(invalidate::activated);
    wait_until(cx, settled);
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| interest.read(cx).loads()),
        loads,
        "activation without changes does not reload"
    );
    for (minutes, more) in [(1, 0), (10, 2)] {
        cx.update(invalidate::deactivated);
        cx.executor()
            .advance_clock(Duration::from_secs(minutes * 60));
        cx.update(invalidate::activated);
        wait_until(cx, settled);
        cx.run_until_parked();
        wait_until(cx, settled);
        assert_eq!(
            cx.read(|cx| interest.read(cx).loads()),
            loads + more,
            "a long absence alone reloads what is watched, once per repo"
        );
    }

    let git = |dir: &std::path::Path, args: &[&str]| {
        // A CI runner has no git identity.
        let id = ["-c", "user.name=T", "-c", "user.email=t@t"];
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(id.iter().chain(args))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&tree, &["commit", "-qm", "more", "--allow-empty"]);
    crate::wait_watched(cx, |cx| row(cx).is_some_and(|r| r != first));
    let moved = cx.read(row).unwrap();

    git(&repo, &["commit", "-qm", "base", "--allow-empty"]);
    crate::wait_watched(cx, |cx| row(cx).is_some_and(|r| r != moved));

    let head = cx.read(|cx| {
        let c = &interest.read(cx).value.as_ref().unwrap()[0].commit;
        c.as_ref()
            .map(|c| (c.branch.clone(), c.sha.clone()))
            .unwrap()
    });
    let core = cx.read(|cx| crate::core(cx).clone());
    let run = cx.update(|cx| {
        let tree = tree.clone();
        blocking::run(cx, move || {
            gate::run_on(&core, &tree, &head.0, &head.1, &Cancel::default())
        })
    });
    assert_eq!(
        cx.foreground_executor().block_test(run).unwrap().exit_code,
        Some(0)
    );
    cx.run_until_parked();
    assert_eq!(cx.read(gate), Some("Ok(Needed)".into()));
    cx.update(|cx| invalidate::checked(cx, scope.id(), &checkout));
    wait_until(cx, |cx| {
        row(cx).is_some() && gate(cx) == Some("Ok(Passed)".into())
    });
}

#[gpui::test]
fn host_review_keeps_partial_results_and_refuses_a_concurrent_batch(cx: &mut TestAppContext) {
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
        !invalidate::rescanning(cx) && Workspace::get(cx).sessions().iter().any(|s| s.id == set.id)
    });
    let mut client = cx.new_app();
    let _local = crate::boot(&mut client);
    let remote = cx
        .read(|server| client.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx)));
    wait_until(&mut client, |cx| {
        remote.read(cx).state() == &LinkState::Online
    });
    let scope = client.read(|cx| remote.read(cx).scope().clone());
    let interest = client.update(|cx| {
        let resource = preview(cx, scope.clone(), &set);
        Interest::new(resource, cx)
    });
    wait_until(&mut client, |cx| {
        interest.loaded(cx).and_then(|r| r.value.as_ref()).is_some()
    });
    let rows: Vec<_> = client.read(|cx| {
        let rows = interest.read(cx).value.as_ref().unwrap();
        assert_eq!(rows.iter().filter(|r| r.can_merge()).count(), 2);
        rows.iter().map(|r| r.selection().unwrap()).collect()
    });
    fs::write(repos[1].join("draft"), "keep").unwrap();
    let lock = cx.read(|cx| crate::core(cx).locks.get(&repos[0]));
    let guard = lock.lock().unwrap();
    let result = client.update(|cx| run(cx, scope.id(), &set.id));
    let submit = |cx: &App| scope.accept_session(cx, set.id.clone(), rows.clone(), Action::Merge);
    let pending = client.read(submit);
    wait_until(&mut client, |cx| result.read(cx).running);
    let executor = client.foreground_executor().clone();
    assert!(
        executor
            .block_test(client.read(submit))
            .unwrap_err()
            .to_string()
            .contains("The last step still runs")
    );
    drop(guard);
    executor.block_test(pending).unwrap();
    wait_until(&mut client, |cx| {
        !result.read(cx).running && result.read(cx).results.len() == 2
    });
    let host_result = cx.update(|cx| run(cx, &ScopeId::local(ws), &set.id));
    let results = client.read(|cx| result.read(cx).results.clone());
    assert_eq!(results, cx.read(|cx| host_result.read(cx).results.clone()));
    assert!(matches!(results[0].2, Outcome::Merged));
    assert!(matches!(results[1].2, Outcome::Failed(_)));
    // The same failure once more is told as soon as it is there.
    let (tx, told) = std::sync::mpsc::channel();
    let from = client.executor().now();
    client.update(|cx| {
        let rows = vec![rows[1].clone()];
        let again =
            crate::workset::requests::open_requests(cx, &scope, &set.id, rows, Action::Merge);
        crate::spawn(cx, async move |_| _ = tx.send(again.await.is_ok())).detach();
    });
    wait_until(&mut client, |_| told.try_recv().is_ok());
    assert!(client.executor().now() - from < Duration::from_secs(5));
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

#[test]
fn run_failures_clear_when_state_moves_or_action_succeeds() {
    use detached_core::processes::Unusable;
    use detached_core::sessions::ComparisonBase;
    use detached_core::sessions::acceptance::{Commit, Merge};

    let make = |sha: &str, gate| Row {
        repo: "/r/api".into(),
        checkout: "/wt/api".into(),
        base: ComparisonBase::Selected {
            reference: "main".into(),
            sha: Ok("base".into()),
        },
        commit: Ok(Commit {
            branch: "topic".into(),
            sha: sha.into(),
            ahead: Ok(1),
            clean: true,
        }),
        barred: None,
        gate,
        gate_log: None,
        target: Ok("main".into()),
        behind: Some(Ok(0)),
        merge: Ok(Merge::Rebase {
            head: "main1".into(),
            tree: None,
        }),
        staged: Ok(None),
        merged: false,
        loose: false,
    };
    let failed = |s: &str| Outcome::Failed(s.into());
    let mut run = Run::default();
    let row = make("a1", Ok(gate::Status::Passed));
    let sel = row.selection().unwrap();
    run.record(sel.clone(), Action::Rebase, failed("conflict"));
    assert_eq!(run.failure(Some(&[row])), Some("conflict"));
    let failed_on = |run: &Run, sha, gate| run.failure(Some(&[make(sha, gate)])).is_some();
    assert!(!failed_on(&run, "a1", Err(Unusable::NotAccepted)));
    assert!(!failed_on(&run, "a2", Ok(gate::Status::Passed)));
    run.record(sel.clone(), Action::Merge, Outcome::Merged);
    assert!(!failed_on(&run, "a1", Ok(gate::Status::Passed)));

    let need = make("a1", Ok(gate::Status::Needed));
    run.record(sel.clone(), Action::Check, failed("dirty"));
    assert_eq!(run.check_failure(&need), Some("dirty"));
    assert_eq!(run.failure(Some(&[need])), Some("dirty"));
    let same = make("a1", Ok(gate::Status::Passed));
    assert_eq!(run.check_failure(&same), None);
    let publish = Action::Publish {
        title: "t".into(),
        text: String::new(),
        draft: false,
    };
    run.record(sel, publish, failed("mr failed"));
    assert_eq!(run.failure(Some(&[same])), None);
}
