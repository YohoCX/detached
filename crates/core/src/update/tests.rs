use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::time::Instant;

use super::testutil::{Server, keys};
use super::*;

#[test]
fn only_a_newer_version_is_offered() {
    let newer = |version: &str, current| {
        let package = serde_json::json!({"url": "u", "signature": "s"});
        let json = serde_json::json!({"version": version, "platforms": {"linux-x86_64": package}});
        release(json.to_string().as_bytes(), "linux-x86_64", current).map(|r| r.is_some())
    };
    assert!(newer("0.10.0", "0.9.0").unwrap());
    assert!(!newer("0.3.0", "0.3.0").unwrap());
    assert!(!newer("0.2.9", "0.3.0").unwrap());
    assert!(newer("v1.0.0", "0.3.0").is_err());
    assert!(is_newer("0.12.0", "0.11.4"));
    assert!(!is_newer("0.11.4", "0.11.4"));
    assert!(!is_newer("0.11.3", "0.11.4"));
    assert!(!is_newer("bad", "0.11.4"));
}

#[test]
fn a_signature_holds_for_its_bytes_and_key_only() {
    let (key, sign) = keys();
    let signature = sign(b"package");
    assert!(verify(b"package", &signature, &key).is_ok());
    assert!(verify(b"packagf", &signature, &key).is_err());
    assert!(verify(b"package", &signature, &keys().0).is_err());
    assert!(verify(b"package", "garbage", &key).is_err());
    assert!(verify(b"package", &signature, PUBLIC_KEY).is_err());
}

/// Downloads `release` into `dir` with no cancel, recording its progress.
fn fetch(release: &Release, key: &str, dir: &Path) -> (Result<TempPath>, Vec<Progress>) {
    let seen = RefCell::new(vec![]);
    let file = download(release, key, dir, &Cancel::default(), &|p| {
        seen.borrow_mut().push(p)
    });
    (file, seen.into_inner())
}

#[test]
fn a_newer_release_is_offered_downloaded_and_verified() {
    let (key, sign) = keys();
    let package = b"the new app".to_vec();
    let server = Server::start(&sign, "9.9.9", &package, &sign(&package));
    let release = check(&server.base, "0.3.0", &key)
        .unwrap()
        .expect("offered");
    assert_eq!(release.version, Version::new(9, 9, 9));
    let dir = tempfile::tempdir().unwrap();
    let file = fetch(&release, &key, dir.path()).0.unwrap();
    assert_eq!(fs::read(&file).unwrap(), package);
    drop(file);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_download_removes_the_package_a_quit_left() {
    let (key, sign) = keys();
    let package = b"the new app".to_vec();
    let server = Server::start(&sign, "9.9.9", &package, &sign(&package));
    let release = check(&server.base, "0.3.0", &key).unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    fetch(&release, &key, dir.path()).0.unwrap().keep().unwrap();
    fs::write(dir.path().join("other"), "").unwrap();
    let file = fetch(&release, &key, dir.path()).0.unwrap();
    let mut left: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    left.sort();
    let mut want = vec![file.to_path_buf(), dir.path().join("other")];
    want.sort();
    assert_eq!(left, want);
}

#[test]
fn the_running_version_is_not_offered() {
    let (key, sign) = keys();
    let server = Server::start(&sign, "0.3.0", b"", "");
    assert_eq!(check(&server.base, "0.3.0", &key).unwrap(), None);
}

#[test]
fn a_missing_file_or_a_bad_signature_is_an_error_and_leaves_no_file() {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"tampered", &sign(b"signed"));
    assert!(check(&format!("{}/missing", server.base), "0.3.0", &key).is_err());
    let release = check(&server.base, "0.3.0", &key).unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let err = fetch(&release, &key, dir.path()).0.unwrap_err();
    assert!(err.to_string().starts_with("signature: "), "{err}");
    let missing = Release {
        url: format!("{}/missing", server.base),
        ..release
    };
    assert!(fetch(&missing, &key, dir.path()).0.is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// Its URL and signature would otherwise offer any signed package: an older release's, or
/// another platform's.
#[test]
fn a_latest_json_not_signed_by_the_key_is_not_offered() {
    let (key, sign) = keys();
    let package = b"an older app".to_vec();
    let server = Server::start(keys().1, "9.9.9", &package, &sign(&package));
    let err = check(&server.base, "0.3.0", &key).unwrap_err();
    assert!(err.to_string().starts_with("signature: "), "{err}");
}

#[test]
fn a_cancelled_download_stops_and_leaves_no_file() {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"package", &sign(b"package"));
    let release = check(&server.base, "0.3.0", &key).unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cancel = Cancel::new(true.into());
    let done = download(&release, &key, dir.path(), &cancel, &|_| {});
    assert!(matches!(done, Err(Error::Cancelled)));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn progress_rises_to_the_length_the_server_sends_then_verifies() {
    let (key, sign) = keys();
    let package = vec![7; 11 << 20];
    let server = Server::start(&sign, "9.9.9", &package, &sign(&package));
    let release = check(&server.base, "0.3.0", &key).unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (file, seen) = fetch(&release, &key, dir.path());
    assert_eq!(
        fs::metadata(file.unwrap()).unwrap().len(),
        package.len() as u64
    );
    let len = package.len() as u64;
    assert_eq!(seen.last(), Some(&Progress::Verifying));
    let received: Vec<_> = seen[..seen.len() - 1]
        .iter()
        .map(|p| match p {
            Progress::Received(n, total) => (*n, *total),
            Progress::Verifying => panic!("verifying before the end"),
        })
        .collect();
    assert!(received.len() > 1);
    assert!(received.windows(2).all(|w| w[0].0 < w[1].0));
    assert!(received.iter().all(|r| r.1 == Some(len)));
    assert_eq!(received.last().unwrap().0, len);
}

#[test]
fn without_a_length_progress_counts_bytes_alone() {
    let (key, sign) = keys();
    let package = vec![7; 1 << 20];
    let server = Server::start(&sign, "9.9.9", &package, &sign(&package));
    server.without_length();
    let release = check(&server.base, "0.3.0", &key).unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (file, seen) = fetch(&release, &key, dir.path());
    file.unwrap();
    let len = package.len() as u64;
    assert_eq!(seen[seen.len() - 2], Progress::Received(len, None));
    assert!(
        seen.iter()
            .all(|p| !matches!(p, Progress::Received(_, Some(_))))
    );
}

/// scripts/latest-json.sh, which the release job runs on Linux.
#[cfg(unix)]
#[test]
fn the_release_jobs_latest_json_names_each_platforms_package() {
    let (key, sign) = keys();
    let dir = tempfile::tempdir().unwrap();
    let packages = [
        ("macos-aarch64", "Detached-macos-arm64.zip"),
        ("linux-x86_64", "Detached-linux-x86_64.AppImage"),
        ("linux-x86_64-deb", "Detached-linux-amd64.deb"),
        ("windows-x86_64", "Detached-windows-x64-setup.exe"),
    ];
    for (_, file) in packages {
        fs::write(
            dir.path().join(format!("{file}.minisig")),
            sign(file.as_bytes()),
        )
        .unwrap();
    }
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/latest-json.sh");
    let out = Command::new("sh")
        .args([script, "0.3.0", "https://x"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = &out.stdout;
    for (platform, file) in packages {
        let release = release(json, platform, "0.2.9").unwrap().unwrap();
        assert_eq!(release.url, format!("https://x/{file}"));
        verify(file.as_bytes(), &release.signature, &key).unwrap();
    }
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        let mine = release(json, &platform(), "0.2.9").unwrap().unwrap();
        assert_eq!(mine.url, "https://x/Detached-macos-arm64.zip");
    }
    assert_eq!(release(json, "macos-x86_64", "0.2.9").unwrap(), None);
    assert_eq!(release(json, "linux-aarch64", "0.2.9").unwrap(), None);
    assert_eq!(release(json, "windows-aarch64", "0.2.9").unwrap(), None);
    assert!(release(&json[..40], "linux-x86_64", "0.2.9").is_err());
}

#[test]
fn a_cargo_built_binary_is_not_an_install() {
    assert_eq!(Install::current(), None);
}

#[test]
fn install_writability_checks_the_apps_folder() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Install::Mac(dir.path().join("Detached.app")).writable());
    assert!(Install::AppImage(dir.path().join("Detached.AppImage")).writable());
    assert!(Install::Windows.writable());
    assert!(!Install::Deb.writable());
    assert!(!Install::Rpm.writable());
    assert!(!Install::Mac(dir.path().join("missing/Detached.app")).writable());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = dir.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        let app = locked.join("Detached.app");
        let writable = Install::Mac(app).writable();
        if tempfile::NamedTempFile::new_in(&locked).is_err() {
            assert!(!writable);
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn an_appimage_is_replaced_in_place_and_executable() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (image, package) = (dir.path().join("Detached.AppImage"), dir.path().join("p"));
    fs::write(&image, "old").unwrap();
    fs::write(&package, "new").unwrap();
    replace_file(&image, &package).unwrap();
    assert_eq!(fs::read(&image).unwrap(), b"new");
    let mode = fs::metadata(&image).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn windows_updates_stage_uniquely_in_cache_and_stale_files_are_cleaned() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let pkg = dir.path().join("pkg");
    fs::write(&pkg, b"first-installer").unwrap();
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("keep.txt"), b"stay").unwrap();

    let first = Install::Windows.apply(&pkg, &cache).unwrap().unwrap();
    assert_eq!(first.parent(), Some(cache.as_path()));
    let name = first.file_name().unwrap().to_string_lossy();
    assert!(
        name.starts_with(WINDOWS_SETUP_PREFIX) && name.ends_with(WINDOWS_SETUP_SUFFIX),
        "{name}"
    );
    assert_eq!(fs::read(&first).unwrap(), b"first-installer");

    fs::write(&pkg, b"second-installer").unwrap();
    let second = Install::Windows.apply(&pkg, &cache).unwrap().unwrap();
    assert_ne!(first, second);
    assert!(!first.exists());
    assert_eq!(fs::read(&second).unwrap(), b"second-installer");

    clean_stale(&cache);
    assert!(!second.exists());
    assert!(cache.join("keep.txt").exists());

    // AppImage staging cleans up on failure and removes a stray `.new`.
    let blocked = dir.path().join("Detached.AppImage");
    fs::create_dir(&blocked).unwrap();
    assert!(replace_file(&blocked, &pkg).is_err());
    assert!(!appimage_new(&blocked).exists());
    let stray = appimage_new(&blocked);
    fs::write(&stray, b"partial").unwrap();
    clean_appimage_new(&blocked);
    assert!(!stray.exists());

    // Undone rollback marker is consumed once.
    let data = dir.path().join("data");
    assert!(!take_undone(&data));
    mark_undone(&data);
    assert!(take_undone(&data));
    assert!(!take_undone(&data));
}

#[test]
fn get_refuses_manifests_exceeding_4_mib() {
    let server = Server::empty();
    server.put("/ok", vec![b'a'; 1024]);
    server.put("/big", vec![b'x'; MAX_MANIFEST + 1]);
    assert_eq!(get(&format!("{}/ok", server.base)).unwrap().len(), 1024);
    let err = get(&format!("{}/big", server.base)).unwrap_err();
    assert!(err.to_string().contains("4 MB"), "{err}");
}

#[cfg(target_os = "linux")]
#[test]
fn started_from_a_terminal_of_another_appimage_it_links_its_own_cli() {
    const CHILD: &str = "DETACHED_TEST_OTHER_APPIMAGE";
    if std::env::var_os(CHILD).is_none() {
        return crate::testutil::again(|cmd| {
            cmd.env(CHILD, "1").env("APPIMAGE", "/opt/other.AppImage");
            cmd.env("APPDIR", "/tmp/.mount_other");
        });
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("detached-cli"), "").unwrap();
    let env = crate::env::Env {
        vars: vec![("HOME".into(), dir.path().display().to_string())],
        ..Default::default()
    };
    crate::owner::install(dir.path(), &env).unwrap();
    let link = std::fs::read_link(crate::owner::install_path(dir.path(), &env).unwrap()).unwrap();
    assert_eq!(link, dir.path().join("detached-cli"));
}

#[test]
fn a_download_left_behind_is_cleared_and_a_fresh_one_stays() {
    let dir = tempfile::tempdir().unwrap();
    let [old, fresh, other] =
        [format!("{PACKAGE}1"), format!("{PACKAGE}2"), "else".into()].map(|n| dir.path().join(n));
    for path in [&old, &fresh, &other] {
        fs::write(path, "").unwrap();
    }
    let day = Duration::from_secs(24 * 60 * 60);
    for path in [&old, &other] {
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - day * 2)
            .unwrap();
    }
    clear(dir.path(), day).unwrap();
    assert_eq!(
        [&old, &fresh, &other].map(|p| p.exists()),
        [false, true, true]
    );
}

#[test]
fn cancelling_a_stalled_download_returns_without_waiting_for_the_server() {
    let (key, sign) = keys();
    let dir = tempfile::tempdir().unwrap();
    let limit = crate::testutil::scaled(Duration::from_secs(2));

    // Stalled before headers.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (accepted_tx, accepted_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let _ = accepted_tx.send(());
            let _ = release_rx.recv();
            drop(stream);
        }
    });
    let release = Release {
        version: Version::new(9, 9, 9),
        url: format!("http://{addr}/package"),
        signature: sign(b"package"),
    };
    let cancel = Cancel::default();
    let started = Instant::now();
    let res = thread::scope(|s| {
        let h = s.spawn(|| download(&release, &key, dir.path(), &cancel, &|_| {}));
        accepted_rx.recv_timeout(limit).unwrap();
        cancel.store(true, Ordering::Relaxed);
        h.join().unwrap()
    });
    assert!(matches!(res, Err(Error::Cancelled)), "{res:?}");
    assert!(started.elapsed() < limit);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    drop(release_tx);

    // Stalled mid-body.
    let package = vec![7u8; 64 << 10];
    let server = Server::start(&sign, "9.9.9", &package, &sign(&package));
    let (body_started, body_release) = server.hold_path_notified("/package");
    let release = check(&server.base, "0.3.0", &key).unwrap().unwrap();
    let cancel = Cancel::default();
    let started = Instant::now();
    let res = thread::scope(|s| {
        let h = s.spawn(|| download(&release, &key, dir.path(), &cancel, &|_| {}));
        body_started.recv_timeout(limit).unwrap();
        cancel.store(true, Ordering::Relaxed);
        h.join().unwrap()
    });
    assert!(matches!(res, Err(Error::Cancelled)), "{res:?}");
    assert!(started.elapsed() < limit);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    drop(body_release);
}

#[test]
fn streaming_calls_bound_headers_and_reads_without_a_global_limit() {
    let io = crate::testutil::scaled(Duration::from_millis(300));
    let gap = io / 4;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let (stall_tx, stall_rx) = mpsc::channel::<()>();
    thread::spawn(move || {
        let (_hold_tx, hold_rx) = mpsc::channel::<()>();
        for mut stream in listener.incoming().flatten() {
            let mut req = String::new();
            let mut reader = BufReader::new(&stream);
            if reader.read_line(&mut req).is_err() {
                continue;
            }
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let path = req.split_whitespace().nth(1).unwrap_or("");
            match path {
                "/silent" => {
                    let _ = stop_rx.recv();
                    break;
                }
                "/stall" => {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhi");
                    let _ = stream.flush();
                    let _ = stall_rx.recv();
                }
                "/slow" => {
                    let chunks = 7usize;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        chunks * 4
                    );
                    if stream.write_all(head.as_bytes()).is_err() {
                        continue;
                    }
                    for i in 0..chunks {
                        if i > 0 {
                            let _ = hold_rx.recv_timeout(gap);
                        }
                        if stream.write_all(b"abcd").is_err() || stream.flush().is_err() {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    });

    // Without a global limit, a steady stream longer than `io` completes; with one, it times out.
    let slow_url = format!("http://{addr}/slow");
    let mut body = Vec::new();
    call_with(&slow_url, None, io)
        .unwrap()
        .body_mut()
        .as_reader()
        .read_to_end(&mut body)
        .unwrap();
    assert_eq!(body.len(), 28);
    let mut capped = Vec::new();
    let global_res = call_with(&slow_url, Some(io), io).and_then(|mut r| {
        r.body_mut()
            .as_reader()
            .read_to_end(&mut capped)
            .map_err(|e| fail(&slow_url, &e))
    });
    assert!(global_res.is_err());

    // A stalled body still trips the per-read timeout without a global limit.
    let mut partial = Vec::new();
    let mut stalled = call_with(&format!("http://{addr}/stall"), None, io).unwrap();
    assert!(
        stalled
            .body_mut()
            .as_reader()
            .read_to_end(&mut partial)
            .is_err()
    );
    drop(stall_tx);

    // Silent headers still trip the response timeout without a global limit.
    assert!(call_with(&format!("http://{addr}/silent"), None, io).is_err());
    drop(stop_tx);
}
