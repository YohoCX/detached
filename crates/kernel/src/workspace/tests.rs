use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use detached_core::git::runner::{Kind, out};
use detached_core::git::testutil::Sandbox;
use detached_core::sessions::MAIN;
use gpui::{App, Entity, Subscription, TestAppContext, WindowId};
use tempfile::TempDir;

use super::*;
use crate::activity::Activity;
use crate::calls::Scope;
use crate::doc::Doc;
use crate::repo::{Repo, SyncError};
use crate::settings::Settings;
use crate::{ui_state, wait_until, wait_watched};

/// The kernel over repos `a` and `b` in an active workspace, every status loaded; `a` is current.
fn boot(cx: &mut TestAppContext) -> (TempDir, String, String) {
    let sb = Sandbox::new();
    // `later/c` is moved into the folder by a test.
    for dir in ["repos/a", "repos/b", "later/c"] {
        let repo = sb.path(dir);
        std::fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "f", "x\n", "initial");
    }
    let Sandbox { dir, state } = sb;
    let folder = dir.path().join("repos").display().to_string();
    state.add_folder(None, folder).unwrap();
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| {
        let w = Workspace::get(cx);
        let loaded = w.repos().len() == 2 && w.repos().iter().all(|r| status(cx, &r.path));
        loaded && !crate::invalidate::rescanning(cx) && !Settings::get(cx).workspaces.is_empty()
    });
    let path = |name| cx.read(|cx| path_of(cx, name));
    (dir, path("a"), path("b"))
}

fn path_of(cx: &App, name: &str) -> String {
    let repos = Workspace::get(cx).repos();
    repos.iter().find(|r| r.name == name).unwrap().path.clone()
}

fn status(cx: &App, repo: &str) -> bool {
    Repo::get(cx, repo).is_some_and(|r| r.status().is_some())
}

#[gpui::test]
fn a_show_event_keeps_its_doc_when_the_dock_changes_the_shown_tab(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let workspace = cx.read(Workspace::global);
    let docs = Rc::new(RefCell::new(vec![]));
    let seen = docs.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &Event, _| {
            if let Event::Shown { doc, .. } = event {
                seen.borrow_mut().push(doc.as_ref().clone());
            }
        })
    });
    workspace.update(cx, |w, cx| {
        w.show(Doc::NewTab, cx);
        w.set_shown(Some(Doc::SessionOverview), cx);
    });
    assert_eq!(*docs.borrow(), [Doc::NewTab]);
}

/// Counts the notifications of `entity` from now on.
fn count<T: 'static>(
    cx: &mut TestAppContext,
    entity: &Entity<T>,
) -> (Rc<Cell<usize>>, Subscription) {
    let n = Rc::new(Cell::new(0));
    let seen = n.clone();
    let sub = cx.update(|cx| cx.observe(entity, move |_, _| seen.set(seen.get() + 1)));
    (n, sub)
}

fn entity(cx: &mut TestAppContext, repo: &str) -> Entity<Repo> {
    cx.read(|cx| Workspace::get(cx).repo(repo).unwrap().clone())
}

fn rescan(cx: &mut TestAppContext) {
    cx.update(crate::invalidate::rescan);
    wait_until(cx, |cx| !crate::invalidate::rescanning(cx));
}

#[gpui::test]
fn a_host_with_equal_ids_has_its_own_selection_and_late_status(cx: &mut TestAppContext) {
    let (_client, a, b) = boot(cx);
    let mut host_cx = cx.new_app();
    let mut host = Sandbox::new();
    let repo = host.path("host");
    host.git(host.dir.path(), &["init", "-q", "host"]);
    let head = host.commit(&repo, "host.txt", "host", "host");
    host.state.env.get_mut().unwrap().vars.extend([
        ("GIT_DIR".into(), repo.join(".git").display().to_string()),
        ("GIT_WORK_TREE".into(), repo.display().to_string()),
    ]);
    host_cx.update(|cx| crate::init(Arc::new(host.state), cx));
    wait_until(&mut host_cx, |cx| !crate::invalidate::rescanning(cx));

    let (workspace, local, repos) = cx.read(|cx| {
        let w = Workspace::get(cx);
        (
            Workspace::global(cx),
            w.local_id().clone(),
            w.repos().to_vec(),
        )
    });
    let scope = host_cx.update(|cx| Scope::loopback("home".into(), local.workspace.clone(), cx));
    let remote = scope.id().clone();
    let local_repo = entity(cx, &a);
    let local_head = cx.read(|cx| local_repo.read(cx).status().unwrap().head.clone());
    let core = cx.read(|cx| crate::core(cx).clone());
    let (_, local_set) =
        detached_core::sessions::new_mission(&core, Some(&local.workspace)).unwrap();
    let mut remote_set = local_set.clone();
    remote_set.name = "Host session".into();
    let events = Rc::new(Cell::new((0, 0)));
    let seen = events.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&workspace, move |_, e: &Event, _| {
            let (switches, statuses) = seen.get();
            match e {
                Event::Switched => seen.set((switches + 1, statuses)),
                Event::Status(_) => seen.set((switches, statuses + 1)),
                _ => {}
            }
        })
    });
    workspace.update(cx, |w, cx| {
        w.session_saved(&local.workspace, local_set.clone(), false, cx);
        w.set_current(Some(b.clone()), cx);
        w.set_shown(Some(Doc::Log { repo: b.clone() }), cx);
        w.project(scope, repos, HashMap::new(), vec![remote_set], cx);
        w.switch_scope(&remote, cx);
        assert_eq!(w.view(cx).id(), Some(local.workspace.as_str()));
        assert_eq!(w.view(cx).current(), Some(a.as_str()));
        assert_eq!(w.view(cx).shown(), None);
        w.switch_session(&local_set.id, cx);
        assert_eq!(w.view(cx).session_name(), "Host session");
        w.set_shown(Some(Doc::NewTab), cx);
    });
    let load = cx.update(|cx| crate::invalidate::status_in(cx, &remote, &a));
    workspace.update(cx, |w, cx| w.switch_scope(&local, cx));
    cx.foreground_executor().block_test(load);
    cx.read(|cx| {
        let w = Workspace::get(cx);
        assert_eq!(w.session_id(), MAIN);
        assert_eq!(w.current(), Some(b.as_str()));
        assert_eq!(w.shown(), Some(&Doc::Log { repo: b.clone() }));
        assert_eq!(
            ui_state::get::<String>(CURRENT, cx),
            Some(local.workspace.clone())
        );
        assert_eq!(w.repo(&a), Some(&local_repo));
        assert_eq!(local_repo.read(cx).status().unwrap().head, local_head);
        let host_repo = w.repo_in(&remote, &a).unwrap();
        assert_ne!(*host_repo, local_repo);
        assert_eq!(host_repo.read(cx).scope(), &remote);
        assert_eq!(
            host_repo.read(cx).status().unwrap().head.as_ref(),
            Some(&head)
        );
    });
    workspace.update(cx, |w, cx| {
        w.switch_scope(&remote, cx);
        assert_eq!(w.view(cx).session_id(), local_set.id);
        assert_eq!(w.view(cx).shown(), Some(&Doc::NewTab));
    });
    assert_eq!(events.get(), (3, 0));
}

#[gpui::test]
fn a_new_projection_supersedes_an_in_flight_status(cx: &mut TestAppContext) {
    let (_dir, a, _) = boot(cx);
    let workspace = cx.read(Workspace::global);
    let task = workspace.update(cx, |w, cx| {
        let id = w.view(cx).local_id().clone();
        let load = w.sources.update(cx, |s, cx| s.refresh(&id, a.clone(), cx));
        w.project_status(&id, &a, Err("newer".into()), cx);
        load
    });
    assert!(!cx.foreground_executor().block_test(task));
    cx.read(|cx| {
        assert!(matches!(
            &Repo::get(cx, &a).unwrap().status,
            Some(Err(e)) if e == "newer"
        ));
    });
}

#[gpui::test]
fn an_empty_mission_is_selectable_and_survives_a_rescan(cx: &mut TestAppContext) {
    use detached_core::sessions;

    let (_dir, a, _) = boot(cx);
    let (core, ws) = cx.read(|cx| {
        let w = Workspace::get(cx);
        assert_eq!(w.session_current(), Some(a.as_str()));
        (crate::core(cx).clone(), w.id().unwrap().to_owned())
    });
    let (_, set) = sessions::new_mission(&core, Some(&ws)).unwrap();
    let id = set.id.clone();
    let cwd = sessions::chat_root(&core, &ws, &id).unwrap().join("chat");
    let doc = Doc::Chat {
        repo: cwd.to_string_lossy().into_owned(),
        n: 0,
    };
    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.session_saved(&ws, set, false, cx);
            w.show_in_scope(ScopeId::local(ws), id.clone(), doc.clone(), false, cx);
        });
    });
    rescan(cx);
    cx.read(|cx| {
        let w = Workspace::get(cx);
        assert_eq!(w.session_id(), id);
        assert!(w.session_tab_only());
        assert!(w.session_repos().is_empty());
        assert_eq!(w.session_current(), None);
        assert_eq!(w.shown(), Some(&doc));
    });
}

#[gpui::test]
fn a_session_is_restored_from_ui_state_and_keeps_workspace_discovery(cx: &mut TestAppContext) {
    use detached_core::sessions;
    let sb = Sandbox::new();
    let a = sb.clone_pair("a");
    let b = sb.clone_pair("b");
    let ws = sb.state.save_workspace("Default".into(), None).unwrap();
    for repo in [&a, &b] {
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
    }
    let linked = sb.path("linked").display().to_string();
    sb.git(&a, &["worktree", "add", "-b", "topic", &linked]);
    std::fs::create_dir(sb.path("alias")).unwrap();
    let alias = sb.path("alias/../linked").display().to_string();
    sb.state
        .add_folder(Some(ws.clone()), alias.clone())
        .unwrap();
    let set = sessions::adopt(&sb.state, &ws, "Topic", &[linked]).unwrap();
    let member = &set.members[0].path;
    cx.update(|cx| {
        ui_state::set(&format!("session.current.{ws}"), &set.id, cx);
        ui_state::set(&format!("workspace.repo.{ws}"), &alias, cx);
        crate::init(Arc::new(sb.state), cx);
    });
    wait_until(cx, |cx| !crate::invalidate::rescanning(cx));
    cx.update(|cx| {
        let w = Workspace::get(cx);
        assert_eq!(w.session_id(), set.id);
        assert_eq!(w.repos().len(), 3);
        assert!(w.repos().iter().any(|r| r.path == alias));
        assert_eq!(w.session_repos()[0].path, *member);
        assert_eq!(w.source().listed_repos().count(), 3);
        assert_eq!(w.repo(&alias), w.repo(member));
        assert!(status(cx, member));
        let workspace = Workspace::global(cx);
        workspace.update(cx, |w, cx| w.switch_session(MAIN, cx));
        assert_eq!(Workspace::get(cx).session_repos().len(), 2);
        assert_eq!(Workspace::get(cx).current(), Some(a.to_str().unwrap()));
        assert!(!crate::invalidate::rescanning(cx));
        assert!(
            Workspace::get(cx)
                .session_repos()
                .iter()
                .all(|r| r.worktree_of.is_none())
        );
        assert_eq!(
            ui_state::get::<String>(&format!("session.current.{ws}"), cx).as_deref(),
            Some(MAIN)
        );
    });
}

#[gpui::test]
fn a_broken_session_is_reported_once_and_its_selection_is_restored(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let main = sb.clone_pair("api");
    let ws = sb.state.save_workspace("Default".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), main.display().to_string())
        .unwrap();
    let linked = sb.path("linked").display().to_string();
    sb.git(&main, &["worktree", "add", "-b", "topic", &linked]);
    let set = detached_core::sessions::adopt(&sb.state, &ws, "Topic", &[linked]).unwrap();
    let manifest = sb
        .state
        .data_dir
        .join("workspaces")
        .join(&ws)
        .join("sessions")
        .join(&set.id)
        .join("manifest.json");
    let saved = std::fs::read(&manifest).unwrap();
    std::fs::write(&manifest, "{").unwrap();
    let key = format!("session.current.{ws}");
    cx.update(|cx| {
        ui_state::set(&key, &set.id, cx);
        crate::init(Arc::new(sb.state), cx);
    });
    wait_until(cx, |cx| !crate::invalidate::rescanning(cx));
    rescan(cx);
    cx.read(|cx| {
        assert_eq!(Workspace::get(cx).session_id(), MAIN);
        assert_eq!(
            ui_state::get::<String>(&key, cx).as_deref(),
            Some(set.id.as_str())
        );
        let activity = Activity::global(cx);
        let notices = &activity.read(cx).notices;
        assert_eq!(
            notices
                .iter()
                .filter(|n| n.reveal.as_ref() == Some(&manifest))
                .count(),
            1
        );
    });
    std::fs::write(&manifest, saved).unwrap();
    rescan(cx);
    cx.read(|cx| assert_eq!(Workspace::get(cx).session_id(), set.id));
}

#[gpui::test]
fn boots_with_the_first_repo_current_and_its_status(cx: &mut TestAppContext) {
    let (_dir, a, _) = boot(cx);
    cx.read(|cx| {
        let w = Workspace::get(cx);
        assert!(w.loaded());
        assert_eq!(w.repos()[0].name, "a");
        assert_eq!(w.current(), Some(a.as_str()));
        let branch = Repo::get(cx, &a).unwrap().status().unwrap().branch.clone();
        assert_eq!(branch.as_deref(), Some("main"));
    });
}

#[gpui::test]
fn a_status_change_notifies_its_repo_and_no_other(cx: &mut TestAppContext) {
    use crate::resource::{self, Interest, On, Policy, Resource};

    let (_dir, a, b) = boot(cx);
    let workspace = cx.read(Workspace::global);
    let held = cx.update(|cx| {
        let repo = a.clone();
        let resource = resource::get(cx, "change count".into(), || {
            Resource::new(
                Policy {
                    fresh_for: None,
                    poll: None,
                },
                move |cx| {
                    let repo = Workspace::get(cx).repo(&repo).unwrap().read(cx);
                    let count = repo.status().unwrap().changes.len();
                    move || Ok(count)
                },
            )
            .on(On::Status(a.clone()))
        });
        Interest::new(resource, cx)
    });
    wait_until(cx, |cx| held.read(cx).value == Some(0));
    let e = entity(cx, &a);
    let (of_a, _a) = count(cx, &e);
    let e = entity(cx, &b);
    let (of_b, _b) = count(cx, &e);
    let (of_w, _w) = count(cx, &workspace);
    let events = Rc::new(RefCell::new(vec![]));
    let seen = events.clone();
    let _events = cx.update(|cx| {
        cx.subscribe(&workspace, move |_, e: &Event, _| match e {
            Event::Status(r) => seen.borrow_mut().push(format!("status {r}")),
            Event::Changed(r) => seen.borrow_mut().push(format!("changed {r}")),
            Event::Shown { .. } => seen.borrow_mut().push("shown".into()),
            Event::Switched => seen.borrow_mut().push("switched".into()),
            Event::SessionGone => seen.borrow_mut().push("session gone".into()),
            Event::SessionBack => seen.borrow_mut().push("session back".into()),
            Event::SessionChanged => seen.borrow_mut().push("session changed".into()),
            Event::Raised | Event::Homeless => unreachable!("one window"),
        })
    });
    std::fs::write(Path::new(&a).join("f"), "y\n").unwrap();
    let task = workspace.update(cx, |w, cx| {
        w.sources
            .update(cx, |s, cx| s.refresh(&w.active.clone(), a.clone(), cx))
    });
    assert!(cx.foreground_executor().block_test(task));
    wait_until(cx, |cx| held.read(cx).value == Some(1));
    let changes = cx.read(|cx| Repo::get(cx, &a).unwrap().status().unwrap().changes.len());
    assert_eq!(changes, 1);
    assert_eq!((of_a.get(), of_b.get(), of_w.get()), (1, 0, 0));
    assert_eq!(
        *events.borrow(),
        [format!("status {a}"), format!("changed {a}")]
    );
}

#[gpui::test]
fn a_fetch_progress_line_notifies_activity_and_no_repo(cx: &mut TestAppContext) {
    // Notices observe `Activity`; the sidebar the workspace and its repos.
    let (_dir, a, b) = boot(cx);
    let (activity, workspace) = cx.read(|cx| (Activity::global(cx), Workspace::global(cx)));
    let (of_activity, _s) = count(cx, &activity);
    let (of_w, _w) = count(cx, &workspace);
    let e = entity(cx, &a);
    let (of_a, _a) = count(cx, &e);
    let e = entity(cx, &b);
    let (of_b, _b) = count(cx, &e);
    let events = Rc::new(Cell::new(0));
    let seen = events.clone();
    let _events =
        cx.update(|cx| cx.subscribe(&workspace, move |_, _: &Event, _| seen.set(seen.get() + 1)));
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (r, task) = (
        a.clone(),
        cx.update(|cx| {
            let r = a.clone();
            activity.update(cx, |act, cx| {
                act.run_op(
                    &r,
                    "Fetch",
                    move |_, _, progress| {
                        progress("Receiving objects: 50%");
                        wait.recv().unwrap();
                    },
                    cx,
                )
            })
        }),
    );
    wait_until(cx, |cx| {
        let ops = &Activity::global(cx).read(cx).ops;
        ops.first().is_some_and(|o| !o.line.is_empty())
    });
    assert!(of_activity.get() >= 2, "the op and its line");
    assert_eq!(
        (of_w.get(), of_a.get(), of_b.get(), events.get()),
        (0, 0, 0, 0)
    );
    go.send(()).unwrap();
    cx.foreground_executor().block_test(task);
    wait_until(cx, |_| of_a.get() == 1);
    assert_eq!(
        (of_w.get(), of_b.get()),
        (0, 0),
        "the op's end refreshes {r} alone"
    );
}

#[gpui::test]
fn a_repository_listed_under_two_paths_is_one_checkout(cx: &mut TestAppContext) {
    let (dir, a, _) = boot(cx);
    let alias = dir.path().join("repos/b/../a").display().to_string();
    cx.update(|cx| crate::core(cx).add_folder(None, alias))
        .unwrap();
    rescan(cx);
    wait_until(cx, |cx| Workspace::get(cx).session_repos().len() == 3);
    cx.read(|cx| {
        let all = Workspace::get(cx).session_checkouts();
        let name = Path::new(&a).file_name();
        assert_eq!(
            all.filter(|r| Path::new(&r.path).file_name() == name)
                .count(),
            1
        );
    });
}

#[gpui::test]
fn a_repo_appearing_on_disk_gains_its_entity_and_one_removed_loses_it(cx: &mut TestAppContext) {
    let (dir, a, b) = boot(cx);
    let kept = entity(cx, &a).downgrade();
    let gone = entity(cx, &b).downgrade();
    std::fs::rename(dir.path().join("later/c"), dir.path().join("repos/c")).unwrap();
    std::fs::remove_dir_all(&b).unwrap();
    rescan(cx);
    cx.read(|cx| {
        let names: Vec<_> = Workspace::get(cx)
            .repos()
            .iter()
            .map(|r| r.name.clone())
            .collect();
        assert_eq!(names, ["a", "c"]);
        let c = path_of(cx, "c");
        assert_eq!(Repo::get(cx, &c).unwrap().path, c);
        assert!(Workspace::get(cx).repo(&b).is_none());
    });
    assert!(kept.upgrade().is_some_and(|k| k == entity(cx, &a)));
    assert!(gone.upgrade().is_none());
}

#[gpui::test]
fn a_status_load_reloads_what_follows_that_repo_and_nothing_else(cx: &mut TestAppContext) {
    use crate::resource::{self, Interest, On, Policy, Resource};
    let (_dir, a, b) = boot(cx);
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let loads = n.clone();
    let r = cx.update(|cx| {
        let policy = Policy {
            fresh_for: None,
            poll: None,
        };
        let load = move |_: &App| {
            let n = loads.clone();
            move || Ok(n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1)
        };
        let r = resource::get(cx, "follows a".into(), || {
            Resource::new(policy, load).on(On::Status(a.clone()))
        });
        Interest::new(r, cx)
    });
    let value = |cx: &mut TestAppContext| {
        wait_until(cx, |cx| !r.read(cx).loading());
        cx.read(|cx| r.read(cx).value)
    };
    assert_eq!(value(cx), Some(1));
    for (repo, want) in [(&b, 1), (&a, 2)] {
        let task = cx.update(|cx| crate::invalidate::status(cx, repo));
        cx.foreground_executor().block_test(task);
        assert_eq!(value(cx), Some(want));
    }
}

#[gpui::test]
fn switching_the_current_repo_notifies_once(cx: &mut TestAppContext) {
    let (_dir, a, b) = boot(cx);
    let workspace = cx.read(Workspace::global);
    let (of_w, _w) = count(cx, &workspace);
    let e = entity(cx, &a);
    let (of_a, _a) = count(cx, &e);
    workspace.update(cx, |w, cx| w.set_current(Some(b.clone()), cx));
    cx.run_until_parked();
    assert_eq!((of_w.get(), of_a.get()), (1, 0));
    assert_eq!(
        cx.read(|cx| Workspace::get(cx).current().map(str::to_owned)),
        Some(b)
    );
}

#[gpui::test]
fn a_switch_relists_emits_once_and_brings_back_each_workspace_s_current_repo(
    cx: &mut TestAppContext,
) {
    let (dir, _a, b) = boot(cx);
    let core = cx.read(|cx| crate::core(cx).clone());
    let first = cx.read(|cx| Workspace::get(cx).id().unwrap().to_string());
    let other = core.save_workspace("Other".into(), None).unwrap();
    let later = dir.path().join("later").display().to_string();
    core.add_folder(Some(other.clone()), later).unwrap();
    let workspace = cx.read(Workspace::global);
    workspace.update(cx, |w, cx| w.set_current(Some(b.clone()), cx));
    let switched = Rc::new(Cell::new(0));
    let n = switched.clone();
    let _s = cx.update(|cx| {
        cx.subscribe(&workspace, move |_, e: &Event, _| {
            if matches!(e, Event::Switched) {
                n.set(n.get() + 1)
            }
        })
    });
    let switch = |cx: &mut TestAppContext, id: &str| {
        let id = id.to_string();
        workspace.update(cx, |w, cx| w.switch(id.clone(), cx));
        wait_until(cx, |cx| {
            Workspace::get(cx).id() == Some(id.as_str()) && !crate::invalidate::rescanning(cx)
        });
    };
    switch(cx, &other);
    assert_eq!(switched.get(), 1);
    cx.read(|cx| {
        let w = Workspace::get(cx);
        let names: Vec<_> = w.repos().iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["c"]);
        assert_eq!(w.current(), Some(w.repos()[0].path.as_str()));
        assert_eq!(w.name(cx), Some("Other"));
        assert!(w.repo(&b).is_none(), "nothing holds it");
        assert_eq!(ui_state::get::<String>(CURRENT, cx), Some(other.clone()));
    });
    switch(cx, &first);
    assert_eq!(switched.get(), 2);
    cx.read(|cx| {
        let w = Workspace::get(cx);
        assert_eq!(w.repos().len(), 2);
        assert_eq!(w.current(), Some(b.as_str()), "its current repo is back");
    });
}

#[gpui::test]
fn a_held_repo_keeps_its_entity_off_the_list_until_released(cx: &mut TestAppContext) {
    let (_dir, a, b) = boot(cx);
    let workspace = cx.read(Workspace::global);
    let kept = entity(cx, &a);
    workspace.update(cx, |w, cx| {
        w.sources
            .update(cx, |s, cx| s.hold_in(&w.active.clone(), &a, cx));
        let rb = w.view(cx).repos()[1].clone();
        w.set_repos(vec![rb.clone()], cx);
        assert!(w.view(cx).repo(&a).is_some_and(|e| *e == kept));
        assert!(w.view(cx).repos().iter().all(|r| r.path != a));
        w.sources
            .update(cx, |s, _| s.release_in(&w.active.clone(), &a));
        assert!(w.view(cx).repo(&a).is_none());
        assert_eq!(w.view(cx).current(), Some(b.as_str()));
    });
}

#[gpui::test]
fn a_listing_moves_current_off_a_repo_gone(cx: &mut TestAppContext) {
    let (_dir, a, b) = boot(cx);
    let workspace = cx.read(Workspace::global);
    workspace.update(cx, |w, cx| {
        let (ra, rb) = (w.view(cx).repos()[0].clone(), w.view(cx).repos()[1].clone());
        w.set_current(Some(b.clone()), cx);
        w.set_repos(vec![ra.clone()], cx);
        assert_eq!(w.view(cx).current(), Some(a.as_str()));
        w.set_repos(vec![rb, ra], cx);
        assert_eq!(
            w.view(cx).current(),
            Some(a.as_str()),
            "a listed current stays"
        );
        w.set_repos(vec![], cx);
        assert_eq!(w.view(cx).current(), None);
        assert!(w.view(cx).source().entities.is_empty());
    });
}

#[gpui::test]
fn an_op_shows_its_latest_progress_then_refreshes_the_status(cx: &mut TestAppContext) {
    let (_dir, repo, _) = boot(cx);
    cx.update(|cx| Repo::update(cx, &repo, |r, _| r.status = None));
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let r = repo.clone();
    let task = cx.update(|cx| {
        Activity::global(cx).update(cx, |a, cx| {
            a.run_op(
                &r,
                "Fetch",
                move |_, id, progress| {
                    progress("one");
                    progress("two");
                    wait.recv().unwrap();
                    id
                },
                cx,
            )
        })
    });
    wait_until(cx, |cx| {
        let ops = &Activity::global(cx).read(cx).ops;
        ops.first().is_some_and(|o| o.line == "two")
    });
    let id = cx.read(|cx| {
        let op = &Activity::global(cx).read(cx).ops[0];
        assert_eq!(
            (op.label.as_str(), op.repo.as_str()),
            ("Fetch", repo.as_str())
        );
        op.id
    });
    go.send(()).unwrap();
    assert_eq!(cx.foreground_executor().block_test(task), id);
    wait_until(cx, |cx| {
        Activity::global(cx).read(cx).ops.is_empty() && status(cx, &repo)
    });
}

fn watch(cx: &mut TestAppContext) {
    cx.update(crate::invalidate::watch);
    wait_until(cx, crate::invalidate::watching);
}

fn changes(cx: &App, repo: &str) -> usize {
    Repo::get(cx, repo)
        .and_then(|r| r.status())
        .map_or(0, |s| s.changes.len())
}

#[gpui::test]
fn the_watcher_follows_the_current_repo_and_a_commit_anywhere(cx: &mut TestAppContext) {
    let (_dir, a, b) = boot(cx);
    watch(cx);
    std::fs::write(Path::new(&a).join("new"), "x").unwrap();
    wait_watched(cx, |cx| changes(cx, &a) == 1);
    let head = |cx: &App| {
        Repo::get(cx, &b)
            .and_then(|r| r.status())
            .and_then(|s| s.head.clone())
    };
    let before = cx.read(head);
    let env = cx.read(|cx| crate::core(cx).env());
    let git = |args: &[&str]| out(&env, Path::new(&b), args, Kind::Write).unwrap();
    git(&["commit", "-qm", "outside", "--allow-empty"]);
    wait_watched(cx, |cx| head(cx) != before);
    let workspace = cx.read(Workspace::global);
    workspace.update(cx, |w, cx| w.set_current(Some(b.clone()), cx));
    wait_until(cx, crate::invalidate::watching);
    std::fs::write(Path::new(&b).join("new"), "x").unwrap();
    wait_watched(cx, |cx| changes(cx, &b) == 1);
}

#[gpui::test]
fn a_branch_made_outside_shows_in_the_branch_list(cx: &mut TestAppContext) {
    let (_dir, a, _) = boot(cx);
    watch(cx);
    cx.update(|cx| Repo::update(cx, &a, |r, cx| r.load_branch_names(cx)));
    let names = |cx: &App| Repo::get(cx, &a).and_then(|r| r.branch_names.clone());
    wait_until(cx, |cx| names(cx).is_some());
    let env = cx.read(|cx| crate::core(cx).env());
    out(&env, Path::new(&a), &["branch", "topic"], Kind::Write).unwrap();
    wait_watched(cx, |cx| {
        names(cx).is_some_and(|n| n.contains(&"topic".into()))
    });
}

#[gpui::test]
fn a_sync_failure_stays_until_success_or_status_clears_it(cx: &mut TestAppContext) {
    use detached_core::error::Error;
    use detached_core::types::{PullResult, RepoStatus};

    let (_dir, a, _) = boot(cx);
    let status = cx.read(|cx| Repo::get(cx, &a).unwrap().status().unwrap().clone());
    let err = |cx: &App| Repo::get(cx, &a).unwrap().last_sync.clone();
    cx.update(|cx| {
        Repo::update(cx, &a, |r, cx| {
            r.record_sync(&Err(Error::Other("offline".into())), cx);
        });
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(60));
    assert_eq!(cx.read(err), Some(SyncError::Failed("offline".into())));

    cx.update(|cx| {
        Repo::update(cx, &a, |r, cx| r.record_auto_fetch(None, cx));
    });
    assert_eq!(cx.read(err), None);

    cx.update(|cx| {
        Repo::update(cx, &a, |r, cx| {
            let diverged = Ok(Some(PullResult::Diverged {
                ahead: 1,
                behind: 1,
            }));
            r.record_sync(&diverged, cx);
        });
    });
    assert!(matches!(cx.read(err), Some(SyncError::Diverged(_))));
    cx.update(|cx| {
        Repo::update(cx, &a, |r, _| {
            r.set_status(Some(Ok(RepoStatus {
                ahead: 1,
                behind: 1,
                ..status.clone()
            })));
        });
    });
    assert!(matches!(cx.read(err), Some(SyncError::Diverged(_))));
    cx.update(|cx| {
        Repo::update(cx, &a, |r, _| {
            r.set_status(Some(Ok(RepoStatus {
                ahead: 0,
                behind: 1,
                ..status.clone()
            })));
        });
    });
    assert_eq!(cx.read(err), None);
}

#[gpui::test]
fn open_scope_switches_before_projection_and_remove_scope_returns_to_local(
    cx: &mut TestAppContext,
) {
    let (_dir, _, _) = boot(cx);
    let local = cx.read(|cx| Workspace::get(cx).local_id().clone());
    let remote = Scope::remote("home".into(), "ws".into(), || async {
        Err(detached_core::error::Error::Other("offline".into()))
    });
    let remote_id = remote.id().clone();
    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.open_scope(remote, cx));
    });
    cx.read(|cx| {
        let w = Workspace::get(cx);
        assert_eq!(w.scope().id(), &remote_id);
        assert!(!w.loaded());
    });
    cx.update(|cx| {
        Workspace::remove_scope(&remote_id, cx);
    });
    cx.read(|cx| {
        let w = Workspace::get(cx);
        assert_eq!(w.scope().id(), &local);
        assert!(w.scope_in(&remote_id).is_none());
    });
}

#[gpui::test]
fn the_windows_of_the_last_quit_are_known_after_the_first_has_a_workspace_here(
    cx: &mut TestAppContext,
) {
    let away = Scope::remote("home".into(), "ws".into(), || async {
        Err(detached_core::error::Error::Other("offline".into()))
    });
    let away = away.id().clone();
    cx.update(|cx| {
        ui_state::set("window.open", [1, 0], cx);
        ui_state::set("workspace.away@2", &away, cx);
    });
    let _boot = boot(cx);
    assert_eq!(cx.update(last), [(1, Some(away)), (0, None)]);
    assert!(cx.update(last).is_empty(), "they come back once");
}

#[gpui::test]
fn switch_session_refreshes_all_session_repos_and_set_current_clamps(cx: &mut TestAppContext) {
    let (dir, a, b) = boot(cx);
    let env = cx.read(|cx| crate::core(cx).env());
    let wt_a = dir.path().join("wt-a");
    let wt_b = dir.path().join("wt-b");
    out(
        &env,
        Path::new(&a),
        &["worktree", "add", "-b", "topic-a", wt_a.to_str().unwrap()],
        Kind::Write,
    )
    .unwrap();
    out(
        &env,
        Path::new(&b),
        &["worktree", "add", "-b", "topic-b", wt_b.to_str().unwrap()],
        Kind::Write,
    )
    .unwrap();
    let wt_a_str = detached_core::os::canonical(&wt_a)
        .unwrap()
        .display()
        .to_string();
    let wt_b_str = detached_core::os::canonical(&wt_b)
        .unwrap()
        .display()
        .to_string();

    let (core, ws) = cx.read(|cx| {
        (
            crate::core(cx).clone(),
            Workspace::get(cx).id().unwrap().to_owned(),
        )
    });
    let set = detached_core::sessions::adopt(
        &core,
        &ws,
        "Feature",
        &[wt_a_str.clone(), wt_b_str.clone()],
    )
    .unwrap();
    let sid = set.id.clone();

    let workspace = cx.read(Workspace::global);
    workspace.update(cx, |w, cx| w.session_saved(&ws, set, true, cx));
    wait_until(cx, |cx| status(cx, &wt_a_str) && status(cx, &wt_b_str));

    // set_current clamps out-of-session paths and None in named sessions.
    workspace.update(cx, |w, cx| {
        assert_eq!(w.view(cx).current(), Some(wt_a_str.as_str()));
        assert_eq!(w.view(cx).session_current(), Some(wt_a_str.as_str()));
        w.set_current(Some(a.clone()), cx);
        assert_eq!(w.view(cx).current(), Some(wt_a_str.as_str()));
        assert_eq!(w.view(cx).session_current(), Some(wt_a_str.as_str()));
        w.set_current(None, cx);
        assert_eq!(w.view(cx).current(), Some(wt_a_str.as_str()));
        assert_eq!(w.view(cx).session_current(), Some(wt_a_str.as_str()));
        w.set_current(Some(wt_b_str.clone()), cx);
        assert_eq!(w.view(cx).current(), Some(wt_b_str.as_str()));
        assert_eq!(w.view(cx).session_current(), Some(wt_b_str.as_str()));
    });

    // Switch away so worktrees are unwatched, dirty both, then switch back.
    workspace.update(cx, |w, cx| w.switch_session(MAIN, cx));
    std::fs::write(wt_a.join("dirty-a.txt"), "a\n").unwrap();
    std::fs::write(wt_b.join("dirty-b.txt"), "b\n").unwrap();

    workspace.update(cx, |w, cx| w.switch_session(&sid, cx));
    wait_until(cx, |cx| {
        changes(cx, &wt_a_str) == 1 && changes(cx, &wt_b_str) == 1
    });
}

#[gpui::test]
fn vanished_worktree_skips_status_and_branch_errors_while_existing_repo_errors_surface(
    cx: &mut TestAppContext,
) {
    let (dir, a, b) = boot(cx);
    let env = cx.read(|cx| crate::core(cx).env());
    let wt = dir.path().join("wt-a");
    out(
        &env,
        Path::new(&a),
        &[
            "worktree",
            "add",
            "-qb",
            "feat/vanish",
            wt.to_str().unwrap(),
        ],
        Kind::Write,
    )
    .unwrap();
    let wt_str = detached_core::os::canonical(&wt)
        .unwrap()
        .display()
        .to_string();
    let (core, ws, scope) = cx.read(|cx| {
        let w = Workspace::get(cx);
        (
            crate::core(cx).clone(),
            w.id().unwrap().to_owned(),
            w.local_id().clone(),
        )
    });
    let set = detached_core::sessions::adopt(&core, &ws, "Vanish", std::slice::from_ref(&wt_str))
        .unwrap();
    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.session_saved(&ws, set, true, cx);
            w.sources.update(cx, |s, cx| s.hold_in(&scope, &wt_str, cx));
        });
    });
    wait_until(cx, |cx| status(cx, &wt_str));
    cx.update(|cx| {
        Repo::update_in(cx, &scope, &wt_str, |r, cx| r.load_branch_names(cx));
        Repo::update_in(cx, &scope, &b, |r, cx| r.load_branch_names(cx));
    });
    wait_until(cx, |cx| {
        Repo::get_in(cx, &scope, &wt_str).is_some_and(|r| r.branch_names.is_some())
            && Repo::get_in(cx, &scope, &b).is_some_and(|r| r.branch_names.is_some())
    });

    out(
        &env,
        Path::new(&a),
        &["worktree", "remove", "--force", &wt_str],
        Kind::Write,
    )
    .unwrap();
    assert!(!Path::new(&wt_str).exists());

    let before = cx.read(|cx| {
        Repo::get_in(cx, &scope, &wt_str)
            .unwrap()
            .branches_finished()
    });
    let refresh = cx.update(|cx| {
        crate::invalidate::refs(cx, &scope, &wt_str);
        crate::invalidate::status_in(cx, &scope, &wt_str)
    });
    cx.foreground_executor().block_test(refresh);
    wait_until(cx, |cx| {
        crate::blocking::idle(cx)
            && Repo::get_in(cx, &scope, &wt_str)
                .is_some_and(|r| r.branches_finished() > before && !r.branches_loading())
    });
    cx.run_until_parked();

    cx.read(|cx| {
        let errors: Vec<_> = Activity::global(cx)
            .read(cx)
            .log
            .iter()
            .filter(|e| e.level != crate::activity::Level::Info)
            .map(|e| e.text.clone())
            .collect();
        assert!(errors.is_empty(), "unexpected Activity errors: {errors:?}");
        assert!(
            Repo::get_in(cx, &scope, &wt_str).is_some_and(|r| !matches!(r.status, Some(Err(_)))),
            "vanished worktree should not store a raw git status error"
        );
    });

    // A real git error on an existing directory must still surface in status and Activity.
    std::fs::remove_dir_all(Path::new(&b).join(".git")).unwrap();
    assert!(Path::new(&b).is_dir());
    let broken_refresh = cx.update(|cx| {
        crate::invalidate::refs(cx, &scope, &b);
        crate::invalidate::status_in(cx, &scope, &b)
    });
    cx.foreground_executor().block_test(broken_refresh);
    wait_until(cx, |cx| crate::activity::quiet(cx, ""));
    cx.read(|cx| {
        assert!(
            Repo::get_in(cx, &scope, &b).is_some_and(|r| matches!(r.status, Some(Err(_)))),
            "existing directory with broken git must still report a status error"
        );
    });
}

/// Two windows over workspaces One and Two, and a third workspace that neither has.
fn boot_two(cx: &mut TestAppContext) -> (TempDir, [ScopeId; 3], [Entity<Workspace>; 2]) {
    let sb = Sandbox::new();
    let ids = ["One", "Two", "Three"].map(|name| {
        let id = sb.state.save_workspace(name.into(), None).unwrap();
        let folder = sb.clone_pair(&name.to_lowercase()).display().to_string();
        sb.state.add_folder(Some(id.clone()), folder).unwrap();
        ScopeId::local(id)
    });
    let Sandbox { dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| !crate::invalidate::rescanning(cx));
    let windows = cx.update(|cx| {
        attach(WindowId::from(1), cx);
        prepare(
            free_slot(cx),
            Some(Scope::local(ids[1].workspace.clone())),
            cx,
        );
        attach(WindowId::from(2), cx);
        [1, 2].map(|n| cx.at_window(Some(WindowId::from(n)), |cx| Workspace::global(cx)))
    });
    (dir, ids, windows)
}

fn active(cx: &mut TestAppContext, windows: &[Entity<Workspace>; 2]) -> [ScopeId; 2] {
    windows
        .each_ref()
        .map(|w| cx.read(|cx| w.read(cx).active.clone()))
}

#[gpui::test]
fn each_window_has_its_own_workspace_and_keeps_it_for_the_next_start(cx: &mut TestAppContext) {
    let (_dir, [one, two, _], windows) = boot_two(cx);
    assert_eq!(active(cx, &windows), [one.clone(), two.clone()]);
    cx.update(|cx| {
        let names = [1, 2].map(|n| {
            let name = |cx: &mut App| Workspace::get(cx).repos()[0].name.clone();
            cx.at_window(Some(WindowId::from(n)), name)
        });
        assert_eq!(names, ["one", "two"]);
        assert_eq!(Workspace::get(cx).scope_id(), &two, "the last one in front");
        came_forward(WindowId::from(1), cx);
        assert_eq!(Workspace::get(cx).scope_id(), &one);
        let kept = |key: &str, cx: &App| ui_state::get::<String>(key, cx);
        assert_eq!(kept("workspace.current", cx), Some(one.workspace.clone()));
        assert_eq!(kept("workspace.current@2", cx), Some(two.workspace.clone()));
        assert_eq!(
            ui_state::get::<Vec<usize>>("window.open", cx).unwrap(),
            [0, 1]
        );
    });
    rescan(cx);
    assert_eq!(active(cx, &windows), [one, two]);
}

#[gpui::test]
fn what_is_open_in_another_window_is_shown_there(cx: &mut TestAppContext) {
    let (_dir, [one, two, _], windows) = boot_two(cx);
    let raised = Rc::new(Cell::new(0));
    let shown = Rc::new(RefCell::new(vec![]));
    let _subs = cx.update(|cx| {
        let (raised, shown) = (raised.clone(), shown.clone());
        let first = cx.subscribe(&windows[0], |_, _: &Event, _| {
            panic!("nothing happens here")
        });
        let second = cx.subscribe(&windows[1], move |_, e: &Event, _| match e {
            Event::Raised => raised.set(raised.get() + 1),
            Event::Shown { doc, .. } => shown.borrow_mut().push(doc.as_ref().clone()),
            _ => {}
        });
        (first, second)
    });
    windows[0].update(cx, |w, cx| {
        w.switch_scope(&two, cx);
        w.show_in_scope(two.clone(), MAIN.into(), Doc::NewTab, false, cx);
    });
    cx.run_until_parked();
    assert_eq!(active(cx, &windows), [one, two]);
    assert_eq!(raised.get(), 2);
    assert_eq!(*shown.borrow(), [Doc::NewTab]);
}

#[gpui::test]
fn a_window_whose_workspace_is_gone_takes_a_free_one_or_closes(cx: &mut TestAppContext) {
    let (_dir, [one, two, three], windows) = boot_two(cx);
    let homeless = Rc::new(Cell::new(false));
    let seen = homeless.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&windows[1], move |_, e: &Event, _| {
            seen.set(seen.get() || matches!(e, Event::Homeless));
        })
    });
    let delete = |cx: &mut TestAppContext, scope: &ScopeId| {
        let core = cx.read(|cx| crate::core(cx).clone());
        core.remove_workspace(scope.workspace.clone()).unwrap();
        rescan(cx);
    };
    delete(cx, &two);
    assert_eq!(active(cx, &windows), [one, three.clone()]);
    assert!(!homeless.get());
    delete(cx, &three);
    assert!(homeless.get());
}

#[gpui::test]
fn the_last_window_that_closes_leaves_its_workspace_to_the_next(cx: &mut TestAppContext) {
    let (_dir, [_, two, _], windows) = boot_two(cx);
    cx.update(|cx| {
        closed(WindowId::from(1), cx);
        assert_eq!(ui_state::get::<Vec<usize>>("window.open", cx).unwrap(), [1]);
        closed(WindowId::from(2), cx);
        assert_eq!(ui_state::get::<Vec<usize>>("window.open", cx).unwrap(), [1]);
        assert_eq!(Workspace::get(cx).scope_id(), &two);
        attach(WindowId::from(3), cx);
        assert_eq!(Workspace::global(cx), windows[1]);
        assert_eq!(Workspace::window_of(&two, cx), Some(WindowId::from(3)));
    });
}

#[gpui::test]
fn a_window_on_another_machine_keeps_its_local_workspace_across_restart(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let [one, two, three] = ["One", "Two", "Three"].map(|name| {
        let id = sb.state.save_workspace(name.into(), None).unwrap();
        let folder = sb.clone_pair(&name.to_lowercase()).display().to_string();
        sb.state.add_folder(Some(id.clone()), folder).unwrap();
        ScopeId::local(id)
    });
    let Sandbox { dir: _dir, state } = sb;
    let offline = |host: &str, ws: &str| {
        Scope::remote(host.into(), ws.into(), || async {
            Err(detached_core::error::Error::Other("offline".into()))
        })
    };
    let away_one = offline("home", "remote-1");
    let away_two = offline("home", "remote-2");
    cx.update(|cx| {
        ui_state::set("window.open", [0usize, 1], cx);
        ui_state::set("workspace.current", &two.workspace, cx);
        ui_state::set("workspace.current@2", &three.workspace, cx);
        ui_state::set("workspace.away", away_one.id(), cx);
        ui_state::set("workspace.away@2", away_two.id(), cx);
        crate::init(Arc::new(state), cx);
        // Matches `shell::open_windows`: remote scopes are opened before the first listing finishes.
        attach(WindowId::from(1), cx);
        Workspace::global(cx).update(cx, |w, cx| w.open_scope(away_one, cx));
        prepare(1, Some(away_two), cx);
        attach(WindowId::from(2), cx);
    });
    wait_until(cx, |cx| !crate::invalidate::rescanning(cx));
    cx.update(|cx| {
        let first_local = cx.at_window(Some(WindowId::from(1)), |cx| {
            Workspace::get(cx).local_id().clone()
        });
        let second_local = cx.at_window(Some(WindowId::from(2)), |cx| {
            Workspace::get(cx).local_id().clone()
        });
        assert_ne!(first_local, one);
        assert_eq!(first_local, two);
        assert_eq!(second_local, three);
        assert_eq!(
            ui_state::get::<String>("workspace.current", cx),
            Some(two.workspace.clone())
        );
        assert_eq!(
            ui_state::get::<String>("workspace.current@2", cx),
            Some(three.workspace.clone())
        );
    });
}

#[gpui::test]
fn a_window_goes_home_to_a_workspace_that_no_other_window_has(cx: &mut TestAppContext) {
    let (_dir, [one, two, _], windows) = boot_two(cx);
    let remote = Scope::remote("home".into(), "ws".into(), || async {
        Err(detached_core::error::Error::Other("offline".into()))
    });
    let home = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.at_window(Some(WindowId::from(1)), |cx| Workspace::home(cx)))
    };
    windows[0].update(cx, |w, cx| w.open_scope(remote, cx));
    assert_eq!(home(cx), one);
    windows[1].update(cx, |w, cx| w.switch_scope(&one, cx));
    wait_until(cx, |cx| {
        windows[1].read(cx).active == one && !crate::invalidate::rescanning(cx)
    });
    assert_eq!(home(cx), two, "another window has the last one");
}

#[gpui::test]
fn a_window_opening_on_another_machine_keeps_its_own_local_workspace(cx: &mut TestAppContext) {
    let (_dir, [one, two, three], windows) = boot_two(cx);
    let remote = || {
        Scope::remote("home".into(), "ws".into(), || async {
            Err(detached_core::error::Error::Other("offline".into()))
        })
    };
    windows[1].update(cx, |w, cx| w.switch_scope(&three, cx));
    wait_until(cx, |cx| {
        windows[1].read(cx).active == three && !crate::invalidate::rescanning(cx)
    });
    windows[1].update(cx, |w, cx| w.open_scope(remote(), cx));
    assert_eq!(
        windows[1].read_with(cx, |w, _| w.local.clone()),
        three,
        "opening a remote scope keeps the window's local workspace"
    );
    // Closing and reopening slot 1 on a remote scope restores its remembered local workspace.
    cx.update(|cx| {
        closed(WindowId::from(2), cx);
        prepare(1, Some(remote()), cx);
        attach(WindowId::from(3), cx);
        let reopened = cx.at_window(Some(WindowId::from(3)), |cx| {
            Workspace::get(cx).local_id().clone()
        });
        assert_eq!(reopened, three);
    });
    // Without a remembered local workspace, a remote window picks a free one rather than empty or taken.
    cx.update(|cx| {
        closed(WindowId::from(3), cx);
        ui_state::remove("workspace.current@2", cx);
        ui_state::remove("workspace.local@2", cx);
        prepare(1, Some(remote()), cx);
        attach(WindowId::from(4), cx);
        let picked = cx.at_window(Some(WindowId::from(4)), |cx| {
            Workspace::get(cx).local_id().clone()
        });
        assert!(!picked.workspace.is_empty());
        assert_ne!(picked, one);
        assert!(picked == two || picked == three);
    });
}

#[gpui::test]
fn switching_to_an_unloaded_local_workspace_from_a_remote_scope_activates_it(
    cx: &mut TestAppContext,
) {
    let sb = Sandbox::new();
    let [_one, two] = ["One", "Two"].map(|name| {
        let id = sb.state.save_workspace(name.into(), None).unwrap();
        let folder = sb.clone_pair(&name.to_lowercase()).display().to_string();
        sb.state.add_folder(Some(id.clone()), folder).unwrap();
        ScopeId::local(id)
    });
    let Sandbox { dir: _dir, state } = sb;
    let remote = Scope::remote("home".into(), "office".into(), || async {
        Err(detached_core::error::Error::Other("offline".into()))
    });
    let remote_id = remote.id().clone();
    cx.update(|cx| {
        ui_state::set("workspace.current@2", &two.workspace, cx);
        crate::init(Arc::new(state), cx);
        attach(WindowId::from(1), cx);
        prepare(1, Some(remote), cx);
        attach(WindowId::from(2), cx);
        cx.at_window(Some(WindowId::from(2)), |cx| {
            let w = Workspace::get(cx);
            assert_eq!(w.scope_id(), &remote_id);
            assert_eq!(w.local_id(), &two);
            assert!(!w.loaded_in(&two));
            Workspace::global(cx).update(cx, |w, cx| w.switch_scope(&two, cx));
        });
    });
    wait_until(cx, |cx| !crate::invalidate::rescanning(cx));
    cx.update(|cx| {
        let active = cx.at_window(Some(WindowId::from(2)), |cx| {
            Workspace::get(cx).scope_id().clone()
        });
        assert_eq!(active, two);
    });
}
