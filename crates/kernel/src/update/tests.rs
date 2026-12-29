use std::fs;
use std::sync::{Mutex, mpsc};

use detached_core::update::testutil::{Server, keys};
use gpui::TestAppContext;
use tempfile::TempDir;

use super::*;
use crate::calls::WriteOutcome;
use crate::remote::{LinkState, Remote};
use crate::wait_until;
use crate::workspace::Workspace;

#[derive(Clone, Default)]
struct FakeInstaller {
    events: Arc<Mutex<Vec<String>>>,
    fail: Arc<std::sync::atomic::AtomicBool>,
    hold: Arc<Mutex<Option<mpsc::Receiver<()>>>>,
}

impl HostInstaller for FakeInstaller {
    fn install(&self, version: &str, cancel: &Cancel) -> Result<()> {
        self.events
            .lock()
            .unwrap()
            .push(format!("install {version}"));
        if let Some(hold) = self.hold.lock().unwrap().take() {
            hold.recv().unwrap();
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        if self.fail.load(Ordering::Relaxed) {
            return Err(Error::Other("fake dpkg failure".into()));
        }
        Ok(())
    }

    fn restart(&self) -> Result<()> {
        self.events.lock().unwrap().push("restart".into());
        Ok(())
    }
}

#[gpui::test]
fn remote_updates_check_versions_and_restart_only_after_install(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let _host_dirs = boot(&mut host, &server, &key, Install::Rpm);
    let _client_dir = crate::boot(cx);
    let fake = FakeInstaller::default();
    host.update(|cx| serve_host(fake.clone(), cx));
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let remote =
        host.read(|host| cx.update(|cx| Remote::loopback("home".into(), workspace, host, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let foreground = cx.foreground_executor().clone();
    let check = |cx: &mut TestAppContext| {
        let checked = cx.read(|cx| scope.check_host_update(cx));
        foreground.block_test(checked).unwrap()
    };
    let (_, status) = check(cx);
    assert_eq!(
        status.offer.unwrap_err(),
        "Detached 9.9.9 is out. Update it on that machine."
    );
    update(&mut host, |u, _| u.install = Some(Install::Deb));
    let (target, status) = check(cx);
    assert_eq!(status.version, "0.3.0");
    assert_eq!(status.offer.unwrap().as_deref(), Some("9.9.9"));
    let install = |cx: &mut TestAppContext, version: &str| {
        cx.update(|cx| {
            target.confirm(
                cx,
                HostAction::Install {
                    version: version.into(),
                },
            )
        })
    };
    assert!(matches!(
        foreground.block_test(install(cx, "0.3.0")),
        WriteOutcome::Refused(_)
    ));
    assert!(fake.events.lock().unwrap().is_empty());
    server.offer(&sign, "10.0.0", b"deb", &sign(b"deb"));
    assert!(matches!(
        foreground.block_test(install(cx, "9.9.9")),
        WriteOutcome::Refused(_)
    ));
    assert!(fake.events.lock().unwrap().is_empty());

    let (release, held) = mpsc::channel();
    *fake.hold.lock().unwrap() = Some(held);
    let pending = install(cx, "10.0.0");
    wait_until(cx, |cx| {
        fake.events.lock().unwrap().len() == 1
            && Activity::global(cx)
                .read(cx)
                .host_ops(scope.id())
                .is_some_and(|(_, ops)| ops.len() == 1)
    });
    for _ in 0..5 {
        cx.executor().advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
    }
    assert_eq!(
        cx.read(|cx| remote.read(cx).state().clone()),
        LinkState::Online
    );
    assert!(!pending.is_ready());
    let (boot, op) = cx.read(|cx| {
        let activity = Activity::global(cx);
        let (boot, ops) = activity.read(cx).host_ops(scope.id()).unwrap();
        (boot.to_string(), ops[0].id)
    });
    let cancel = cx.read(|cx| scope.cancel_host_op(cx, &boot, op));
    assert!(matches!(
        foreground.block_test(cancel),
        WriteOutcome::Confirmed(())
    ));
    release.send(()).unwrap();
    assert!(matches!(
        foreground.block_test(pending),
        WriteOutcome::Refused(Error::Cancelled)
    ));
    assert_eq!(*fake.events.lock().unwrap(), ["install 10.0.0"]);

    fake.fail.store(true, Ordering::Relaxed);
    assert!(matches!(
        foreground.block_test(install(cx, "10.0.0")),
        WriteOutcome::Refused(error) if error.to_string() == "fake dpkg failure"
    ));
    assert_eq!(*fake.events.lock().unwrap(), ["install 10.0.0"; 2]);

    fake.fail.store(false, Ordering::Relaxed);
    assert!(matches!(
        foreground.block_test(install(cx, "10.0.0")),
        WriteOutcome::Confirmed(())
    ));
    assert_eq!(
        *fake.events.lock().unwrap(),
        [
            "install 10.0.0",
            "install 10.0.0",
            "install 10.0.0",
            "restart"
        ]
    );
    assert!(!cx.read(serving_host));
    let restart = |cx: &mut TestAppContext| {
        let repeat = cx.update(|cx| target.confirm(cx, HostAction::Restart));
        foreground.block_test(repeat)
    };
    assert!(matches!(restart(cx), WriteOutcome::Refused(_)));
    // It never went: nothing looks after it.
    cx.run_until_parked();
    cx.executor().advance_clock(RESTART_WAIT);
    cx.run_until_parked();
    assert!(matches!(restart(cx), WriteOutcome::Confirmed(())));
}

/// The kernel with an update feed on `server`, as an install of `install` at version 0.3.0;
/// the second dir is where packages download.
fn boot(cx: &mut TestAppContext, server: &Server, key: &str, install: Install) -> [TempDir; 2] {
    let dir = crate::boot(cx);
    let packages = tempfile::tempdir().unwrap();
    let feed = Feed {
        base: server.base.clone(),
        key: key.into(),
        version: "0.3.0".into(),
        dir: packages.path().into(),
    };
    update(cx, |u, _| (u.install, u.feed) = (Some(install), feed));
    [dir, packages]
}

fn update<R>(cx: &mut TestAppContext, f: impl FnOnce(&mut Update, &mut Context<Update>) -> R) -> R {
    cx.update(|cx| Update::global(cx).update(cx, f))
}

fn state(cx: &TestAppContext) -> State {
    cx.read(|cx| Update::global(cx).read(cx).state.clone())
}

fn wait_for(cx: &mut TestAppContext, done: impl Fn(&State) -> bool) {
    wait_until(cx, |cx| done(&Update::global(cx).read(cx).state));
}

fn version(cx: &TestAppContext) -> Option<String> {
    cx.read(|cx| {
        let r = Update::global(cx).read(cx).release.clone();
        r.map(|r| r.version.to_string())
    })
}

fn files(dir: &TempDir) -> usize {
    fs::read_dir(dir.path()).unwrap().count()
}

#[gpui::test]
fn a_cancel_mid_download_offers_again_leaves_no_file_and_a_new_download_starts(
    cx: &mut TestAppContext,
) {
    let (key, sign) = keys();
    let package = vec![7; 256 << 10];
    let server = Server::start(&sign, "9.9.9", &package, &sign(&package));
    let [_dir, packages] = boot(cx, &server, &key, Install::Windows);
    update(cx, |u, cx| u.check(cx));
    wait_for(cx, |s| *s == State::Offered);
    let release = server.hold();
    update(cx, |u, cx| u.download(cx));
    let half = package.len() as u64 / 2;
    wait_for(
        cx,
        |s| matches!(s, State::Downloading { received, .. } if *received == half),
    );
    assert_eq!(state(cx).percent(), Some(50));
    update(cx, |u, cx| {
        u.cancel();
        u.download(cx);
    });
    assert!(
        matches!(state(cx), State::Downloading { .. }),
        "nothing new until it ends"
    );
    drop(release);
    wait_for(cx, |s| *s == State::Offered);
    assert_eq!(files(&packages), 0);
    update(cx, |u, cx| u.download(cx));
    wait_for(cx, |s| *s == State::Ready);
    assert_eq!(files(&packages), 1);
}

#[gpui::test]
fn a_click_while_a_download_runs_starts_nothing(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let package = vec![7; 256 << 10];
    let server = Server::start(&sign, "9.9.9", &package, &sign(&package));
    let [_dir, packages] = boot(cx, &server, &key, Install::Windows);
    update(cx, |u, cx| u.check(cx));
    wait_for(cx, |s| *s == State::Offered);
    let release = server.hold();
    update(cx, |u, cx| u.download(cx));
    wait_for(
        cx,
        |s| matches!(s, State::Downloading { received, .. } if *received > 0),
    );
    update(cx, |u, cx| {
        u.download(cx);
        u.check(cx);
    });
    assert!(matches!(state(cx), State::Downloading { .. }));
    drop(release);
    wait_for(cx, |s| *s == State::Ready);
    assert_eq!(files(&packages), 1);
}

#[gpui::test]
fn a_bad_signature_fails_with_its_text_and_no_file(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"tampered", &sign(b"signed"));
    let [_dir, packages] = boot(cx, &server, &key, Install::Windows);
    update(cx, |u, cx| u.check(cx));
    wait_for(cx, |s| *s == State::Offered);
    update(cx, |u, cx| u.download(cx));
    wait_for(cx, |s| matches!(s, State::Failed(_)));
    let State::Failed(text) = state(cx) else {
        unreachable!()
    };
    assert!(text.starts_with("signature: "), "{text}");
    assert_eq!(files(&packages), 0);
    assert_eq!(version(cx).as_deref(), Some("9.9.9"), "still offered");
}

#[gpui::test]
fn checks_go_on_daily_after_an_offer_and_find_a_newer_release(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"p", &sign(b"p"));
    let _dirs = boot(cx, &server, &key, Install::Windows);
    cx.update(start);
    wait_for(cx, |s| *s == State::Offered);
    assert_eq!(version(cx).as_deref(), Some("9.9.9"));
    server.offer(&sign, "10.0.0", b"p", &sign(b"p"));
    cx.run_until_parked();
    cx.update(|cx| clock::sleep(cx, clock::DAY));
    cx.executor().advance_clock(Duration::from_secs(60));
    wait_until(cx, |cx| {
        let r = Update::global(cx).read(cx).release.clone();
        r.is_some_and(|r| r.version.major == 10)
    });
    assert_eq!(state(cx), State::Offered);
}

#[gpui::test]
fn a_check_reports_up_to_date_and_an_error(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let server = Server::start(&sign, "0.3.0", b"", "");
    let _dirs = boot(cx, &server, &key, Install::Windows);
    update(cx, |u, cx| u.check(cx));
    assert_eq!(state(cx), State::Checking);
    wait_for(cx, |s| *s == State::UpToDate);
    update(cx, |u, cx| u.check(cx));
    wait_for(cx, |s| *s == State::UpToDate);
    server.offer(keys().1, "9.9.9", b"", "");
    update(cx, |u, cx| u.check(cx));
    wait_for(
        cx,
        |s| matches!(s, State::Failed(t) if t.starts_with("signature: ")),
    );
    assert_eq!(version(cx), None);
}

#[gpui::test]
fn a_deb_or_rpm_never_downloads(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"p", &sign(b"p"));
    let [_dir, packages] = boot(cx, &server, &key, Install::Deb);
    for install in [Install::Deb, Install::Rpm] {
        update(cx, |u, cx| {
            u.install = Some(install);
            u.check(cx);
        });
        wait_for(cx, |s| *s == State::Offered);
        update(cx, |u, cx| u.download(cx));
        cx.run_until_parked();
        assert_eq!(state(cx), State::Offered);
        assert_eq!(files(&packages), 0);
    }
}

#[gpui::test]
fn an_unwritable_install_never_downloads(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"p", &sign(b"p"));
    let dir = tempfile::tempdir().unwrap();
    let app = Install::Mac(dir.path().join("missing/Detached.app"));
    let [_dir, packages] = boot(cx, &server, &key, app);
    update(cx, |u, cx| u.check(cx));
    wait_for(cx, |s| *s == State::Offered);
    assert!(cx.read(|cx| !Update::global(cx).read(cx).writable));
    update(cx, |u, cx| u.download(cx));
    cx.run_until_parked();
    assert_eq!(state(cx), State::Offered);
    assert_eq!(files(&packages), 0);
}

#[gpui::test]
fn packaged_handoff_marks_newer_version_installed_and_ready_to_restart(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"p", &sign(b"p"));
    let _dirs = boot(cx, &server, &key, Install::Deb);
    update(cx, |u, cx| {
        u.note_installed("0.3.0", cx);
        assert_eq!(u.installed, None);
        u.note_installed("0.2.0", cx);
        assert_eq!(u.installed, None);
        u.note_installed("9.9.9", cx);
        assert_eq!(u.installed.as_deref(), Some("9.9.9"));
        assert!(!u.can_check());
        u.note_installed("9.9.8", cx);
        assert_eq!(u.installed.as_deref(), Some("9.9.9"));
        u.note_installed("10.0.0", cx);
        assert_eq!(u.installed.as_deref(), Some("10.0.0"));
    });
    let ready = update(cx, Update::apply_ready);
    assert!(cx.foreground_executor().block_test(ready));
    assert!(cx.read(|cx| Update::global(cx).read(cx).applied));
}

#[gpui::test]
fn a_build_that_is_not_an_install_never_checks(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    update(cx, |u, cx| {
        assert_eq!(u.install, None);
        u.check(cx);
    });
    assert_eq!(state(cx), State::Idle);
}

#[gpui::test]
fn a_failed_check_retries_in_ten_minutes_then_hourly_across_sleep(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let server = Server::start(keys().1, "9.9.9", b"p", "");
    let _dirs = boot(cx, &server, &key, Install::Windows);
    update(cx, |u, _| u.feed.base = "://bad".into());
    cx.update(start);
    wait_for(
        cx,
        |s| matches!(s, State::Failed(t) if !t.starts_with("signature: ")),
    );
    cx.run_until_parked();

    update(cx, |u, _| u.feed.base = server.base.clone());
    cx.update(|cx| clock::sleep(cx, Duration::from_secs(8 * 60)));
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert!(matches!(state(cx), State::Failed(t) if !t.starts_with("signature: ")));

    cx.update(|cx| clock::sleep(cx, Duration::from_secs(2 * 60)));
    cx.executor().advance_clock(Duration::from_secs(60));
    wait_for(
        cx,
        |s| matches!(s, State::Failed(t) if t.starts_with("signature: ")),
    );
    cx.run_until_parked();

    server.offer(&sign, "9.9.9", b"p", &sign(b"p"));
    cx.update(|cx| clock::sleep(cx, Duration::from_secs(55 * 60)));
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert!(matches!(state(cx), State::Failed(_)));

    cx.update(|cx| clock::sleep(cx, Duration::from_secs(5 * 60)));
    cx.executor().advance_clock(Duration::from_secs(60));
    wait_for(cx, |s| *s == State::Offered);
    assert_eq!(version(cx).as_deref(), Some("9.9.9"));
    cx.run_until_parked();

    server.offer(&sign, "10.0.0", b"p", &sign(b"p"));
    cx.update(|cx| clock::sleep(cx, clock::RETRY_LATER));
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(version(cx).as_deref(), Some("9.9.9"));

    cx.update(|cx| clock::sleep(cx, clock::DAY - clock::RETRY_LATER));
    cx.executor().advance_clock(Duration::from_secs(60));
    wait_until(cx, |cx| {
        let r = Update::global(cx).read(cx).release.clone();
        r.is_some_and(|r| r.version.to_string() == "10.0.0")
    });
}

#[gpui::test]
fn host_updates_work_across_protocols_and_non_service_reports_version(cx: &mut TestAppContext) {
    use futures::channel::mpsc as async_mpsc;
    use futures::{SinkExt, StreamExt};

    use crate::calls::{Call, Pipe, Request, decode, encode, serve};
    use crate::remote::{Version, devices, knock};

    let mut host = cx.new_app();
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let _host_dirs = boot(&mut host, &server, &key, Install::Deb);
    let _client_dir = crate::boot(cx);
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let foreground = cx.foreground_executor().clone();

    // A non-service host still reports its version without claiming service controls.
    let plain = host
        .read(|host| cx.update(|cx| Remote::loopback("plain".into(), workspace.clone(), host, cx)));
    wait_until(cx, |cx| plain.read(cx).state() == &LinkState::Online);
    let plain_scope = cx.read(|cx| plain.read(cx).scope().clone());
    let (target, status) = foreground
        .block_test(cx.read(|cx| plain_scope.check_host_update(cx)))
        .unwrap();
    assert_eq!(status.version, "0.3.0");
    assert!(!status.service);
    assert_eq!(status.offer.unwrap(), None);
    let refused = foreground.block_test(cx.update(|cx| target.confirm(cx, HostAction::Restart)));
    assert!(matches!(
        refused,
        WriteOutcome::Refused(error) if error.to_string().contains("not running as a host service")
    ));
    drop(plain);

    // Pair "laptop" and turn on the host service.
    let fake = FakeInstaller::default();
    host.update(|cx| serve_host(fake.clone(), cx));
    let manage = |cmd| {
        let task = host.update(|cx| devices::local(cx, cmd));
        host.foreground_executor().block_test(task).unwrap()
    };
    manage(devices::Command::SetEnabled(true));
    let devices::Reply::Invite(invite) = manage(devices::Command::Invite) else {
        panic!("expected invite");
    };
    let (client_pipe, host_pipe) = Pipe::pair();
    let _pair_serve = host.update(|cx| serve(cx, host_pipe, "laptop".into()));
    let pairing = foreground
        .block_test(cx.update(|cx| {
            cx.spawn(async move |cx| knock(client_pipe, invite.code, "Laptop".into(), cx).await)
        }))
        .unwrap();
    manage(devices::Command::Approve {
        knock: pairing.knock.id.clone(),
    });
    foreground
        .block_test(pairing.wait(std::future::ready(true)))
        .unwrap();

    // Unpaired stranger is still refused even for HostUpdateStatus across protocols.
    let newer = Version {
        protocol: Version::current().protocol + 1,
        ..Version::current()
    };
    let raw_call = |endpoint: &str, call: Call| -> serde_json::Value {
        let (mut client_pipe, host_pipe) = Pipe::pair();
        let _served = host.update(|cx| serve(cx, host_pipe, endpoint.into()));
        let req = Request::Start {
            id: 1,
            workspace: workspace.clone(),
            version: newer.clone(),
            ticket: None,
            call: Box::new(call),
            cancelled: false,
        };
        foreground.block_test(async {
            client_pipe.send(&req).await.unwrap();
            client_pipe.recv::<serde_json::Value>().await.unwrap()["reply"].clone()
        })
    };
    assert!(
        raw_call("stranger", Call::HostUpdateStatus)
            .get("refused")
            .is_some()
    );
    let refused = raw_call("laptop", Call::RemoteInfo)["refused"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(refused.contains("Update the older one"), "{refused}");

    // Paired client on a newer protocol sees Incompatible, still fails normal calls, and updates the host.
    let (tx, mut rx) = async_mpsc::unbounded::<Pipe>();
    host.update(|cx| {
        crate::spawn(cx, async move |cx| {
            while let Some(mut client_side) = rx.next().await {
                let (mut host_in, host_pipe) = Pipe::pair();
                cx.update(|cx| serve(cx, host_pipe, "laptop".into()))
                    .detach();
                cx.spawn(async move |_| {
                    let mut first = true;
                    while let Some(mut frame) = client_side.rx.next().await {
                        if first {
                            first = false;
                            if let Ok(mut v) = decode::<serde_json::Value>(&frame)
                                && let Some(p) = v.pointer_mut("/start/version/protocol")
                            {
                                *p = serde_json::json!(Version::current().protocol + 1);
                                if let Ok(encoded) = encode(&v) {
                                    frame = encoded;
                                }
                            }
                        }
                        if host_in.tx.send(frame).await.is_err() {
                            break;
                        }
                    }
                })
                .detach();
                cx.spawn(async move |_| {
                    let mut first = true;
                    while let Some(mut frame) = host_in.rx.next().await {
                        if first {
                            first = false;
                            if let Ok(mut v) = decode::<serde_json::Value>(&frame)
                                && let Some(p) = v.get_mut("protocol")
                            {
                                *p = serde_json::json!(Version::current().protocol - 1);
                                if let Ok(encoded) = encode(&v) {
                                    frame = encoded;
                                }
                            }
                        }
                        if client_side.tx.send(frame).await.is_err() {
                            break;
                        }
                    }
                })
                .detach();
            }
        })
        .detach();
    });
    let remote = cx.update(|cx| {
        Remote::connect(
            "home".into(),
            workspace.clone(),
            move || {
                let (client, side) = Pipe::pair();
                std::future::ready(
                    tx.unbounded_send(side)
                        .map(|()| client)
                        .map_err(|_| Error::Other("closed".into())),
                )
            },
            cx,
        )
    });
    wait_until(cx, |cx| {
        matches!(remote.read(cx).state(), LinkState::Incompatible { .. })
    });
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    assert!(
        foreground
            .block_test(cx.read(|cx| scope.status(cx, "/repo".into())))
            .is_err()
    );
    let (target, status) = foreground
        .block_test(cx.read(|cx| scope.check_host_update(cx)))
        .unwrap();
    assert_eq!(status.version, "0.3.0");
    assert!(status.service);
    assert_eq!(status.offer.unwrap().as_deref(), Some("9.9.9"));
    let done = foreground.block_test(cx.update(|cx| {
        target.confirm(
            cx,
            HostAction::Install {
                version: "9.9.9".into(),
            },
        )
    }));
    assert!(matches!(done, WriteOutcome::Confirmed(())));
    assert_eq!(*fake.events.lock().unwrap(), ["install 9.9.9", "restart"]);
}

#[gpui::test]
fn a_host_service_does_not_start_desktop_update_checks(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let _dirs = boot(cx, &server, &key, Install::Deb);
    cx.update(|cx| serve_host(FakeInstaller::default(), cx));
    cx.update(start);
    cx.run_until_parked();
    cx.update(|cx| clock::sleep(cx, clock::DAY));
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(state(cx), State::Idle);
    assert_eq!(version(cx), None);
    assert!(!cx.read(|cx| Update::global(cx).read(cx).can_check()));
}
