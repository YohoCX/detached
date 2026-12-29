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
    two.git(&["commit", "-qm", "work", "--allow-empty"]);
    two.catch_up("after", cx);
    assert_eq!(cx.read(|cx| two.ahead(cx)), [true, false]);
    assert_eq!(two.compared(cx)[1], second);

    two.git(&["push", "-q", "origin", "HEAD:main"]);
    crate::wait_watched(cx, |cx| two.ahead(cx) == [false, false]);
    two.settle(cx);
    assert!(two.compared(cx)[1] > second);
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
