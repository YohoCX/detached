use std::os::fd::AsRawFd;

use super::*;

/// Frozen representation of an older broker before optional `size` and `host` fields existed.
#[derive(Deserialize, Serialize)]
enum OlderRequest {
    Attach {
        offset: u64,
        snapshot_version: Option<String>,
        controls: bool,
    },
    Input(Vec<u8>),
    Palette(Vec<u8>),
    Watch,
    Close,
}

#[derive(Deserialize, Serialize)]
enum OlderEvent {
    Changed {
        offset: u64,
        change: super::super::Change,
    },
    Ready {
        next: u64,
    },
    Exited,
    InputRefused(String),
    Leader(bool),
    Snapshot {
        next: u64,
        size: super::super::Size,
        bytes: Vec<u8>,
    },
}

#[test]
fn broker_wire_format_stays_compatible_with_older_brokers() {
    let size = super::super::Size {
        cols: 120,
        rows: 40,
        pixel_width: 960,
        pixel_height: 640,
    };
    // A newer app attaching with `size` is still accepted by an older broker.
    let newer_attach = serde_json::to_vec(&Request::Attach {
        offset: 12,
        snapshot_version: Some("1.0.2".into()),
        controls: true,
        size: Some(size),
        from_kept: false,
    })
    .unwrap();
    let seen_by_old: OlderRequest = serde_json::from_slice(&newer_attach).unwrap();
    assert!(matches!(
        seen_by_old,
        OlderRequest::Attach {
            offset: 12,
            snapshot_version: Some(ref v),
            controls: true
        } if v == "1.0.2"
    ));

    // Older app requests (all variants, without `size`) decode into the newer broker's `Request`.
    for (old, check) in [
        (
            OlderRequest::Attach {
                offset: 0,
                snapshot_version: None,
                controls: true,
            },
            (|r: &Request| {
                matches!(
                    r,
                    Request::Attach {
                        offset: 0,
                        snapshot_version: None,
                        controls: true,
                        size: None,
                        from_kept: false,
                    }
                )
            }) as fn(&Request) -> bool,
        ),
        (
            OlderRequest::Input(b"hi".to_vec()),
            |r| matches!(r, Request::Input(b) if b == b"hi"),
        ),
        (
            OlderRequest::Palette(vec![1, 2]),
            |r| matches!(r, Request::Palette(b) if *b == [1, 2]),
        ),
        (OlderRequest::Watch, |r| matches!(r, Request::Watch)),
        (OlderRequest::Close, |r| matches!(r, Request::Close)),
    ] {
        let bytes = serde_json::to_vec(&old).unwrap();
        let decoded: Request = serde_json::from_slice(&bytes).unwrap();
        assert!(check(&decoded));
    }

    // Older broker events (all variants, `Ready` without `host`) decode into newer `Event`.
    for (old, check) in [
        (
            OlderEvent::Changed {
                offset: 0,
                change: super::super::Change::Output(b"x".to_vec()),
            },
            (|e: &super::super::Event| {
                matches!(
                    e,
                    super::super::Event::Changed {
                        offset: 0,
                        change: super::super::Change::Output(b)
                    } if b == b"x"
                )
            }) as fn(&super::super::Event) -> bool,
        ),
        (OlderEvent::Ready { next: 5 }, |e| {
            matches!(
                e,
                super::super::Event::Ready {
                    next: 5,
                    host: None
                }
            )
        }),
        (OlderEvent::Exited, |e| {
            matches!(e, super::super::Event::Exited)
        }),
        (
            OlderEvent::InputRefused("full".into()),
            |e| matches!(e, super::super::Event::InputRefused(s) if s == "full"),
        ),
        (OlderEvent::Leader(true), |e| {
            matches!(e, super::super::Event::Leader(true))
        }),
        (
            OlderEvent::Snapshot {
                next: 9,
                size,
                bytes: vec![3, 4],
            },
            |e| {
                matches!(
                    e,
                    super::super::Event::Snapshot {
                        next: 9,
                        bytes,
                        ..
                    } if *bytes == [3, 4]
                )
            },
        ),
    ] {
        let bytes = serde_json::to_vec(&old).unwrap();
        let decoded: super::super::Event = serde_json::from_slice(&bytes).unwrap();
        assert!(check(&decoded));
    }

    // Newer `Ready` with `host` is still accepted by an older client/broker decoder.
    let newer_ready = serde_json::to_vec(&super::super::Event::Ready {
        next: 5,
        host: Some("dev-box".into()),
    })
    .unwrap();
    let old_ready: OlderEvent = serde_json::from_slice(&newer_ready).unwrap();
    assert!(matches!(old_ready, OlderEvent::Ready { next: 5 }));

    // Frozen `Launch`, `Metadata`, and control requests round-trip cleanly.
    let old_launch = br#"{"workspace":"w","cwd":"/tmp","argv":[],"env":[],"controlling_tty":true}"#;
    let launch: Launch = serde_json::from_slice(old_launch).unwrap();
    assert_eq!(launch.place.workspace, "w");
    assert!(launch.palette.is_empty());

    let meta_json = br#"{"workspace":"w","cwd":"/tmp","pid":42}"#;
    let meta: Metadata = serde_json::from_slice(meta_json).unwrap();
    assert_eq!(meta.pid, 42);
    assert_eq!(meta.broker_pid, None);

    let meta_with_broker = br#"{"workspace":"w","cwd":"/tmp","pid":42,"broker_pid":99}"#;
    let meta: Metadata = serde_json::from_slice(meta_with_broker).unwrap();
    assert_eq!(meta.broker_pid, Some(99));

    assert_eq!(
        serde_json::to_string(&Request::Watch).unwrap(),
        r#""Watch""#
    );
    assert_eq!(
        serde_json::to_string(&Request::Close).unwrap(),
        r#""Close""#
    );
}

#[test]
fn broker_socket_path_fits_within_unix_limit() {
    let mac_tmp = Path::new("/var/folders/k7/8s2v1m9x4p0q3w6z8c5n2b7r0000gn/T/");
    let typical = user_runtime_dir_for(Some(mac_tmp), 501);
    assert_eq!(typical, mac_tmp.join("dt-501"));
    assert!(runtime_fits(&typical));
    assert!(socket_path_len(&typical.join("dt-pty-0123456789abcdef")) <= MAX_SOCKET_PATH);

    let large_uid = user_runtime_dir_for(Some(mac_tmp), u32::MAX);
    assert_eq!(large_uid, PathBuf::from(format!("/tmp/dt-{}", u32::MAX)));
    assert!(runtime_fits(&large_uid));

    let long_tmp = PathBuf::from(format!("/var/folders/{}/T", "a".repeat(60)));
    let fallback = user_runtime_dir_for(Some(&long_tmp), 501);
    assert_eq!(fallback, PathBuf::from("/tmp/dt-501"));
    assert!(runtime_fits(&fallback));

    assert_eq!(
        user_runtime_dir_for(None, 501),
        PathBuf::from("/tmp/dt-501")
    );
    assert_eq!(
        user_runtime_dir_for(Some(Path::new("relative/tmp")), 501),
        PathBuf::from("/tmp/dt-501")
    );

    let base = tempfile::Builder::new()
        .prefix("dt-len-")
        .tempdir_in("/tmp")
        .unwrap();
    let too_long = base.path().join("x".repeat(70));
    fs::create_dir(&too_long).unwrap();
    let err = Broker::new(
        &too_long,
        Path::new("/cfg"),
        PathBuf::from("/bin/true"),
        false,
    )
    .err()
    .expect("overlong runtime directory must fail");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn runtime_dir_validates_xdg_and_falls_back_to_private_dir() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let uid = detached_core::os::euid();
    let base = tempfile::Builder::new()
        .prefix("dt-xdg-")
        .tempdir_in("/tmp")
        .unwrap();
    let good = base.path().join("ok");
    detached_core::os::ensure_private_dir(&good).unwrap();
    assert_eq!(runtime_dir_for(Some(&good), None, uid).unwrap(), good);

    let wide = base.path().join("wide");
    fs::create_dir(&wide).unwrap();
    fs::set_permissions(&wide, fs::Permissions::from_mode(0o755)).unwrap();
    let long = base.path().join("x".repeat(70));
    detached_core::os::ensure_private_dir(&long).unwrap();
    let missing = base.path().join("missing");

    let fallback = PathBuf::from(format!("/tmp/dt-{uid}"));
    for bad in [
        None,
        Some(Path::new("")),
        Some(Path::new("relative/run")),
        Some(missing.as_path()),
        Some(wide.as_path()),
        Some(long.as_path()),
    ] {
        let dir = runtime_dir_for(bad, None, uid).unwrap();
        assert_eq!(dir, fallback, "{bad:?}");
        assert_eq!(dir.symlink_metadata().unwrap().mode() & 0o077, 0);
    }
}

#[test]
fn cloexec_inherited_drops_non_cloexec_fds_in_spawned_child() {
    let (_reader, writer) = io::pipe().unwrap();
    let fd = writer.as_raw_fd();
    fds::clear_cloexec(fd).unwrap();

    let probe = || {
        let mut cmd = Command::new("/bin/sh");
        // dash redirects only single-digit fds, and parallel tests push this one past 9.
        cmd.args(["-c", &format!("[ -e /dev/fd/{fd} ]")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd
    };
    assert!(probe().status().unwrap().success());

    let mut cmd = probe();
    fds::cloexec_inherited(&mut cmd);
    assert!(!cmd.status().unwrap().success());
}

#[gpui::test]
fn watch_holds_a_lease_until_its_stream_closes(cx: &mut gpui::TestAppContext) {
    let _boot = crate::boot(cx);
    let base = tempfile::Builder::new()
        .prefix("dt-watch-")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = base.path().join("run");
    fs::create_dir(&dir).unwrap();
    let socket_path = dir.join("io");
    let _listener = UnixListener::bind(&socket_path).unwrap();
    let sid = socket_id(&socket_path).unwrap();
    let ptys = cx.read(Ptys::get);
    ptys.set_emulator(|_| {
        Ok(crate::pty::Emulator {
            change: Box::new(|_| {}),
            snapshot: None,
        })
    });
    let mut cmd = super::super::CommandBuilder::from_argv(vec![
        OsString::from("/bin/sh"),
        OsString::from("-c"),
        OsString::from("read _"),
    ]);
    cmd.env_clear();
    let place = Place::new("ws".into(), dir.clone());
    let (id, exited) = ptys.spawn_shell(place, Some(cmd), None, None).unwrap();
    let leases = Arc::new(AtomicUsize::new(0));
    let closed = Arc::new(AtomicBool::new(false));
    let (mut tx, rx) = mpsc::channel(8);
    let run = BrokerRun {
        ptys,
        id,
        workspace: "ws".into(),
        dir,
        socket_path,
        socket_id: sid,
        leases: leases.clone(),
        closed: closed.clone(),
        ended: exited.shared(),
    };
    cx.update(|cx| {
        crate::spawn(cx, async move |cx| {
            serve_connections(run, rx, |_| {}, cx).await;
        })
        .detach();
    });

    let send = |tx: &mut mpsc::Sender<UnixStream>, req: &Request| {
        let (mut client, server) = UnixStream::pair().unwrap();
        client.write_all(&calls::encode(req).unwrap()).unwrap();
        tx.try_send(server).unwrap();
        client
    };
    let sync = |tx: &mut mpsc::Sender<UnixStream>, cx: &mut gpui::TestAppContext| {
        let mut probe = send(tx, &Request::Palette(vec![]));
        probe
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let got = cx.update(|cx| {
            crate::blocking::run(cx, move || {
                read_json::<std::result::Result<(), String>>(&mut probe)
            })
        });
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(got).unwrap().unwrap();
    };

    let watch = send(&mut tx, &Request::Watch);
    sync(&mut tx, cx);
    assert_eq!(leases.load(Ordering::Acquire), 1);

    drop(watch);
    crate::wait_until(cx, |_| leases.load(Ordering::Acquire) == 0);

    let mut watch2 = send(&mut tx, &Request::Watch);
    watch2
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    sync(&mut tx, cx);
    assert_eq!(leases.load(Ordering::Acquire), 1);

    let mut close = send(&mut tx, &Request::Close);
    close
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let eof = cx.update(|cx| {
        crate::blocking::run(cx, move || {
            read_json::<std::result::Result<(), String>>(&mut close)?.unwrap();
            let mut buf = [0u8; 1];
            Ok::<_, detached_core::error::Error>(watch2.read(&mut buf)?)
        })
    });
    cx.executor().allow_parking();
    assert_eq!(cx.foreground_executor().block_test(eof).unwrap(), 0);
    crate::wait_until(cx, |_| leases.load(Ordering::Acquire) == 0);
    assert!(closed.load(Ordering::Acquire));
}
