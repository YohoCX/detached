use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use detached_core::env::Env;
use detached_core::git::runner::{Kind, out};
use detached_core::git::testutil::Sandbox;
use detached_core::git::worktree::RECIPE;
use detached_core::sessions;
use detached_core::store::{self, RepoStore, Scope};
use gpui::{Subscription, TestAppContext};

use super::*;
use crate::repo::Repo;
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
        loads + 1,
        "a short absence reloads the mission on screen"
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
        loads,
        "a short absence leaves what is watched to the watcher"
    );
    cx.update(invalidate::deactivated);
    cx.executor().advance_clock(Duration::from_secs(10 * 60));
    cx.update(invalidate::activated);
    wait_until(cx, settled);
    cx.run_until_parked();
    wait_until(cx, settled);
    assert_eq!(
        cx.read(|cx| interest.read(cx).loads()),
        loads + 2,
        "a long absence reloads held session checkouts"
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
                    && v.comparison.as_ref().is_ok_and(|c| c.ahead == ahead)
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

/// Two missions of one repo, the first on screen, each compared with its target.
struct Two {
    _dir: tempfile::TempDir,
    env: Env,
    sets: [Workset; 2],
    /// The repo and each mission's checkout.
    paths: [String; 3],
    bases: [Interest<SessionBase>; 2],
    /// The paths whose status was read.
    read: Rc<RefCell<BTreeSet<String>>>,
    _reads: Subscription,
    watched: bool,
}

impl Two {
    fn new(watched: bool, cx: &mut TestAppContext) -> Self {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        let sets = ["one", "two"].map(|branch| {
            let path = sb.path(branch).display().to_string();
            sb.git(&repo, &["worktree", "add", "-qb", branch, &path]);
            sessions::adopt(&sb.state, &ws, branch, &[path]).unwrap()
        });
        let [one, two] = sets.each_ref().map(|set| &set.members[0]);
        let paths = [&one.repo, &one.path, &two.path].map(String::clone);
        let Sandbox { dir, state } = sb;
        let env = state.env();
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));
        if watched {
            cx.update(invalidate::watch);
        }
        let read = Rc::new(RefCell::new(BTreeSet::new()));
        let seen = read.clone();
        let (bases, reads) = cx.update(|cx| {
            let workspace = Workspace::global(cx);
            workspace.update(cx, |w, cx| w.switch_session(&sets[0].id, cx));
            let reads = cx.subscribe(&workspace, move |_, e, _| {
                if let crate::workspace::Event::Status(path) = e {
                    seen.borrow_mut().insert(path.clone());
                }
            });
            let base = |set: &Workset| Interest::new(compare_base(cx, &set.members[0]), cx);
            (sets.each_ref().map(base), reads)
        });
        let two = Self {
            _dir: dir,
            env,
            sets,
            paths,
            bases,
            read,
            _reads: reads,
            watched,
        };
        two.settle(cx);
        two
    }

    fn settle(&self, cx: &mut TestAppContext) {
        for _ in 0..2 {
            wait_until(cx, |cx| {
                !invalidate::rescanning(cx)
                    && (!self.watched || invalidate::watching(cx))
                    && !(self.paths.iter()).any(|r| invalidate::status_loading(cx, r))
                    && (self.bases.iter()).all(|b| b.loaded(cx).is_some_and(|b| !b.loading()))
            });
            cx.run_until_parked();
        }
    }

    fn compared(&self, cx: &TestAppContext) -> [u64; 2] {
        cx.read(|cx| self.bases.each_ref().map(|b| b.read(cx).loads()))
    }

    fn ahead(&self, cx: &App) -> [bool; 2] {
        let ahead = |set: &Workset| has_commits_ahead(cx, &set.members[0]);
        self.sets.each_ref().map(ahead)
    }

    /// Git in the checkout of the first mission.
    fn git(&self, args: &[&str]) {
        out(&self.env, Path::new(&self.paths[1]), args, Kind::Write).unwrap();
    }

    /// Writes `file` in the first mission and waits until it shows: what the watcher tells of
    /// earlier steps comes before it.
    fn catch_up(&self, file: &str, cx: &mut TestAppContext) {
        let one = &self.paths[1];
        fs::write(Path::new(one).join(file), file).unwrap();
        crate::wait_watched(cx, |cx| shows(one, file, cx));
        self.settle(cx);
    }
}

fn shows(repo: &str, file: &str, cx: &App) -> bool {
    let status = Repo::get(cx, repo).and_then(Repo::status);
    status.is_some_and(|s| s.changes.iter().any(|c| c.path == file))
}

#[gpui::test]
fn a_mission_is_compared_again_when_its_status_changed_or_its_target_moved(
    cx: &mut TestAppContext,
) {
    let two = Two::new(false, cx);
    let [first, second] = two.compared(cx);
    let status = |repo: &str, cx: &mut TestAppContext| {
        cx.update(|cx| invalidate::status(cx, repo).detach());
        two.settle(cx);
    };
    two.read.take();
    for repo in &two.paths {
        status(repo, cx);
    }
    assert_eq!(two.read.take().len(), 3);
    assert_eq!(two.compared(cx), [first, second], "the same status");

    let one = &two.paths[1];
    two.git(&["commit", "-qm", "work", "--allow-empty"]);
    status(one, cx);
    assert_eq!(cx.read(|cx| two.ahead(cx)), [true, false]);
    assert_eq!(two.compared(cx)[1], second);

    two.git(&["push", "-q", "origin", "HEAD:main"]);
    cx.update(|cx| {
        let here = Workspace::get(cx).local_id().clone();
        invalidate::refs(cx, &here, one);
    });
    two.settle(cx);
    assert_eq!(cx.read(|cx| two.ahead(cx)), [false, false]);
}

#[gpui::test]
fn a_commit_compares_its_own_mission_and_a_push_to_the_target_every_one(cx: &mut TestAppContext) {
    let two = Two::new(true, cx);
    two.catch_up("before", cx);
    let [_, second] = two.compared(cx);
    two.read.take();
    two.git(&["commit", "-qm", "work", "--allow-empty"]);
    two.catch_up("after", cx);
    assert_eq!(two.read.take(), [two.paths[1].clone()].into());
    assert_eq!(cx.read(|cx| two.ahead(cx)), [true, false]);
    assert_eq!(two.compared(cx)[1], second);

    two.git(&["push", "-q", "origin", "HEAD:main"]);
    crate::wait_watched(cx, |cx| two.ahead(cx) == [false, false]);
    two.settle(cx);
    assert!(two.compared(cx)[1] > second);
}

#[gpui::test]
fn a_commit_in_main_updates_other_missions_branches_and_behind_without_rereading_their_status(
    cx: &mut TestAppContext,
) {
    let sb = Sandbox::new();
    let repo = sb.path("api");
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    sb.commit(&repo, "f", "base\n", "initial");
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    let wt_path = sb.path("topic").display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "topic", &wt_path]);
    let set = sessions::adopt(&sb.state, &ws, "Topic", &[wt_path]).unwrap();
    let member = set.members[0].clone();
    let (main, topic) = (member.repo.clone(), member.path.clone());
    let Sandbox { dir: _dir, state } = sb;
    let env = state.env();
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    cx.update(invalidate::watch);
    let read = Rc::new(RefCell::new(BTreeSet::new()));
    let seen = read.clone();
    let (base, branches, _reads) = cx.update(|cx| {
        let workspace = Workspace::global(cx);
        workspace.update(cx, |w, cx| w.switch_session(&set.id, cx));
        let reads = cx.subscribe(&workspace, move |_, e, _| {
            if let crate::workspace::Event::Status(path) = e {
                seen.borrow_mut().insert(path.clone());
            }
        });
        let scope = Workspace::get(cx).scope().clone();
        (
            Interest::new(compare_base(cx, &member), cx),
            Interest::new(crate::repo::branches(cx, &scope, &topic), cx),
            reads,
        )
    });
    let settled = |cx: &App| {
        !invalidate::rescanning(cx)
            && invalidate::watching(cx)
            && !invalidate::status_loading(cx, &main)
            && !invalidate::status_loading(cx, &topic)
            && base.loaded(cx).is_some_and(|r| !r.loading())
            && branches.loaded(cx).is_some_and(|r| !r.loading())
    };
    for _ in 0..2 {
        wait_until(cx, settled);
        cx.run_until_parked();
    }
    let behind = |cx: &App| {
        base.loaded(cx)
            .and_then(|r| r.value.as_ref())
            .and_then(|b| b.comparison.as_ref().ok())
            .map(|c| c.behind)
    };
    assert_eq!(cx.read(behind), Some(0));

    read.take();
    out(
        &env,
        Path::new(&main),
        &["commit", "-qm", "main-1", "--allow-empty"],
        Kind::Write,
    )
    .unwrap();
    out(&env, Path::new(&main), &["branch", "side"], Kind::Write).unwrap();
    crate::wait_watched(cx, |cx| {
        behind(cx) == Some(1)
            && branches
                .loaded(cx)
                .and_then(|r| r.value.as_ref())
                .is_some_and(|b| b.local.iter().any(|l| l.name == "side"))
    });
    wait_until(cx, settled);
    assert_eq!(read.take(), [main.clone()].into());

    out(
        &env,
        Path::new(&main),
        &["switch", "-q", "side"],
        Kind::Write,
    )
    .unwrap();
    out(
        &env,
        Path::new(&main),
        &["commit", "-qm", "side-1", "--allow-empty"],
        Kind::Write,
    )
    .unwrap();
    fs::write(Path::new(&topic).join("sync-1"), "1").unwrap();
    crate::wait_watched(cx, |cx| {
        shows(&topic, "sync-1", cx)
            && Repo::get(cx, &main).and_then(Repo::branch).as_deref() == Some("side")
    });
    for _ in 0..2 {
        wait_until(cx, settled);
        cx.run_until_parked();
    }

    read.take();
    out(
        &env,
        Path::new(&main),
        &["update-ref", "refs/heads/main", "HEAD"],
        Kind::Write,
    )
    .unwrap();
    crate::wait_watched(cx, |cx| behind(cx) == Some(2));
    wait_until(cx, settled);
    assert!(read.take().is_empty());
}

#[gpui::test]
fn a_short_absence_reads_the_mission_on_screen_and_what_no_watch_sees(cx: &mut TestAppContext) {
    let two = Two::new(true, cx);
    let [main, one, _] = &two.paths;
    two.catch_up("draft.txt", cx);

    two.read.take();
    cx.update(invalidate::deactivated);
    fs::write(Path::new(main).join("new.txt"), "new").unwrap();
    cx.update(invalidate::activated);
    crate::wait_watched(cx, |cx| shows(main, "new.txt", cx));
    two.settle(cx);
    assert_eq!(two.read.take(), [main.clone(), one.clone()].into());

    cx.update(invalidate::deactivated);
    cx.executor().advance_clock(Duration::from_secs(10 * 60));
    cx.update(invalidate::activated);
    two.settle(cx);
    assert_eq!(two.read.take().len(), 3);
}

#[gpui::test]
fn overlap_check_skips_reloads_and_git_when_no_peer_shares_the_repo(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.commit(&repo, "shared.txt", "base\n", "base");
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    let add = |name: &str| {
        let path = sb.path(name);
        sb.git(
            &repo,
            &["worktree", "add", "-qb", name, path.to_str().unwrap()],
        );
        path
    };
    let solo_dir = add("solo");
    let solo = sessions::adopt(&sb.state, &ws, "Solo", &[solo_dir.display().to_string()]).unwrap();
    let peer_dir = add("peer");
    fs::write(solo_dir.join("shared.txt"), "solo\n").unwrap();
    fs::write(peer_dir.join("shared.txt"), "peer\n").unwrap();

    let trace = sb.path("git.trace");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("GIT_TRACE".into(), trace.display().to_string()));
    let main_repo = solo.members[0].repo.clone();
    let solo_path = solo.members[0].path.clone();
    let Sandbox { dir: _dir, state } = sb;
    let core = Arc::new(state);
    cx.update(|cx| crate::init(core.clone(), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    let interest = cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(&solo.id, cx));
        Interest::new(overlaps(cx, &solo.id), cx)
    });
    wait_until(cx, |cx| {
        !invalidate::status_loading(cx, &solo_path)
            && interest.loaded(cx).is_some_and(|r| !r.loading())
            && crate::blocking::idle(cx)
    });
    cx.run_until_parked();

    let read = || -> Vec<String> {
        fs::read_to_string(&trace)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
            .collect()
    };
    let before_loads = cx.read(|cx| interest.read(cx).loads());
    let before_git = read().len();
    fs::write(solo_dir.join("shared.txt"), "solo again\n").unwrap();
    let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());
    let status = cx.update(|cx| invalidate::status(cx, &solo_path));
    cx.foreground_executor().block_test(status);
    cx.update(|cx| invalidate::fetched(cx, &scope, &main_repo));
    wait_until(cx, |cx| {
        !invalidate::status_loading(cx, &solo_path)
            && !interest.read(cx).loading()
            && crate::blocking::idle(cx)
    });
    cx.run_until_parked();
    let ran = read().split_off(before_git);
    assert_eq!(
        cx.read(|cx| interest.read(cx).loads()),
        before_loads,
        "solo mission reloaded overlaps"
    );
    assert!(
        !ran.iter()
            .any(|c| c.starts_with("git worktree") || c.starts_with("git rev-parse")),
        "solo mission ran overlap git:\n{}",
        ran.join("\n")
    );

    sessions::adopt(&core, &ws, "Peer", &[peer_dir.display().to_string()]).unwrap();
    cx.update(invalidate::rescan);
    wait_until(cx, |cx| {
        !invalidate::rescanning(cx)
            && Workspace::get(cx)
                .sessions()
                .iter()
                .any(|s| s.name == "Peer")
    });
    let with_peer = cx.update(|cx| Interest::new(overlaps(cx, &solo.id), cx));
    wait_until(cx, |cx| {
        with_peer
            .loaded(cx)
            .filter(|r| !r.loading())
            .and_then(|r| r.value.as_ref())
            .is_some_and(|v| v.len() == 1)
    });
}

#[gpui::test]
fn a_held_plan_reloads_when_sharing_or_worktrees_change(cx: &mut TestAppContext) {
    use crate::calls::{WorktreeEdit, WriteOutcome};
    use crate::sharing::{RepoEdit, SharingEdit};

    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let repo_str = repo.display().to_string();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state.add_folder(Some(ws), repo_str.clone()).unwrap();
    let recipe_dir = repo.join(".detached/recipes");
    fs::create_dir_all(&recipe_dir).unwrap();
    fs::write(recipe_dir.join(RECIPE), "base = 'main'\n").unwrap();
    let side_wt = sb.path("side-wt").display().to_string();
    let Sandbox { dir: _dir, state } = sb;
    let env = state.env();
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));

    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let start = Beginning {
        repos: vec![repo_str.clone()],
        branch: Some("topic".into()),
        name: "Topic".into(),
        bases: Default::default(),
    };
    let (plan, _held) = cx.update(|cx| {
        let plan = planned(cx, scope.clone(), &start);
        (plan.clone(), Interest::new(plan, cx))
    });
    let from = |cx: &App| -> Option<std::result::Result<Option<String>, String>> {
        let r = plan.read(cx);
        (!r.loading()).then(|| r.value.as_ref()?.from.first().cloned())?
    };
    wait_until(
        cx,
        |cx| matches!(from(cx), Some(Err(why)) if why.contains("Accept the worktree recipe")),
    );

    let sharing = cx.update(|cx| scope.read_sharing(cx, repo_str.clone()));
    let item = cx
        .foreground_executor()
        .block_test(sharing)
        .unwrap()
        .items
        .into_iter()
        .find(|i| i.name == RECIPE)
        .unwrap();
    let share = |cx: &mut TestAppContext, edit: SharingEdit| {
        let task = cx.update(|cx| scope.edit_sharing(cx, edit));
        cx.foreground_executor().block_test(task).unwrap();
        cx.run_until_parked();
    };
    let accept = || SharingEdit::Repo {
        repo: repo_str.clone(),
        edit: RepoEdit::Accept(item.clone()),
    };

    share(cx, accept());
    assert!(
        cx.read(|cx| {
            let r = plan.read(cx);
            r.loading() || r.value.as_ref().is_some_and(|p| p.from[0].is_ok())
        }),
        "accepting the worktree recipe did not reload the held plan"
    );
    wait_until(cx, |cx| matches!(from(cx), Some(Ok(_))));

    share(cx, SharingEdit::Revoke(item.path.display().to_string()));
    wait_until(
        cx,
        |cx| matches!(from(cx), Some(Err(why)) if why.contains("Accept the worktree recipe")),
    );

    share(cx, accept());
    wait_until(cx, |cx| matches!(from(cx), Some(Ok(_))));

    out(
        &env,
        &repo,
        &["worktree", "add", "-qb", "topic", &side_wt],
        Kind::Write,
    )
    .unwrap();
    cx.update(|cx| invalidate::refs(cx, scope.id(), &repo_str));
    wait_until(
        cx,
        |cx| matches!(from(cx), Some(Err(why)) if why.contains("already checked out")),
    );

    let remove = cx.update(|cx| {
        scope.edit_worktree(
            cx,
            repo_str.clone(),
            WorktreeEdit::Remove {
                path: side_wt,
                force: false,
            },
        )
    });
    assert!(matches!(
        cx.foreground_executor().block_test(remove),
        WriteOutcome::Confirmed(_)
    ));
    wait_until(cx, |cx| matches!(from(cx), Some(Ok(_))));
}

struct CheckPreview {
    _dir: tempfile::TempDir,
    _local_client: tempfile::TempDir,
    _remote: Entity<crate::remote::Remote>,
    client: TestAppContext,
    ws_a: String,
    ws_b: String,
    repo: String,
    checkout: String,
    local: Interest<Vec<detached_core::sessions::acceptance::Row>>,
    mirrored: Interest<Vec<detached_core::sessions::acceptance::Row>>,
}

impl CheckPreview {
    fn open(cx: &mut TestAppContext) -> Self {
        use crate::calls::{Scope as CallScope, ScopeId};
        use crate::invalidate::WatchPath;
        use crate::remote::{LinkState, Remote};

        let sb = Sandbox::new();
        let ws_a = sb.state.save_workspace("Office".into(), None).unwrap();
        let ws_b = sb.state.save_workspace("Home".into(), None).unwrap();
        let api = sb.clone_pair("api").canonicalize().unwrap();
        let web = sb.clone_pair("web").canonicalize().unwrap();
        for (ws, path) in [(&ws_a, &api), (&ws_b, &web)] {
            let dir = path.display().to_string();
            sb.state.add_folder(Some(ws.clone()), dir).unwrap();
        }
        let tree = sb.path("api-worktree");
        let wt = tree.display().to_string();
        sb.git(&api, &["worktree", "add", "-qb", "topic", &wt]);
        sb.commit(&tree, "work", "api", "work");
        let set = sessions::adopt(&sb.state, &ws_a, "Topic", &[wt]).unwrap();
        let (repo, checkout) = (set.members[0].repo.clone(), set.members[0].path.clone());
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| {
            !invalidate::rescanning(cx)
                && crate::settings::loaded(cx)
                && Workspace::get(cx).sessions().iter().any(|s| s.id == set.id)
        });
        let mut client = cx.new_app();
        let _local_client = crate::boot(&mut client);
        let remote = cx.read(|server| {
            client.update(|cx| Remote::loopback("home".into(), ws_a.clone(), server, cx))
        });
        wait_until(&mut client, |cx| {
            remote.read(cx).state() == &LinkState::Online
        });
        let remote_scope = client.read(|cx| remote.read(cx).scope().clone());
        let mirrored =
            client.update(|cx| Interest::new(acceptance::preview(cx, remote_scope, &set), cx));
        let local_id = ScopeId::local(ws_a.clone());
        wait_until(cx, |cx| {
            let w = invalidate::held_watches(&local_id, cx);
            w.contains(&WatchPath::Repo(repo.clone()))
                && w.contains(&WatchPath::Repo(checkout.clone()))
        });
        let scope_a = CallScope::local(ws_a.clone());
        let local = cx.update(|cx| Interest::new(acceptance::preview(cx, scope_a, &set), cx));
        Self {
            _dir,
            _local_client,
            _remote: remote,
            client,
            ws_a,
            ws_b,
            repo,
            checkout,
            local,
            mirrored,
        }
    }

    fn expect(&mut self, cx: &mut TestAppContext, want: &str) {
        let lim = Duration::from_secs(10);
        let gate = |i: &Interest<Vec<detached_core::sessions::acceptance::Row>>, cx: &App| {
            let r = i.read(cx);
            let row = r.value.as_ref()?.first().filter(|_| !r.loading())?;
            Some(format!("{:?}", row.gate))
        };
        let (local, mirrored) = (&self.local, &self.mirrored);
        crate::wait_on(
            cx,
            lim,
            |cx| gate(local, cx),
            |g| g.as_deref() == Some(want),
        );
        crate::wait_on(
            &mut self.client,
            lim,
            |cx| gate(mirrored, cx),
            |g| g.as_deref() == Some(want),
        );
    }
}

#[gpui::test]
fn check_edits_and_revocations_reload_local_and_remote_previews(cx: &mut TestAppContext) {
    use detached_core::processes::{Agents, Definition, gate};
    use detached_core::settings::repo_defaults::{
        CheckException, CheckSpec, DefaultEdit, ExceptionEdit,
    };

    use crate::calls::{Scope as CallScope, SettingsEdit};
    use crate::sharing::{RepoEdit, SharingEdit};

    let mut p = CheckPreview::open(cx);
    p.expect(cx, "Ok(Unconfigured)");
    let (ws_a, repo, checkout) = (p.ws_a.clone(), p.repo.clone(), p.checkout.clone());
    let (scope_a, scope_b) = (
        CallScope::local(ws_a.clone()),
        CallScope::local(p.ws_b.clone()),
    );
    let exec = cx.foreground_executor().clone();
    let settings = |cx: &mut TestAppContext, edit: SettingsEdit| {
        exec.block_test(cx.read(|cx| scope_a.edit_settings(cx, edit)))
            .unwrap();
    };
    let check = CheckSpec {
        command: "exit 0".into(),
        ..Default::default()
    };
    let default = |spec| SettingsEdit::RepoDefault {
        workspace: ws_a.clone(),
        edit: DefaultEdit::Check(spec),
    };
    let own = |own| SettingsEdit::RepoException {
        workspace: ws_a.clone(),
        repo: repo.clone(),
        edit: ExceptionEdit::Check(own),
    };
    settings(cx, default(Some(check)));
    p.expect(cx, "Ok(Needed)");
    settings(cx, own(Some(CheckException::None)));
    p.expect(cx, "Ok(Unconfigured)");
    settings(cx, default(None));
    settings(cx, own(None));

    let def = Definition {
        name: gate::NAME.into(),
        command: "exit 0".into(),
        agents: Agents::Start,
        ..Default::default()
    };
    let create = crate::proc::Edit::Create {
        name: gate::NAME.into(),
        def,
    };
    exec.block_test(cx.read(|cx| scope_a.edit_process(cx, checkout.clone(), create)))
        .unwrap();
    p.expect(cx, "Ok(Needed)");
    let delete = crate::proc::Edit::Delete(gate::NAME.into());
    exec.block_test(cx.read(|cx| scope_a.edit_process(cx, checkout.clone(), delete)))
        .unwrap();
    p.expect(cx, "Ok(Unconfigured)");
    settings(cx, own(None));

    let core = cx.read(|cx| crate::core(cx).clone());
    let store = RepoStore::open(&core, Path::new(&checkout)).unwrap();
    let file = store
        .path(&core, store::Kind::Processes, Scope::Shared, "check.toml")
        .unwrap();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "command = \"exit 0\"\n").unwrap();
    let item = store
        .item(&core, store::Kind::Processes, Scope::Shared, "check.toml")
        .unwrap();
    cx.update(|cx| p.local.refresh(cx));
    p.client.update(|cx| p.mirrored.refresh(cx));
    p.expect(cx, "Err(NotAccepted)");

    let accept = SharingEdit::Repo {
        repo: checkout,
        edit: RepoEdit::Accept(item.clone()),
    };
    exec.block_test(cx.read(|cx| scope_a.edit_sharing(cx, accept)))
        .unwrap();
    p.expect(cx, "Ok(Needed)");
    let revoke = SharingEdit::Revoke(item.path.to_string_lossy().into_owned());
    exec.block_test(cx.read(|cx| scope_b.edit_sharing(cx, revoke)))
        .unwrap();
    p.expect(cx, "Err(NotAccepted)");
}

#[gpui::test]
fn overlap_targets_includes_other_workspaces_on_a_remote_host(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let ws1 = sb.state.save_workspace("First".into(), None).unwrap();
    let ws2 = sb.state.save_workspace("Second".into(), None).unwrap();
    for ws in [&ws1, &ws2] {
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
    }
    let make = |ws: &str, branch: &str| {
        let path = sb.path(branch).display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", branch, &path]);
        sessions::adopt(&sb.state, ws, branch, &[path]).unwrap()
    };
    let one = make(&ws1, "one");
    let two = make(&ws2, "two");
    let (one_id, tree1, tree2) = (
        one.id.clone(),
        one.members[0].path.clone(),
        two.members[0].path.clone(),
    );
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    let scope = |ws: String| {
        crate::calls::Scope::remote("home".into(), ws, || async {
            Err(detached_core::error::Error::Other("unused".into()))
        })
    };
    let (s1, s2) = (scope(ws1), scope(ws2));
    let id1 = s1.id().clone();
    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.project(s1, vec![], std::collections::HashMap::new(), vec![one], cx);
            w.project(s2, vec![], std::collections::HashMap::new(), vec![two], cx);
        });
    });
    let (_, checkouts, has_peers) = cx.read(|cx| overlap_targets(cx, &id1, &one_id));
    assert!(has_peers);
    assert!(checkouts.contains(&tree1));
    assert!(checkouts.contains(&tree2));
}
