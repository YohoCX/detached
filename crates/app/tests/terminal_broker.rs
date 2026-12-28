#![cfg(unix)]

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use detached_core::testutil::{alive, eventually, scaled};
use kernel::pty::{Change, Control, Event};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;

const LIMIT: Duration = Duration::from_secs(8);

fn broker_info_pid(runtime: &Path) -> u32 {
    for root in std::fs::read_dir(runtime).unwrap().flatten() {
        for entry in std::fs::read_dir(root.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let info = entry.path().join("info.json");
            if let Ok(bytes) = std::fs::read(&info) {
                let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                return value["pid"].as_u64().unwrap() as u32;
            }
        }
    }
    panic!("broker info.json not found in {}", runtime.display());
}

fn send(stream: &mut impl Write, value: &impl Serialize) {
    let bytes = serde_json::to_vec(value).unwrap();
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&bytes).unwrap();
}

fn recv<T: DeserializeOwned>(stream: &mut impl Read) -> T {
    let mut size = [0; 4];
    stream.read_exact(&mut size).unwrap();
    let mut bytes = vec![0; u32::from_be_bytes(size) as usize];
    stream.read_exact(&mut bytes).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

struct Broker(PathBuf);

impl Broker {
    fn connect(&self) -> UnixStream {
        let stream = UnixStream::connect(&self.0).unwrap();
        stream.set_read_timeout(Some(scaled(LIMIT))).unwrap();
        stream
    }

    fn attach(&self) -> UnixStream {
        let mut stream = self.connect();
        send(
            &mut stream,
            &json!({
                "Attach": { "offset": 0, "snapshot_version": null, "controls": true }
            }),
        );
        assert_eq!(
            recv::<Result<Option<bool>, String>>(&mut stream),
            Ok(Some(true))
        );
        stream
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        if let Ok(mut stream) = UnixStream::connect(&self.0) {
            let _ = stream.write_all(&[0, 0, 0, 7, b'"', b'C', b'l', b'o', b's', b'e', b'"']);
        }
    }
}

fn line(stream: &mut UnixStream, expected: &str) {
    let mut out = Vec::new();
    while !String::from_utf8_lossy(&out).contains(expected) {
        match recv(stream) {
            Event::Changed {
                change: Change::Output(bytes),
                ..
            } => out.extend(bytes),
            Event::Exited => panic!("Shell exited before printing {expected}"),
            _ => {}
        }
    }
}

#[test]
fn a_hosted_shell_survives_its_owner_crash_and_can_be_closed() {
    let directory = tempfile::Builder::new()
        .prefix("dt-pty-")
        .tempdir_in("/tmp")
        .unwrap();
    let mut owner = Command::new("perl")
        .args([
            "-MPOSIX=setsid",
            "-e",
            "my $p = fork(); die $! unless defined $p; if ($p) { close STDIN; close STDOUT; waitpid($p, 0); exit 0 } setsid() >= 0 or die $!; exec @ARGV or die $!",
            "--",
        ])
        .arg(env!("CARGO_BIN_EXE_detached"))
        .arg("--pty-broker")
        .arg(directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("perl is needed for this test");
    let mut input = owner.stdin.take().unwrap();
    let (ready, startup) = std::sync::mpsc::sync_channel(1);
    let mut stdout = owner.stdout.take().unwrap();
    std::thread::spawn(move || {
        let result: Result<serde_json::Value, String> = recv(&mut stdout);
        let _ = ready.send(result);
    });
    let argv = [
        "/bin/sh",
        "-c",
        r#"printf 'ready:%s
' "$$"; while IFS= read -r value; do printf 'same:%s:%s
' "$$" "$value"; done"#,
    ]
    .map(std::ffi::OsString::from);
    send(
        &mut input,
        &json!({
            "workspace": "broker-test",
            "cwd": directory.path(),
            "argv": argv,
            "env": [],
            "controlling_tty": true,
        }),
    );
    let info = startup.recv_timeout(scaled(LIMIT)).unwrap().unwrap();
    let pid = info["pid"].as_u64().unwrap();
    let broker_pid = info["broker_pid"].as_u64().unwrap() as u32;
    assert!(alive(broker_pid));
    input.write_all(&[1]).unwrap();
    drop(input);
    let broker = Broker(directory.path().join("io"));
    let mut original = broker.attach();
    line(&mut original, &format!("ready:{pid}"));
    drop(original);

    owner.kill().unwrap();
    assert!(!owner.wait().unwrap().success());

    let mut reattached = broker.attach();
    while !matches!(recv(&mut reattached), Event::Leader(true)) {}
    send(&mut reattached, &Control::Input(b"reconnected\n".to_vec()));
    line(&mut reattached, &format!("same:{pid}:reconnected"));

    let mut close = broker.connect();
    send(&mut close, &json!("Close"));
    assert_eq!(recv::<Result<(), String>>(&mut close), Ok(()));
    while !matches!(recv(&mut reattached), Event::Exited) {}
    drop(reattached);
    eventually("broker exited", || !alive(broker_pid));
    eventually("shell exited", || !alive(pid as u32));
}

#[gpui_kit::test]
fn a_local_terminal_reattaches_through_a_new_owner_registry(cx: &mut gpui_kit::TestAppContext) {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use kernel::calls::{HostedPty, Scope, WriteOutcome};
    use kernel::pty::{Id, Ptys};
    use kernel::workspace::Workspace;

    let runtime = tempfile::Builder::new()
        .prefix("dt-owner-")
        .tempdir_in("/tmp")
        .unwrap();
    let sandbox = Sandbox::new();
    let cwd = sandbox.dir.path().to_owned();
    let core = Arc::new(sandbox.state);
    let configure = |cx: &mut gpui_kit::App| {
        kernel::init(core.clone(), cx);
        let host = Ptys::get(cx);
        host.configure_broker(
            runtime.path().into(),
            core.config_dir.clone(),
            env!("CARGO_BIN_EXE_detached").into(),
            false,
        )
        .unwrap();
    };
    let first = cx.new_app();
    let workspace = first.update(|cx| {
        configure(cx);
        Workspace::get(cx).local_id().workspace.clone()
    });
    let scope = Scope::local(workspace.clone());
    cx.executor().allow_parking();
    let executor = cx.foreground_executor().clone();
    let opened = first.read(|cx| scope.open_pty(cx, cwd.clone(), None));
    let pty = match executor.block_test(opened) {
        WriteOutcome::Confirmed(pty) => pty,
        outcome => panic!("Cannot open local terminal: {outcome:?}"),
    };
    let restored = Id::from_durable_id(pty.id.as_u64()).unwrap();
    let broker_pid = first.read(|cx| Ptys::get(cx).broker_pid(restored).unwrap());
    assert!(alive(broker_pid));
    let second = cx.new_app();
    second.update(|cx| {
        configure(cx);
        assert!(Ptys::get(cx).keeps(&workspace, restored));
        let processes = Ptys::get(cx)
            .processes(restored)
            .expect("restored broker terminal exposes its process session");
        assert!(processes.memory().is_some_and(|bytes| bytes > 0));
    });
    let reopened = HostedPty::local(restored);
    let attached = second.read(|cx| scope.attach_pty(cx, &reopened, 0));
    let mut link = executor.block_test(attached).unwrap();
    while !matches!(
        executor.block_test(link.recv()).unwrap(),
        Event::Leader(true)
    ) {}
    let closed = second.read(|cx| scope.close_pty(cx, &reopened));
    assert!(matches!(
        executor.block_test(closed),
        WriteOutcome::Confirmed(())
    ));
    assert!(second.read(|cx| Ptys::get(cx).processes(restored).is_none()));
    while !matches!(executor.block_test(link.recv()).unwrap(), Event::Exited) {}
    drop(link);
    eventually("broker exited", || !alive(broker_pid));
}

#[gpui_kit::test]
fn a_newer_app_talks_to_an_older_broker_wire_format(cx: &mut gpui_kit::TestAppContext) {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::DirBuilderExt as _;
    use std::os::unix::net::UnixListener;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use kernel::calls::{HostedPty, Scope, WriteOutcome};
    use kernel::pty::{Id, Ptys, Size};
    use kernel::workspace::Workspace;

    let runtime = tempfile::Builder::new()
        .prefix("dt-old-broker-")
        .tempdir_in("/tmp")
        .unwrap();
    let sandbox = Sandbox::new();
    let cwd = sandbox.dir.path().to_owned();
    let config = sandbox.state.config_dir.clone();
    let core = Arc::new(sandbox.state);

    let app = cx.new_app();
    let workspace = app.update(|cx| {
        kernel::init(core.clone(), cx);
        Workspace::get(cx).local_id().workspace.clone()
    });

    // Compute the broker socket directory matching `Broker::new`.
    let hash = config
        .as_os_str()
        .as_bytes()
        .iter()
        .fold(0xcbf29ce484222325u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
    let id = Id::from_durable_id((1u64 << 63) | 0x2a).unwrap();
    let root = runtime.path().join(format!("dt-pty-{hash:016x}"));
    let dir = root.join(format!("{:016x}", id.as_u64()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    std::fs::write(
        dir.join("info.json"),
        serde_json::to_vec(&json!({
            "workspace": workspace,
            "cwd": cwd,
            "pid": std::process::id(),
        }))
        .unwrap(),
    )
    .unwrap();

    let listener = UnixListener::bind(dir.join("io")).unwrap();
    let server = std::thread::spawn(move || {
        let mut watchers = Vec::new();
        let mut attached: Option<UnixStream> = None;
        while let Ok((mut stream, _)) = listener.accept() {
            stream.set_read_timeout(Some(scaled(LIMIT))).unwrap();
            let req: serde_json::Value = recv(&mut stream);
            if req == json!("Watch") {
                watchers.push(stream);
            } else if let Some(attach) = req.get("Attach") {
                assert_eq!(attach["size"]["cols"], 100);
                // Simulate an older broker that ignores `size` and emits `Ready` without `host`.
                send(&mut stream, &Ok::<Option<bool>, String>(Some(true)));
                send(
                    &mut stream,
                    &json!({"Changed": {"offset": 0, "change": {"Output": b"old-broker".to_vec()}}}),
                );
                send(&mut stream, &json!({"Ready": {"next": 1}}));
                send(&mut stream, &json!({"Leader": true}));
                let input: Control = recv(&mut stream);
                assert!(matches!(input, Control::Input(ref b) if b == b"hi"));
                send(
                    &mut stream,
                    &json!({"Changed": {"offset": 1, "change": {"Output": b"pong".to_vec()}}}),
                );
                attached = Some(stream);
            } else if req == json!("Close") {
                send(&mut stream, &Ok::<(), String>(()));
                if let Some(mut client) = attached.take() {
                    send(&mut client, &json!("Exited"));
                }
                break;
            }
        }
        drop(watchers);
    });

    app.update(|cx| {
        Ptys::get(cx)
            .configure_broker(
                runtime.path().into(),
                config,
                env!("CARGO_BIN_EXE_detached").into(),
                false,
            )
            .unwrap();
        assert!(Ptys::get(cx).keeps(&workspace, id));
    });

    let scope = Scope::local(workspace);
    let pty = HostedPty::local(id);
    cx.executor().allow_parking();
    let executor = cx.foreground_executor().clone();
    let size = Size {
        cols: 100,
        rows: 30,
        pixel_width: 800,
        pixel_height: 480,
    };
    let attached = app.read(|cx| scope.attach_pty_sized(cx, &pty, 0, Some(size)));
    let mut link = executor.block_test(attached).unwrap();

    assert!(matches!(
        executor.block_test(link.recv()).unwrap(),
        Event::Changed { offset: 0, change: Change::Output(ref b) } if b == b"old-broker"
    ));
    assert!(matches!(
        executor.block_test(link.recv()).unwrap(),
        Event::Ready {
            next: 1,
            host: None
        }
    ));
    assert!(matches!(
        executor.block_test(link.recv()).unwrap(),
        Event::Leader(true)
    ));
    executor
        .block_test(link.send(Control::Input(b"hi".to_vec())))
        .unwrap();
    assert!(matches!(
        executor.block_test(link.recv()).unwrap(),
        Event::Changed { offset: 1, change: Change::Output(ref b) } if b == b"pong"
    ));

    let closed = app.read(|cx| scope.close_pty(cx, &pty));
    assert!(matches!(
        executor.block_test(closed),
        WriteOutcome::Confirmed(())
    ));
    assert!(matches!(
        executor.block_test(link.recv()).unwrap(),
        Event::Exited
    ));
    server.join().unwrap();
}

#[gpui_kit::test]
fn a_broker_exits_when_its_socket_directory_is_removed(cx: &mut gpui_kit::TestAppContext) {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use kernel::calls::{Scope, WriteOutcome};
    use kernel::pty::Ptys;
    use kernel::workspace::Workspace;

    let runtime = tempfile::Builder::new()
        .prefix("dt-rm-")
        .tempdir_in("/tmp")
        .unwrap();
    let sandbox = Sandbox::new();
    let cwd = sandbox.dir.path().to_owned();
    let core = Arc::new(sandbox.state);
    let app = cx.new_app();
    let workspace = app.update(|cx| {
        kernel::init(core.clone(), cx);
        Ptys::get(cx)
            .configure_broker(
                runtime.path().into(),
                core.config_dir.clone(),
                env!("CARGO_BIN_EXE_detached").into(),
                false,
            )
            .unwrap();
        Workspace::get(cx).local_id().workspace.clone()
    });
    let scope = Scope::local(workspace);
    cx.executor().allow_parking();
    let executor = cx.foreground_executor().clone();
    let opened = app.read(|cx| scope.open_pty(cx, cwd, None));
    let pty = match executor.block_test(opened) {
        WriteOutcome::Confirmed(pty) => pty,
        outcome => panic!("Cannot open local terminal: {outcome:?}"),
    };
    let broker_pid = app.read(|cx| Ptys::get(cx).broker_pid(pty.id).unwrap());
    let shell_pid = broker_info_pid(runtime.path());
    assert!(alive(broker_pid));
    assert!(alive(shell_pid));

    let attached = app.read(|cx| scope.attach_pty(cx, &pty, 0));
    let mut link = executor.block_test(attached).unwrap();
    while !matches!(
        executor.block_test(link.recv()).unwrap(),
        Event::Leader(true)
    ) {}

    drop(runtime);
    while !matches!(executor.block_test(link.recv()).unwrap(), Event::Exited) {}
    drop(link);
    eventually("broker exited", || !alive(broker_pid));
    eventually("shell exited", || !alive(shell_pid));
}

#[gpui_kit::test]
fn a_broker_does_not_inherit_extra_file_descriptors(cx: &mut gpui_kit::TestAppContext) {
    use std::ffi::c_int;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use kernel::calls::{Scope, WriteOutcome};
    use kernel::pty::Ptys;
    use kernel::workspace::Workspace;

    unsafe extern "C" {
        fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    }
    const F_SETFD: c_int = 2;

    let runtime = tempfile::Builder::new()
        .prefix("dt-fd-")
        .tempdir_in("/tmp")
        .unwrap();
    let lock_path = runtime.path().join("caller.lock");
    let lock_file = std::fs::File::create(&lock_path).unwrap();
    assert_eq!(unsafe { fcntl(lock_file.as_raw_fd(), F_SETFD, 0) }, 0);

    let sandbox = Sandbox::new();
    let cwd = sandbox.dir.path().to_owned();
    let core = Arc::new(sandbox.state);
    let app = cx.new_app();
    let workspace = app.update(|cx| {
        kernel::init(core.clone(), cx);
        Ptys::get(cx)
            .configure_broker(
                runtime.path().into(),
                core.config_dir.clone(),
                env!("CARGO_BIN_EXE_detached").into(),
                false,
            )
            .unwrap();
        Workspace::get(cx).local_id().workspace.clone()
    });
    let scope = Scope::local(workspace);
    cx.executor().allow_parking();
    let executor = cx.foreground_executor().clone();
    let opened = app.read(|cx| scope.open_pty(cx, cwd, None));
    let pty = match executor.block_test(opened) {
        WriteOutcome::Confirmed(pty) => pty,
        outcome => panic!("Cannot open local terminal: {outcome:?}"),
    };
    let broker_pid = app.read(|cx| Ptys::get(cx).broker_pid(pty.id).unwrap());
    assert!(alive(broker_pid));
    drop(lock_file);

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let lock_meta = std::fs::metadata(&lock_path).unwrap();
        let lock_id = (lock_meta.dev(), lock_meta.ino());
        for entry in std::fs::read_dir(format!("/proc/{broker_pid}/fd"))
            .unwrap()
            .flatten()
        {
            if let Ok(meta) = std::fs::metadata(entry.path()) {
                assert_ne!(
                    (meta.dev(), meta.ino()),
                    lock_id,
                    "broker inherited caller fd {:?}",
                    entry.path()
                );
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("/usr/sbin/lsof")
            .args(["-p", &broker_pid.to_string(), "-Fn"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let open_paths = String::from_utf8_lossy(&out.stdout);
        let needle = lock_path.file_name().unwrap().to_str().unwrap();
        assert!(
            !open_paths.contains(needle),
            "broker inherited caller fd {needle}: {open_paths}"
        );
    }

    let closed = app.read(|cx| scope.close_pty(cx, &pty));
    assert!(matches!(
        executor.block_test(closed),
        WriteOutcome::Confirmed(())
    ));
    eventually("broker exited", || !alive(broker_pid));
}
