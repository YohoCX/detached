use super::*;
use crate::git::testutil::Sandbox;
use std::path::PathBuf;
use std::sync::Mutex;

/// A clone with remote `slow` whose ssh never answers; the ssh stand-in records its group.
#[cfg(unix)]
fn silent_remote(sb: &Sandbox) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let work = sb.clone_pair("work");
    let pgid = sb.path("pgid");
    let ssh = sb.path("silent-ssh");
    let script = format!(
        // Renamed into place: the test acts as soon as the file exists.
        "#!/bin/sh\nps -o pgid= -p $$ > '{0}.tmp' && mv '{0}.tmp' '{0}'\nexec sleep 60\n",
        pgid.display()
    );
    std::fs::write(&ssh, script).unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    sb.git(
        &work,
        &["config", "core.sshCommand", &format!("'{}'", ssh.display())],
    );
    sb.git(&work, &["config", "ssh.variant", "simple"]);
    sb.git(
        &work,
        &["remote", "add", "slow", "ssh://example.invalid/x.git"],
    );
    (work, pgid)
}

#[cfg(unix)]
fn group_gone(pgid: &Path) -> bool {
    let pg: i32 = std::fs::read_to_string(pgid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if unsafe { libc::killpg(pg, 0) } != 0 {
            return true;
        }
        thread::sleep(TICK);
    }
    false
}

fn lock_files(dir: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            found.extend(lock_files(&e.path()));
        } else if e.path().extension().is_some_and(|x| x == "lock") {
            found.push(e.path());
        }
    }
    found
}

#[test]
#[cfg(unix)]
fn cancel_stops_the_whole_group_and_leaves_no_lock() {
    let sb = Sandbox::new();
    let (work, pgid) = silent_remote(&sb);
    let cancel = Cancel::default();
    let (c, p) = (cancel.clone(), pgid.clone());
    thread::spawn(move || {
        crate::testutil::eventually("the fetch runs", || p.exists());
        c.store(true, Ordering::SeqCst);
    });
    let opts = Opts {
        cancel: Some(&cancel),
        ..Default::default()
    };
    let r = run(
        &sb.state.env(),
        &work,
        &["fetch", "slow"],
        Kind::Network,
        opts,
    );
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    assert!(group_gone(&pgid));
    assert_eq!(lock_files(&work.join(".git")), Vec::<PathBuf>::new());
}

#[test]
#[cfg(unix)]
fn silent_server_is_stopped_after_the_silence_limit() {
    let sb = Sandbox::new();
    let (work, pgid) = silent_remote(&sb);
    let start = Instant::now();
    let opts = Opts {
        silence: Some(Duration::from_secs(2)),
        ..Default::default()
    };
    let r = run(
        &sb.state.env(),
        &work,
        &["fetch", "slow"],
        Kind::Network,
        opts,
    );
    assert!(
        matches!(&r, Err(Error::Other(e)) if e.contains("no response")),
        "{r:?}"
    );
    assert!(start.elapsed() < crate::testutil::scaled(Duration::from_secs(8)));
    assert!(group_gone(&pgid));
}

#[cfg(windows)]
fn silent_remote_win(sb: &Sandbox) -> (PathBuf, PathBuf) {
    let work = sb.clone_pair("work");
    let pid = sb.path("ssh.pid");
    let script = sb.path("silent-ssh.ps1");
    std::fs::write(
        &script,
        format!(
            "$PID | Set-Content -LiteralPath '{0}.tmp'\r\n\
             Move-Item -LiteralPath '{0}.tmp' -Destination '{0}'\r\n\
             Start-Sleep -Seconds 60\r\n",
            pid.display()
        ),
    )
    .unwrap();
    let cmd = format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -File '{}'",
        crate::testutil::sh_path(&script)
    );
    sb.git(&work, &["config", "core.sshCommand", &cmd]);
    sb.git(&work, &["config", "ssh.variant", "simple"]);
    sb.git(
        &work,
        &["remote", "add", "slow", "ssh://example.invalid/x.git"],
    );
    (work, pid)
}

#[cfg(windows)]
#[test]
fn cancel_stops_the_fetch_tree_and_leaves_no_lock() {
    let sb = Sandbox::new();
    let (work, pid_file) = silent_remote_win(&sb);
    let cancel = Cancel::default();
    let (c, p) = (cancel.clone(), pid_file.clone());
    let trigger = thread::spawn(move || {
        crate::testutil::eventually("pid file written", || p.exists());
        c.store(true, Ordering::SeqCst);
    });
    let opts = Opts {
        cancel: Some(&cancel),
        ..Default::default()
    };
    let r = run(
        &sb.state.env(),
        &work,
        &["fetch", "slow"],
        Kind::Network,
        opts,
    );
    trigger.join().unwrap();
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    let pid: u32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    crate::testutil::eventually("ssh process stopped", || !crate::testutil::alive(pid));
    assert_eq!(lock_files(&work.join(".git")), Vec::<PathBuf>::new());
}

#[cfg(windows)]
#[test]
fn silent_server_is_stopped_after_the_silence_limit_on_windows() {
    let sb = Sandbox::new();
    let (work, pid_file) = silent_remote_win(&sb);
    let start = Instant::now();
    let opts = Opts {
        silence: Some(crate::testutil::scaled(Duration::from_secs(2))),
        ..Default::default()
    };
    let r = run(
        &sb.state.env(),
        &work,
        &["fetch", "slow"],
        Kind::Network,
        opts,
    );
    assert!(
        matches!(&r, Err(Error::Other(e)) if e.contains("no response")),
        "{r:?}"
    );
    assert!(start.elapsed() < crate::testutil::scaled(Duration::from_secs(10)));
    let pid: u32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    crate::testutil::eventually("ssh process stopped", || !crate::testutil::alive(pid));
}

#[test]
#[cfg(unix)]
fn a_stalled_write_is_terminated_gracefully_and_reports_uncertainty() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let env = sb.state.env();
    let before = out(&env, &work, &["rev-parse", "HEAD"], Kind::Read).unwrap();
    std::fs::write(work.join("edit"), "edited").unwrap();
    sb.git(&work, &["add", "edit"]);
    sb.hook(
        &work,
        "pre-commit",
        "trap 'echo stopped > hook-stopped; exit 1' TERM\necho ready >&2\nwhile :; do sleep 30; done",
    );
    let lines = Mutex::new(Vec::<String>::new());
    let progress = |l: &str| lines.lock().unwrap().push(l.to_string());
    let start = Instant::now();
    let opts = Opts {
        progress: Some(&progress),
        write_limit: Some(crate::testutil::scaled(Duration::from_secs(2))),
        ..Default::default()
    };
    let result = run(
        &env,
        &work,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "test",
        ],
        Kind::Write,
        opts,
    );
    assert!(
        matches!(&result, Err(Error::Other(e)) if e.contains("timed out") && e.contains("outcome is uncertain")),
        "{result:?}"
    );
    assert!(start.elapsed() < crate::testutil::scaled(Duration::from_secs(10)));
    assert!(lines.into_inner().unwrap().iter().any(|l| l == "stopping"));
    assert!(work.join("hook-stopped").is_file());
    assert_eq!(
        out(&env, &work, &["rev-parse", "HEAD"], Kind::Read).unwrap(),
        before
    );
    assert!(lock_files(&work.join(".git")).is_empty());
}

#[test]
fn write_stop_decision_is_polite_only_and_never_force_kills() {
    assert_eq!(stop_action(Kind::Write), StopAction::PoliteWait);
    assert_eq!(stop_action(Kind::Network), StopAction::GracefulThenForce);
    assert_eq!(stop_action(Kind::Read), StopAction::ForceKill);
    assert_eq!(write_stop_reason(false, false, false), None);
    assert_eq!(write_stop_reason(true, false, false), Some("was cancelled"));
    assert_eq!(write_stop_reason(false, true, false), Some("was cancelled"));
    assert_eq!(write_stop_reason(false, false, true), Some("timed out"));
    assert_eq!(write_stop_reason(true, false, true), Some("was cancelled"));
}

#[cfg(windows)]
#[test]
fn a_write_stuck_in_a_hook_is_ended_after_it_was_cancelled() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    std::fs::write(work.join("edit"), "edited").unwrap();
    sb.git(&work, &["add", "edit"]);
    sb.hook(&work, "pre-commit", "while :; do sleep 1; done");
    let cancel = Cancel::new(true.into());
    let opts = Opts {
        cancel: Some(&cancel),
        ..Opts::default()
    };
    let args = ["commit", "-qm", "x"];
    let error = run(&sb.state.env(), &work, &args, Kind::Write, opts).unwrap_err();
    assert!(error.to_string().contains("index.lock"), "{error}");
}

#[test]
#[cfg(unix)]
fn a_cancelled_write_reports_stopping_and_releases_the_repo_lock_on_exit() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let env = sb.state.env();
    std::fs::write(work.join("edit"), "edited").unwrap();
    sb.git(&work, &["add", "edit"]);
    sb.hook(
        &work,
        "pre-commit",
        "trap 'echo stopped > hook-stopped; exit 1' TERM\necho ready >&2\nwhile :; do sleep 30; done",
    );
    let cancel = Cancel::default();
    let lines = Mutex::new(Vec::<String>::new());
    let progress = |l: &str| {
        lines.lock().unwrap().push(l.to_string());
        if l == "ready" {
            cancel.store(true, Ordering::SeqCst);
        } else if l == "stopping" {
            assert!(sb.state.locks.get(&work).try_lock().is_err());
        }
    };
    let opts = Opts {
        cancel: Some(&cancel),
        progress: Some(&progress),
        ..Default::default()
    };
    let result = crate::git::locked(&sb.state, &work, || {
        run(
            &env,
            &work,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "test",
            ],
            Kind::Write,
            opts,
        )
    });
    assert!(
        matches!(&result, Err(Error::Other(e)) if e.contains("was cancelled") && e.contains("outcome is uncertain")),
        "{result:?}"
    );
    assert!(lines.into_inner().unwrap().iter().any(|l| l == "stopping"));
    assert!(work.join("hook-stopped").is_file());
    assert!(sb.state.locks.get(&work).try_lock().is_ok());
    assert!(lock_files(&work.join(".git")).is_empty());
}

#[test]
fn network_calls_stream_progress_lines() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let other = sb.clone_pair("other");
    sb.commit(&other, "g", "1\n", "remote");
    sb.git(&other, &["push", "-q"]);
    let lines = Mutex::new(Vec::<String>::new());
    let progress = |l: &str| lines.lock().unwrap().push(l.to_string());
    let opts = Opts {
        progress: Some(&progress),
        ..Default::default()
    };
    let args = ["fetch", "origin"];
    run(&sb.state.env(), &work, &args, Kind::Network, opts)
        .unwrap()
        .ok()
        .unwrap();
    let lines = lines.into_inner().unwrap();
    assert!(lines.iter().any(|l| l.contains("objects")), "{lines:?}");
}

#[test]
fn a_worktree_that_another_git_is_just_making_is_waited_for() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    sb.git(&work, &["worktree", "add", "-q", "../tree"]);
    let made = work.join(".git/worktrees/tree/commondir");
    let whole = std::fs::read(&made).unwrap();
    std::fs::write(&made, "").unwrap();
    // The other git writes it once this one has died of it.
    let write = |_: &str| std::fs::write(&made, &whole).unwrap();
    let opts = Opts {
        progress: Some(&write),
        ..Opts::default()
    };
    let env = sb.state.env();
    let done = run(&env, &work, &["worktree", "list"], Kind::Read, opts).unwrap();
    assert!(done.text().contains("[tree]"), "{}", done.stderr);
}

#[test]
fn max_stdout_stops_git_without_reading_a_big_blob() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let env = sb.state.env();
    std::fs::write(work.join("big"), vec![b'a'; 2 * 1024 * 1024]).unwrap();
    sb.git(&work, &["add", "big"]);
    sb.git(&work, &["commit", "-qm", "big"]);

    let err = run(
        &env,
        &work,
        &["cat-file", "blob", "HEAD:big"],
        Kind::Read,
        Opts {
            max_stdout: Some(16 * 1024),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(
        matches!(err, Error::OutputLimit { limit: 16384 }),
        "{err:?}"
    );

    let exact = run(
        &env,
        &work,
        &["cat-file", "blob", "HEAD:f"],
        Kind::Read,
        Opts {
            max_stdout: Some(8),
            ..Default::default()
        },
    )
    .unwrap()
    .ok()
    .unwrap();
    assert_eq!(exact.stdout, b"initial\n");

    let over = run(
        &env,
        &work,
        &["cat-file", "blob", "HEAD:f"],
        Kind::Read,
        Opts {
            max_stdout: Some(7),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(matches!(over, Error::OutputLimit { limit: 7 }), "{over:?}");
}

#[test]
#[cfg(unix)]
fn read_timeout_is_in_plain_words_and_unlimited_read_can_be_cancelled() {
    use std::os::unix::fs::PermissionsExt;

    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let started = sb.path("started");
    let slow_git = sb.path("slow-git");
    let script = format!("#!/bin/sh\n: > '{}'\nexec sleep 60\n", started.display());
    std::fs::write(&slow_git, script).unwrap();
    std::fs::set_permissions(&slow_git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut env = sb.state.env();
    env.git = slow_git;

    let err = run(
        &env,
        &work,
        &["log", "--date-order", "--format=%H"],
        Kind::Read,
        Opts {
            read_limit: Some(Duration::from_millis(200)),
            ..Default::default()
        },
    )
    .unwrap_err();
    let text = err.to_string();
    assert_eq!(text, "Git did not finish in time");
    assert!(!text.contains("--format") && !text.contains("git log"));

    let _ = std::fs::remove_file(&started);
    let cancel = Cancel::default();
    let (c, s) = (cancel.clone(), started.clone());
    let stopper = thread::spawn(move || {
        crate::testutil::eventually("slow read runs", || s.exists());
        c.store(true, Ordering::SeqCst);
    });
    let err = run(
        &env,
        &work,
        &["log"],
        Kind::Read,
        Opts {
            cancel: Some(&cancel),
            read_limit: Some(Duration::MAX),
            ..Default::default()
        },
    )
    .unwrap_err();
    stopper.join().unwrap();
    assert!(matches!(err, Error::Cancelled), "{err:?}");
}

#[test]
#[cfg(unix)]
fn network_git_runs_in_its_own_detached_session() {
    use std::os::unix::fs::PermissionsExt;

    const OUT: &str = "DETACHED_TEST_GIT_SESSION";
    if let Some(out) = std::env::var_os(OUT) {
        // SAFETY: POSIX process identity queries with no pointers.
        let (pid, pgid, sid) = unsafe { (libc::getpid(), libc::getpgrp(), libc::getsid(0)) };
        let tty = std::fs::File::open("/dev/tty").is_ok();
        std::fs::write(out, format!("{pid} {pgid} {sid} {tty}")).unwrap();
        return;
    }

    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let exe = std::env::current_exe().unwrap();
    let test = std::thread::current()
        .name()
        .filter(|n| *n != "main")
        .unwrap_or("git::runner::tests::network_git_runs_in_its_own_detached_session")
        .to_owned();
    let probe = sb.path("probe-git");
    let script = format!("#!/bin/sh\nexec '{}' --exact '{}'\n", exe.display(), test);
    std::fs::write(&probe, script).unwrap();
    std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).unwrap();

    // SAFETY: POSIX process identity query with no pointers.
    let parent_sid = unsafe { libc::getsid(0) };
    let ask = |kind| {
        let out = sb.path(&format!("session-{kind:?}"));
        let mut env = sb.state.env();
        env.git = probe.clone();
        env.vars.push((OUT.into(), out.display().to_string()));
        run(&env, &work, &["fetch", "origin"], kind, Opts::default())
            .unwrap()
            .ok()
            .unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        let mut parts = text.split_whitespace();
        let pid: i32 = parts.next().unwrap().parse().unwrap();
        let pgid: i32 = parts.next().unwrap().parse().unwrap();
        let sid: i32 = parts.next().unwrap().parse().unwrap();
        let tty: bool = parts.next().unwrap().parse().unwrap();
        (pid, pgid, sid, tty)
    };

    let (net_pid, net_pgid, net_sid, net_tty) = ask(Kind::Network);
    assert_eq!(net_pgid, net_pid);
    assert_eq!(net_sid, net_pid);
    assert_ne!(net_sid, parent_sid);
    assert!(!net_tty, "network git must not keep a controlling terminal");

    let (read_pid, read_pgid, read_sid, _) = ask(Kind::Read);
    assert_eq!(read_pgid, read_pid);
    assert_eq!(read_sid, parent_sid);
}
