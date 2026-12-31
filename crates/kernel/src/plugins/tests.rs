use std::{fs, sync::Arc};

use detached_core::git::testutil::Sandbox;
use gpui::TestAppContext;

use super::*;
use crate::activity::{Level, ToastAction};
use crate::resource::Interest;

fn resolve<T: 'static>(cx: &mut TestAppContext, task: Task<Result<T>>) -> Result<T> {
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    cx.spawn(async move |_| *out.borrow_mut() = Some(task.await))
        .detach();
    crate::wait_until(cx, |_| slot.borrow().is_some());
    slot.borrow_mut().take().unwrap()
}

#[gpui::test]
fn refresh_loads_workspace_shadowing_after_install_and_removal(cx: &mut TestAppContext) {
    let Sandbox { dir, state } = Sandbox::new();
    let ws = state.save_workspace("Test".into(), None).unwrap();
    let from = dir.path().join("source");
    fs::create_dir(&from).unwrap();
    fs::write(
        from.join("plugin.toml"),
        "detached = 1\nid = \"sample\"\nname = \"Sample\"\n",
    )
    .unwrap();
    let global = plugins::Scope::Global;
    let own = plugins::Scope::Workspace(ws.clone());
    plugins::install(&state, &from, &global).unwrap();
    let state = Arc::new(state);
    cx.update(|cx| crate::init(state.clone(), cx));
    let held = cx.update(|cx| {
        let r = list(cx, Scope::local(ws.clone()));
        Interest::new(r, cx)
    });
    crate::wait_until(cx, |cx| held.read(cx).value.is_some());
    assert!(!cx.read(|cx| held.read(cx).value.as_ref().unwrap()[0].shadowed));

    let installed = plugins::install(&state, &from, &own).unwrap();
    cx.update(|cx| held.refresh(cx));
    crate::wait_until(cx, |cx| {
        held.read(cx)
            .value
            .as_ref()
            .and_then(|v| v.first())
            .is_some_and(|p| p.shadowed)
    });
    plugins::remove(&state, &installed).unwrap();
    cx.update(|cx| held.refresh(cx));
    crate::wait_until(cx, |cx| {
        held.read(cx).value.as_ref().is_some_and(|v| v.len() == 1)
    });
    assert!(!cx.read(|cx| held.read(cx).value.as_ref().unwrap()[0].shadowed));
}

#[cfg(unix)]
#[gpui::test]
fn a_hosted_action_rechecks_argv_and_disabling_stops_the_host_pty(cx: &mut TestAppContext) {
    use crate::remote::{LinkState, Remote};
    use crate::workspace::Workspace;

    let _client = crate::boot(cx);
    let host = cx.new_app();
    let sandbox = Sandbox::new();
    let cwd = sandbox.dir.path().to_path_buf();
    let source = sandbox.path("source");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("plugin.toml"),
        r#"
detached = 1
id = "sample"
name = "Sample"

[[tabs]]
id = "table"
title = "Table"
source = ["sh", "-c", "cat rows.json"]

[[tabs.actions]]
id = "mark"
title = "Mark"
run = ["sh", "-c", "printf '%s' \"$1\" > marked", "mark", "{name}"]
confirm = "Mark {name}?"

[[tabs]]
id = "tui"
title = "TUI"
tui = ["sh", "-c", "read line"]
"#,
    )
    .unwrap();
    fs::write(cwd.join("rows.json"), r#"[{"name":"host row"}]"#).unwrap();
    let Sandbox { dir: _dir, state } = sandbox;
    host.update(|cx| {
        crate::init(Arc::new(state), cx);
        Ptys::get(cx).set_emulator(|_| {
            Ok(crate::pty::Emulator {
                change: Box::new(|_| {}),
                snapshot: None,
            })
        });
    });
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), workspace, server, cx)));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let foreground = cx.foreground_executor().clone();
    let edit = |cx: &mut TestAppContext, edit| {
        let task = cx.update(|cx| scope.edit_plugin(cx, edit));
        foreground.block_test(task).unwrap()
    };
    let plugin = edit(cx, Edit::Add(plugins::Scope::Global, source)).unwrap();
    let install: InstallRef = (&plugin).into();
    edit(cx, Edit::Approve(install.clone()));
    let table = TabRef {
        install: install.clone(),
        tab: "table".into(),
        cwd: cwd.to_string_lossy().into_owned(),
    };
    let held = cx.update(|cx| {
        let rows = rows(cx, scope.clone(), table.clone(), None);
        Interest::new(rows, cx)
    });
    crate::wait_until(cx, |cx| held.read(cx).value.is_some());
    let row = cx.read(|cx| held.read(cx).value.as_ref().unwrap()[0].clone());
    assert_eq!(row["name"], "host row");
    let preview = |cx: &mut TestAppContext| {
        let task = cx.update(|cx| {
            scope.preview_plugin_action(cx, table.clone(), "mark".into(), Some(row.clone()))
        });
        foreground.block_test(task).unwrap()
    };
    let run = |cx: &mut TestAppContext, preview| {
        let task = cx.update(|cx| {
            scope.run_plugin_action(cx, table.clone(), "mark".into(), Some(row.clone()), preview)
        });
        foreground.block_test(task)
    };
    let mut stale = preview(cx);
    assert_eq!(stale.confirmation.as_deref(), Some("Mark host row?"));
    stale.args.push("unexpected".into());
    assert!(run(cx, stale).is_err());
    assert!(!cwd.join("marked").exists());
    let approved = preview(cx);
    run(cx, approved).unwrap();
    assert_eq!(fs::read_to_string(cwd.join("marked")).unwrap(), "host row");

    let tui = TabRef {
        tab: "tui".into(),
        ..table
    };
    let task = cx.update(|cx| scope.open_plugin_tui(cx, tui));
    let WriteOutcome::Confirmed(pty) = foreground.block_test(task) else {
        panic!("the plugin did not start on the host");
    };
    assert_eq!(
        host.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64())).as_ref(),
        Some(&cwd)
    );
    assert!(cx.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64())).is_none());
    edit(cx, Edit::Enable(install, false));
    assert!(host.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64())).is_none());
}

#[gpui::test]
fn global_action_runs_as_cancellable_activity_op_and_parses_notice(cx: &mut TestAppContext) {
    use std::env::consts::EXE_SUFFIX;

    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        detached_core::testutil::fake_pg(),
        bin.join(format!("pg-dev{EXE_SUFFIX}")),
    )
    .unwrap();
    fs::write(
        bin.join("dbs.json"),
        r#"{"notice":{"level":"warn","title":"From json"}}"#,
    )
    .unwrap();
    // Keep system PATH so Windows git calls in resolve_context still find sh.
    let old = sb.state.env().path.clone();
    sb.state.env.write().unwrap().path =
        std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
    let source = sb.path("kit");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("plugin.toml"),
        r#"
detached = 2
id = "kit"
name = "Kit"

[[actions]]
id = "announce"
title = "Announce"
run = ["pg-dev", "list", "--json"]
confirm = "Announce {branch}?"
output = "status"

[[actions]]
id = "hang"
title = "Hang"
run = ["pg-dev", "sleep"]
"#,
    )
    .unwrap();
    let plugin = plugins::install(&sb.state, &source, &plugins::Scope::Global).unwrap();
    plugins::set_on(&sb.state, &plugin, true).unwrap();
    plugins::accept(&sb.state, &plugin).unwrap();
    let plugin = plugins::active(&sb.state, None, "kit").unwrap();
    let install: InstallRef = (&plugin).into();
    let pid_file = bin.join("sleep.pid");
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    cx.executor().allow_parking();
    let scope = Scope::local(String::new());
    let foreground = cx.foreground_executor().clone();

    let target = GlobalActionRef {
        install: install.clone(),
        action: "announce".into(),
        repo: Some(repo.display().to_string()),
    };
    let preview = foreground
        .block_test(cx.update(|cx| scope.preview_global_plugin_action(cx, target.clone())))
        .unwrap();
    assert_eq!(preview.confirmation.as_deref(), Some("Announce main?"));
    let mut stale = CommandPreview {
        program: preview.program.clone(),
        args: preview.args.clone(),
        confirmation: preview.confirmation.clone(),
        title: preview.title.clone(),
    };
    stale.args.push("tampered".into());
    assert!(
        foreground
            .block_test(cx.update(|cx| {
                scope.run_global_plugin_action(cx, target.clone(), "Announce".into(), Some(stale))
            }))
            .is_err()
    );
    let out = foreground
        .block_test(cx.update(|cx| {
            scope.run_global_plugin_action(cx, target, "Announce".into(), Some(preview))
        }))
        .unwrap();
    assert_eq!(
        out.notice,
        Some(plugins::PluginNotice {
            level: plugins::NoticeLevel::Warn,
            title: "From json".into(),
            body: None,
            url: None,
        })
    );

    let hang = GlobalActionRef {
        install,
        action: "hang".into(),
        repo: Some(repo.display().to_string()),
    };
    let task = cx.update(|cx| scope.run_global_plugin_action(cx, hang, "Hang".into(), None));
    crate::wait_until(cx, |cx| {
        pid_file.exists() && !Activity::global(cx).read(cx).ops.is_empty()
    });
    let op_id = cx.read(|cx| Activity::global(cx).read(cx).ops[0].id);
    cx.update(|cx| Activity::cancel_op(op_id, cx));
    let cancelled = foreground.block_test(task);
    assert!(matches!(cancelled, Err(Error::Cancelled)), "{cancelled:?}");
    assert!(cx.read(|cx| Activity::global(cx).read(cx).ops.is_empty()));
}

#[gpui::test]
fn git_install_check_and_update_reenters_consent(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let root = sb.dir.path();
    let bare = root.join("plug.git");
    let work = root.join("plug-work");
    sb.git(root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    sb.git(
        root,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            work.to_str().unwrap(),
        ],
    );
    fs::write(
        work.join("plugin.toml"),
        "detached = 1\nid = \"git-k\"\nname = \"Git K\"\nversion = \"0.1.0\"\n\
         [[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"echo\", \"[]\"]\n",
    )
    .unwrap();
    sb.git(&work, &["add", "-A"]);
    sb.git(&work, &["commit", "-qm", "v0.1.0"]);
    sb.git(&work, &["push", "-q", "origin", "HEAD:main"]);
    sb.git(&work, &["tag", "v0.1.0"]);
    sb.git(&work, &["push", "-q", "origin", "v0.1.0"]);

    let ws = sb.state.save_workspace("W".into(), None).unwrap();
    let url = bare.display().to_string();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(cx, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let scope = Scope::local(ws);

    let ended = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let ended_sub = ended.clone();
    let _sub = cx.update(|cx| {
        let activity = Activity::global(cx);
        cx.subscribe(&activity, move |_, _: &crate::activity::OpEnded, _| {
            ended_sub.set(ended_sub.get() + 1);
        })
    });

    let task = cx.update(|cx| {
        scope.edit_plugin(
            cx,
            Edit::AddGit {
                scope: plugins::Scope::Global,
                url,
                rev: "v0.1.0".into(),
                subdir: None,
            },
        )
    });
    let plugin = resolve(cx, task).unwrap().expect("needs consent");
    assert_eq!(ended.get(), 1);
    assert_eq!(plugin.state, State::Consent);
    let target: InstallRef = (&plugin).into();
    let task = cx.update(|cx| scope.edit_plugin(cx, Edit::Approve(target.clone())));
    resolve(cx, task).unwrap();
    let task = cx.update(|cx| scope.check_plugin_update(cx, target.clone()));
    assert!(resolve(cx, task).unwrap().is_none());

    fs::write(
        work.join("plugin.toml"),
        "detached = 1\nid = \"git-k\"\nname = \"Git K\"\nversion = \"0.2.0\"\n\
         [[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"echo\", \"[1]\"]\n",
    )
    .unwrap();
    let env = cx.read(|cx| crate::core(cx).env());
    for args in [
        &["add", "-A"][..],
        &["commit", "-qm", "v0.2.0"],
        &["push", "-q", "origin", "HEAD:main"],
        &["tag", "v0.2.0"],
        &["push", "-q", "origin", "v0.2.0"],
    ] {
        detached_core::git::runner::run(
            &env,
            &work,
            args,
            detached_core::git::runner::Kind::Write,
            Default::default(),
        )
        .unwrap()
        .ok()
        .unwrap();
    }
    let task = cx.update(|cx| scope.check_plugin_update(cx, target.clone()));
    let upd = resolve(cx, task).unwrap().expect("update available");
    assert_eq!(upd.next_rev, "v0.2.0");
    assert_eq!(upd.diff.new_version, "0.2.0");

    let task = cx.update(|cx| {
        scope.edit_plugin(
            cx,
            Edit::UpdateGit {
                target,
                rev: upd.next_rev,
                commit: upd.next_commit,
            },
        )
    });
    let after = resolve(cx, task).unwrap().expect("re-enters consent");
    assert_eq!(ended.get(), 2);
    assert_eq!(after.state, State::Consent);
    assert_ne!(after.hash, plugin.hash);
}

#[gpui::test]
fn a_schedule_runs_on_the_clock_does_not_overlap_emits_notices_and_cancels_on_disable(
    cx: &mut TestAppContext,
) {
    let sb = Sandbox::new();
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        detached_core::testutil::fake_pg(),
        bin.join(format!("pg-dev{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    sb.state.env.write().unwrap().path = bin.display().to_string();

    let dbs = bin.join("dbs.json");
    let sleep_pid = bin.join("sleep.pid");
    fs::write(
        &dbs,
        r#"{"notice":{"level":"warn","title":"Sync done","body":"3 items","url":"https://example.com/sync"}}"#,
    )
    .unwrap();

    let source = sb.path("sched-plugin");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("plugin.toml"),
        r#"detached = 2
id = "sched"
name = "Sched"

[[schedules]]
id = "notify"
every_secs = 60
run = ["pg-dev", "list", "--json"]

[[schedules]]
id = "hold"
every_secs = 60
run = ["pg-dev", "sleep"]
"#,
    )
    .unwrap();

    let p = plugins::install(&sb.state, &source, &plugins::Scope::Global).unwrap();
    plugins::accept(&sb.state, &p).unwrap();
    plugins::set_on(&sb.state, &p, true).unwrap();
    let install: InstallRef = (&plugins::list(&sb.state, None).unwrap()[0]).into();

    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(cx, |cx| {
        crate::settings::loaded(cx)
            && cx
                .try_global::<Schedules>()
                .is_some_and(|s| s.active.len() == 2)
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| Activity::global(cx).read(cx).notices.is_empty()));
    assert!(!sleep_pid.exists());

    // First tick runs both schedules: `notify` posts its JSON notice and `hold` stays active.
    cx.executor().advance_clock(Duration::from_secs(60));
    crate::wait_until(cx, |cx| {
        sleep_pid.exists()
            && Activity::global(cx)
                .read(cx)
                .ops
                .iter()
                .any(|op| op.label == "Sched · hold")
            && Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .any(|n| n.title == "Sync done")
    });
    cx.read(|cx| {
        let n = Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .find(|n| n.title == "Sync done")
            .unwrap();
        assert_eq!(n.level, Level::Warn);
        assert_eq!(n.body.as_deref(), Some("3 items"));
        assert_eq!(
            n.action,
            Some((
                "Open".into(),
                ToastAction::Url("https://example.com/sync".into())
            ))
        );
    });

    // Two more periods elapse while `hold` is still running: `notify` runs again, `hold` does not overlap.
    let pid: u32 = fs::read_to_string(&sleep_pid).unwrap().parse().unwrap();
    fs::remove_file(&sleep_pid).unwrap();
    fs::write(&dbs, r#"{"notice":{"title":"Sync two"}}"#).unwrap();
    cx.executor().advance_clock(Duration::from_secs(120));
    crate::wait_until(cx, |cx| {
        Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .any(|n| n.title == "Sync two")
    });
    assert!(!sleep_pid.exists(), "running schedule must not overlap");
    assert!(detached_core::testutil::alive(pid));
    assert_eq!(
        cx.read(|cx| {
            Activity::global(cx)
                .read(cx)
                .ops
                .iter()
                .filter(|op| op.label == "Sched · hold")
                .count()
        }),
        1
    );

    // Its first failure is told, the next ones stand in the log.
    fs::write(&dbs, "nonsense").unwrap();
    let failures = |cx: &App| {
        let a = Activity::global(cx).read(cx);
        let told = a.notices.iter().filter(|n| n.level == Level::Error);
        let log = a.log.iter().filter(|e| e.level == Level::Error);
        (told.count(), log.map(|e| e.count).sum::<u32>())
    };
    for times in 1..3 {
        cx.executor().advance_clock(Duration::from_secs(60));
        crate::wait_until(cx, |cx| failures(cx) == (1, times));
    }

    // Turning the plugin off cancels the running schedule process and stops future ticks.
    let disable =
        cx.update(|cx| Scope::local(String::new()).edit_plugin(cx, Edit::Enable(install, false)));
    cx.foreground_executor().block_test(disable).unwrap();
    crate::wait_until(cx, |cx| {
        Activity::global(cx).read(cx).ops.is_empty()
            && cx.global::<Schedules>().active.is_empty()
            && !detached_core::testutil::alive(pid)
    });
    fs::write(&dbs, r#"{"notice":{"title":"Sync three"}}"#).unwrap();
    cx.executor().advance_clock(Duration::from_secs(180));
    cx.run_until_parked();
    assert!(!sleep_pid.exists());
    assert!(!cx.read(|cx| {
        Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .any(|n| n.title == "Sync three")
    }));
}

#[gpui::test]
fn global_schedules_follow_workspace_changes_and_quit_waits_for_running_children(
    cx: &mut TestAppContext,
) {
    use crate::workspace::Workspace;

    let sb = Sandbox::new();
    let folder_a = sb.path("ws-a");
    let folder_b = sb.path("ws-b");
    fs::create_dir(&folder_a).unwrap();
    fs::create_dir(&folder_b).unwrap();
    let ws_a = sb.state.save_workspace("Alpha".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws_a.clone()), folder_a.display().to_string())
        .unwrap();
    let ws_b = sb.state.save_workspace("Beta".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws_b.clone()), folder_b.display().to_string())
        .unwrap();

    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        detached_core::testutil::fake_pg(),
        bin.join(format!("pg-dev{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    sb.state.env.write().unwrap().path = bin.display().to_string();
    let sleep_pid = bin.join("sleep.pid");

    let source = sb.path("sched-plugin");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("plugin.toml"),
        r#"detached = 2
id = "sched"
name = "Sched"

[[schedules]]
id = "hold"
every_secs = 60
run = ["pg-dev", "sleep"]
"#,
    )
    .unwrap();
    let p = plugins::install(&sb.state, &source, &plugins::Scope::Global).unwrap();
    plugins::accept(&sb.state, &p).unwrap();
    plugins::set_on(&sb.state, &p, true).unwrap();

    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    let key = ScheduleKey {
        scope: plugins::Scope::Global,
        plugin: "sched".into(),
        schedule: "hold".into(),
    };
    crate::wait_until(cx, |cx| {
        crate::settings::loaded(cx)
            && !crate::invalidate::rescanning(cx)
            && Workspace::get(cx).local_id().workspace == ws_a
            && cx
                .try_global::<Schedules>()
                .and_then(|s| s.active.get(&key))
                .is_some_and(|e| e.cwd == folder_a)
    });

    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(ws_b.clone(), cx)));
    crate::wait_until(cx, |cx| Workspace::get(cx).local_id().workspace == ws_b);
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| cx.global::<Schedules>().active[&key].cwd.clone()),
        folder_a
    );

    cx.executor().advance_clock(Duration::from_secs(60));
    let scope_a = ScopeId::local(ws_a.clone());
    let scope_b = ScopeId::local(ws_b.clone());
    crate::wait_until(cx, |cx| {
        sleep_pid.exists()
            && Activity::global(cx)
                .read(cx)
                .ops_in(&scope_a)
                .any(|op| op.label == "Sched · hold" && op.repo == folder_a.display().to_string())
    });
    assert!(cx.read(|cx| {
        Activity::global(cx)
            .read(cx)
            .ops_in(&scope_b)
            .next()
            .is_none()
    }));
    let pid: u32 = fs::read_to_string(&sleep_pid).unwrap().parse().unwrap();
    assert!(detached_core::testutil::alive(pid));

    let waits = cx.update(stop_all_schedules);
    assert_eq!(waits.len(), 1);
    cx.foreground_executor()
        .block_test(futures::future::join_all(waits));
    // The kill is sent by then; the program may take a moment to go.
    detached_core::testutil::eventually("the program of the schedule goes", || {
        !detached_core::testutil::alive(pid)
    });
}

#[gpui::test]
fn a_dev_plugin_reloads_and_restarts_mcp_when_manifest_changes(cx: &mut TestAppContext) {
    use serde_json::json;
    use std::env::consts::EXE_SUFFIX;

    let Sandbox { dir, state } = Sandbox::new();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::copy(
        detached_core::testutil::fake_mcp(),
        bin.join(format!("fake-mcp{EXE_SUFFIX}")),
    )
    .unwrap();
    state.env.write().unwrap().path = bin.display().to_string();

    let dev_dir = dir.path().join("local-dev-folder");
    fs::create_dir(&dev_dir).unwrap();
    fs::write(
        dev_dir.join("plugin.toml"),
        "detached = 2\nid = \"dev-mcp\"\nname = \"Dev V1\"\n[mcp]\nrun = [\"fake-mcp\"]\n",
    )
    .unwrap();

    let core = Arc::new(state);
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::init(core.clone(), cx);
        crate::invalidate::watch(cx);
    });
    let held = cx.update(|cx| {
        let r = list(cx, Scope::local(String::new()));
        Interest::new(r, cx)
    });
    let linked = cx.update(|cx| add_dev_local(cx, plugins::Scope::Global, dev_dir.clone()));
    let plugin = cx.foreground_executor().block_test(linked).unwrap();
    assert!(plugin.dev);
    assert_eq!(plugin.state, State::On);

    crate::wait_until(cx, |cx| {
        crate::invalidate::watching(cx)
            && held
                .read(cx)
                .value
                .as_deref()
                .is_some_and(|all| all.iter().any(|p| p.manifest.name == "Dev V1" && p.dev))
    });

    let cancel = detached_core::state::Cancel::default();
    let pid1: u32 =
        plugins::mcp::call_tool(&core, &plugin, "read_item", json!({"key": "pid"}), &cancel)
            .unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();

    // Update plugin.toml on disk: watcher reloads manifest and restarts the running MCP server.
    fs::write(
        dev_dir.join("plugin.toml"),
        "detached = 2\nid = \"dev-mcp\"\nname = \"Dev V2\"\n[mcp]\nrun = [\"fake-mcp\"]\ntools = [\"read_item\"]\n",
    )
    .unwrap();

    crate::wait_watched(cx, |cx| {
        held.read(cx).value.as_deref().is_some_and(|all| {
            all.iter()
                .any(|p| p.manifest.name == "Dev V2" && p.state == State::On && p.dev)
        })
    });

    let updated = cx.read(|cx| {
        held.read(cx)
            .value
            .as_ref()
            .unwrap()
            .iter()
            .find(|p| p.manifest.id == "dev-mcp")
            .unwrap()
            .clone()
    });
    let pid2: u32 =
        plugins::mcp::call_tool(&core, &updated, "read_item", json!({"key": "pid"}), &cancel)
            .unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
    assert_ne!(
        pid2, pid1,
        "MCP server must restart after dev manifest change"
    );
    assert!(
        plugins::mcp::call_tool(
            &core,
            &updated,
            "write_item",
            json!({"key": "k", "value": "v"}),
            &cancel,
        )
        .is_err(),
        "updated tools allowlist must take effect"
    );
}

#[gpui::test]
fn a_remote_peer_cannot_add_a_dev_plugin(cx: &mut TestAppContext) {
    use crate::remote::{LinkState, Remote};
    use crate::workspace::Workspace;

    let _client = crate::boot(cx);
    let host = cx.new_app();
    let sandbox = Sandbox::new();
    let source = sandbox.path("dev-source");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("plugin.toml"),
        "detached = 2\nid = \"remote-dev\"\nname = \"Remote Dev\"\n",
    )
    .unwrap();
    let Sandbox { dir: _dir, state } = sandbox;
    let host_core = Arc::new(state);
    host.update(|cx| crate::init(host_core.clone(), cx));
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), workspace, server, cx)));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let foreground = cx.foreground_executor().clone();

    let client_guard =
        cx.update(|cx| scope.edit_plugin(cx, Edit::AddDev(plugins::Scope::Global, source.clone())));
    assert!(foreground.block_test(client_guard).is_err());

    // Send the wire call directly to exercise the host's remote guard.
    let host_guard = cx.update(|cx| {
        scope.edit(
            cx,
            Call::EditPlugin(Edit::AddDev(plugins::Scope::Global, source)),
            |_| Ok(()),
        )
    });
    let err = foreground.block_test(host_guard).unwrap_err();
    assert!(err.to_string().contains("this machine"), "{err}");
    assert!(plugins::dev_dirs(&host_core).is_empty());
    assert!(plugins::list(&host_core, None).unwrap().is_empty());
}

#[gpui::test]
fn catalog_fetch_install_and_update_require_consent(cx: &mut TestAppContext) {
    use detached_core::plugins::catalog::testutil::Fixture;

    let _dir = crate::boot(cx);
    let f = Fixture::new();
    let (url, key) = (f.url(), f.key.clone());
    cx.update(|cx| cx.set_global(CatalogSource { url, key }));
    let scope = Scope::local(String::new());
    let fg = cx.foreground_executor().clone();

    let v1_toml = "detached = 2\nid = \"demo\"\nname = \"Demo\"\nversion = \"0.1.0\"\n\n[mcp]\nrun = [\"fake-mcp\"]\n";
    let v1 = f.entry(
        "demo",
        "Demo",
        "Demo plugin",
        "0.1.0",
        &[("plugin.toml", v1_toml.as_bytes())],
    );
    f.publish(1, &[v1]);
    let cat = fg
        .block_test(cx.update(|cx| scope.plugin_catalog(cx, true)))
        .unwrap()
        .unwrap();
    assert_eq!(cat.serial, 1);

    let needs_consent = fg
        .block_test(cx.update(|cx| {
            scope.edit_plugin(
                cx,
                Edit::InstallCatalog(plugins::Scope::Global, "demo".into(), Version::new(0, 1, 0)),
            )
        }))
        .unwrap()
        .expect("catalog install requires consent");
    assert!(needs_consent.from_catalog);
    assert_eq!(needs_consent.state, State::Consent);
    let install: InstallRef = (&needs_consent).into();
    fg.block_test(cx.update(|cx| scope.edit_plugin(cx, Edit::Approve(install.clone()))))
        .unwrap();

    let v2_toml = "detached = 2\nid = \"demo\"\nname = \"Demo\"\nversion = \"0.2.0\"\n\n[mcp]\nrun = [\"fake-mcp\"]\n";
    let v2 = f.entry(
        "demo",
        "Demo",
        "Demo plugin",
        "0.2.0",
        &[("plugin.toml", v2_toml.as_bytes())],
    );
    f.publish(2, &[v2]);
    fg.block_test(cx.update(|cx| scope.plugin_catalog(cx, true)))
        .unwrap()
        .unwrap();
    let re_consent = fg
        .block_test(cx.update(|cx| {
            scope.edit_plugin(cx, Edit::UpdateCatalog(install, Version::new(0, 2, 0)))
        }))
        .unwrap()
        .expect("catalog update re-enters consent");
    assert_eq!(re_consent.manifest.version, "0.2.0");
    assert_eq!(re_consent.state, State::Consent);
}

#[gpui::test]
fn keyless_catalog_returns_none_without_error(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    cx.update(|cx| {
        cx.set_global(CatalogSource {
            url: String::new(),
            key: String::new(),
        })
    });
    let scope = Scope::local(String::new());
    let fg = cx.foreground_executor().clone();
    let got = fg
        .block_test(cx.update(|cx| scope.plugin_catalog(cx, true)))
        .unwrap();
    assert!(got.is_none());
}

#[gpui::test]
fn cancelling_a_catalog_install_op_stops_the_download_and_cleans_up(cx: &mut TestAppContext) {
    use detached_core::plugins::catalog::testutil::Fixture;

    let _dir = crate::boot(cx);
    let f = Fixture::new();
    let (url, key) = (f.url(), f.key.clone());
    cx.update(|cx| cx.set_global(CatalogSource { url, key }));
    let scope = Scope::local(String::new());
    let fg = cx.foreground_executor().clone();

    let toml = "detached = 2\nid = \"slow\"\nname = \"Slow\"\nversion = \"0.1.0\"\n\n[mcp]\nrun = [\"fake-mcp\"]\n";
    let entry = f.entry(
        "slow",
        "Slow",
        "Slow plugin",
        "0.1.0",
        &[("plugin.toml", toml.as_bytes())],
    );
    f.publish(1, &[entry]);
    fg.block_test(cx.update(|cx| scope.plugin_catalog(cx, true)))
        .unwrap()
        .unwrap();

    let (started, release) = f.server.hold_path_notified("/slow-0.1.0.tar.gz");
    let task = cx.update(|cx| {
        scope.edit_plugin(
            cx,
            Edit::InstallCatalog(plugins::Scope::Global, "slow".into(), Version::new(0, 1, 0)),
        )
    });
    let seen = std::cell::Cell::new(false);
    crate::wait_until(cx, |cx| {
        if started.try_recv().is_ok() {
            seen.set(true);
        }
        seen.get()
            && Activity::global(cx)
                .read(cx)
                .ops
                .iter()
                .any(|op| op.label == "Install plugin")
    });
    let op = cx.read(|cx| {
        Activity::global(cx)
            .read(cx)
            .ops
            .iter()
            .find(|op| op.label == "Install plugin")
            .expect("catalog install op registered")
            .id
    });
    cx.update(|cx| crate::core(cx).ops.cancel(op));
    let err = fg.block_test(task).unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    drop(release);
    let core = cx.read(|cx| crate::core(cx).clone());
    assert!(plugins::list(&core, None).unwrap().is_empty());
    let mut left: Vec<_> = fs::read_dir(core.data_dir.join("plugins"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [".catalog.lock", "catalog.json", "catalog.json.minisig"]
    );
}

#[gpui::test]
fn action_and_schedule_inbox_output_routes_to_inbox(cx: &mut TestAppContext) {
    use std::env::consts::EXE_SUFFIX;

    use crate::inbox::Messages;

    let sb = Sandbox::new();
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        detached_core::testutil::fake_pg(),
        bin.join(format!("pg-dev{EXE_SUFFIX}")),
    )
    .unwrap();
    let dbs = bin.join("dbs.json");
    fs::write(
        &dbs,
        r#"{"inbox":{"session":"sess-inbox","text":"from action"}}"#,
    )
    .unwrap();
    let old = sb.state.env().path.clone();
    sb.state.env.write().unwrap().path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();

    let source = sb.path("inbox-plug");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("plugin.toml"),
        r#"detached = 2
id = "inbox-plug"
name = "Inbox Plug"

[[actions]]
id = "send"
title = "Send"
run = ["pg-dev", "list", "--json"]

[[schedules]]
id = "poll"
every_secs = 60
run = ["pg-dev", "list", "--json"]
"#,
    )
    .unwrap();

    let p = plugins::install(&sb.state, &source, &plugins::Scope::Global).unwrap();
    plugins::accept(&sb.state, &p).unwrap();
    plugins::set_on(&sb.state, &p, true).unwrap();
    let plugin = plugins::active(&sb.state, None, "inbox-plug").unwrap();
    let install: InstallRef = (&plugin).into();

    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(cx, |cx| {
        crate::settings::loaded(cx)
            && cx
                .try_global::<Schedules>()
                .is_some_and(|s| s.active.len() == 1)
    });
    let scope = Scope::local(String::new());

    let target = GlobalActionRef {
        install,
        action: "send".into(),
        repo: None,
    };
    let task =
        cx.update(|cx| scope.run_global_plugin_action(cx, target.clone(), "Send".into(), None));
    let out = resolve(cx, task).unwrap();
    assert!(out.inbox_routed);
    assert!(out.inbox_warning.is_none());
    crate::wait_until(cx, |cx| !Messages::get(cx).inbox("sess-inbox").is_empty());
    cx.read(|cx| {
        let msgs = Messages::get(cx).inbox("sess-inbox");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].from, "plugin:inbox-plug");
        assert_eq!(msgs[0].text, "from action");
    });

    // Missing "current" target surfaces a warning on ActionResult.
    fs::write(
        &dbs,
        r#"{"inbox":{"session":"current","text":"nobody home"}}"#,
    )
    .unwrap();
    let task = cx.update(|cx| scope.run_global_plugin_action(cx, target, "Send".into(), None));
    let missing = resolve(cx, task).unwrap();
    assert!(missing.inbox_routed);
    assert!(
        missing
            .inbox_warning
            .as_deref()
            .is_some_and(|w| w.contains("no active session")),
        "{missing:?}"
    );

    // Schedule stdout inbox routes through route_inbox as well.
    fs::write(
        &dbs,
        r#"{"inbox":{"session":"sess-inbox","text":"from schedule"}}"#,
    )
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(60));
    crate::wait_until(cx, |cx| Messages::get(cx).inbox("sess-inbox").len() == 2);
    cx.read(|cx| {
        let msgs = Messages::get(cx).inbox("sess-inbox");
        assert_eq!(msgs[1].from, "plugin:inbox-plug");
        assert_eq!(msgs[1].text, "from schedule");
    });
}

#[gpui::test]
fn plugin_files_calls_run_locally_and_on_host_with_op_id_and_cancel(cx: &mut TestAppContext) {
    use std::env::consts::EXE_SUFFIX;

    use detached_core::plugins::files::{Mark, RunState};

    use crate::remote::{LinkState, Remote};
    use crate::workspace::Workspace;

    let sb = Sandbox::new();
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        detached_core::testutil::fake_files(),
        bin.join(format!("fake-files{EXE_SUFFIX}")),
    )
    .unwrap();
    sb.state.env.write().unwrap().path = bin.display().to_string();
    let src = sb.path("src/demo");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("plugin.toml"),
        "detached = 3\nid = \"demo\"\nname = \"Demo\"\n\
         [[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\"]\n",
    )
    .unwrap();
    let p = plugins::install(&sb.state, &src, &plugins::Scope::Global).unwrap();
    plugins::set_on(&sb.state, &p, true).unwrap();
    plugins::accept(&sb.state, &p).unwrap();

    let mut host = cx.new_app();
    let Sandbox {
        dir: _host_dir,
        state,
    } = sb;
    host.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(&mut host, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let _client_dir = crate::boot(cx);

    let ws = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let local_scope = Scope::local(ws.clone());
    let text = "run hello\n".to_string();
    let task = host.read(|cx| local_scope.plugin_files_takers(cx, "a.demo".into()));
    let local_takers = resolve(&mut host, task).unwrap();
    assert_eq!(local_takers.len(), 1);
    assert_eq!(local_takers[0].id, "demo");
    let task = host
        .read(|cx| local_scope.plugin_file_read(cx, "demo".into(), "a.demo", text.clone(), None));
    let local_read = resolve(&mut host, task).unwrap();
    assert_eq!(local_read.marks.len(), 1);

    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx)));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let remote_scope = cx.read(|cx| remote.read(cx).scope().clone());

    let task = cx.read(|cx| remote_scope.plugin_files_takers(cx, "a.demo".into()));
    let takers = resolve(cx, task).unwrap();
    assert_eq!(takers.len(), 1);
    assert_eq!(takers[0].id, "demo");

    let task = cx
        .read(|cx| remote_scope.plugin_file_read(cx, "demo".into(), "a.demo", text.clone(), None));
    let read = resolve(cx, task).unwrap();
    assert_eq!(
        read.marks,
        vec![Mark {
            line: 1,
            title: "hello".into()
        }]
    );

    let (query, run_task) = cx.read(|cx| {
        remote_scope.plugin_file_run(cx, "demo".into(), "a.demo", text.clone(), 1, None)
    });
    assert_ne!(query.id, 0);
    let run_out = resolve(cx, run_task).unwrap();
    assert_eq!(run_out.title, "hello");
    assert_eq!(run_out.state, RunState::Warns);
    assert_eq!(run_out.parts[0].text.as_deref(), Some("method not found"));

    let task = cx.read(|cx| {
        remote_scope.plugin_file_complete(cx, "demo".into(), "a.demo", "ru".into(), 1, 2)
    });
    let comp = resolve(cx, task).unwrap();
    assert_eq!(comp.items.len(), 1);
    assert_eq!(comp.items[0].label, "run");

    // Cancel a remote run via its QueryId.
    let (hang_query, hang_task) = cx.read(|cx| {
        remote_scope.plugin_file_run(cx, "demo".into(), "a.demo", "run hang\n".into(), 1, None)
    });
    hang_query.cancel();
    let cancelled = resolve(cx, hang_task);
    assert!(matches!(cancelled, Err(Error::Cancelled)), "{cancelled:?}");
}

#[gpui::test]
fn dev_plugin_changes_invalidate_remote_plugin_lists(cx: &mut TestAppContext) {
    use crate::remote::{LinkState, Remote};
    use crate::workspace::Workspace;

    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let sandbox = Sandbox::new();
    let dev_dir = sandbox.path("dev-plug");
    fs::create_dir(&dev_dir).unwrap();
    fs::write(
        dev_dir.join("plugin.toml"),
        "detached = 2\nid = \"dev-plug\"\nname = \"Dev V1\"\n",
    )
    .unwrap();
    let Sandbox { dir: _dir, state } = sandbox;
    host.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(&mut host, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let ws = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx)));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let remote_scope = cx.read(|cx| remote.read(cx).scope().clone());

    let held = cx.update(|cx| Interest::new(list(cx, remote_scope.clone()), cx));
    crate::wait_until(cx, |cx| {
        held.read(cx).value.as_ref().is_some_and(Vec::is_empty)
    });

    let linked = host.update(|cx| add_dev_local(cx, plugins::Scope::Global, dev_dir.clone()));
    let plugin = resolve(&mut host, linked).unwrap();
    crate::wait_until(cx, |cx| {
        held.read(cx)
            .value
            .as_deref()
            .is_some_and(|all| all.iter().any(|p| p.manifest.name == "Dev V1"))
    });

    fs::write(
        dev_dir.join("plugin.toml"),
        "detached = 2\nid = \"dev-plug\"\nname = \"Dev V2\"\n",
    )
    .unwrap();
    let canonical = detached_core::os::canonical(&dev_dir)
        .unwrap()
        .display()
        .to_string();
    host.update(|cx| dev_changed(cx, [canonical].into()));
    crate::wait_until(cx, |cx| {
        held.read(cx)
            .value
            .as_deref()
            .is_some_and(|all| all.iter().any(|p| p.manifest.name == "Dev V2"))
    });

    let install: InstallRef = (&plugin).into();
    let disable = host.update(|cx| Scope::local(ws).edit_plugin(cx, Edit::Enable(install, false)));
    resolve(&mut host, disable).unwrap();
    crate::wait_until(cx, |cx| {
        held.read(cx).value.as_deref().is_some_and(|all| {
            all.iter()
                .any(|p| p.manifest.id == "dev-plug" && p.state == State::Off)
        })
    });
}

#[test]
fn command_preview_round_trips_arguments_from_both_unix_and_windows() {
    let unix = serde_json::json!({
        "program": "/usr/bin/echo",
        "args": [{"Unix": b"-n".to_vec()}, {"Unix": b"hello".to_vec()}],
        "confirmation": "Run?",
        "title": "Echo",
    });
    let windows = serde_json::json!({
        "program": r"C:\tools\echo.exe",
        "args": [
            {"Windows": "-n".encode_utf16().collect::<Vec<_>>()},
            {"Windows": "hello".encode_utf16().collect::<Vec<_>>()},
        ],
        "confirmation": "Run?",
        "title": "Echo",
    });
    for (wire, native) in [(unix, cfg!(unix)), (windows, cfg!(windows))] {
        let preview: CommandPreview = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&preview).unwrap(), wire);
        let texts: Vec<_> = preview.args.iter().map(Arg::text).collect();
        assert_eq!(texts, ["-n", "hello"]);
        assert_eq!(preview.args_os().is_ok(), native);
    }
    assert_eq!(
        serde_json::to_value(Arg::from("-n")).unwrap(),
        serde_json::to_value(std::ffi::OsString::from("-n")).unwrap()
    );
}

#[test]
fn a_workspace_with_its_own_plugin_does_not_hear_what_the_global_one_asks() {
    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Test".into(), None).unwrap();
    let from = sb.path("source");
    fs::create_dir(&from).unwrap();
    let toml = "detached = 1\nid = \"sample\"\nname = \"Sample\"\n";
    fs::write(from.join("plugin.toml"), toml).unwrap();
    let all = plugins::install(&sb.state, &from, &plugins::Scope::Global).unwrap();
    let _asks = sb.state.plugin_files.enter(&all, Some("Send it?".into()));
    let asks = || match super::files::waiting(&sb.state, &ws, "sample") {
        Reply::PluginFileWaiting(question) => question,
        _ => unreachable!(),
    };
    assert_eq!(asks().as_deref(), Some("Send it?"));
    plugins::install(&sb.state, &from, &plugins::Scope::Workspace(ws.clone())).unwrap();
    assert_eq!(asks(), None);
}

#[gpui::test]
fn a_plugin_that_warns_or_fails_is_told_by_the_system(cx: &mut TestAppContext) {
    use crate::activity::ToastSignal;
    let _dir = crate::boot(cx);
    let key = ScheduleKey {
        scope: plugins::Scope::Global,
        plugin: "nightly".into(),
        schedule: "nightly".into(),
    };
    for (level, want) in [
        ("info", None),
        ("warn", Some(ToastSignal::Wait)),
        ("Error", Some(ToastSignal::Fail)),
    ] {
        let said = format!(r#"{{"notice": {{"level": "{level}", "title": "Told"}}}}"#);
        let said = plugins::parse_output(said.as_bytes());
        cx.update(|cx| output::finish_schedule("", "", &key, "Nightly", Ok(said), cx));
        let signal = cx.read(|cx| Activity::global(cx).read(cx).notices.last().unwrap().signal);
        assert_eq!(signal, want, "{level}");
    }
}

#[gpui::test]
fn a_daily_schedule_counts_time_since_its_last_run_across_restarts(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        detached_core::testutil::fake_pg(),
        bin.join(format!("pg-dev{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    let dbs = bin.join("dbs.json");
    fs::write(&dbs, r#"{"notice":{"title":"Daily one"}}"#).unwrap();
    sb.state.env.write().unwrap().path = bin.display().to_string();

    let source = sb.path("daily-plugin");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("plugin.toml"),
        r#"detached = 2
id = "daily"
name = "Daily"

[[schedules]]
id = "sync"
every_secs = 86400
run = ["pg-dev", "list", "--json"]
"#,
    )
    .unwrap();
    let p = plugins::install(&sb.state, &source, &plugins::Scope::Global).unwrap();
    plugins::accept(&sb.state, &p).unwrap();
    plugins::set_on(&sb.state, &p, true).unwrap();

    let Sandbox { dir: _dir, state } = sb;
    let state = Arc::new(state);
    cx.update(|cx| crate::init(state.clone(), cx));
    crate::wait_until(cx, |cx| {
        crate::settings::loaded(cx)
            && cx
                .try_global::<Schedules>()
                .is_some_and(|s| s.active.len() == 1)
    });

    // Never ran before: runs after the one-minute startup floor rather than waiting 24 hours.
    cx.executor().advance_clock(Duration::from_secs(60));
    crate::wait_until(cx, |cx| {
        Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .any(|n| n.title == "Daily one")
    });

    // Restart 20 hours later: waits the remaining 4 hours, not a fresh 24 hours.
    fs::write(&dbs, r#"{"notice":{"title":"Daily two"}}"#).unwrap();
    cx.update(|cx| {
        let _ = stop_all_schedules(cx);
    });
    crate::clock::pass(cx, Duration::from_secs(20 * 3600));
    cx.update(|cx| {
        cx.set_global(Schedules::default());
        sync_schedules(true, cx);
    });
    crate::wait_until(cx, |cx| {
        cx.try_global::<Schedules>()
            .is_some_and(|s| s.active.len() == 1)
    });
    cx.executor().advance_clock(Duration::from_secs(3 * 3600));
    cx.run_until_parked();
    assert!(!cx.read(|cx| {
        Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .any(|n| n.title == "Daily two")
    }));
    cx.executor().advance_clock(Duration::from_secs(3600));
    crate::wait_until(cx, |cx| {
        Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .any(|n| n.title == "Daily two")
    });

    // Restart 25 hours later (overdue): runs after the one-minute floor.
    fs::write(&dbs, r#"{"notice":{"title":"Daily three"}}"#).unwrap();
    cx.update(|cx| {
        let _ = stop_all_schedules(cx);
    });
    crate::clock::pass(cx, Duration::from_secs(25 * 3600));
    cx.update(|cx| {
        cx.set_global(Schedules::default());
        sync_schedules(true, cx);
    });
    crate::wait_until(cx, |cx| {
        cx.try_global::<Schedules>()
            .is_some_and(|s| s.active.len() == 1)
    });
    cx.executor().advance_clock(Duration::from_secs(60));
    crate::wait_until(cx, |cx| {
        Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .any(|n| n.title == "Daily three")
    });
}

#[gpui::test]
fn updating_a_hosted_plugin_keeps_its_tui_in_consent_until_approved_or_disabled(
    cx: &mut TestAppContext,
) {
    use std::env::consts::EXE_SUFFIX;

    use crate::remote::{LinkState, Remote};
    use crate::workspace::Workspace;

    let _client = crate::boot(cx);
    let host = cx.new_app();
    let sandbox = Sandbox::new();
    let cwd = sandbox.dir.path().to_path_buf();
    let bin = sandbox.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        detached_core::testutil::fake_pg(),
        bin.join(format!("pg-dev{EXE_SUFFIX}")),
    )
    .unwrap();
    let old = sandbox.state.env().path.clone();
    sandbox.state.env.write().unwrap().path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
    let write_plugin = |dir: &std::path::Path, title: &str| {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            format!(
                "detached = 1\nid = \"sample\"\nname = \"Sample\"\n\n\
                 [[tabs]]\nid = \"tui\"\ntitle = \"{title}\"\ntui = [\"pg-dev\", \"sleep\"]\n"
            ),
        )
        .unwrap();
    };
    let v1 = sandbox.path("v1");
    let v2 = sandbox.path("v2");
    let v3 = sandbox.path("v3");
    write_plugin(&v1, "TUI v1");
    write_plugin(&v2, "TUI v2");
    write_plugin(&v3, "TUI v3");

    let Sandbox { dir: _dir, state } = sandbox;
    host.update(|cx| {
        crate::init(Arc::new(state), cx);
        Ptys::get(cx).set_emulator(|_| {
            Ok(crate::pty::Emulator {
                change: Box::new(|_| {}),
                snapshot: None,
            })
        });
    });
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), workspace, server, cx)));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let foreground = cx.foreground_executor().clone();
    let edit = |cx: &mut TestAppContext, edit| {
        let task = cx.update(|cx| scope.edit_plugin(cx, edit));
        foreground.block_test(task).unwrap()
    };
    let open = |cx: &mut TestAppContext, install: InstallRef| {
        let tui = TabRef {
            install,
            tab: "tui".into(),
            cwd: cwd.to_string_lossy().into_owned(),
        };
        let task = cx.update(|cx| scope.open_plugin_tui(cx, tui));
        let WriteOutcome::Confirmed(pty) = foreground.block_test(task) else {
            panic!("the plugin did not start on the host");
        };
        pty
    };

    let p1 = edit(cx, Edit::Add(plugins::Scope::Global, v1)).unwrap();
    let install1: InstallRef = (&p1).into();
    edit(cx, Edit::Approve(install1.clone()));
    let pty1 = open(cx, install1.clone());
    assert_eq!(
        host.read(|cx| Ptys::get(cx).cwd(pty1.id.as_u64())).as_ref(),
        Some(&cwd)
    );

    // Updating moves the plugin to State::Consent and must keep the running TUI alive.
    let p2 = edit(cx, Edit::Update(install1, v2)).unwrap();
    assert_eq!(p2.state, plugins::State::Consent);
    assert_eq!(
        host.read(|cx| Ptys::get(cx).cwd(pty1.id.as_u64())).as_ref(),
        Some(&cwd)
    );

    // Approving the updated hash replaces the old version and closes the old TUI run.
    let install2: InstallRef = (&p2).into();
    edit(cx, Edit::Approve(install2.clone()));
    assert!(
        host.read(|cx| Ptys::get(cx).cwd(pty1.id.as_u64()))
            .is_none()
    );

    // Disabling while in State::Consent closes the running TUI.
    let pty2 = open(cx, install2.clone());
    assert_eq!(
        host.read(|cx| Ptys::get(cx).cwd(pty2.id.as_u64())).as_ref(),
        Some(&cwd)
    );
    let p3 = edit(cx, Edit::Update(install2, v3)).unwrap();
    assert_eq!(p3.state, plugins::State::Consent);
    assert_eq!(
        host.read(|cx| Ptys::get(cx).cwd(pty2.id.as_u64())).as_ref(),
        Some(&cwd)
    );
    edit(cx, Edit::Enable((&p3).into(), false));
    assert!(
        host.read(|cx| Ptys::get(cx).cwd(pty2.id.as_u64()))
            .is_none()
    );
}
