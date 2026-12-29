use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::sync::Barrier;
use std::sync::atomic::Ordering;
use std::sync::mpsc as sync_mpsc;
use std::time::Instant;

use super::*;
use crate::git::testutil::Sandbox;
use crate::plugins;

fn install_fake_tracker(sb: &Sandbox, id: &str, extra: &str) -> Plugin {
    let dir = sb.path(&format!("src-{id}"));
    fs::create_dir_all(&dir).unwrap();
    let bin = format!("fake_tracker{EXE_SUFFIX}");
    fs::copy(crate::testutil::fake_tracker(), dir.join(&bin)).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        format!(
            "detached = 2\nid = \"{id}\"\nname = \"Fake\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\"]\n{extra}"
        ),
    )
    .unwrap();
    let installed = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
    plugins::set_on(&sb.state, &installed, true).unwrap();
    plugins::accept(&sb.state, &installed).unwrap();
    plugins::list(&sb.state, None)
        .unwrap()
        .into_iter()
        .find(|p| p.manifest.id == id)
        .unwrap()
}

fn install_fake_files(sb: &Sandbox, id: &str) -> Plugin {
    let dir = sb.path(&format!("src-{id}"));
    fs::create_dir_all(&dir).unwrap();
    let bin = format!("fake_files{EXE_SUFFIX}");
    fs::copy(crate::testutil::fake_files(), dir.join(&bin)).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        format!(
            "detached = 3\nid = \"{id}\"\nname = \"Files\"\n\n[[files]]\nextensions = [\"demo\"]\nrun = [\"./{bin}\"]\n"
        ),
    )
    .unwrap();
    let installed = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
    plugins::set_on(&sb.state, &installed, true).unwrap();
    plugins::accept(&sb.state, &installed).unwrap();
    plugins::list(&sb.state, None)
        .unwrap()
        .into_iter()
        .find(|p| p.manifest.id == id)
        .unwrap()
}

#[test]
fn concurrent_first_calls_share_one_daemon() {
    let sb = Sandbox::new();
    let plugin = install_fake_tracker(&sb, "concurrent", "");
    let pool = Pool::default();
    let key = (
        plugin.scope.clone(),
        plugin.manifest.id.clone(),
        Channel::Tracker,
    );
    let barrier = Barrier::new(4);
    let daemons: Vec<Arc<Daemon>> = thread::scope(|s| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    barrier.wait();
                    let d = pool
                        .ensure(&sb.state, &plugin, Cmd::Tracker, &key, &Cancel::default())
                        .unwrap();
                    let res = d.call("tracker/verify", json!({}), CALL_TIMEOUT).unwrap();
                    assert_eq!(res["ok"], json!(true));
                    d
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for d in &daemons[1..] {
        assert!(Arc::ptr_eq(&daemons[0], d));
    }
}

#[test]
fn call_fails_immediately_after_pending_is_closed() {
    let sb = Sandbox::new();
    let plugin = install_fake_tracker(&sb, "closed", "");
    let spec = plugins::spec(&sb.state, &plugin, Cmd::Tracker, &plugin.dir).unwrap();
    let daemon = Daemon::spawn(&spec, plugin.hash.clone(), Vec::new()).unwrap();
    // Simulate read_loop closing pending just before dead is observed by call().
    fail_all(&daemon.pending, "Plugin closed stdout");
    let started = Instant::now();
    let err = daemon
        .call("tracker/verify", json!({}), CALL_TIMEOUT)
        .unwrap_err();
    let limit = crate::testutil::scaled(Duration::from_secs(5));
    assert!(started.elapsed() < limit, "{err}");
}

#[test]
fn timed_out_call_kills_and_evicts_daemon_and_stop_all_stops_pool() {
    let sb = Sandbox::new();
    let plugin = install_fake_tracker(&sb, "hang", "");
    let pool = Pool::default();
    let pid = || {
        pool.call(&sb.state, &plugin, Cmd::Tracker, "tracker/pid", json!({}))
            .unwrap()["pid"]
            .as_u64()
            .unwrap() as u32
    };

    let pid1 = pid();
    let err = pool
        .call_timed(
            &sb.state,
            &plugin,
            Cmd::Tracker,
            "tracker/hang",
            json!({}),
            Duration::from_millis(200),
        )
        .unwrap_err();
    assert!(err.to_string().contains("timed out"), "{err}");
    assert!(pool.daemons.lock().unwrap().is_empty());
    crate::testutil::eventually("timed-out tracker killed", || !crate::testutil::alive(pid1));

    let pid2 = pid();
    assert_ne!(pid2, pid1);

    pool.stop_all();
    assert!(pool.daemons.lock().unwrap().is_empty());
    crate::testutil::eventually("tracker stopped by stop_all", || {
        !crate::testutil::alive(pid2)
    });
}

#[test]
fn secret_rotation_stops_pooled_tracker_daemon() {
    let sb = Sandbox::new();
    let plugin = install_fake_tracker(
        &sb,
        "rot",
        "\n[[secrets]]\nname = \"API_TOKEN\"\ntitle = \"Token\"\ndefault = \"initial\"\n",
    );
    let pid = || {
        sb.state
            .plugin_rpc
            .call(&sb.state, &plugin, Cmd::Tracker, "tracker/pid", json!({}))
            .unwrap()["pid"]
            .as_u64()
            .unwrap() as u32
    };

    let pid1 = pid();
    crate::secrets::save_plugin(
        &sb.state,
        &plugin.scope,
        &plugin.manifest.id,
        &[("API_TOKEN".into(), Some("rotated-token".into()))],
    )
    .unwrap();
    crate::testutil::eventually("tracker stopped on secret rotation", || {
        !crate::testutil::alive(pid1)
    });

    let pid2 = pid();
    assert_ne!(pid2, pid1);

    crate::secrets::save_plugin(
        &sb.state,
        &plugin.scope,
        &plugin.manifest.id,
        &[("API_TOKEN".into(), Some(String::new()))],
    )
    .unwrap();
    assert_eq!(pid(), pid2);
}

#[test]
fn closed_error_and_finish_redact_secrets_from_stderr() {
    let sb = Sandbox::new();
    let secret = "super-secret-token-xyz";
    let dir = sb.path("src-leak");
    fs::create_dir_all(&dir).unwrap();
    let bin = format!("fake_hook{EXE_SUFFIX}");
    fs::copy(crate::testutil::fake_hook(), dir.join(&bin)).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        format!(
            "detached = 2\nid = \"leak\"\nname = \"Leak\"\nversion = \"0.1.0\"\n\n\
             [tracker]\nrun = [\"./{bin}\", \"boom\", \"{secret}\"]\n\n\
             [[secrets]]\nname = \"API_TOKEN\"\ntitle = \"Token\"\nrequired = true\n"
        ),
    )
    .unwrap();
    let installed = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
    plugins::set_on(&sb.state, &installed, true).unwrap();
    plugins::accept(&sb.state, &installed).unwrap();
    crate::secrets::save_plugin(
        &sb.state,
        &installed.scope,
        &installed.manifest.id,
        &[("API_TOKEN".into(), Some(secret.into()))],
    )
    .unwrap();
    let plugin = plugins::list(&sb.state, None)
        .unwrap()
        .into_iter()
        .find(|p| p.manifest.id == "leak")
        .unwrap();

    let pool = Pool::default();
    let key = (
        plugin.scope.clone(),
        plugin.manifest.id.clone(),
        Channel::Tracker,
    );
    let daemon = pool
        .ensure(&sb.state, &plugin, Cmd::Tracker, &key, &Cancel::default())
        .unwrap();
    crate::testutil::eventually("crashed tracker exited", || !daemon.alive());
    let err = daemon
        .call("tracker/verify", json!({}), CALL_TIMEOUT)
        .unwrap_err()
        .to_string();
    assert!(err.contains("[redacted]"), "{err}");
    assert!(!err.contains(secret), "{err}");

    let spec = plugins::spec(&sb.state, &plugin, Cmd::Tracker, &plugin.dir).unwrap();
    let direct = Daemon::spawn(
        &spec,
        plugin.hash.clone(),
        crate::processes::redactions([secret]),
    )
    .unwrap();
    crate::testutil::eventually("direct tracker exited", || !direct.alive());
    let stderr = direct.finish();
    assert!(stderr.contains("[redacted]"), "{stderr}");
    assert!(!stderr.contains(secret), "{stderr}");
}

#[test]
fn what_a_plugin_refuses_with_has_no_secret_in_it() {
    let sb = Sandbox::new();
    let plugin = install_fake_tracker(&sb, "echoes", "");
    let secret = "super-secret-token-xyz";
    let redact = crate::processes::redactions([secret]);
    let spec = plugins::spec(&sb.state, &plugin, Cmd::Tracker, &plugin.dir).unwrap();
    let daemon = Daemon::spawn(&spec, plugin.hash.clone(), redact.clone()).unwrap();
    let refused = daemon.call(secret, json!({}), CALL_TIMEOUT).unwrap_err();
    assert_eq!(refused.to_string(), "Unknown method [redacted]");
    let fine = daemon.call("tracker/verify", json!({}), CALL_TIMEOUT);
    assert_eq!(fine.unwrap()["ok"], true);

    let program = crate::testutil::fake_mcp();
    let spec = crate::proc::Spec { program, ..spec };
    let (cancel, stop) = Default::default();
    let (server, _) =
        plugins::mcp::Server::start_with(&spec, None, redact, CALL_TIMEOUT, &cancel, &stop)
            .unwrap();
    let call = |method| server.request(method, json!({}), CALL_TIMEOUT, &cancel, None);
    let refused = call(secret).unwrap_err().to_string();
    assert!(refused.contains("No method [redacted]"), "{refused}");
    assert!(call("tools/list").is_ok());
}

#[test]
fn bidirectional_host_asks_handle_results_errors_cap_no_host_and_cancel() {
    let sb = Sandbox::new();
    let plugin = install_fake_files(&sb, "bidir");
    let pool = Pool::default();
    let cancel = Cancel::default();
    let params = |title: &str| {
        json!({
            "path": "a.demo",
            "text": format!("run {title}\n"),
            "mark": 1,
        })
    };

    // Call without a host answers method not found.
    let no_host = pool
        .call_with(
            &sb.state,
            &plugin,
            Cmd::Files(0),
            RpcCall {
                alone: true,
                ..RpcCall::new("files/run", params("hello"), CALL_TIMEOUT, &cancel)
            },
            None,
        )
        .unwrap();
    assert_eq!(no_host["state"], json!("warns"));
    assert_eq!(no_host["parts"][0]["text"], json!("method not found"));

    // Call with a host receives the ask and sends back result.
    let mut seen = Vec::new();
    let mut host = |method: &str, p: Value| -> Result<Value> {
        seen.push(method.to_owned());
        Ok(json!({ "got": p["arg"] }))
    };
    let with_host = pool
        .call_with(
            &sb.state,
            &plugin,
            Cmd::Files(0),
            RpcCall {
                alone: true,
                ..RpcCall::new("files/run", params("hello"), CALL_TIMEOUT, &cancel)
            },
            Some(&mut host),
        )
        .unwrap();
    assert_eq!(seen, ["host/echo"]);
    assert_eq!(with_host["state"], json!("good"));
    assert!(
        with_host["parts"][0]["text"]
            .as_str()
            .unwrap()
            .contains("\"got\":\"hello\"")
    );

    // Host error goes back as a JSON-RPC error to the plugin.
    let mut failing = |_: &str, _: Value| -> Result<Value> { Err(Error::Other("nope".into())) };
    let host_err = pool
        .call_with(
            &sb.state,
            &plugin,
            Cmd::Files(0),
            RpcCall {
                alone: true,
                ..RpcCall::new("files/run", params("hello"), CALL_TIMEOUT, &cancel)
            },
            Some(&mut failing),
        )
        .unwrap();
    assert_eq!(host_err["state"], json!("warns"));
    assert_eq!(host_err["parts"][0]["text"], json!("nope"));

    // Exceeding 64 host asks fails and stops the daemon.
    let mut count = 0usize;
    let mut counter = |_: &str, _: Value| -> Result<Value> {
        count += 1;
        Ok(json!(count))
    };
    let capped = pool
        .call_with(
            &sb.state,
            &plugin,
            Cmd::Files(0),
            RpcCall {
                alone: true,
                ..RpcCall::new("files/run", params("spam"), CALL_TIMEOUT, &cancel)
            },
            Some(&mut counter),
        )
        .unwrap_err()
        .to_string();
    assert_eq!(count, MAX_ASKS);
    assert!(capped.contains("64"), "{capped}");

    // Cancel in the middle stops both sides.
    let (pid_tx, pid_rx) = sync_mpsc::channel::<u32>();
    let run_cancel = Cancel::default();
    let result = thread::scope(|s| {
        let h = s.spawn(|| {
            let mut on_host = |method: &str, p: Value| -> Result<Value> {
                if method == "host/started"
                    && let Some(pid) = p["pid"].as_u64()
                {
                    let _ = pid_tx.send(pid as u32);
                }
                Ok(json!({ "ok": true }))
            };
            pool.call_with(
                &sb.state,
                &plugin,
                Cmd::Files(0),
                RpcCall {
                    alone: true,
                    ..RpcCall::new("files/run", params("hang"), CALL_TIMEOUT, &run_cancel)
                },
                Some(&mut on_host),
            )
        });
        let pid = pid_rx
            .recv_timeout(crate::testutil::scaled(Duration::from_secs(10)))
            .unwrap();
        run_cancel.store(true, Ordering::SeqCst);
        let res = h.join().unwrap();
        crate::testutil::eventually("cancelled rpc daemon exited", || {
            !crate::testutil::alive(pid)
        });
        res
    });
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
}

fn files_call<'a>(method: &'a str, text: &str, cancel: &'a Cancel) -> RpcCall<'a> {
    RpcCall {
        alone: true,
        ..RpcCall::new(
            method,
            json!({"path": "a.demo", "text": text, "mark": 1}),
            CALL_TIMEOUT,
            cancel,
        )
    }
}

#[test]
fn asks_that_are_many_broken_or_late_do_not_hold_up_a_call() {
    let sb = Sandbox::new();
    let plugin = install_fake_files(&sb, "odd");
    let pool = Pool::default();
    let cancel = Cancel::default();
    let call = |method, text| {
        let mut host = |_: &str, params: Value| Ok(params);
        let call = files_call(method, text, &cancel);
        pool.call_with(&sb.state, &plugin, Cmd::Files(0), call, Some(&mut host))
    };
    assert_eq!(call("files/run", "run flood").unwrap()["title"], "32");
    let broken = call("files/run", "run broken").unwrap();
    assert!(broken["title"].as_str().unwrap().contains("-32600"));

    let started = Instant::now();
    call("files/read", "late").unwrap();
    call("files/read", "").unwrap();
    assert!(started.elapsed() < CALL_TIMEOUT / 2);
}

#[test]
fn a_plugin_that_does_not_read_is_cancelled_and_the_next_call_gets_a_new_one() {
    let sb = Sandbox::new();
    let plugin = install_fake_files(&sb, "deaf");
    let pool = Pool::default();
    let cancel = Cancel::default();
    let call = |text: &str, cancel: &Cancel| {
        let call = files_call("files/read", text, cancel);
        pool.call_with(&sb.state, &plugin, Cmd::Files(0), call, None)
    };
    call("deaf", &cancel).unwrap();
    let daemon = pool
        .daemons
        .lock()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    let huge = "x".repeat(2 << 20);
    let started = Instant::now();
    thread::scope(|s| {
        let stuck = s.spawn(|| call(&huge, &cancel));
        crate::testutil::eventually("the call was sent", || {
            daemon
                .pending
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|p| !p.is_empty())
        });
        let next = s.spawn(|| call("", &Cancel::default()));
        let gone = Cancel::new(true.into());
        assert!(matches!(call("", &gone), Err(Error::Cancelled)));
        cancel.store(true, Ordering::SeqCst);
        assert!(matches!(stuck.join().unwrap(), Err(Error::Cancelled)));
        next.join().unwrap().unwrap();
    });
    assert!(started.elapsed() < CALL_TIMEOUT / 2);
    assert!(!daemon.alive());
    crate::testutil::eventually("its threads ended", || {
        Arc::strong_count(&daemon.outbox) == 1
    });
}

#[test]
fn the_time_the_host_takes_is_not_the_plugins() {
    let sb = Sandbox::new();
    let plugin = install_fake_files(&sb, "slow");
    let pool = Pool::default();
    let cancel = Cancel::default();
    let timeout = crate::testutil::scaled(Duration::from_secs(1));
    let warm = files_call("files/read", "", &cancel);
    pool.call_with(&sb.state, &plugin, Cmd::Files(0), warm, None)
        .unwrap();
    let mut host = |_: &str, _: Value| {
        let asked = Instant::now();
        crate::testutil::eventually("the call's own time passed", || asked.elapsed() > timeout);
        Ok(json!(null))
    };
    let call = RpcCall {
        timeout,
        ..files_call("files/run", "run slow", &cancel)
    };
    pool.call_with(&sb.state, &plugin, Cmd::Files(0), call, Some(&mut host))
        .unwrap();
}

/// Windows moves no folder that a program runs in.
#[test]
fn a_program_of_a_plugin_ends_before_its_folder_moves() {
    let sb = Sandbox::new();
    let plugin = install_fake_tracker(&sb, "moves", "");
    let from = sb.path("src-moves");
    for update in [true, false] {
        let pool = &sb.state.plugin_rpc;
        let answer = pool.call(&sb.state, &plugin, Cmd::Tracker, "tracker/pid", json!({}));
        let pid = answer.unwrap()["pid"].as_u64().unwrap() as u32;
        thread::scope(|s| {
            // Nothing moves while the settings are locked.
            let held = crate::settings::lock(&sb.state).unwrap();
            let moved = s.spawn(|| match update {
                true => plugins::update(&sb.state, &plugin, &from),
                false => plugins::remove(&sb.state, &plugin),
            });
            crate::testutil::eventually("its program ended", || !crate::testutil::alive(pid));
            drop(held);
            moved.join().unwrap().unwrap();
        });
    }
}

#[test]
fn broken_stdin_stops_and_evicts_plugin_and_alive_tracks_process() {
    let sb = Sandbox::new();
    let plugin = install_fake_files(&sb, "broken-stdin");
    let pool = Pool::default();
    let cancel = Cancel::default();
    let call = |text: &str| {
        pool.call_with(
            &sb.state,
            &plugin,
            Cmd::Files(0),
            files_call("files/read", text, &cancel),
            None,
        )
    };

    // "deaf" replies and parks with stdout open so closing stdin alone does not end the child.
    call("deaf").unwrap();
    let daemon = pool
        .daemons
        .lock()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    let pid = daemon.proc.lock().unwrap().pid();
    daemon.outbox.close();
    assert!(daemon.alive());

    assert!(call("").is_err());
    assert!(!daemon.alive());
    assert!(pool.daemons.lock().unwrap().is_empty());
    crate::testutil::eventually("broken rpc daemon stopped", || !crate::testutil::alive(pid));

    // The pool starts a fresh daemon on the next call, and alive() tracks a dead process directly.
    call("").unwrap();
    let fresh = pool
        .daemons
        .lock()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    fresh.proc.lock().unwrap().kill();
    crate::testutil::eventually("killed rpc daemon exited", || {
        !fresh.proc.lock().unwrap().running()
    });
    fresh.dead.store(false, Ordering::SeqCst);
    assert!(!fresh.alive());

    // The same rule holds for MCP servers when stdin fails while stdout stays open.
    let spec = plugins::spec(&sb.state, &plugin, Cmd::Files(0), &plugin.dir).unwrap();
    let stop = Cancel::default();
    let (server, _) =
        plugins::mcp::Server::start_with(&spec, None, vec![], CALL_TIMEOUT, &cancel, &stop)
            .unwrap();
    server
        .request(
            "files/read",
            json!({"path": "a.demo", "text": "deaf", "mark": 1}),
            CALL_TIMEOUT,
            &cancel,
            None,
        )
        .unwrap();
    server.outbox.close();
    assert!(server.alive());
    assert!(
        server
            .request("tools/list", json!({}), CALL_TIMEOUT, &cancel, None)
            .is_err()
    );
    assert!(!server.alive());
}
