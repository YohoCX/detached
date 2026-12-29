use super::*;

fn serve(path: &Path, tabs: Arc<Tabs>, handle: Handler) -> Result<Server> {
    bind(path)?.serve(tabs, handle)
}

#[cfg(unix)]
#[test]
fn control_reports_a_lost_reply_without_sending_again() {
    use std::os::unix::net::UnixListener;
    let dir = crate::testutil::socket_dir();
    let path = dir.path().join("control.sock");
    let req = Ask::Message(ShellMessage {
        from: "sender".into(),
        to: "receiver".into(),
        text: "one".into(),
        generation: None,
    });
    assert!(matches!(
        control(&path, &req),
        Err(ControlError::Unavailable(_))
    ));
    let listener = UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(conn).read_line(&mut line).unwrap();
        serde_json::from_str::<Ask>(&line).unwrap()
    });
    assert!(matches!(
        control(&path, &req),
        Err(ControlError::Unconfirmed(_))
    ));
    assert_eq!(server.join().unwrap(), req);
}

#[test]
fn answers_a_process_in_a_tab_s_session_and_refuses_one_outside() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket(dir.path());
    let tabs = Arc::new(Tabs::default());
    let handle: Handler = Box::new(|tab, ask| Ok(serde_json::json!({ "tab": tab, "ask": ask })));
    let opens = vec![PathBuf::from("/a/b.rs")];
    let _server = serve(&path, tabs.clone(), handle).unwrap();
    let q = Ask::Q("{ schema }".into());
    let refused = ask(&path, &q).unwrap_err().to_string();
    assert_eq!(refused, REFUSED);
    #[cfg(unix)]
    let events = Ask::Events { after: None };
    #[cfg(unix)]
    assert!(
        matches!(control(&path, &events), Err(ControlError::Refused(message)) if message == REFUSED)
    );
    // This process's own session, or on Windows a job it joins.
    #[cfg(unix)]
    let me = unsafe { libc::getsid(0) } as u32;
    #[cfg(windows)]
    let me = std::process::id();
    let shell = Arc::new(os::Session::new(me));
    tabs.add(7, &shell);
    let answer = ask(&path, &q).unwrap();
    #[cfg(unix)]
    assert_eq!(control(&path, &events).unwrap()["tab"], 7);
    assert_eq!(
        answer,
        serde_json::json!({ "tab": 7, "ask": { "q": "{ schema }" } })
    );
    drop(shell);
    assert_eq!(ask(&path, &q).unwrap_err().to_string(), REFUSED);
    let opened = ask(&path, &Ask::Open(opens.clone())).unwrap();
    assert_eq!(opened["tab"], Value::Null);
    assert_eq!(opened["ask"], serde_json::json!({ "open": ["/a/b.rs"] }));
    assert!(open(dir.path(), opens).is_ok());
}

#[cfg(unix)]
#[test]
fn recovery_requires_peer_credentials_and_works_without_a_tab() {
    let uid = unsafe { libc::geteuid() };
    assert_eq!(
        recovery_peer(None).unwrap_err().to_string(),
        RECOVERY_REFUSED
    );
    assert_eq!(
        recovery_peer(Some(uid ^ 1)).unwrap_err().to_string(),
        RECOVERY_REFUSED
    );
    let dir = tempfile::tempdir().unwrap();
    let path = socket(dir.path());
    let _server = serve(
        &path,
        Arc::default(),
        Box::new(|tab, ask| {
            assert_eq!(tab, None);
            Ok(serde_json::to_value(ask)?)
        }),
    )
    .unwrap();
    assert_eq!(
        ask(&path, &Ask::Recovery(Recovery::Devices)).unwrap(),
        serde_json::json!({ "recovery": "devices" })
    );
    for request in [Ask::Q("x".into()), Ask::Env("dev".into())] {
        assert_eq!(ask(&path, &request).unwrap_err().to_string(), REFUSED);
    }
}

#[cfg(unix)]
#[test]
fn install_links_the_cli_into_local_bin_and_keeps_a_file_that_is_not_its_link() {
    let dir = tempfile::tempdir().unwrap();
    let (exe, home) = (dir.path().join("app"), dir.path().join("home"));
    let env = |path: String| Env {
        path,
        git: "git".into(),
        vars: vec![("HOME".into(), home.display().to_string())],
        ..Default::default()
    };
    let install = |path| install_target(&exe, &env(path), None);
    assert!(install("/usr/bin".into()).is_err());
    std::fs::create_dir(&exe).unwrap();
    std::fs::write(exe.join("detached-cli"), "").unwrap();
    let said = install("/usr/bin".into()).unwrap();
    assert!(said.contains("Add that folder"), "{said}");
    let link = home.join(".local/bin/detached-cli");
    assert_eq!(std::fs::read_link(&link).unwrap(), exe.join("detached-cli"));
    let path = format!("/usr/bin:{}", home.join(".local/bin").display());
    assert!(install(path.clone()).unwrap().contains("is on the PATH"));
    let theirs = dir.path().join("theirs");
    std::fs::write(&theirs, "").unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&theirs, &link).unwrap();
    let refused = install(path.clone()).unwrap_err().to_string();
    assert!(refused.contains(&link.display().to_string()), "{refused}");
    assert_eq!(std::fs::read_link(&link).unwrap(), theirs);
    std::fs::remove_file(&theirs).unwrap();
    install(path.clone()).unwrap();
    assert_eq!(std::fs::read_link(&link).unwrap(), exe.join("detached-cli"));
    std::fs::remove_file(&link).unwrap();
    std::fs::write(&link, "a script").unwrap();
    assert!(install(path).is_err());
    assert_eq!(std::fs::read_to_string(&link).unwrap(), "a script");
}

#[cfg(target_os = "linux")]
#[test]
fn installing_from_an_appimage_replaces_the_mount_link() {
    let dir = tempfile::tempdir().unwrap();
    let mount = dir.path().join("mount");
    let image = dir.path().join("Detached.AppImage");
    std::fs::create_dir(&mount).unwrap();
    std::fs::write(mount.join("detached-cli"), "").unwrap();
    std::fs::write(&image, "").unwrap();
    let env = Env {
        vars: vec![("HOME".into(), dir.path().display().to_string())],
        ..Default::default()
    };
    install_target(&mount, &env, None).unwrap();
    install_target(&mount, &env, Some(&image)).unwrap();
    std::fs::remove_dir_all(mount).unwrap();
    let link = dir.path().join(".local/bin/detached-cli");
    assert_eq!(std::fs::read_link(&link).unwrap(), image);
    assert!(link.is_file());
}

#[test]
fn a_second_server_is_refused_and_the_first_removes_its_socket() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket(dir.path());
    let null = || -> Handler { Box::new(|_, _| Ok(Value::Null)) };
    let first = serve(&path, Default::default(), null()).unwrap();
    assert!(serve(&path, Default::default(), null()).is_err());
    let q = Ask::Q("x".into());
    assert_eq!(ask(&path, &q).unwrap_err().to_string(), REFUSED);
    drop(first);
    #[cfg(unix)]
    assert!(!path.exists());
}

#[cfg(unix)]
#[test]
fn a_data_dir_too_long_for_a_socket_listens_in_tmp() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("d".repeat(100));
    let path = socket(&data);
    assert!(path.to_str().unwrap().starts_with("/tmp/detached-") && path.as_os_str().len() < 104);
    assert_ne!(path, socket(dir.path().join("e".repeat(100)).as_path()));
    let handle: Handler = Box::new(|_, _| Ok(Value::Null));
    let server = serve(&socket(&data), Default::default(), handle).unwrap();
    let q = Ask::Q("x".into());
    assert_eq!(ask(&path, &q).unwrap_err().to_string(), REFUSED);
    drop(server);
    assert!(!path.exists());
}

#[test]
fn a_path_keeps_its_entries_unexpanded_and_gets_the_folder_once() {
    let apps = r"%USERPROFILE%\AppData\Local\Microsoft\WindowsApps";
    let dir = r"C:\Program Files\Detached";
    let added = path_with(Some((&format!("{apps};"), true)), dir);
    assert_eq!(added, Some((format!("{apps};{dir}"), true)));
    let (path, _) = added.unwrap();
    assert_eq!(path_with(Some((&path, true)), dir), None);
    let other_case = format!("{apps};{}\\", dir.to_uppercase());
    assert_eq!(path_with(Some((&other_case, true)), dir), None);
    assert_eq!(
        path_with(Some(("C:\\bin", false)), dir),
        Some((format!("C:\\bin;{dir}"), false))
    );
    assert_eq!(path_with(None, dir), Some((dir.into(), true)));
    assert_eq!(path_with(Some(("", false)), dir), Some((dir.into(), false)));
}

#[test]
fn path_entries_match_case_and_trailing_backslashes_only_on_windows() {
    let dir = r"C:\Program Files\Detached";
    assert!(same_entry(dir, &format!("{}\\", dir.to_uppercase())));
    assert!(same_entry(dir, &dir.to_lowercase()));
    assert!(!same_entry(dir, r"C:\Program Files\Other"));

    #[cfg(windows)]
    {
        let path = format!("C:\\bin;{dir}\\");
        assert!(on_path(&path.to_uppercase(), Path::new(dir)));
        assert!(on_path(&dir.to_lowercase(), Path::new(dir)));
        assert!(!on_path(r"C:\bin;C:\Program Files\Other", Path::new(dir)));
    }
    #[cfg(unix)]
    {
        assert!(on_path(
            "/usr/bin:/Users/me/.local/bin",
            Path::new("/Users/me/.local/bin")
        ));
        assert!(!on_path(
            "/usr/bin:/USERS/ME/.LOCAL/BIN",
            Path::new("/Users/me/.local/bin")
        ));
    }
}

#[cfg(unix)]
#[test]
fn the_socket_is_the_owner_s_alone() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = socket(dir.path());
    let _server = serve(&path, Default::default(), Box::new(|_, _| Ok(Value::Null))).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(path.parent().unwrap()), 0o700);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&path.with_extension("lock")), 0o600);
}

#[test]
fn show_is_answered_outside_a_tab_and_carries_the_display_env() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket(dir.path());
    let handle: Handler = Box::new(|tab, ask| Ok(serde_json::json!({ "tab": tab, "ask": ask })));
    let _server = serve(&path, Arc::default(), handle).unwrap();
    let env = DisplayEnv {
        wayland_display: Some("wayland-0".into()),
        x11_display: Some(":0".into()),
        xdg_runtime_dir: Some("/run/user/1000".into()),
        activation_token: Some("tok-1".into()),
        session_id: Some(2),
        version: Some("0.12.0".into()),
    };
    let reply = ask(&path, &Ask::Show(env.clone())).unwrap();
    assert_eq!(reply["tab"], Value::Null);
    let roundtrip: Ask = serde_json::from_value(reply["ask"].clone()).unwrap();
    assert_eq!(roundtrip, Ask::Show(env.clone()));
    assert!(show(dir.path(), env).is_ok());
    assert_eq!(
        serde_json::to_value(Ask::Show(DisplayEnv::default())).unwrap(),
        serde_json::json!({ "show": {} })
    );
}

#[test]
fn bind_takes_ownership_atomically_and_serves_waiting_clients() {
    use std::sync::Barrier;
    let dir = tempfile::tempdir().unwrap();
    let path = socket(dir.path());
    let n = 6;
    let barrier = Arc::new(Barrier::new(n));
    let threads: Vec<_> = (0..n)
        .map(|_| {
            let (b, p) = (barrier.clone(), path.clone());
            std::thread::spawn(move || {
                b.wait();
                bind(&p)
            })
        })
        .collect();
    let (mut won, mut lost) = (vec![], vec![]);
    for t in threads {
        match t.join().unwrap() {
            Ok(bound) => won.push(bound),
            Err(e) => lost.push(e),
        }
    }
    assert_eq!(won.len(), 1);
    assert_eq!(lost.len(), n - 1);
    assert!(lost.iter().all(is_in_use), "{lost:?}");

    let bound = won.pop().unwrap();
    assert!(bind(&path).err().is_some_and(|e| is_in_use(&e)));
    let env = DisplayEnv {
        wayland_display: Some("wayland-1".into()),
        ..DisplayEnv::default()
    };
    let (data, sent) = (dir.path().to_path_buf(), env.clone());
    let client = std::thread::spawn(move || show(&data, sent));
    let seen = Arc::new(Mutex::new(None));
    let capture = seen.clone();
    let server = bound
        .serve(
            Arc::default(),
            Box::new(move |_, ask| {
                *capture.lock().unwrap() = Some(ask);
                Ok(Value::Null)
            }),
        )
        .unwrap();
    client.join().unwrap().unwrap();
    assert_eq!(seen.lock().unwrap().take(), Some(Ask::Show(env)));
    let dev_dir = dir.path().join("my-plugin");
    let got = ask(&path, &Ask::PluginDev(dev_dir.clone())).unwrap();
    assert_eq!(got, Value::Null);
    assert_eq!(seen.lock().unwrap().take(), Some(Ask::PluginDev(dev_dir)));
    drop(server);

    let bound = rebind(&path);
    drop(bound);
    #[cfg(unix)]
    assert!(!path.exists());
    let _again = rebind(&path);
}

/// A process another test forks inherits the lock until its exec closes it.
fn rebind(path: &Path) -> Bound {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match bind(path) {
            Err(e) if is_in_use(&e) && std::time::Instant::now() < deadline => {
                std::thread::yield_now()
            }
            bound => return bound.unwrap(),
        }
    }
}

#[cfg(unix)]
#[test]
fn control_error_formats_each_variant() {
    assert_eq!(
        ControlError::Unavailable(io::Error::other("gone")).to_string(),
        "gone"
    );
    assert_eq!(
        ControlError::Temporary(io::Error::other("busy")).to_string(),
        "busy"
    );
    assert_eq!(ControlError::Refused("no".into()).to_string(), "no");
    assert_eq!(
        ControlError::Unconfirmed("eof".into()).to_string(),
        "The owner did not confirm the request: eof"
    );
}

#[test]
fn ask_timeout_is_bounded_and_longer_only_for_interactive_env() {
    assert_eq!(ask_timeout(&Ask::Show(DisplayEnv::default())), ASK_TIMEOUT);
    assert_eq!(ask_timeout(&Ask::Q("x".into())), ASK_TIMEOUT);
    assert_eq!(ask_timeout(&Ask::Open(vec![])), ASK_TIMEOUT);
    assert_eq!(
        ask_timeout(&Ask::PluginDev(PathBuf::from("p"))),
        ASK_TIMEOUT
    );
    assert!(ask_timeout(&Ask::Env("dev".into())) > ASK_TIMEOUT);
}

#[cfg(unix)]
#[test]
fn ask_times_out_on_a_silent_server_and_caps_oversized_replies() {
    use std::os::unix::net::UnixListener;

    let dir = crate::testutil::socket_dir();
    let path = dir.path().join("ask.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let (release, wait_release) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let (_silent, _) = listener.accept().unwrap();
        let _ = wait_release.recv();
        drop(_silent);

        let (mut huge, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&huge).read_line(&mut line).unwrap();
        let mut payload = vec![b'a'; (MAX_FRAME as usize) + 64];
        payload.push(b'\n');
        let _ = huge.write_all(&payload);
    });

    let req = Ask::Show(DisplayEnv::default());
    let short = Duration::from_millis(100);
    let err = ask_with(&path, &req, short, short).unwrap_err();
    assert!(
        matches!(&err, Error::Io(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)),
        "{err:?}"
    );
    drop(release);

    let err = ask_with(&path, &req, ASK_TIMEOUT, ASK_TIMEOUT)
        .unwrap_err()
        .to_string();
    assert!(err.contains("Incomplete owner reply"), "{err}");
    server.join().unwrap();
}

#[cfg(unix)]
#[test]
fn server_times_out_silent_clients_and_caps_concurrent_connections() {
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc;

    let dir = crate::testutil::socket_dir();
    let path = dir.path().join("capped.sock");
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let timeout = Duration::from_millis(150);
    let _server = bind(&path)
        .unwrap()
        .serve_with(
            Arc::default(),
            Box::new(move |_, _| {
                let _ = entered_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
                Ok(Value::Null)
            }),
            2,
            timeout,
        )
        .unwrap();

    let req = Ask::Show(DisplayEnv::default());
    let limit = crate::testutil::scaled(Duration::from_secs(2));
    let (p1, p2, r1, r2) = (path.clone(), path.clone(), req.clone(), req.clone());
    let c1 = std::thread::spawn(move || ask_with(&p1, &r1, limit, limit));
    let c2 = std::thread::spawn(move || ask_with(&p2, &r2, limit, limit));
    entered_rx.recv_timeout(limit).unwrap();
    entered_rx.recv_timeout(limit).unwrap();

    // Third connection exceeds max_conns = 2 and is dropped immediately instead of blocking.
    assert!(ask_with(&path, &req, limit, limit).is_err());

    drop(release_tx);
    assert_eq!(c1.join().unwrap().unwrap(), Value::Null);
    assert_eq!(c2.join().unwrap().unwrap(), Value::Null);

    // Silent peer that never sends a line is closed by the server's read timeout and frees its slot.
    let path2 = dir.path().join("silent.sock");
    let _server2 = bind(&path2)
        .unwrap()
        .serve_with(Arc::default(), Box::new(|_, _| Ok(Value::Null)), 1, timeout)
        .unwrap();
    let mut silent = UnixStream::connect(&path2).unwrap();
    silent.set_read_timeout(Some(limit)).unwrap();
    let mut buf = [0u8; 1];
    assert_eq!(silent.read(&mut buf).unwrap(), 0);
    crate::testutil::eventually("timed-out slot freed", || {
        ask_with(&path2, &req, limit, limit).is_ok()
    });
}
