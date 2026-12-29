use std::sync::{Arc, Mutex};

use detached_core::git::testutil::Sandbox;
use detached_core::git::worktree::RECIPE;
use detached_core::host::AssembleRepo;
use detached_core::store::{Kind, RepoStore};
use detached_core::testutil::{alive, eventually};
use gpui::TestAppContext;

use super::*;
use crate::blocking;
use crate::invalidate;
use crate::remote::{LinkState, Remote};
use crate::wait_until;

#[test]
fn multi_repo_provisioning_progress_uses_names_and_branches() {
    let sb = Sandbox::new();
    let requests = ["api", "web"].map(|name| {
        let repo = sb.clone_pair(name).display().to_string();
        sb.state.add_folder(None, repo.clone()).unwrap();
        Request {
            repo,
            branch: format!("feature/{name}"),
            base: None,
        }
    });
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let status = Mutex::new(Vec::new());
    let created = run_job(
        &sb.state,
        &ws,
        RunWorkset::Create {
            name: "Feature".into(),
            branch: "feature/api".into(),
            requests: requests.into(),
        },
        &Cancel::default(),
        &|line| {
            if line.starts_with("Working on ") {
                status.lock().unwrap().push(line.to_owned());
            }
        },
    )
    .unwrap();
    assert!(!created.discarded);
    assert_eq!(
        status.into_inner().unwrap(),
        [
            "Working on api · feature/api",
            "Working on web · feature/web"
        ]
    );
}

#[test]
fn the_phone_gets_the_commits_of_a_checkout() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let base = sb.git(&repo, &["rev-parse", "HEAD"]);
    let sha = sb.commit(&repo, "a.txt", "a", "Mend it");
    let asked = WorksetQuery::Commits {
        repo: repo.display().to_string(),
        base: base.trim().into(),
    };
    let reply = serde_json::to_value(query(&sb.state, "", asked).unwrap()).unwrap();
    let rows = reply["workset"]["Commits"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (&rows[0]["sha"], &rows[0]["subject"]),
        (&sha.into(), &"Mend it".into())
    );
}

#[gpui::test]
fn deleting_sessions_deletes_their_chats_unless_a_worktree_stays(cx: &mut TestAppContext) {
    use detached_core::chat_index;

    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let codex = sb.path("codex");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("CODEX_HOME".into(), codex.display().to_string()));
    let mut seeded = vec![];
    for (n, name) in ["clean", "dirty"].into_iter().enumerate() {
        let tree = sb.path(name);
        sb.git(
            &repo,
            &["worktree", "add", "-b", name, &tree.display().to_string()],
        );
        let set = sessions::adopt(&sb.state, &ws, name, &[tree.display().to_string()]).unwrap();
        sessions::archive(&sb.state, &ws, &set.id).unwrap();
        let cwd = sessions::chat_root(&sb.state, &ws, &set.id)
            .unwrap()
            .join("first");
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd = cwd.display().to_string();
        let id = format!("00000000-0000-0000-0000-{:012}", n + 1);
        let archived = codex.join("archived_sessions");
        std::fs::create_dir_all(&archived).unwrap();
        std::fs::write(
            archived.join(format!("rollout-2026-11-23T12-00-00-{id}.jsonl")),
            "{}\n",
        )
        .unwrap();
        chat_index::created_in(&sb.state, &id, "codex", Some(&cwd)).unwrap();
        let home = chat_index::Home {
            workspace: ws.clone(),
            session: set.id.clone(),
            ..Default::default()
        };
        chat_index::place(&sb.state, &id, &cwd, home).unwrap();
        seeded.push((set.id, id, tree));
    }
    std::fs::write(seeded[1].2.join("draft"), "keep").unwrap();
    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions()
            .iter()
            .filter(|s| s.archived.is_some())
            .count()
            == 2
            && !chat::owned_by(&ws, &seeded[0].0, cx).is_empty()
    });
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let ids = seeded.iter().map(|s| s.0.clone()).collect();
    cx.foreground_executor()
        .block_test(cx.read(|cx| scope.edit_session(cx, EditSession::Delete(ids))))
        .unwrap();
    let index = chat_index::index(&state);
    assert!(sessions::get(&state, &ws, &seeded[0].0).is_err());
    assert!(index[&seeded[0].1].owner.is_none());
    assert!(sessions::get(&state, &ws, &seeded[1].0).is_ok());
    assert!(index[&seeded[1].1].owner.is_some());
    let lines = cx
        .foreground_executor()
        .block_test(cx.read(|cx| scope.ledger(cx)))
        .unwrap();
    let lines: Vec<_> = lines
        .iter()
        .map(|l| (l.name.as_str(), l.deleted.is_some()))
        .collect();
    assert_eq!(lines, [("clean", true), ("dirty", false)]);
    assert!(seeded[1].2.join("draft").exists());
}

#[gpui::test]
fn remote_assembly_rechecks_the_preview_and_publishes_in_its_own_workspace(
    cx: &mut TestAppContext,
) {
    let _client = crate::boot(cx);
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api").display().to_string();
    sb.state.add_folder(None, repo.clone()).unwrap();
    let home = sb.state.get_settings().workspaces[0].id.clone();
    let (_, set) = sessions::new_mission(&sb.state, Some(&home)).unwrap();
    let other = sb.state.save_workspace("Other".into(), None).unwrap();
    let Sandbox { dir: _host, state } = sb;
    let mut host = cx.new_app();
    host.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(&mut host, |cx| !invalidate::rescanning(cx));
    host.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx)));
    wait_until(&mut host, |cx| {
        Workspace::get(cx).id() == Some(other.as_str())
    });
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), home, server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let executor = cx.foreground_executor().clone();
    let repo = executor
        .block_test(cx.read(|cx| scope.assembly_repositories(cx)))
        .unwrap()
        .remove(0)
        .path;
    let act = AssembleAct {
        branch: Some("feature/remote".into()),
        repos: vec![AssembleRepo {
            repo,
            branch: None,
            base: None,
        }],
        scope: None,
    };
    let preview = |cx: &TestAppContext| {
        executor
            .block_test(cx.read(|cx| scope.preview_assembly(cx, set.id.clone(), act.clone())))
            .unwrap()
    };
    let assemble = |cx: &TestAppContext, approved| {
        executor.block_test(cx.read(|cx| {
            scope.edit_session(
                cx,
                EditSession::Assemble {
                    id: set.id.clone(),
                    act: act.clone(),
                    approved,
                },
            )
        }))
    };
    let mut stale = preview(cx);
    stale.branch = "feature/other".into();
    let refused = assemble(cx, stale).unwrap_err().to_string();
    assert!(refused.contains("plan changed"), "{refused}");
    let approved = preview(cx);
    executor
        .block_test(cx.read(|cx| {
            scope.edit_session(
                cx,
                EditSession::Rename {
                    id: set.id.clone(),
                    name: "Named on host".into(),
                },
            )
        }))
        .unwrap();
    let assembled = assemble(cx, approved).unwrap().unwrap();
    assert_eq!(assembled.name, "Named on host");
    assert!(assembled.members[0].state.usable());
    assert!(Path::new(&assembled.members[0].path).is_dir());
    wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions_in(scope.id())
            .iter()
            .any(|s| s.id == set.id && s.listed())
    });
    let archive = || cx.read(|cx| scope.edit_session(cx, EditSession::Archive(set.id.clone())));
    #[cfg(unix)]
    {
        use detached_core::proc::pty::CommandBuilder;

        let ptys = host.read(crate::pty::Ptys::get);
        ptys.set_emulator(|_| {
            Ok(crate::pty::Emulator {
                change: Box::new(|_| {}),
                snapshot: None,
            })
        });
        let registry = ptys.clone();
        let workspace = scope.id().workspace.clone();
        let cwd = Path::new(&assembled.members[0].path).to_path_buf();
        let launch = host.read(|cx| {
            crate::blocking::run(cx, move || {
                let mut cmd = CommandBuilder::new("/bin/sh");
                cmd.args(["-ic", "sleep 60; :"]);
                registry.open_shell(crate::pty::Place::new(workspace, cwd), Some(cmd), None)
            })
        });
        let pty = executor.block_test(launch).unwrap();
        let tree = assembled.members[0].path.as_str();
        detached_core::testutil::eventually("the command runs", || {
            ptys.at_work_in(&[tree], None).as_deref() == Some("sleep")
        });
        assert!(
            executor
                .block_test(archive())
                .unwrap_err()
                .to_string()
                .contains("sleep is running in the terminal")
        );
        ptys.close(&scope.id().workspace, pty).unwrap();
    }
    host.update(|cx| {
        workset::register_shell_blocker(cx, |paths, _| paths.first().map(|path| (*path).to_owned()))
    });
    assert!(
        executor
            .block_test(archive())
            .unwrap_err()
            .to_string()
            .contains("is running in the terminal")
    );
    host.read(|cx| assert_eq!(Workspace::get(cx).id(), Some(other.as_str())));
}

#[gpui::test]
fn failed_worktree_removal_keeps_its_live_chat_open(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let wt = sb.path("dirty-wt");
    let wt_str = wt.display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "dirty-branch", &wt_str]);
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let set = sessions::adopt(&sb.state, &ws, "Dirty", std::slice::from_ref(&wt_str)).unwrap();
    std::fs::write(wt.join("untracked.txt"), "wip").unwrap();

    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state.clone(), cx));
    let scope = Scope::local(ws.clone());
    crate::wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions_in(scope.id())
            .iter()
            .any(|s| s.id == set.id)
    });
    let expected = set.members.clone();
    let live =
        cx.update(|cx| chat::local(ws.clone(), set.id.clone(), wt_str.clone(), 0, vec![], cx));
    let run = cx.update(|cx| {
        scope.run_workset(
            cx,
            format!("workset.{}", set.id),
            RunWorkset::Change {
                id: set.id.clone(),
                repos: vec![expected[0].repo.clone()],
                action: Change::Remove {
                    force: false,
                    drop_member: false,
                    expected,
                },
            },
        )
    });
    let outcome = cx.foreground_executor().block_test(run).unwrap();
    assert!(outcome.set.members[0].error.is_some());
    assert_ne!(outcome.set.members[0].stage, sessions::Stage::Removed);
    cx.read(|cx| {
        assert!(
            chat::find(scope.id(), &set.id, &wt_str, 0, cx).is_some_and(|c| c == live),
            "failed removal must keep live chat open"
        );
    });
}

#[gpui::test]
fn deleting_sessions_stops_open_chats_and_worktree_chats(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let repo_str = repo.display().to_string();
    sb.state.add_folder(None, repo_str.clone()).unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let tree = sb.path("clean-wt");
    let tree_str = tree.display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "clean-wt", &tree_str]);
    let set = sessions::adopt(&sb.state, &ws, "Clean", std::slice::from_ref(&tree_str)).unwrap();
    sessions::archive(&sb.state, &ws, &set.id).unwrap();

    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    let scope = Scope::local(ws.clone());
    wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions_in(scope.id())
            .iter()
            .any(|s| s.id == set.id && s.archived.is_some())
    });

    let _owned =
        cx.update(|cx| chat::local(ws.clone(), set.id.clone(), repo_str.clone(), 0, vec![], cx));
    let _worktree = cx.update(|cx| {
        chat::local(
            ws.clone(),
            sessions::MAIN.into(),
            tree_str.clone(),
            1,
            vec![],
            cx,
        )
    });
    let keep = cx.update(|cx| {
        chat::local(
            ws.clone(),
            sessions::MAIN.into(),
            repo_str.clone(),
            2,
            vec![],
            cx,
        )
    });

    cx.foreground_executor()
        .block_test(cx.read(|cx| scope.edit_session(cx, EditSession::Delete(vec![set.id.clone()]))))
        .unwrap();

    assert!(sessions::get(&state, &ws, &set.id).is_err());
    assert!(!tree.exists());
    cx.read(|cx| {
        assert!(chat::find(scope.id(), &set.id, &repo_str, 0, cx).is_none());
        assert!(chat::find(scope.id(), sessions::MAIN, &tree_str, 1, cx).is_none());
        assert!(
            chat::find(scope.id(), sessions::MAIN, &repo_str, 2, cx).is_some_and(|c| c == keep)
        );
    });
}

#[gpui::test]
fn a_worktree_in_the_making_stops_with_the_app(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let file = sb.path("pid");
    let at = file.display();
    let script = match cfg!(windows) {
        true => format!("powershell -c \"[IO.File]::WriteAllText('{at}', $PID); sleep 300\""),
        false => format!("echo $$ > '{at}'; exec sleep 300"),
    };
    let recipe = format!("install = '''{script}'''\n");
    let files = [(std::path::PathBuf::new(), recipe.into_bytes())].into();
    let store = RepoStore::open(&sb.state, &repo).unwrap();
    store
        .write(&sb.state, Kind::Recipes, RECIPE, &files)
        .unwrap();
    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state.clone(), cx));
    let create = RunWorkset::Create {
        name: "Feature".into(),
        branch: "feature".into(),
        requests: vec![Request {
            repo: repo.display().to_string(),
            branch: "feature".into(),
            base: None,
        }],
    };
    cx.update(|cx| {
        let run = move || run_job(&state, &ws, create, &Cancel::default(), &|_| {});
        blocking::run(cx, run).detach();
    });
    let pid = || std::fs::read_to_string(&file).ok()?.trim().parse().ok();
    wait_until(cx, |_| pid().is_some());
    cx.update(|cx| cx.shutdown());
    // Windows ends what a killed shell started a moment after the shell.
    let pid = pid().unwrap();
    eventually("the preparation outlived the app", || !alive(pid));
}

#[gpui::test]
fn cancelling_delete_sessions_stops_the_batch(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let mut seeded = vec![];
    for name in ["first", "second"] {
        let tree = sb.path(name);
        let tree_str = tree.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", name, &tree_str]);
        let set = sessions::adopt(&sb.state, &ws, name, &[tree_str]).unwrap();
        sessions::archive(&sb.state, &ws, &set.id).unwrap();
        seeded.push((set.id, tree));
    }

    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    let scope = Scope::local(ws.clone());
    wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions_in(scope.id())
            .iter()
            .filter(|s| s.archived.is_some())
            .count()
            == 2
    });

    let lock = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.config_dir.join(".sessions.lock"))
        .unwrap();
    lock.lock().unwrap();

    let ids = seeded.iter().map(|(id, _)| id.clone()).collect();
    let deleting = cx.read(|cx| scope.edit_session(cx, EditSession::Delete(ids)));
    wait_until(cx, |cx| {
        Activity::global(cx)
            .read(cx)
            .ops_in(scope.id())
            .any(|op| op.label == "Delete session")
    });
    let op = cx.read(|cx| {
        Activity::global(cx)
            .read(cx)
            .ops_in(scope.id())
            .find(|op| op.label == "Delete session")
            .unwrap()
            .id
    });
    cx.update(|cx| Activity::cancel_op(op, cx));
    drop(lock);

    assert!(matches!(
        cx.foreground_executor().block_test(deleting),
        Err(Error::Cancelled)
    ));
    for (id, tree) in &seeded {
        assert!(sessions::get(&state, &ws, id).is_ok());
        assert!(tree.is_dir());
    }
}

#[gpui::test]
fn a_connected_host_sends_its_ledger_and_usage_and_erases_a_line(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let sb = Sandbox::new();
    let (home, gone) = sessions::new_mission(&sb.state, None).unwrap();
    sessions::archive(&sb.state, &home, &gone.id).unwrap();
    sessions::delete_record(&sb.state, &home, &gone.id).unwrap();
    let other = sb.state.save_workspace("Other".into(), None).unwrap();
    let (_, live) = sessions::new_mission(&sb.state, Some(&other)).unwrap();
    let Sandbox { dir: _host, state } = sb;
    let mut host = cx.new_app();
    host.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(&mut host, |cx| !invalidate::rescanning(cx));
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), home, server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let executor = cx.foreground_executor().clone();
    let ids = |cx: &TestAppContext| {
        let lines = executor.block_test(cx.read(|cx| scope.ledger(cx))).unwrap();
        lines.into_iter().map(|l| l.id).collect::<Vec<_>>()
    };

    let mut both = ids(cx);
    both.sort();
    let mut want = vec![gone.id.clone(), live.id.clone()];
    want.sort();
    assert_eq!(both, want);
    let usage = executor.block_test(cx.read(|cx| scope.usage(cx, Period::All)));
    assert_eq!(usage.unwrap().totals.turns, 0);

    let erase = cx.read(|cx| scope.edit_session(cx, EditSession::EraseLine(gone.id.clone())));
    executor.block_test(erase).unwrap();
    assert_eq!(ids(cx), [live.id]);
}

#[gpui::test]
fn adopt_rename_and_finish_record_invalidate_history_resources(cx: &mut TestAppContext) {
    use crate::resource::{self, Interest, On};

    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let tree = sb.path("topic").display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "topic", &tree]);
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    let scope = Scope::local(ws);
    let exec = cx.foreground_executor().clone();

    let (ledger, notes) = cx.update(|cx| {
        let on = vec![On::ChatHistory];
        let l = resource::named_for_view(
            cx,
            scope.clone(),
            "ledger".into(),
            session::history_policy(),
            on.clone(),
            |s, cx| s.ledger(cx),
        );
        let n = resource::named_for_view(
            cx,
            scope.clone(),
            "work.history".into(),
            session::history_policy(),
            on,
            |s, cx| s.work_history(cx),
        );
        (Interest::new(l, cx), Interest::new(n, cx))
    });
    wait_until(cx, |cx| {
        ledger.loaded(cx).is_some() && notes.loaded(cx).is_some()
    });

    let edit = |cx: &TestAppContext, edit| {
        exec.block_test(cx.read(|cx| scope.edit_session(cx, edit)))
            .unwrap()
    };
    let set = edit(
        cx,
        EditSession::Adopt {
            name: "First".into(),
            paths: vec![tree],
        },
    )
    .unwrap();
    wait_until(cx, |cx| {
        ledger
            .read(cx)
            .value
            .as_ref()
            .is_some_and(|lines| lines.iter().any(|l| l.id == set.id && l.name == "First"))
    });

    edit(
        cx,
        EditSession::Rename {
            id: set.id.clone(),
            name: "Renamed".into(),
        },
    );
    wait_until(cx, |cx| {
        ledger
            .read(cx)
            .value
            .as_ref()
            .is_some_and(|lines| lines.iter().any(|l| l.id == set.id && l.name == "Renamed"))
    });

    let job = finish::Job::Archive {
        session: set.id.clone(),
        name: "Renamed".into(),
    };
    let finish_edit = |cx: &TestAppContext, edit| {
        exec.block_test(cx.read(|cx| scope.edit_finish(cx, edit)))
            .unwrap()
    };
    let rec = finish_edit(
        cx,
        finish::Edit::Begin {
            target: finish::Target::Session(set.id.clone()),
            summary: finish::Summary {
                outcome: "Shipped it".into(),
                ..Default::default()
            },
            jobs: vec![job.clone()],
        },
    );
    edit(cx, EditSession::Archive(set.id.clone()));
    wait_until(cx, |cx| {
        let r = notes.read(cx);
        !r.loading()
            && r.value
                .as_ref()
                .is_some_and(|all| all.iter().any(|r| r.id == rec.id))
    });
    finish_edit(
        cx,
        finish::Edit::Record {
            id: rec.id.clone(),
            key: job.key(),
            outcome: finish::Outcome::Confirmed("Archived".into()),
        },
    );
    wait_until(cx, |cx| {
        notes.read(cx).value.as_ref().is_some_and(|all| {
            all.iter().any(|r| {
                r.id == rec.id
                    && matches!(
                        r.results.get(&job.key()),
                        Some(finish::Outcome::Confirmed(_))
                    )
            })
        })
    });
}

#[gpui::test]
fn renaming_a_mission_returns_the_set_and_updates_the_workspace_at_once(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let tree = sb.path("topic").display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "topic", &tree]);
    let set = sessions::adopt(&sb.state, &ws, "Original", &[tree]).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    let scope = Scope::local(ws);
    wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions_in(scope.id())
            .iter()
            .any(|s| s.id == set.id && s.name == "Original")
    });

    let renamed = cx
        .foreground_executor()
        .block_test(cx.read(|cx| {
            scope.edit_session(
                cx,
                EditSession::Rename {
                    id: set.id.clone(),
                    name: "Better name".into(),
                },
            )
        }))
        .unwrap();
    assert_eq!(
        renamed.as_ref().map(|s| s.name.as_str()),
        Some("Better name")
    );
    assert_eq!(
        cx.read(|cx| {
            Workspace::get(cx)
                .sessions_in(scope.id())
                .iter()
                .find(|s| s.id == set.id)
                .map(|s| s.name.clone())
        })
        .as_deref(),
        Some("Better name")
    );
}

#[gpui::test]
fn another_machine_is_asked_for_the_days_of_this_one(cx: &mut TestAppContext) {
    let (client, mut host) = crate::calls::Pipe::pair();
    let client = std::cell::RefCell::new(Some(client));
    let scope = Scope::remote("home".into(), "ws".into(), move || {
        let pipe = client.borrow_mut().take().unwrap();
        async move { Ok(pipe) }
    });
    let _asked = cx.read(|cx| scope.usage(cx, Period::Today));
    let sent = cx.foreground_executor().block_test(host.recv()).unwrap();
    let crate::calls::Request::Start { call, .. } = sent else {
        panic!("not a call");
    };
    assert!(matches!(
        *call,
        Call::WorksetQuery(WorksetQuery::Usage(Period::Custom { .. }))
    ));
}

#[gpui::test]
fn deleting_a_mission_waits_for_the_chat_index_and_handles_missing_transcripts(
    cx: &mut TestAppContext,
) {
    use std::sync::atomic::{AtomicBool, Ordering};

    use detached_core::adapters::{BLOCK, Config};
    use detached_core::chat_index;

    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let claude_dir = sb.path("claude");
    let codex_dir = sb.path("codex");
    {
        let mut env = sb.state.env.write().unwrap();
        env.vars
            .push(("CLAUDE_CONFIG_DIR".into(), claude_dir.display().to_string()));
        env.vars
            .push(("CODEX_HOME".into(), codex_dir.display().to_string()));
    }
    let config = Config {
        cli: [("codex".into(), "/nowhere/codex".into())].into(),
        ..Config::default()
    };
    sb.state.set_block(BLOCK, config).unwrap();

    let (_, set) = sessions::new_mission(&sb.state, Some(&ws)).unwrap();
    sessions::archive(&sb.state, &ws, &set.id).unwrap();
    let cwd = sessions::chat_root(&sb.state, &ws, &set.id)
        .unwrap()
        .join("first");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.display().to_string();

    let claude_live = "00000000-0000-0000-0000-000000000001";
    let claude_gone = "00000000-0000-0000-0000-000000000002";
    let codex_gone = "00000000-0000-0000-0000-000000000003";
    let live_file = claude_dir
        .join("projects/p")
        .join(format!("{claude_live}.jsonl"));
    std::fs::create_dir_all(live_file.parent().unwrap()).unwrap();
    std::fs::write(&live_file, "{}\n").unwrap();
    for (id, provider) in [
        (claude_live, "claude"),
        (claude_gone, "claude"),
        (codex_gone, "codex"),
    ] {
        chat_index::created_in(&sb.state, id, provider, Some(&cwd)).unwrap();
        let home = chat_index::Home {
            workspace: ws.clone(),
            session: set.id.clone(),
            ..Default::default()
        };
        chat_index::place(&sb.state, id, &cwd, home).unwrap();
    }

    // Force startup chat_index::index into edit() so .chat-index.lock holds the index unread.
    _ = std::fs::remove_file(sb.state.data_dir.join(".chat-homes"));
    let lock = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(sb.state.data_dir.join(".chat-index.lock"))
        .unwrap();
    lock.lock().unwrap();

    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    let scope = Scope::local(ws.clone());
    wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions_in(scope.id())
            .iter()
            .any(|s| s.id == set.id && s.archived.is_some())
    });
    cx.read(|cx| assert!(chat::owned_by(&ws, &set.id, cx).is_empty()));

    let ended = Arc::new(AtomicBool::new(false));
    let flag = ended.clone();
    let _watch = cx.update(|cx| {
        let activity = Activity::global(cx);
        cx.subscribe(&activity, move |_, _: &crate::activity::OpEnded, _| {
            flag.store(true, Ordering::SeqCst);
        })
    });

    let deleting = cx.read(|cx| scope.edit_session(cx, EditSession::Delete(vec![set.id.clone()])));
    wait_until(cx, |_| ended.load(Ordering::SeqCst));
    cx.run_until_parked();
    drop(lock);

    cx.foreground_executor().block_test(deleting).unwrap();
    assert!(sessions::get(&state, &ws, &set.id).is_err());
    assert!(!live_file.exists());
    let index = chat_index::index(&state);
    for id in [claude_live, claude_gone, codex_gone] {
        assert!(index[id].owner.is_none(), "{id} still owned");
    }
}
