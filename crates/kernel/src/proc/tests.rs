#[cfg(unix)]
use std::path::Path;

use detached_core::processes::Definition;

use super::*;

#[cfg(unix)]
#[gpui::test]
fn the_host_process_keeps_its_run_and_log_through_a_dropped_subscription(
    cx: &mut gpui::TestAppContext,
) {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;

    use crate::calls::{Pipe, serve_local};
    use crate::remote::{LinkState, Remote};
    use crate::resource::Interest;

    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let sb = Sandbox::new();
    let checkout = sb.clone_pair("repo");
    let repo = checkout.display().to_string();
    let (workspace, _) = detached_core::api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
    host.update(|cx| crate::init(Arc::new(sb.state), cx));
    let next_feed = Rc::new(Cell::new(true));
    let (tx, mut pipes) = mpsc::unbounded();
    let remote = host.read(|server| {
        let calls = Scope::loopback("home".into(), workspace.clone(), server);
        let next_feed = next_feed.clone();
        cx.update(|cx| {
            Remote::connect(
                "home".into(),
                workspace,
                move || {
                    let calls = calls.clone();
                    let tx = tx.clone();
                    let feed = next_feed.replace(false);
                    async move {
                        if feed {
                            let (client, host) = Pipe::pair();
                            tx.unbounded_send(host).unwrap();
                            Ok(client)
                        } else {
                            calls.open().await
                        }
                    }
                },
                cx,
            )
        })
    });
    let exec = cx.foreground_executor().clone();
    let pipe = exec.block_test(pipes.next()).unwrap();
    let feed = host.update(|cx| serve_local(cx, pipe));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let local = cx.update(|cx| entity(cx, &repo, "web"));
    let (defs, log) = cx.update(|cx| {
        let defs = definitions_in(cx, scope.clone(), &repo);
        let log = log_in(cx, scope.clone(), &repo, "web");
        (Interest::new(defs, cx), Interest::new(log, cx))
    });
    let write = |cx: &mut gpui::TestAppContext, edit| {
        exec.block_test(cx.update(|cx| scope.edit_process(cx, repo.clone(), edit)))
    };
    let control = |op| Edit::Control {
        name: "web".into(),
        op,
    };
    crate::wait_until(cx, |cx| {
        defs.read(cx).value.as_ref().is_some_and(Vec::is_empty)
    });
    let def = Definition {
        name: "web".into(),
        command: concat!(
            "echo up; while [ ! -f resume ]; do sleep 0.1; done; ",
            "echo resumed; exec sleep 60"
        )
        .into(),
        ready: Some("^up$".into()),
        ..Default::default()
    };
    write(
        cx,
        Edit::Save {
            name: def.name.clone(),
            def: def.clone(),
            was: None,
        },
    )
    .unwrap();
    crate::wait_until(cx, |cx| {
        defs.read(cx)
            .value
            .as_ref()
            .is_some_and(|entries| entries.iter().any(|e| e.def.as_ref() == Ok(&def)))
    });
    write(cx, control(Op::Start)).unwrap();
    crate::wait_until(cx, |cx| {
        get_in(cx, scope.id(), &repo, "web").is_some_and(|p| p.read(cx).ready)
            && log
                .read(cx)
                .value
                .as_deref()
                .is_some_and(|lines| lines == ["up"])
    });
    let mirror = cx.read(|cx| get_in(cx, scope.id(), &repo, "web").unwrap());
    assert_ne!(mirror, local);
    let duplicate = Edit::Create {
        name: def.name.clone(),
        def: Definition {
            command: "echo duplicate".into(),
            ..Default::default()
        },
    };
    assert!(matches!(write(cx, duplicate), Err(Error::ProcessExists(name)) if name == "web"));
    assert_eq!(
        host.read(|cx| processes::get(crate::core(cx), &checkout, "web").unwrap()),
        def
    );
    // The words of 0.11.3: a new one is "off" by itself, a saved one because a person closed it.
    for (edit, agents) in [("Create", Agents::Start), ("Save", Agents::Closed)] {
        let def = serde_json::json!({"command": "true", "agents": "off"});
        let edit = serde_json::json!({ edit: {"name": "old", "def": def} });
        write(cx, serde_json::from_value(edit).unwrap()).unwrap();
        let old = host.read(|cx| processes::get(crate::core(cx), &checkout, "old").unwrap());
        assert_eq!(old.agents, agents);
    }
    write(cx, Edit::Delete("old".into())).unwrap();
    let pid = host.read(|cx| {
        get(cx, &repo, "web")
            .unwrap()
            .read(cx)
            .run
            .as_ref()
            .unwrap()
            .pid()
    });

    cx.run_until_parked();
    next_feed.set(true);
    drop(feed);
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Reconnecting);
    assert!(write(cx, control(Op::Stop)).is_err());
    std::fs::write(checkout.join("resume"), "").unwrap();
    crate::wait_until(&mut host, |cx| {
        get(cx, &repo, "web").is_some_and(|run| {
            run.read(cx)
                .log
                .back()
                .is_some_and(|line| line == "resumed")
        })
    });
    cx.read(|cx| assert_eq!(log.read(cx).value.as_deref().unwrap(), ["up"]));
    cx.executor().advance_clock(Duration::from_secs(1));
    let pipe = exec.block_test(pipes.next()).unwrap();
    let _feed = host.update(|cx| serve_local(cx, pipe));
    crate::wait_until(cx, |cx| {
        remote.read(cx).state() == &LinkState::Online
            && log
                .read(cx)
                .value
                .as_deref()
                .is_some_and(|lines| lines == ["up", "resumed"])
    });
    cx.read(|cx| {
        let current = get_in(cx, scope.id(), &repo, "web").unwrap();
        assert_eq!(current, mirror);
        assert_eq!(current.read(cx).state, State::Running);
        assert!(current.read(cx).running() && current.read(cx).ready);
        assert!(!local.read(cx).running());
    });
    host.read(|cx| {
        let run = get(cx, &repo, "web").unwrap();
        assert_eq!(run.read(cx).run.as_ref().unwrap().pid(), pid);
    });

    std::fs::remove_file(checkout.join("resume")).unwrap();
    write(cx, control(Op::Restart)).unwrap();
    crate::wait_until(cx, |cx| {
        mirror.read(cx).running()
            && mirror.read(cx).ready
            && log
                .read(cx)
                .value
                .as_deref()
                .is_some_and(|lines| lines == ["up"])
    });
    write(cx, Edit::Delete("web".into())).unwrap();
    crate::wait_until(cx, |cx| {
        !mirror.read(cx).running() && defs.read(cx).value.as_ref().is_some_and(Vec::is_empty)
    });
    assert!(host.read(|cx| get(cx, &repo, "web").is_none()));
}

/// The kernel on a repo with `slow`, which runs `command` which is open to agents.
#[cfg(unix)]
fn slow(cx: &mut gpui::TestAppContext, command: &str) -> (tempfile::TempDir, String) {
    let dir = crate::boot(cx);
    let core = cx.update(|cx| crate::core(cx).clone());
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let mut init = std::process::Command::new("git");
    let init = init.args(["init", "-q"]).current_dir(&repo).status();
    assert!(init.unwrap().success());
    let repo = repo.display().to_string();
    let def = processes::Definition {
        name: "slow".into(),
        command: command.into(),
        agents: Agents::Start,
        ..Default::default()
    };
    processes::save(&core, Path::new(&repo), &def).unwrap();
    cx.executor().allow_parking();
    (dir, repo)
}

/// A string only this run's processes of one test hold: pgrep sees every process on the
/// machine, other runs of the test and what they left included.
#[cfg(unix)]
fn marker(test: &str) -> String {
    format!("{test}-{}", std::process::id())
}

/// Whether a process holding `marker` runs. Only its absence is sure: a process that is
/// just starting may not show its arguments yet.
#[cfg(unix)]
fn alive(marker: &str) -> bool {
    let out = std::process::Command::new("pgrep")
        .args(["-f", marker])
        .output();
    !out.unwrap().stdout.is_empty()
}

/// The run's process group.
#[cfg(unix)]
fn group(cx: &mut gpui::TestAppContext, repo: &str) -> Option<u32> {
    let p = cx.update(|cx| get(cx, repo, "slow").unwrap());
    p.read_with(cx, |p, _| p.run.as_ref().map(|r| r.pid()))
}

#[cfg(unix)]
fn in_group(group: u32) -> bool {
    let mut kill = std::process::Command::new("kill");
    // Without `--`, procps' kill reports success for `-0 -<pgid>` of a group that is gone.
    let kill = kill.args(["-0", "--", &format!("-{group}")]);
    kill.stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[cfg(unix)]
fn done<R: 'static>(cx: &mut gpui::TestAppContext, t: Task<R>) -> R {
    cx.foreground_executor().block_test(t)
}

#[cfg(unix)]
fn running(cx: &mut gpui::TestAppContext, repo: &str) -> bool {
    let p = cx.update(|cx| get(cx, repo, "slow").unwrap());
    p.read_with(cx, |p, _| p.running())
}

#[cfg(unix)]
#[gpui::test]
fn a_stop_while_it_starts_ends_the_run(cx: &mut gpui::TestAppContext) {
    let marker = &marker("stop-while-starting");
    let (_dir, repo) = slow(cx, &format!("sleep 30; echo {marker}"));
    for restart in [false, true] {
        let started = cx.update(|cx| start(cx, &repo, "slow", false));
        let stopped = cx.update(|cx| match restart {
            false => stop(cx, &repo, "slow", false),
            true => super::restart(cx, &repo, "slow", false),
        });
        done(cx, stopped).unwrap();
        let _ = done(cx, started);
        if restart {
            let group = group(cx, &repo).expect("the restart's own run");
            assert!(in_group(group));
            let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
            done(cx, stopped).unwrap();
        }
        assert!(!alive(marker), "restart: {restart}");
        assert!(!running(cx, &repo));
    }
}

#[cfg(unix)]
#[gpui::test]
fn a_stop_cancels_a_restart_under_way_or_waiting_for_its_check(cx: &mut gpui::TestAppContext) {
    let marker = &marker("restart-then-stop");
    let (_dir, repo) = slow(cx, &format!("echo up; sleep 30; echo {marker}"));
    for agent in [false, true] {
        let started = cx.update(|cx| start(cx, &repo, "slow", false));
        done(cx, started).unwrap();
        let group = group(cx, &repo).unwrap();
        assert!(in_group(group));
        let restarted = cx.update(|cx| restart(cx, &repo, "slow", agent));
        let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
        done(cx, stopped).unwrap();
        assert!(done(cx, restarted).is_err(), "agent: {agent}");
        assert!(!in_group(group) && !alive(marker), "agent: {agent}");
        assert!(!running(cx, &repo));
    }
}

#[cfg(unix)]
#[gpui::test]
fn a_start_is_refused_while_a_stop_waits_for_the_run_to_end(cx: &mut gpui::TestAppContext) {
    let marker = &marker("slow-to-stop");
    let command = format!(
        "trap 'while [ ! -f release ]; do sleep 0.05; done; exit 0' TERM; echo {marker}; while :; do sleep 0.1; done"
    );
    let (_dir, repo) = slow(cx, &command);
    let release = Path::new(&repo).join("release");
    let started = cx.update(|cx| start(cx, &repo, "slow", false));
    done(cx, started).unwrap();
    // Its trap is set once it printed.
    crate::wait_until(cx, |cx| {
        get(cx, &repo, "slow").is_some_and(|p| p.read(cx).log.iter().any(|l| l == marker))
    });
    let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
    cx.run_until_parked();
    assert!(running(cx, &repo), "the handle stays while it stops");
    let again = cx.update(|cx| start(cx, &repo, "slow", false));
    let refused = done(cx, again).unwrap_err().to_string();
    assert!(refused.contains("running or stopping"), "{refused}");
    std::fs::write(&release, "").unwrap();
    done(cx, stopped).unwrap();
    assert!(!alive(marker) && !running(cx, &repo));
    let again = cx.update(|cx| start(cx, &repo, "slow", false));
    done(cx, again).unwrap();
    let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
    done(cx, stopped).unwrap();
}

#[cfg(unix)]
#[gpui::test]
fn an_agent_s_restart_does_not_launch_once_its_grant_is_revoked(cx: &mut gpui::TestAppContext) {
    let marker = &marker("revoked-restart");
    let command = format!(
        "trap 'while [ ! -f release ]; do sleep 0.05; done; exit 0' TERM; echo {marker}; while :; do sleep 0.1; done"
    );
    let (_dir, repo) = slow(cx, &command);
    let release = Path::new(&repo).join("release");
    let started = cx.update(|cx| start(cx, &repo, "slow", false));
    done(cx, started).unwrap();
    crate::wait_until(cx, |cx| {
        get(cx, &repo, "slow").is_some_and(|p| p.read(cx).log.iter().any(|l| l == marker))
    });
    let restarted = cx.update(|cx| restart(cx, &repo, "slow", true));
    crate::wait_until(cx, |cx| {
        get(cx, &repo, "slow").is_some_and(|p| p.read(cx).busy > 0)
    });
    let core = cx.update(|cx| crate::core(cx).clone());
    let mut def = processes::get(&core, Path::new(&repo), "slow").unwrap();
    def.agents = Agents::Read;
    processes::save(&core, Path::new(&repo), &def).unwrap();
    std::fs::write(&release, "").unwrap();
    let refused = done(cx, restarted).unwrap_err().to_string();
    assert!(refused.contains("closed slow to agents"), "{refused}");
    assert!(!alive(marker) && !running(cx, &repo));
}

#[cfg(unix)]
#[gpui::test]
fn a_run_has_the_values_of_the_workspace_that_began_it(cx: &mut gpui::TestAppContext) {
    use detached_core::secrets::{self, Place};

    let (_dir, repo) = slow(cx, "echo port-$PORT; exec sleep 30");
    let core = cx.update(|cx| crate::core(cx).clone());
    let [one, two] = ["One", "Two"].map(|name| {
        let ws = core.save_workspace(name.into(), None).unwrap();
        core.add_folder(Some(ws.clone()), repo.clone()).unwrap();
        let place = Place::repository(&core.get_settings(), &ws, Path::new(&repo)).unwrap();
        secrets::save_in(&core, &place, "dev", &[("PORT".into(), name.into())], true).unwrap();
        let mut def = processes::get(&core, Path::new(&repo), "slow").unwrap();
        def.profile = Some("dev".into());
        processes::save(&core, (&*ws, Path::new(&repo)), &def).unwrap();
        ws
    });
    let begin = |ws: &str, cx: &mut gpui::TestAppContext| {
        cx.update(|cx| start_with(cx, Some(ws), &repo, "slow", false, false))
    };
    let of = |cx: &gpui::TestAppContext| cx.read(|cx| running_local(cx)[0].workspace.clone());
    let started = begin(&one, cx);
    done(cx, started).unwrap();
    let refused = begin(&two, cx);
    done(cx, refused).unwrap_err();
    assert_eq!(of(cx), one);

    let again = cx.update(|cx| restart_with(cx, Some(&one), &repo, "slow", false, false));
    let refused = begin(&two, cx);
    done(cx, refused).unwrap_err();
    done(cx, again).unwrap();
    assert_eq!(of(cx), one);
    let p = cx.update(|cx| get(cx, &repo, "slow").unwrap());
    crate::wait_until(cx, |cx| p.read(cx).log.iter().any(|l| l == "port-One"));
    let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
    done(cx, stopped).unwrap();
}

#[test]
fn the_queue_keeps_the_last_lines_and_says_how_many_went() {
    let mut q = Queue::default();
    let line = |i: usize| Output::Line(format!("line {i}"));
    assert!(q.push(line(0)));
    assert!(!(1..3 * LOG).any(|i| q.push(line(i))));
    q.push(Output::Exit(Some(0)));
    let got = q.take();
    assert_eq!(got.len(), LOG + 2);
    assert_eq!(got[0], Output::Line(format!("… {} lines dropped", 2 * LOG)));
    assert_eq!(got[1], line(2 * LOG));
    assert_eq!(got[LOG + 1], Output::Exit(Some(0)));
    assert!(q.push(line(0)));
    assert_eq!(q.take(), [line(0)]);
}

#[cfg(unix)]
#[gpui::test]
fn quit_stops_running_defined_processes(cx: &mut gpui::TestAppContext) {
    let marker = &marker("quit-stops-proc");
    let command = format!("trap '' HUP; echo {marker}; exec sleep 30");
    let (_dir, repo) = slow(cx, &command);
    let started = cx.update(|cx| start(cx, &repo, "slow", false));
    done(cx, started).unwrap();
    crate::wait_until(cx, |cx| {
        get(cx, &repo, "slow").is_some_and(|p| p.read(cx).log.iter().any(|l| l == marker))
    });
    let pgid = group(cx, &repo).unwrap();
    assert!(in_group(pgid));

    cx.update(|cx| cx.shutdown());
    assert!(!in_group(pgid) && !alive(marker));
}

#[cfg(unix)]
#[gpui::test]
fn dropped_start_stop_and_delete_tasks_never_wedge(cx: &mut gpui::TestAppContext) {
    let marker = &marker("dropped-tasks");
    let command =
        format!("trap 'sleep 0.3; exit 0' TERM; echo {marker}; while :; do sleep 0.1; done");
    let (_dir, repo) = slow(cx, &command);
    let ready = |cx: &App| {
        get(cx, &repo, "slow").is_some_and(|p| {
            let p = p.read(cx);
            p.busy == 0 && p.state == State::Running && p.log.iter().any(|l| l == marker)
        })
    };

    let started = cx.update(|cx| start(cx, &repo, "slow", false));
    assert!(cx.read(|cx| get(cx, &repo, "slow").is_some_and(|p| p.read(cx).busy > 0)));
    drop(started);
    crate::wait_until(cx, ready);

    let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
    crate::wait_until(cx, |cx| {
        get(cx, &repo, "slow").is_some_and(|p| p.read(cx).busy > 0)
    });
    drop(stopped);
    crate::wait_until(cx, |cx| {
        get(cx, &repo, "slow").is_some_and(|p| p.read(cx).busy == 0 && !p.read(cx).running())
    });
    assert!(!alive(marker));

    done(cx, cx.update(|cx| start(cx, &repo, "slow", false))).unwrap();
    crate::wait_until(cx, ready);

    let weak = cx.read(|cx| get(cx, &repo, "slow").unwrap().downgrade());
    let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());
    let deleted = cx.update(|cx| edit(cx, &scope, repo.clone(), Edit::Delete("slow".into())));
    let key = (repo.clone(), "slow".to_string());
    assert!(cx.read(|cx| cx.global::<Procs>().deleting.contains(&key)));
    drop(deleted);
    crate::wait_until(cx, |cx| {
        !cx.global::<Procs>().deleting.contains(&key) && get(cx, &repo, "slow").is_none()
    });
    assert!(weak.upgrade().is_none() && !alive(marker));
    let core = cx.read(|cx| crate::core(cx).clone());
    assert!(
        processes::entry(&core, Path::new(&repo), "slow")
            .unwrap()
            .is_none()
    );
}

#[cfg(unix)]
#[gpui::test]
fn log_lines_notify_proc_without_waking_procs_global(cx: &mut gpui::TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;

    let command = "echo up; while [ ! -f go ]; do sleep 0.05; done; \
        for i in 1 2 3 4 5; do echo line-$i; done; exec sleep 30";
    let (dir, repo) = slow(cx, command);
    done(cx, cx.update(|cx| start(cx, &repo, "slow", false))).unwrap();
    crate::wait_until(cx, |cx| {
        get(cx, &repo, "slow").is_some_and(|p| p.read(cx).log.iter().any(|l| l == "up"))
    });

    let proc = cx.read(|cx| get(cx, &repo, "slow").unwrap());
    let (global_hits, entity_hits) = (Rc::new(Cell::new(0usize)), Rc::new(Cell::new(0usize)));
    let (gh, eh) = (global_hits.clone(), entity_hits.clone());
    let _subs = cx.update(|cx| {
        (
            cx.observe_global::<Procs>(move |_| gh.set(gh.get() + 1)),
            cx.observe(&proc, move |_, _| eh.set(eh.get() + 1)),
        )
    });
    cx.run_until_parked();
    global_hits.set(0);
    entity_hits.set(0);

    std::fs::write(dir.path().join("repo/go"), "").unwrap();
    crate::wait_until(cx, |cx| proc.read(cx).log.iter().any(|l| l == "line-5"));
    assert!(entity_hits.get() >= 1);
    assert_eq!(global_hits.get(), 0);

    done(cx, cx.update(|cx| stop(cx, &repo, "slow", false))).unwrap();
    assert!(global_hits.get() >= 1);
}

fn tap_pipe(
    server: crate::calls::Pipe,
    recorded: std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>>,
    exec: gpui::ForegroundExecutor,
) -> crate::calls::Pipe {
    use futures::SinkExt;

    let (client, proxy) = crate::calls::Pipe::pair();
    let (mut p_tx, mut p_rx) = (proxy.tx, proxy.rx);
    let (mut s_tx, mut s_rx) = (server.tx, server.rx);
    exec.spawn(async move {
        let up = async {
            while let Some(f) = p_rx.next().await {
                if s_tx.send(f).await.is_err() {
                    break;
                }
            }
        };
        let down = async {
            while let Some(f) = s_rx.next().await {
                recorded.borrow_mut().push(f.clone());
                if p_tx.send(f).await.is_err() {
                    break;
                }
            }
        };
        futures::future::join(up, down).await;
    })
    .detach();
    client
}

#[gpui::test]
fn remote_process_log_fetches_only_new_lines_and_recovers_on_overflow_and_restart(
    cx: &mut gpui::TestAppContext,
) {
    use std::cell::RefCell;
    use std::rc::Rc;

    use detached_core::git::testutil::Sandbox;

    use crate::remote::{LinkState, Remote};
    use crate::resource::Interest;

    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo").display().to_string();
    let (workspace, _) = detached_core::api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(&mut host, |cx| {
        Workspace::get(cx).id() == Some(workspace.as_str()) && !crate::invalidate::rescanning(cx)
    });

    let recorded: Rc<RefCell<Vec<Vec<u8>>>> = Rc::default();
    let exec = cx.foreground_executor().clone();
    let remote = host.read(|server| {
        let calls = Scope::loopback("home".into(), workspace.clone(), server);
        let (recorded, exec) = (recorded.clone(), exec.clone());
        cx.update(|cx| {
            Remote::connect(
                "home".into(),
                workspace,
                move || {
                    let (calls, recorded, exec) = (calls.clone(), recorded.clone(), exec.clone());
                    async move { Ok(tap_pipe(calls.open().await?, recorded, exec)) }
                },
                cx,
            )
        })
    });
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let log = cx.update(|cx| Interest::new(log_in(cx, scope.clone(), &repo, "web"), cx));
    let proc = host.update(|cx| entity(cx, &repo, "web"));

    let pad = "x".repeat(180);
    let batch = (0..200)
        .map(|i| Output::Line(format!("line-{i:04}-{pad}")))
        .collect();
    host.update(|cx| proc.update(cx, |p, cx| p.on(batch, cx)));
    crate::wait_until(cx, |cx| {
        log.read(cx)
            .value
            .as_deref()
            .is_some_and(|l| l.len() == 200 && l[199].starts_with("line-0199-"))
    });

    recorded.borrow_mut().clear();
    let delta = vec![Output::Line("next-1".into()), Output::Line("next-2".into())];
    host.update(|cx| proc.update(cx, |p, cx| p.on(delta, cx)));
    crate::wait_until(cx, |cx| {
        log.read(cx)
            .value
            .as_deref()
            .is_some_and(|l| l.len() == 202 && l[201] == "next-2")
    });
    cx.read(|cx| {
        let lines = log.read(cx).value.as_deref().unwrap();
        assert!(lines[0].starts_with("line-0000-") && lines[200] == "next-1");
    });
    let replies: Vec<String> = recorded
        .borrow()
        .iter()
        .filter_map(|f| std::str::from_utf8(f.get(4..)?).ok().map(String::from))
        .filter(|body| body.contains("\"processLog\""))
        .collect();
    let bytes: usize = replies.iter().map(String::len).sum();
    assert!(
        !replies.is_empty() && bytes < 2048,
        "processLog sent {bytes} bytes"
    );
    assert!(
        replies.iter().all(|b| !b.contains("line-0000-")),
        "re-sent old lines"
    );

    let over = (0..LOG + 5)
        .map(|i| Output::Line(format!("over-{i}")))
        .collect();
    let last = format!("over-{}", LOG + 4);
    host.update(|cx| proc.update(cx, |p, cx| p.on(over, cx)));
    crate::wait_until(cx, |cx| {
        log.read(cx)
            .value
            .as_deref()
            .is_some_and(|l| l.len() == LOG && l.last() == Some(&last))
    });
    cx.read(|cx| assert_eq!(log.read(cx).value.as_deref().unwrap()[0], "over-5"));

    host.update(|cx| {
        proc.update(cx, |p, cx| {
            p.log.clear();
            p.log_revision += 1;
            p.on(vec![Output::Line("fresh".into())], cx);
        });
    });
    crate::wait_until(cx, |cx| {
        log.read(cx)
            .value
            .as_deref()
            .is_some_and(|l| l == ["fresh"])
    });
}

#[cfg(unix)]
#[gpui::test]
fn a_question_is_seen_before_its_line_ends(cx: &mut gpui::TestAppContext) {
    let command = "printf 'Proceed? '; until [ -f go ]; do sleep 0.05; done; echo yes; sleep 30";
    let (dir, repo) = slow(cx, command);
    done(cx, cx.update(|cx| start(cx, &repo, "slow", false))).unwrap();
    let p = cx.read(|cx| get(cx, &repo, "slow").unwrap());
    let mut shows = |line: &str| crate::wait_until(cx, |cx| p.read(cx).log == [line]);
    shows("Proceed?");
    std::fs::write(dir.path().join("repo/go"), "").unwrap();
    shows("Proceed? yes");
    done(cx, cx.update(|cx| stop(cx, &repo, "slow", false))).unwrap();
}

#[gpui::test]
fn starting_check_records_gate_verdict_and_stopping_keeps_previous_one(
    cx: &mut gpui::TestAppContext,
) {
    use detached_core::council::marks;
    use detached_core::git::testutil::Sandbox;
    use detached_core::processes::gate::{self, Status};

    let sb = Sandbox::new();
    let checkout = sb.clone_pair("repo");
    let repo = checkout.display().to_string();
    let head = sb.git(&checkout, &["rev-parse", "HEAD"]);
    marks::mark_repo(&sb.state, &repo).unwrap();
    let pass = Definition {
        name: gate::NAME.into(),
        command: "echo ok-check".into(),
        ..Default::default()
    };
    processes::save(&sb.state, &checkout, &pass).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.executor().allow_parking();
    cx.update(|cx| crate::init(Arc::new(state), cx));

    let started = cx.update(|cx| start(cx, &repo, gate::NAME, false));
    cx.foreground_executor().block_test(started).unwrap();
    let proc = cx.read(|cx| get(cx, &repo, gate::NAME).unwrap());
    crate::wait_until(cx, |cx| proc.read(cx).state == State::Exited(Some(0)));
    cx.read(|cx| {
        assert!(proc.read(cx).log.iter().any(|l| l.contains("ok-check")));
        assert_eq!(
            gate::status(crate::core(cx), &checkout, "main", &head),
            Ok(Status::Passed)
        );
    });

    let wait_cmd = if cfg!(windows) {
        "echo waiting && ping -n 60 127.0.0.1 >NUL"
    } else {
        "echo waiting && sleep 60"
    };
    let slow_def = Definition {
        name: gate::NAME.into(),
        command: wait_cmd.into(),
        ..Default::default()
    };
    cx.read(|cx| processes::save(crate::core(cx), &checkout, &slow_def).unwrap());
    let started = cx.update(|cx| start(cx, &repo, gate::NAME, false));
    cx.foreground_executor().block_test(started).unwrap();
    crate::wait_until(cx, |cx| {
        proc.read(cx).log.iter().any(|l| l.contains("waiting"))
    });
    let stopped = cx.update(|cx| stop(cx, &repo, gate::NAME, false));
    cx.foreground_executor().block_test(stopped).unwrap();
    cx.read(|cx| {
        assert_eq!(proc.read(cx).state, State::Stopped);
        processes::save(crate::core(cx), &checkout, &pass).unwrap();
        assert_eq!(
            gate::status(crate::core(cx), &checkout, "main", &head),
            Ok(Status::Passed)
        );
    });
}
