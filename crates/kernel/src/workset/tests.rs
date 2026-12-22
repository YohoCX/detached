use std::fs;
use std::path::Path;
use std::sync::Arc;

use detached_core::git::runner::{Kind, out};
use detached_core::git::testutil::Sandbox;
use detached_core::git::worktree::RECIPE;
use detached_core::sessions;
use detached_core::store::{self, RepoStore, Scope};
use gpui::TestAppContext;

use super::*;
use crate::resource::Interest;
use crate::{blocking, invalidate, wait_until};

#[gpui::test]
fn a_held_overlap_check_reloads_on_peer_changes_and_never_polls(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    let make = |branch: &str| {
        let path = sb.path(branch);
        let checkout = path.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", branch, &checkout]);
        let set = sessions::adopt(&sb.state, &ws, branch, &[checkout]).unwrap();
        (set, path.join("shared.txt"))
    };
    let (active, file) = make("active");
    let (peer, peer_file) = make("peer");
    let main_repo = active.members[0].repo.clone();
    let active_checkout = active.members[0].path.clone();
    let peer_checkout = peer.members[0].path.clone();
    fs::write(file, "active edits").unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    cx.update(invalidate::watch);
    wait_until(cx, invalidate::watching);
    let interest = cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(&active.id, cx));
        let resource = overlaps(cx, &active.id);
        Interest::new(resource, cx)
    });
    let has = |cx: &App, count| {
        interest
            .loaded(cx)
            .filter(|r| !r.loading())
            .and_then(|r| r.value.as_ref())
            .is_some_and(|v| v.len() == count)
    };
    let settled = |cx: &App| {
        !invalidate::rescanning(cx)
            && invalidate::watching(cx)
            && !invalidate::status_loading(cx, &main_repo)
            && !invalidate::status_loading(cx, &active_checkout)
            && !invalidate::status_loading(cx, &peer_checkout)
            && has(cx, 0)
    };
    cx.run_until_parked();
    wait_until(cx, settled);
    cx.run_until_parked();
    wait_until(cx, settled);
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
    cx.update(invalidate::deactivated);
    cx.update(invalidate::activated);
    wait_until(cx, settled);
    cx.run_until_parked();
    wait_until(cx, settled);
    assert_eq!(
        cx.read(|cx| interest.read(cx).loads()),
        loads + 2,
        "deactivated + activated reloads once per watched checkout"
    );

    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(sessions::MAIN, cx));
    });
    cx.run_until_parked();
    wait_until(cx, settled);
    let loads = cx.read(|cx| interest.read(cx).loads());
    cx.update(invalidate::activated);
    wait_until(cx, settled);
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| interest.read(cx).loads()),
        loads,
        "activation on MAIN without deactivation does not reload"
    );
    cx.update(invalidate::deactivated);
    cx.update(invalidate::activated);
    wait_until(cx, settled);
    cx.run_until_parked();
    wait_until(cx, settled);
    assert_eq!(
        cx.read(|cx| interest.read(cx).loads()),
        loads + 2,
        "deactivated + activated on MAIN reloads held session checkouts"
    );

    let loads = cx.read(|cx| interest.read(cx).loads());
    let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());
    cx.update(|cx| invalidate::fetched(cx, &scope, &main_repo));
    wait_until(cx, settled);
    cx.run_until_parked();
    wait_until(cx, settled);
    assert_eq!(
        cx.read(|cx| interest.read(cx).loads()),
        loads + 1,
        "main repo fetch reloads overlaps once"
    );

    fs::write(&peer_file, "peer edits").unwrap();
    crate::wait_watched(cx, |cx| has(cx, 1));
    fs::remove_file(peer_file).unwrap();
    crate::wait_watched(cx, |cx| has(cx, 0));
}

#[gpui::test]
fn a_held_session_base_counts_new_work_against_the_saved_commit(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    let path = sb.path("linked").display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "topic", &path]);
    let set = sessions::adopt(&sb.state, &ws, "Topic", &[path]).unwrap();
    let release = sb.commit(&repo, "release", "release\n", "release");
    sb.git(
        &repo,
        &["update-ref", "refs/remotes/origin/release", &release],
    );
    let store = RepoStore::open(&sb.state, &repo).unwrap();
    let recipe = store
        .path(&sb.state, store::Kind::Recipes, Scope::Shared, RECIPE)
        .unwrap();
    std::fs::create_dir_all(recipe.parent().unwrap()).unwrap();
    std::fs::write(&recipe, "base = 'release'\n").unwrap();
    sb.git(&repo, &["add", ".detached"]);
    sb.git(&repo, &["commit", "-qm", "recipe"]);
    let Sandbox { dir: _dir, state } = sb;
    let env = state.env();
    let core = Arc::new(state);
    cx.update(|cx| crate::init(core.clone(), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    let member = &set.members[0];
    let (base, _held) = cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(&set.id, cx));
        assert_eq!(Workspace::get(cx).session_id(), set.id);
        let base = compare_base(cx, member);
        let held = Interest::new(base.clone(), cx);
        (base, held)
    });
    let check = |cx: &App, ahead| {
        let base = base.read(cx);
        !base.loading()
            && base.error.is_none()
            && base.value.as_ref().is_some_and(|v| {
                v.reference == "origin/HEAD"
                    && v.comparison
                        .as_ref()
                        .is_ok_and(|c| (c.ahead, c.behind) == (ahead, 0))
            })
    };
    wait_until(cx, |cx| check(cx, 0));
    assert!(!cx.read(|cx| has_commits_ahead(cx, member)));

    let accept = cx.update(|cx| {
        blocking::run(cx, move || {
            let item = store.item(&core, store::Kind::Recipes, Scope::Shared, RECIPE)?;
            store.accept(&core, &item)
        })
    });
    cx.foreground_executor().block_test(accept).unwrap();
    out(
        &env,
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/release",
        ],
        Kind::Write,
    )
    .unwrap();
    out(
        &env,
        Path::new(&member.path),
        &["commit", "-qm", "more work", "--allow-empty"],
        Kind::Write,
    )
    .unwrap();
    let status = cx.update(|cx| invalidate::status(cx, &member.path));
    cx.foreground_executor().block_test(status);
    wait_until(cx, |cx| check(cx, 1));
    assert!(cx.read(|cx| has_commits_ahead(cx, member)));
}

#[gpui::test]
fn commits_ahead_lists_branch_commits_and_reloads_on_status(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    let path = sb.path("linked").display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "topic", &path]);
    sb.commit(Path::new(&path), "first.txt", "1\n", "first commit");
    let set = sessions::adopt(&sb.state, &ws, "Topic", std::slice::from_ref(&path)).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    let env = state.env();
    let core = Arc::new(state);
    cx.update(|cx| crate::init(core, cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    let (base, _held_base) = cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(&set.id, cx));
        let base = compare_base(cx, &set.members[0]);
        let held = Interest::new(base.clone(), cx);
        (base, held)
    });
    wait_until(cx, |cx| {
        base.read(cx)
            .value
            .as_ref()
            .is_some_and(|b| b.comparison.is_ok())
    });
    let merge_base = cx.read(|cx| {
        base.read(cx)
            .value
            .as_ref()
            .unwrap()
            .comparison
            .as_ref()
            .unwrap()
            .merge_base
            .clone()
    });
    let (commits, _held_commits) = cx.update(|cx| {
        let r = commits_ahead(cx, &path, &merge_base);
        let held = Interest::new(r.clone(), cx);
        (r, held)
    });
    wait_until(cx, |cx| {
        commits
            .read(cx)
            .value
            .as_ref()
            .is_some_and(|list| list.len() == 1 && list[0].subject == "first commit")
    });
    out(
        &env,
        Path::new(&path),
        &["commit", "-qm", "second commit", "--allow-empty"],
        Kind::Write,
    )
    .unwrap();
    let status = cx.update(|cx| invalidate::status(cx, &path));
    cx.foreground_executor().block_test(status);
    wait_until(cx, |cx| {
        commits
            .read(cx)
            .value
            .as_ref()
            .is_some_and(|list| list.len() == 2 && list[0].subject == "second commit")
    });
}

#[test]
fn mission_view_planned_matches_launched_workers_by_repo_and_omits_launched_loops() {
    use detached_core::sessions::mission::{Approval, Brief};
    use detached_core::sessions::plan_loop::{Plan, Step};

    let worker = |repo: Option<&str>, brief: &str| WorkAct {
        repo: repo.map(str::to_owned),
        brief: brief.into(),
        request_id: None,
        scope: None,
        agent: Default::default(),
        plugins: None,
    };
    let plan = Plan {
        repo: "/api".into(),
        branch: "topic".into(),
        steps: vec![Step {
            item: "Ship step".into(),
            check: "Check step".into(),
            paths: vec![],
        }],
        budget: Some(50),
        request_id: None,
        agent: Default::default(),
        plugins: None,
    };
    let mission = Mission {
        revision: 2,
        brief: Brief {
            goal: "Ship".into(),
            limits: "Scope".into(),
            acceptance: "Passes".into(),
            verification: "cargo test".into(),
            workers: vec![worker(Some("/api"), "Fix"), worker(Some("/web"), "Fix")],
            loops: vec![plan.clone()],
            ..Brief::default()
        },
        approval: Some(Approval {
            revision: 2,
            at: 1,
            decision: "ok".into(),
        }),
    };
    let launched = vec![Act::Work(worker(Some("/web"), "Fix")), Act::Loop(plan)];
    let view = MissionView::from_mission(&mission, &launched);
    assert_eq!(view.stage, MissionStage::Approved(2));
    assert_eq!(
        view.planned,
        vec![Assignment {
            kind: AssignmentKind::Worker,
            title: "Fix".into(),
            repo: Some("/api".into()),
        }]
    );
}

#[test]
fn mission_view_matches_workers_and_loops_by_plugins() {
    use detached_core::sessions::mission::{Approval, Brief};
    use detached_core::sessions::plan_loop::{Plan, Step};

    let worker = |repo: Option<&str>, plugins: Option<Vec<&str>>| WorkAct {
        repo: repo.map(str::to_owned),
        brief: "Fix".into(),
        request_id: None,
        scope: None,
        agent: Default::default(),
        plugins: plugins.map(|v| v.into_iter().map(str::to_owned).collect()),
    };
    let plan = |plugins: Option<Vec<&str>>| Plan {
        repo: "/api".into(),
        branch: "topic".into(),
        steps: vec![Step {
            item: "Ship step".into(),
            check: "Check step".into(),
            paths: vec![],
        }],
        budget: Some(50),
        request_id: None,
        agent: Default::default(),
        plugins: plugins.map(|v| v.into_iter().map(str::to_owned).collect()),
    };
    let mission = Mission {
        revision: 2,
        brief: Brief {
            goal: "Ship".into(),
            limits: "Scope".into(),
            acceptance: "Passes".into(),
            verification: "cargo test".into(),
            workers: vec![
                worker(None, Some(vec!["a"])),
                worker(Some("/api"), Some(vec!["b"])),
            ],
            loops: vec![plan(Some(vec!["a"])), plan(Some(vec!["b"]))],
            ..Brief::default()
        },
        approval: Some(Approval {
            revision: 2,
            at: 1,
            decision: "ok".into(),
        }),
    };
    let launched = vec![
        Act::Work(worker(Some("/api"), Some(vec!["a"]))),
        Act::Loop(plan(Some(vec!["b"]))),
        Act::Loop(plan(Some(vec!["b"]))),
    ];
    let view = MissionView::from_mission(&mission, &launched);
    assert_eq!(
        view.planned,
        vec![
            Assignment {
                kind: AssignmentKind::Worker,
                title: "Fix".into(),
                repo: Some("/api".into()),
            },
            Assignment {
                kind: AssignmentKind::Loop { steps: 1 },
                title: "Ship step".into(),
                repo: Some("/api".into()),
            },
        ]
    );
}
