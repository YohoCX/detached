#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use kernel::pty::{Change, Control, Event};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;

const LIMIT: Duration = Duration::from_secs(8);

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
        stream.set_read_timeout(Some(LIMIT)).unwrap();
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
    let mut owner = Command::new("/bin/sh")
        .args([
            "-c",
            r#"exec 3<&0; setsid "$1" --pty-broker "$2" <&3 & wait"#,
            "owner",
        ])
        .arg(env!("CARGO_BIN_EXE_detached"))
        .arg(directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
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
    let info = startup.recv_timeout(LIMIT).unwrap().unwrap();
    let pid = info["pid"].as_u64().unwrap();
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
    let opened = first.read(|cx| scope.open_pty(cx, cwd.clone()));
    let pty = match executor.block_test(opened) {
        WriteOutcome::Confirmed(pty) => pty,
        outcome => panic!("Cannot open local terminal: {outcome:?}"),
    };
    let restored = Id::from_durable_id(pty.id.as_u64()).unwrap();
    let second = cx.new_app();
    second.update(|cx| {
        configure(cx);
        assert!(Ptys::get(cx).can_restore(&workspace, restored));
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
    while !matches!(executor.block_test(link.recv()).unwrap(), Event::Exited) {}
}
