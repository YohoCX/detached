use std::cell::RefCell;
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::{Arc, mpsc as sync};

use detached_core::backend::Part;
use detached_core::git::runner::{self, Kind, Opts};
use detached_core::git::testutil::Sandbox;
use detached_core::said::Refusal;
use detached_core::types::{CheckoutTarget, LogRefs};
use gpui::{Global, TestAppContext};

use super::serve::check_cancel;
use super::*;
use crate::activity::Activity;
#[cfg(unix)]
use crate::pty::{self, Place, Ptys};
use crate::remote::{LinkState, Remote};
use crate::update::{self, HostAction};
use crate::workspace::Workspace;

#[cfg(unix)]
#[gpui::test]
fn a_host_pty_keeps_its_shell_and_size_when_the_client_leaves(cx: &mut TestAppContext) {
    use std::cell::Cell;

    use detached_core::proc::pty::{CommandBuilder, PtySize};

    let mut host = cx.new_app();
    let host_dir = crate::boot(&mut host);
    let _client = crate::boot(cx);
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let connect = |cx: &mut TestAppContext| {
        let remote = host.read(|host| {
            cx.update(|cx| Remote::loopback("home".into(), workspace.clone(), host, cx))
        });
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        (remote, scope)
    };
    let (remote, scope) = connect(cx);
    let started = host.read(|cx| {
        let ptys = Ptys::get(cx);
        ptys.set_emulator(|_| {
            Ok(crate::pty::Emulator {
                change: Box::new(|_| {}),
                snapshot: None,
            })
        });
        let workspace = workspace.clone();
        let cwd = host_dir.path().to_path_buf();
        blocking::run(cx, move || {
            let mut command = CommandBuilder::new("/bin/sh");
            command.args([
                "-c",
                "stty -echo
                 n=0
                 while IFS= read -r line; do
                     n=$((n+1))
                     printf 'reply %s %s %s\\n' \"$n\" \"$line\" \"$(stty size)\"
                 done",
            ]);
            ptys.open_shell(Place::new(workspace, cwd), Some(command), None)
        })
    });
    let foreground = cx.foreground_executor().clone();
    let pty = HostedPty {
        id: foreground.block_test(started).unwrap(),
        boot: scope.stamp().flatten().unwrap().boot,
    };
    assert_eq!(
        host.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64()))
            .as_deref(),
        Some(host_dir.path())
    );
    assert!(cx.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64())).is_none());
    assert!(
        host.read(|cx| Ptys::get(cx).close("other", pty.id))
            .is_err()
    );

    let attach = |cx: &TestAppContext, scope: &Scope, offset| {
        let task = cx.read(|cx| scope.attach_pty(cx, &pty, offset));
        foreground.block_test(task).unwrap()
    };
    let mut link = attach(cx, &scope, 0);
    assert!(link.input().is_none());
    assert!(
        foreground
            .block_test(link.send(pty::Control::Input(vec![b'x'])))
            .is_err()
    );
    assert!(matches!(
        foreground.block_test(link.recv()).unwrap(),
        pty::Event::Ready { next: 0, .. }
    ));
    assert!(matches!(
        foreground.block_test(link.recv()).unwrap(),
        pty::Event::Leader(true)
    ));
    let oversized = || pty::Control::Input(vec![b'x'; pty::INPUT_BYTES + 1]);
    assert!(link.input().unwrap().try_send(oversized()).is_err());
    foreground.block_test(link.send(oversized())).unwrap();
    assert!(matches!(
        foreground.block_test(link.recv()).unwrap(),
        pty::Event::InputRefused(error) if error.contains("input queue is full")
    ));
    let mut viewer = attach(cx, &scope, 0);
    assert!(matches!(
        foreground.block_test(viewer.recv()).unwrap(),
        pty::Event::Ready { next: 0, .. }
    ));
    assert!(matches!(
        foreground.block_test(viewer.recv()).unwrap(),
        pty::Event::Leader(false)
    ));
    foreground
        .block_test(viewer.send(pty::Control::Input(b"observer\n".to_vec())))
        .unwrap();
    assert!(matches!(
        foreground.block_test(viewer.recv()).unwrap(),
        pty::Event::InputRefused(error) if error.contains("Another viewer")
    ));
    foreground
        .block_test(viewer.send(pty::Control::TakeControl))
        .unwrap();
    assert!(matches!(
        foreground.block_test(viewer.recv()).unwrap(),
        pty::Event::Leader(true)
    ));
    assert!(matches!(
        foreground.block_test(link.recv()).unwrap(),
        pty::Event::Leader(false)
    ));
    drop(viewer);
    assert!(matches!(
        foreground.block_test(link.recv()).unwrap(),
        pty::Event::Leader(true)
    ));
    let mut legacy = foreground.block_test(scope.open()).unwrap();
    let request = Request::AttachPty {
        workspace: workspace.clone(),
        version: Version::current(),
        ticket: scope.connection().unwrap().unwrap().ticket,
        pty: pty.id,
        offset: 0,
        snapshot_version: None,
        controls: false,
        size: None,
        from_kept: false,
    };
    foreground.block_test(legacy.send(&request)).unwrap();
    foreground
        .block_test(legacy.recv::<std::result::Result<(), String>>())
        .unwrap()
        .unwrap();
    assert!(matches!(
        foreground.block_test(legacy.recv::<pty::Event>()).unwrap(),
        pty::Event::Ready { next: 0, .. }
    ));
    let size = PtySize {
        rows: 31,
        cols: 92,
        pixel_width: 736,
        pixel_height: 496,
    };
    foreground.block_test(link.send(size.into())).unwrap();
    assert!(matches!(
        foreground.block_test(legacy.recv::<pty::Event>()).unwrap(),
        pty::Event::Changed { offset: 0, .. }
    ));
    drop(legacy);
    let send_and_read = |cx: &mut TestAppContext,
                         mut link: PtyLink,
                         input: &'static str,
                         expected: &'static str| {
        let mut writer = link.input().unwrap();
        for byte in input.bytes() {
            writer.try_send(pty::Control::Input(vec![byte])).unwrap();
        }
        let done = Rc::new(Cell::new(false));
        let finished = done.clone();
        let reply = cx.read(|cx| {
            cx.spawn(async move |_| {
                let result: Result<()> = async {
                    let mut output = Vec::new();
                    loop {
                        match link.recv().await? {
                            pty::Event::Changed {
                                change: pty::Change::Output(bytes),
                                ..
                            } => {
                                output.extend(bytes);
                                if String::from_utf8_lossy(&output).contains(expected) {
                                    return Ok(());
                                }
                            }
                            pty::Event::Exited => {
                                return Err(Error::Other(format!(
                                    "PTY exited before printing {expected}"
                                )));
                            }
                            _ => {}
                        }
                    }
                }
                .await;
                finished.set(true);
                result.map(|()| link)
            })
        });
        crate::wait_until(cx, |_| done.get());
        foreground.block_test(reply).unwrap()
    };
    let link = send_and_read(cx, link, "alpha\n", "reply 1 alpha 31 92");
    let next = link.next;
    drop(link);
    drop(remote);
    cx.update(|_| ());
    cx.run_until_parked();
    let offline = cx.read(|cx| scope.close_pty(cx, &pty));
    assert!(matches!(
        foreground.block_test(offline),
        WriteOutcome::Refused(_)
    ));

    let (_remote, scope) = connect(cx);
    let unavailable = cx.read(|cx| scope.attach_pty(cx, &pty, u64::MAX));
    assert!(matches!(
        foreground.block_test(unavailable),
        Err(AttachError::Unavailable(_))
    ));
    let mut fresh = attach(cx, &scope, 0);
    assert!(matches!(
        foreground.block_test(fresh.recv()).unwrap(),
        pty::Event::Changed { offset: 0, change: pty::Change::Resize(recorded) }
            if recorded == pty::Size::from(size)
    ));
    drop(fresh);
    let mut link = attach(cx, &scope, next);
    loop {
        match foreground.block_test(link.recv()).unwrap() {
            pty::Event::Ready {
                next: replay_end, ..
            } => {
                assert!(replay_end >= next);
                break;
            }
            pty::Event::Changed { offset, .. } => assert!(offset >= next),
            pty::Event::Exited => panic!("PTY exited during replay"),
            pty::Event::InputRefused(error) => panic!("{error}"),
            pty::Event::Leader(_) => {}
            pty::Event::Snapshot { .. } => panic!("unexpected snapshot"),
        }
    }
    let mut link = send_and_read(cx, link, "beta\n", "reply 2 beta 31 92");
    let close = cx.read(|cx| scope.close_pty(cx, &pty));
    assert!(matches!(
        foreground.block_test(close),
        WriteOutcome::Confirmed(())
    ));
    loop {
        match foreground.block_test(link.recv()).unwrap() {
            pty::Event::Exited => break,
            pty::Event::Changed { .. } => {}
            pty::Event::Ready { .. } => panic!("unexpected replay boundary"),
            pty::Event::InputRefused(error) => panic!("{error}"),
            pty::Event::Leader(_) => {}
            pty::Event::Snapshot { .. } => panic!("unexpected snapshot"),
        }
    }
    let invalid = cx.read(|cx| scope.open_pty(cx, host_dir.path().join("missing"), None));
    assert!(matches!(
        foreground.block_test(invalid),
        WriteOutcome::Refused(_)
    ));
}

struct TestWrite {
    started: usize,
    release: Option<sync::Receiver<()>>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
}

impl Global for TestWrite {}

pub(super) fn test_write(cx: &mut App, scope: &ScopeId) -> Task<Result<()>> {
    let fixture = cx.global_mut::<TestWrite>();
    fixture.started += 1;
    let release = fixture.release.take().unwrap();
    let cancelled = fixture.cancelled.clone();
    let done = Activity::global(cx).update(cx, |activity, cx| {
        activity.run_op_in(
            scope.clone(),
            "/repo",
            "Write",
            move |core, id, _| {
                let flag = core.ops.start(id);
                let _ = release.recv();
                cancelled.store(flag.load(Ordering::SeqCst), Ordering::SeqCst);
            },
            cx,
        )
    });
    cx.spawn(async move |_| {
        done.await;
        Ok(())
    })
}

#[gpui::test]
fn an_accepted_write_survives_a_lost_ack_and_reconnect_without_replay(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let _host = crate::boot(&mut host);
    let _client = crate::boot(cx);
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let (release, wait) = sync::channel();
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    host.update(|cx| {
        cx.set_global(TestWrite {
            started: 0,
            release: Some(wait),
            cancelled: cancelled.clone(),
        });
    });
    let (tx, mut pipes) = mpsc::unbounded();
    let remote = cx.update(|cx| {
        Remote::connect(
            "host".into(),
            workspace,
            move || {
                let (client, host) = Pipe::pair();
                tx.unbounded_send(host).unwrap();
                std::future::ready(Ok(client))
            },
            cx,
        )
    });
    let foreground = cx.foreground_executor().clone();
    let pipe = foreground.block_test(pipes.next()).unwrap();
    let feed = host.update(|cx| serve_local(cx, pipe));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let (scope, boot) = cx.read(|cx| {
        let route = remote.read(cx);
        let scope = route.scope().clone();
        let activity = Activity::global(cx);
        let (boot, ops) = activity.read(cx).host_ops(scope.id()).unwrap();
        assert!(ops.is_empty());
        (scope, boot.to_owned())
    });
    let old_ticket = scope.stamp().flatten().unwrap();
    let write = cx.read(|cx| scope.write_call(cx, Some(&boot), Call::TestWrite, written));
    let pipe = foreground.block_test(pipes.next()).unwrap();
    let ack = host.update(|cx| serve_local(cx, pipe));
    cx.run_until_parked();
    let id = host.read(|cx| {
        assert_eq!(cx.global::<TestWrite>().started, 1);
        Activity::global(cx).read(cx).ops[0].id
    });
    drop(ack);
    drop(feed);
    assert!(matches!(
        foreground.block_test(write),
        WriteOutcome::Unknown
    ));
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting));
    let offline = cx.read(|cx| scope.write_call(cx, Some(&boot), Call::TestWrite, written));
    assert!(matches!(
        foreground.block_test(offline),
        WriteOutcome::Refused(_)
    ));

    cx.executor().advance_clock(Duration::from_secs(1));
    let pipe = foreground.block_test(pipes.next()).unwrap();
    let _feed = host.update(|cx| serve_local(cx, pipe));
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(remote.read(cx).state(), &LinkState::Online);
        let activity = Activity::global(cx);
        let (seen, ops) = activity.read(cx).host_ops(scope.id()).unwrap();
        assert_eq!((seen, ops[0].id), (boot.as_str(), id));
        assert!(activity.read(cx).ops.is_empty());
    });

    let (mut stale, pipe) = Pipe::pair();
    let _stale = host.update(|cx| serve_local(cx, pipe));
    let outcome = foreground.block_test(async {
        stale
            .send(&Request::Start {
                id: request_id(),
                workspace: scope.id().workspace.clone(),
                version: Version::current(),
                ticket: Some(old_ticket),
                call: Box::new(Call::CancelOp { op: id }),
                cancelled: false,
            })
            .await
            .unwrap();
        stale.recv::<Response>().await.unwrap()
    });
    assert!(matches!(outcome.reply, Reply::Refused(_)));

    let cancel = cx.read(|cx| Activity::cancel_host_op(&scope, &boot, id, cx));
    let pipe = foreground.block_test(pipes.next()).unwrap();
    let _ack = host.update(|cx| serve_local(cx, pipe));
    assert!(matches!(
        foreground.block_test(cancel),
        WriteOutcome::Confirmed(())
    ));
    release.send(()).unwrap();
    crate::wait_until(&mut host, |cx| Activity::global(cx).read(cx).ops.is_empty());
    assert!(cancelled.load(Ordering::SeqCst));
    assert_eq!(host.read(|cx| cx.global::<TestWrite>().started), 1);
    cx.executor().advance_clock(blocking::FRAME);
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(
            Activity::global(cx)
                .read(cx)
                .host_ops(scope.id())
                .unwrap()
                .1
                .is_empty()
        );
    });
}

#[gpui::test]
fn a_setting_changed_right_before_the_quit_is_kept(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let core = cx.read(|cx| crate::core(cx).clone());
    let was = core.get_settings();
    cx.update(|cx| {
        let scope = Workspace::get(cx).scope().clone();
        let edit = settings::SettingsEdit::AgentEnvironments(false);
        scope.edit_settings(cx, edit).detach();
        cx.shutdown();
    });
    assert!(core.get_settings() != was);
}

#[gpui::test]
fn dropping_app_during_in_flight_writes_resolves_to_unknown(cx: &mut TestAppContext) {
    let mut local = cx.new_app();
    let _local_dir = crate::boot(&mut local);
    let (release, wait) = sync::channel();
    local.update(|cx| {
        cx.set_global(TestWrite {
            started: 0,
            release: Some(wait),
            cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        });
    });
    let local_write = local.read(|cx| {
        let scope = Workspace::get(cx).scope().clone();
        scope.write_call(cx, None, Call::TestWrite, written)
    });
    local.run_until_parked();
    drop(local);
    assert!(matches!(
        cx.foreground_executor().block_test(local_write),
        WriteOutcome::Unknown
    ));
    let _ = release.send(());

    let mut host = cx.new_app();
    let _host_dir = crate::boot(&mut host);
    let mut client = cx.new_app();
    let _client_dir = crate::boot(&mut client);
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let (tx, mut pipes) = mpsc::unbounded();
    let remote = client.update(|cx| {
        Remote::connect(
            "host".into(),
            workspace,
            move || {
                let (c, h) = Pipe::pair();
                tx.unbounded_send(h).unwrap();
                std::future::ready(Ok(c))
            },
            cx,
        )
    });
    let foreground = cx.foreground_executor();
    let pipe = foreground.block_test(pipes.next()).unwrap();
    let _feed = host.update(|cx| serve_local(cx, pipe));
    crate::wait_until(&mut client, |cx| {
        remote.read(cx).state() == &LinkState::Online
    });
    let remote_write = client.read(|cx| {
        let scope = remote.read(cx).scope().clone();
        let boot = Activity::global(cx)
            .read(cx)
            .host_ops(scope.id())
            .unwrap()
            .0
            .to_owned();
        scope.write_call(cx, Some(&boot), Call::TestWrite, written)
    });
    client.run_until_parked();
    drop(remote);
    drop(client);
    assert!(matches!(
        foreground.block_test(remote_write),
        WriteOutcome::Unknown
    ));
}

#[gpui::test]
fn dropping_app_during_local_host_update_resolves_to_unknown(cx: &mut TestAppContext) {
    struct HoldRestart {
        started: std::sync::Mutex<Option<sync::Sender<()>>>,
        release: std::sync::Mutex<Option<sync::Receiver<()>>>,
    }
    impl update::HostInstaller for HoldRestart {
        fn install(&self, _: &str, _: &detached_core::state::Cancel) -> Result<()> {
            Ok(())
        }
        fn restart(&self) -> Result<()> {
            if let Some(tx) = self.started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = self.release.lock().unwrap().take() {
                let _ = rx.recv();
            }
            Ok(())
        }
    }

    let mut local = cx.new_app();
    let _dir = crate::boot(&mut local);
    let (started_tx, started_rx) = sync::channel();
    let (release_tx, release_rx) = sync::channel();
    local.update(|cx| {
        update::serve_host(
            HoldRestart {
                started: std::sync::Mutex::new(Some(started_tx)),
                release: std::sync::Mutex::new(Some(release_rx)),
            },
            cx,
        );
    });
    let target = local.read(|cx| HostUpdateTarget {
        scope: Workspace::get(cx).scope().clone(),
        boot: None,
    });
    let task = local.update(|cx| target.confirm(cx, HostAction::Restart));
    local.run_until_parked();
    started_rx
        .recv_timeout(detached_core::testutil::scaled(Duration::from_secs(10)))
        .unwrap();
    drop(local);
    assert!(matches!(
        cx.foreground_executor().block_test(task),
        WriteOutcome::Unknown
    ));
    let _ = release_tx.send(());
}

fn boot(cx: &mut TestAppContext, sb: Sandbox) -> tempfile::TempDir {
    cx.update(|cx| crate::init(Arc::new(sb.state), cx));
    crate::wait_until(cx, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    sb.dir
}

fn history(sb: &Sandbox, count: usize) -> PathBuf {
    sb.git(sb.dir.path(), &["init", "-q", "repo"]);
    let repo = sb.path("repo");
    let mut import = String::new();
    for n in 1..=count {
        let subject = format!("host {n}");
        writeln!(
            import,
            "commit refs/heads/main\nmark :{n}\ncommitter Test <t@e> {} +0000\ndata {}\n{subject}",
            1_000_000_000 + n,
            subject.len()
        )
        .unwrap();
        if n > 1 {
            writeln!(import, "from :{}", n - 1).unwrap();
        }
        import.push('\n');
    }
    runner::run(
        &sb.state.env(),
        &repo,
        &["fast-import", "--quiet"],
        Kind::Write,
        Opts {
            input: Some(import.into_bytes()),
            ..Opts::default()
        },
    )
    .unwrap()
    .ok()
    .unwrap();
    repo
}

fn head() -> LogQuery {
    LogQuery {
        refs: LogRefs::Head,
        path: None,
        text: None,
        author: None,
    }
}

#[gpui::test]
fn loopback_reads_the_host_and_streams_in_order(cx: &mut TestAppContext) {
    const COMMITS: usize = 503;
    let host = Sandbox::new();
    let repo = history(&host, COMMITS);
    let host_head = host.git(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("host.txt"), "host").unwrap();
    let mut host_cx = cx.new_app();
    let host_dir = boot(&mut host_cx, host);
    let scope = host_cx.update(|cx| Scope::loopback("host".into(), "workspace".into(), cx));

    let mut client = Sandbox::new();
    client.git(client.dir.path(), &["init", "-q", "repo"]);
    let client_repo = client.path("repo");
    let client_head = client.commit(&client_repo, "client.txt", "client", "client");
    client.state.env.get_mut().unwrap().vars.extend([
        (
            "GIT_DIR".into(),
            client_repo.join(".git").display().to_string(),
        ),
        ("GIT_WORK_TREE".into(), client_repo.display().to_string()),
    ]);
    let client_config = client.state.config_dir.clone();
    let _client = boot(cx, client);
    let repo = repo.display().to_string();

    cx.executor().allow_parking();
    let local = Scope::local("client".into());
    let status = cx.update(|cx| local.status(cx, repo.clone()));
    assert_eq!(
        cx.foreground_executor().block_test(status).unwrap().head,
        Some(client_head)
    );
    let status = cx.update(|cx| scope.status(cx, repo.clone()));
    let status = cx.foreground_executor().block_test(status).unwrap();
    assert_eq!(status.head, Some(host_head));
    assert_eq!(status.changes[0].path, "host.txt");

    let subjects = Rc::new(RefCell::new(Vec::new()));
    let sink = subjects.clone();
    let (_query, task) = cx.update(|cx| {
        scope.log(cx, repo.clone(), head(), move |batch, cx| {
            assert_eq!(crate::core(cx).config_dir, client_config);
            sink.borrow_mut()
                .extend(batch.into_iter().map(|row| row.subject));
        })
    });
    assert!(!cx.foreground_executor().block_test(task).unwrap());
    let expected: Vec<_> = (1..=COMMITS).rev().map(|n| format!("host {n}")).collect();
    assert_eq!(*subjects.borrow(), expected);

    let (query, task) = cx.update(|cx| {
        scope.log(cx, repo, head(), |_, _| {
            panic!("cancelled log emitted rows")
        })
    });
    drop(query);
    assert!(matches!(
        cx.foreground_executor().block_test(task),
        Err(Error::Cancelled)
    ));

    let missing = host_dir.path().join("missing").display().to_string();
    let (_query, task) = cx.update(|cx| {
        scope.log(cx, missing, head(), |_, _| {
            panic!("failed log emitted rows")
        })
    });
    assert!(matches!(
        cx.foreground_executor().block_test(task),
        Err(Error::Other(message)) if message.contains("missing")
    ));
}

#[gpui::test]
fn dropping_a_started_query_sends_its_request_id(cx: &mut TestAppContext) {
    let (client, mut host) = Pipe::pair();
    let pipe = RefCell::new(Some(client));
    let scope = Scope::remote("host".into(), "workspace".into(), move || {
        std::future::ready(Ok(pipe.borrow_mut().take().unwrap()))
    });
    let (query, task) = cx.update(|cx| scope.log(cx, "repo".into(), head(), |_, _| {}));
    let foreground = cx.foreground_executor();
    let request = foreground.block_test(host.rx.next()).unwrap();
    assert!(matches!(
        decode::<Request>(&request).unwrap(),
        Request::Start { id, workspace, cancelled: false, .. }
            if id == query.id && workspace == "workspace"
    ));
    let id = query.id;
    drop(query);
    let cancel = foreground.block_test(host.rx.next()).unwrap();
    check_cancel(&cancel, id).unwrap();
    let reply = Response {
        id,
        reply: Reply::Cancelled,
    };
    foreground
        .block_test(host.tx.send(encode(&reply).unwrap()))
        .unwrap();
    assert!(matches!(foreground.block_test(task), Err(Error::Cancelled)));
}

#[gpui::test]
fn a_refusal_an_older_host_says_in_words_is_told_apart(cx: &mut TestAppContext) {
    let (client, mut host) = Pipe::pair();
    let pipe = RefCell::new(Some(client));
    let scope = Scope::remote("host".into(), "workspace".into(), move || {
        std::future::ready(Ok(pipe.borrow_mut().take().unwrap()))
    });
    let (query, task) = cx.update(|cx| scope.log(cx, "repo".into(), head(), |_, _| {}));
    let words = "Confirm recreating the missing worktrees: api";
    let reply = Response {
        id: query.id,
        reply: Reply::Refused(words.into()),
    };
    let foreground = cx.foreground_executor();
    foreground
        .block_test(host.tx.send(encode(&reply).unwrap()))
        .unwrap();
    assert!(matches!(
        foreground.block_test(task),
        Err(Error::Refused(why @ Refusal::Recreate(_))) if *why == *words
    ));
}

#[gpui::test]
fn an_edit_this_version_does_not_know_is_refused_in_words(cx: &mut TestAppContext) {
    let said = detached_core::testutil::logged();
    let _app = crate::boot(cx);
    let (mut client, host) = Pipe::pair();
    let _served = cx.update(|cx| serve_local(cx, host));
    let known = Request::Start {
        id: 7,
        workspace: "workspace".into(),
        version: Version::current(),
        ticket: None,
        call: Box::new(Call::CancelOp { op: 1 }),
        cancelled: false,
    };
    let mut older = serde_json::to_value(&known).unwrap();
    older["start"]["call"] = serde_json::json!({"EditSharing": {"AddIdentity": "me@example.com"}});
    let answer = cx.foreground_executor().block_test(async {
        client.send(&older).await.unwrap();
        client.recv::<Response>().await.unwrap()
    });
    assert_eq!(answer.id, 7);
    assert!(matches!(answer.reply, Reply::Refused(why) if why.contains("does not do that")));
    assert!(said().contains(" warn  call    Refused EditSharing of this machine: "));
}

#[gpui::test]
fn incompatible_version_calls_name_both_builds(cx: &mut TestAppContext) {
    let _app = crate::boot(cx);
    let old = Version {
        protocol: Version::current().protocol - 1,
        build: "0.10.0".into(),
        ..Version::current()
    };
    let want = old.mismatch(&Version::current());

    let (mut client, host) = Pipe::pair();
    let _served = cx.update(|cx| serve_local(cx, host));
    let devices: std::result::Result<crate::remote::devices::Reply, String> =
        cx.foreground_executor().block_test(async {
            client
                .send(&Request::Devices {
                    version: old.clone(),
                    command: crate::remote::devices::Command::List,
                })
                .await
                .unwrap();
            client.recv().await.unwrap()
        });
    assert_eq!(devices.err().as_deref(), Some(want.as_str()));

    let (mut client, host) = Pipe::pair();
    let _served = cx.update(|cx| serve_local(cx, host));
    let start: Response = cx.foreground_executor().block_test(async {
        client
            .send(&Request::Start {
                id: 9,
                workspace: "workspace".into(),
                version: old,
                ticket: None,
                call: Box::new(Call::CancelOp { op: 1 }),
                cancelled: false,
            })
            .await
            .unwrap();
        client.recv().await.unwrap()
    });
    assert!(matches!(start.reply, Reply::Refused(why) if why == want));
}

#[gpui::test]
fn findings_of_a_repository_outside_the_workspace_are_not_touched_from_afar(
    cx: &mut TestAppContext,
) {
    let _app = crate::boot(cx);
    let (repo, task, run) = ("/elsewhere".into(), "feat".into(), "1".into());
    let run = CouncilRef { repo, task, run };
    let action = CouncilAction::Seen;
    let call = Call::CouncilAction { run, action };
    let scope = ScopeId::local("workspace".into());
    let done = cx.update(|cx| super::council::edit(call, &scope, true, cx));
    let why = cx.foreground_executor().block_test(done).err().unwrap();
    assert!(why.to_string().contains("outside this workspace"), "{why}");
}

#[test]
fn frames_require_one_complete_payload() {
    let mut bytes = encode(&Request::Cancel { id: 7 }).unwrap();
    check_cancel(&bytes, 7).unwrap();
    assert!(check_cancel(&bytes, 8).is_err());
    assert!(decode::<Request>(&bytes[..bytes.len() - 1]).is_err());
    bytes.push(0);
    assert!(decode::<Request>(&bytes).is_err());
}

#[test]
fn a_file_goes_as_its_text_a_picture_or_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let repo = [dir.path().join("repo").display().to_string()];
    std::fs::create_dir(&repo[0]).unwrap();
    let load = |name: &str, size: usize, byte: u8| {
        let path = dir.path().join(name);
        std::fs::write(&path, vec![byte; size]).unwrap();
        Attachment::load(&path, &repo).unwrap()
    };
    for (name, size, byte, goes) in [
        ("repo/notes.txt", 5, b'a', "text"),
        ("repo/long.txt", 100_001, b'a', "link"),
        ("repo/nul.dat", 5, 0, "link"),
        ("repo/latin.txt", 5, 0xff, "link"),
        ("shot.PNG", 5, 1, "picture"),
    ] {
        let file = load(name, size, byte);
        let is = match file.part {
            Part::Image { .. } => "picture",
            Part::File { text: Some(_), .. } => "text",
            Part::File { .. } => "link",
        };
        assert_eq!((is, file.size), (goes, size), "{name}");
        assert_eq!(file.outside, !name.starts_with("repo"), "{name}");
    }
    assert!(Attachment::load(dir.path(), &repo).is_err());
}

fn write_codex_rollout(sb: &Sandbox, id: &str, cwd: &str, message: &str) {
    let dir = sb.path("codex/sessions");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("rollout-2026-11-23T12-00-00-{id}.jsonl"));
    let meta = serde_json::json!({"type": "session_meta", "payload": {"cwd": cwd}});
    let turn = serde_json::json!({
        "type": "event_msg",
        "payload": {"type": "user_message", "message": message}
    });
    std::fs::write(file, format!("{meta}\n{turn}\n")).unwrap();
}

#[gpui::test]
fn unarchiving_a_chat_whose_folder_is_gone_is_refused(cx: &mut TestAppContext) {
    use detached_core::chat_index;

    let sb = Sandbox::new();
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("CODEX_HOME".into(), sb.path("codex").display().to_string()));
    let gone = sb.path("gone");
    std::fs::create_dir_all(&gone).unwrap();
    let gone_str = gone.display().to_string();
    let id = "00000000-0000-0000-0000-000000000001";
    write_codex_rollout(&sb, id, &gone_str, "Hello");
    chat_index::created_in(&sb.state, id, "codex", Some(&gone_str)).unwrap();
    chat_index::archive(&sb.state, id, true).unwrap();
    std::fs::remove_dir_all(&gone).unwrap();

    let _dir = boot(cx, sb);
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let edit = HistoryEdit {
        provider: "codex".into(),
        repo: gone_str,
        id: id.into(),
        archived: Some(false),
    };
    let task = cx.read(|cx| scope.edit_chat_history(cx, edit));
    let err = cx
        .foreground_executor()
        .block_test(task)
        .unwrap_err()
        .to_string();
    assert_eq!(err, "Its folder is gone, the conversation can only be read");
    let core = cx.read(|cx| crate::core(cx).clone());
    assert!(chat_index::index(&core)[id].archived);
}

#[gpui::test]
fn opening_a_mission_chat_does_not_fall_back_to_a_blank_chat_when_its_past_chat_cannot_open(
    cx: &mut TestAppContext,
) {
    use detached_core::chat_index::{self, Home};
    use detached_core::sessions;

    let sb = Sandbox::new();
    {
        let mut env = sb.state.env.write().unwrap();
        env.vars
            .push(("CODEX_HOME".into(), sb.path("codex").display().to_string()));
        env.vars.push((
            "CLAUDE_CONFIG_DIR".into(),
            sb.path("claude").display().to_string(),
        ));
    }
    let (ws, empty_set) = sessions::new_mission(&sb.state, None).unwrap();
    let (_, disabled_set) = sessions::new_mission(&sb.state, Some(&ws)).unwrap();
    let (_, missing_set) = sessions::new_mission(&sb.state, Some(&ws)).unwrap();

    let disabled_dir = sessions::chat_root(&sb.state, &ws, &disabled_set.id)
        .unwrap()
        .join("c1");
    std::fs::create_dir_all(&disabled_dir).unwrap();
    let disabled_cwd = disabled_dir.display().to_string();
    let disabled_id = "00000000-0000-0000-0000-000000000002";
    write_codex_rollout(&sb, disabled_id, &disabled_cwd, "Earlier");
    chat_index::created_in(&sb.state, disabled_id, "codex", Some(&disabled_cwd)).unwrap();
    chat_index::place(
        &sb.state,
        disabled_id,
        &disabled_cwd,
        Home {
            workspace: ws.clone(),
            session: disabled_set.id.clone(),
            provider: Some("codex".into()),
            ..Home::default()
        },
    )
    .unwrap();

    let missing_dir = sessions::chat_root(&sb.state, &ws, &missing_set.id)
        .unwrap()
        .join("c2");
    std::fs::create_dir_all(&missing_dir).unwrap();
    let missing_cwd = missing_dir.display().to_string();
    let missing_id = "00000000-0000-0000-0000-000000000003";
    chat_index::created_in(&sb.state, missing_id, "claude", Some(&missing_cwd)).unwrap();
    chat_index::place(
        &sb.state,
        missing_id,
        &missing_cwd,
        Home {
            workspace: ws.clone(),
            session: missing_set.id.clone(),
            provider: Some("claude".into()),
            ..Home::default()
        },
    )
    .unwrap();

    let _dir = boot(cx, sb);
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let open = |workset: &str, cx: &mut TestAppContext| {
        let task = cx.read(|cx| {
            scope.open_chat(
                cx,
                OpenChat::New {
                    workset: workset.into(),
                    repo: None,
                    prompt: None,
                },
            )
        });
        cx.foreground_executor().block_test(task)
    };

    let err = open(&disabled_set.id, cx).err().unwrap().to_string();
    assert_eq!(err, "This agent is disabled on the host");
    cx.read(|cx| {
        assert!(
            crate::chat::all(scope.id(), cx).all(|c| !c.read(cx).owned_by(&ws, &disabled_set.id))
        );
    });

    let err = open(&missing_set.id, cx).err().unwrap().to_string();
    assert_eq!(err, "The conversation is no longer available");
    cx.read(|cx| {
        assert!(
            crate::chat::all(scope.id(), cx).all(|c| !c.read(cx).owned_by(&ws, &missing_set.id))
        );
    });

    let opened = open(&empty_set.id, cx).unwrap();
    assert_eq!(opened.workset, empty_set.id);
}

#[gpui::test]
fn a_checkout_is_seen_while_it_runs(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let done = cx.update(|cx| {
        let scope = Workspace::get(cx).scope().clone();
        let to = BranchEdit::Checkout(CheckoutTarget::Local {
            name: "main".into(),
        });
        let done = super::repos::edit_branch("/nowhere".into(), to, scope.id(), cx);
        let ops = &Activity::global(cx).read(cx).ops;
        let seen: Vec<_> = ops.iter().map(|op| &*op.label).collect();
        assert_eq!(seen, ["Checkout"]);
        done
    });
    assert!(cx.foreground_executor().block_test(done).is_err());
}

#[gpui::test]
fn a_silent_tracker_leaves_common_reads_free(cx: &mut TestAppContext) {
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
    use detached_core::tracker::TrackerSource;

    assert!(!Call::JiraRead(JiraRead::Sources).asks());
    assert!(Call::JiraRead(JiraRead::Projects).asks());
    let forge = |read| Call::Forge {
        repo: String::new(),
        read,
    };
    assert!(forge(ForgeRead::CurrentMr).asks());
    assert!(!forge(ForgeRead::PipelineHosts).asks());

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let accepted = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let (seen, done) = (accepted.clone(), stop.clone());
    let server = std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            if done.load(Ordering::SeqCst) {
                break;
            }
            seen.fetch_add(1, Ordering::SeqCst);
            held.push(stream);
        }
    });

    let sb = Sandbox::new();
    let account = jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: format!("http://{addr}"),
            email: "dev@example.com".into(),
            label: "Silent".into(),
            token: Some("token".into()),
        },
    )
    .unwrap();
    let file = sb.path("notes.txt");
    std::fs::write(&file, "still responsive").unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.executor().allow_parking();
    cx.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(cx, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });

    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let source = TrackerSource::Jira {
        account_id: account.id,
    };
    let reads: Vec<_> = (0..blocking::THREADS)
        .map(|i| {
            let source = source.clone();
            cx.read(|cx| {
                scope.jira_read(
                    cx,
                    JiraRead::IssueDetail {
                        source: Some(source),
                        key: format!("DET-{i}"),
                    },
                    |view| match view {
                        JiraView::IssueDetail(detail) => Some(detail),
                        _ => None,
                    },
                )
            })
        })
        .collect();
    crate::wait_until(cx, |_| accepted.load(Ordering::SeqCst) == 4);

    let read =
        cx.read(|cx| scope.read_file(cx, FileSource::Loose(file.display().to_string()), false));
    let file_read = cx.foreground_executor().block_test(read).unwrap();
    assert!(matches!(file_read.data, FileData::Content(_)));
    assert_eq!(accepted.load(Ordering::SeqCst), 4);

    drop(reads);
    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    server.join().unwrap();
    crate::wait_until(cx, blocking::idle);
}

#[gpui::test]
fn images_and_report_chunks_use_base64_for_current_peers_and_arrays_for_older_ones(
    cx: &mut TestAppContext,
) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let sample: Vec<u8> = (0..=255).collect();
    std::fs::write(repo.join("pic.png"), &sample).unwrap();
    std::fs::write(repo.join("report.html"), r#"<img src="pic.png">"#).unwrap();
    let repo_str = repo.display().to_string();
    let (workspace, _) =
        detached_core::api::add_folder_in(&sb.state, None, repo_str.clone()).unwrap();
    let report = detached_core::report::Source {
        session: String::new(),
        path: repo.join("report.html").display().to_string(),
    };
    let manifest = detached_core::report::manifest(&sb.state, &workspace, &report).unwrap();
    let part = manifest
        .parts
        .into_iter()
        .find(|p| p.path == "pic.png")
        .unwrap();
    let _dir = boot(cx, sb);

    let (mut feed, server) = Pipe::pair();
    let _feed = cx.update(|cx| serve_local(cx, server));
    let ticket: Ticket = cx.foreground_executor().block_test(async {
        feed.send(&Request::Subscribe {
            workspace: workspace.clone(),
            version: Version::current(),
        })
        .await
        .unwrap();
        let _: serde_json::Value = feed.recv().await.unwrap();
        let first: serde_json::Value = feed.recv().await.unwrap();
        feed.send(&0u64).await.unwrap();
        serde_json::from_value(first["ticket"].clone()).unwrap()
    });

    let old = Version {
        build: "0.11.3".into(),
        level: 1,
        ..Version::current()
    };
    let bytes = |reply| match reply {
        Reply::FileRead(FileRead {
            data: FileData::Image(bytes),
            ..
        }) => bytes,
        Reply::ReportChunk(bytes) => bytes,
        _ => panic!("unexpected reply"),
    };
    let encoded = detached_core::base64::encode(&sample);
    for (peer, version) in [("current", Version::current()), ("0.11.3", old)] {
        for name in ["image", "report"] {
            let call = match name {
                "image" => Call::ReadFile {
                    source: FileSource::Repo {
                        repo: repo_str.clone(),
                        rev: None,
                        path: "pic.png".into(),
                    },
                    image: true,
                },
                _ => Call::ReportChunk {
                    report: report.clone(),
                    part: part.clone(),
                    offset: 0,
                },
            };
            let (mut client, server) = Pipe::pair();
            let _served = cx.update(|cx| serve_local(cx, server));
            let raw: serde_json::Value = cx.foreground_executor().block_test(async {
                client
                    .send(&Request::Start {
                        id: 1,
                        workspace: workspace.clone(),
                        version: version.clone(),
                        ticket: Some(ticket.clone()),
                        call: Box::new(call),
                        cancelled: false,
                    })
                    .await
                    .unwrap();
                client.recv().await.unwrap()
            });
            let wire = match name {
                "image" => &raw["reply"]["fileRead"]["data"]["Image"],
                _ => &raw["reply"]["reportChunk"],
            };
            if version.reads_base64() {
                assert_eq!(wire.as_str(), Some(encoded.as_str()), "{peer} {name}");
            } else {
                let nums: Vec<u8> = wire
                    .as_array()
                    .unwrap_or_else(|| panic!("{peer} {name}: expected array, got {wire}"))
                    .iter()
                    .map(|n| u8::try_from(n.as_u64().unwrap()).unwrap())
                    .collect();
                assert_eq!(nums, sample, "{peer} {name}");
            }
            let decoded: Response = serde_json::from_value(raw).unwrap();
            assert_eq!(bytes(decoded.reply), sample, "{peer} {name}");
        }
    }

    for raw in [
        serde_json::json!({"fileRead": {"data": {"Image": ""}}}),
        serde_json::json!({"fileRead": {"data": {"Image": []}}}),
        serde_json::json!({"reportChunk": ""}),
        serde_json::json!({"reportChunk": []}),
    ] {
        assert!(bytes(serde_json::from_value(raw).unwrap()).is_empty());
    }
    for bad in [
        serde_json::json!({"fileRead": {"data": {"Image": "not!base64"}}}),
        serde_json::json!({"reportChunk": "not!base64"}),
        serde_json::json!({"reportChunk": 42}),
    ] {
        assert!(serde_json::from_value::<Reply>(bad).is_err());
    }
    drop(feed);
}
