use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::common::*;
use detached_app::remote::{self, PathInfo};
use detached_core::api;
use detached_core::error::Error;
use detached_remote::{PathKind, RelayIdentity, SecretKey};
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, Task, TestAppContext, VisualTestContext};
use kernel::calls::{self, Pipe};
use kernel::remote::devices::{self, Access, Command, Reply};
use kernel::remote::{LinkState, Remote, Version, knock};
use kernel::workspace::Workspace;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn desc(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.description().map(String::from))
}

fn assert_tooltip(cx: &mut VisualTestContext, id: impl Into<ElementId>, want: &str) {
    cx.update(|w, cx| w.hover(id.into(), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|t| {
                t.visible() && t.path().contains(&"tooltip-popup".into()) && t.text().contains(want)
            }),
            "missing tooltip containing {want:?}"
        );
    });
}

fn frame(value: &impl serde::Serialize) -> Vec<u8> {
    let mut bytes = vec![0; 4];
    serde_json::to_writer(&mut bytes, value).unwrap();
    let len = bytes.len() - 4;
    bytes[..4].copy_from_slice(&(len as u32).to_be_bytes());
    bytes
}

fn boot_host(
    cx: &mut TestAppContext,
    seed: impl FnOnce(&Sandbox),
) -> (TestAppContext, tempfile::TempDir, String) {
    let host = cx.new_app();
    let sb = Sandbox::new();
    let folder = sb.path("repos");
    std::fs::create_dir(&folder).unwrap();
    api::add_folder(&sb.state, None, folder.display().to_string()).unwrap();
    seed(&sb);
    let workspace = api::get_settings(&sb.state).workspaces[0].id.clone();
    let Sandbox { dir, state } = sb;
    let core = Arc::new(state);
    host.executor().allow_parking();
    host.update(|cx| kernel::init(core, cx));
    (host, dir, workspace)
}

fn host_device_pipe(
    host: &TestAppContext,
    endpoint: &str,
) -> (
    Task<()>,
    impl Fn() -> std::future::Ready<detached_core::error::Result<Pipe>> + Clone + use<>,
) {
    let (tx, mut rx) = mpsc::unbounded();
    let endpoint = endpoint.to_owned();
    let accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let endpoint = endpoint.clone();
                cx.update(|cx| calls::serve(cx, pipe, endpoint)).detach();
            }
        })
    });
    (accept, move || std::future::ready(open_test_pipe(&tx)))
}

fn manage(host: &TestAppContext, command: Command) -> Reply {
    let task = host.update(|cx| devices::local(cx, command));
    host.foreground_executor().block_test(task).unwrap()
}

#[gpui_kit::test]
fn interrupted_finish_resumes_the_hosts_journal_after_client_restart(cx: &mut TestAppContext) {
    check_lost_finish_reply(cx, false);
}

#[gpui_kit::test]
fn retry_after_a_lost_final_finish_reply_only_reads_the_completed_journal(cx: &mut TestAppContext) {
    check_lost_finish_reply(cx, true);
}

fn check_lost_finish_reply(cx: &mut TestAppContext, final_reply: bool) {
    use detached_core::sessions::{self, finish};

    let mut session = String::new();
    let (host, _profile, ws) = boot_host(cx, |sb| {
        let workspace = sb.state.get_settings().workspaces[0].id.clone();
        session = sessions::new_mission(&sb.state, Some(&workspace))
            .unwrap()
            .1
            .id;
    });
    let host_core = host.read(|cx| kernel::core(cx).clone());
    let mut app = open_app(cx);
    let local_workspace = app.workspace(|w, _| w.scope().id().workspace.clone());
    let interrupt = Rc::new(Cell::new(false));
    let armed = interrupt.clone();
    let write_count = Rc::new(Cell::new(0));
    let writes = write_count.clone();
    let (pipes_tx, mut pipes_rx) = mpsc::unbounded::<(Pipe, bool)>();
    let _accept = host.update(|cx| {
        let writes = writes.clone();
        kernel::spawn(cx, async move |cx| {
            while let Some((mut pipe, arm)) = pipes_rx.next().await {
                if arm {
                    let writes = writes.clone();
                    cx.update(|cx| {
                        kernel::spawn(cx, async move |cx| {
                            let Some(start) = pipe.rx.next().await else {
                                return;
                            };
                            let request: serde_json::Value =
                                serde_json::from_slice(&start[4..]).unwrap();
                            let record_step =
                                request.pointer("/start/call/editFinish/Record").is_some();
                            if record_step {
                                writes.set(writes.get() + 1);
                            }
                            let (mut upstream, host) = Pipe::pair();
                            let _serving = cx.update(|cx| calls::serve_local(cx, host));
                            upstream.tx.send(start).await.unwrap();
                            while let Some(reply) = upstream.rx.next().await {
                                let response: serde_json::Value =
                                    serde_json::from_slice(&reply[4..]).unwrap();
                                // Lose the acknowledgement only after the host has journaled its first step.
                                if record_step
                                    && response
                                        .pointer("/reply/finishRecord")
                                        .is_some_and(|r| !final_reply || !r["completed"].is_null())
                                {
                                    break;
                                }
                                if pipe.tx.send(reply).await.is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                    });
                } else {
                    cx.update(|cx| calls::serve_local(cx, pipe)).detach();
                }
            }
        })
    });
    let remote = app.update(|_, cx| {
        Remote::connect(
            "finish-host".into(),
            ws.clone(),
            move || {
                let (client, pipe) = Pipe::pair();
                std::future::ready(
                    pipes_tx
                        .unbounded_send((pipe, armed.get()))
                        .map(|()| client)
                        .map_err(|_| Error::Other("host closed".into())),
                )
            },
            cx,
        )
    });
    wait_until(&mut app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| remote::switch_to_host(remote.clone(), cx));
    wait_until(&mut app, |app| {
        app.workspace(|w, _| {
            w.sessions_in(w.scope().id())
                .iter()
                .any(|s| s.id == session)
        })
    });
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "work.finishAll"));
    wait_until(&mut app, |app| app.find("work.finish.start").is_some());
    interrupt.set(true);
    app.click("work.finish.start");
    wait_until(&mut app, |app| app.find("work.finish.error").is_some());
    let before = finish::list(&host_core, &ws).unwrap().remove(0);
    if final_reply {
        assert!(before.completed.is_some());
        let total = write_count.get();
        assert_eq!(total, before.jobs.len());
        assert_eq!(
            label(&mut app, "work.finish.start").as_deref(),
            Some("Go on")
        );
        app.click("work.finish.start");
        wait_until(&mut app, |app| app.find("work.finish.start").is_none());
        assert!(app.find("work.finish.error").is_none());
        assert_eq!(
            write_count.get(),
            total,
            "Retry wrote a step already confirmed by the host"
        );
        let records = finish::list(&host_core, &ws).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].completed, before.completed);
        assert_eq!(records[0].id, before.id);
        return;
    }
    assert!(before.completed.is_none());
    assert_eq!(before.results.len(), 1);
    assert!(matches!(
        before.results.get(&format!("archive:{session}")),
        Some(finish::Outcome::Confirmed(_))
    ));
    assert!(
        sessions::get(&host_core, &ws, &session)
            .unwrap()
            .archived
            .is_some()
    );
    assert!(
        before
            .jobs
            .iter()
            .any(|job| matches!(job, finish::Job::Archive { session: id, .. } if *id == session))
    );
    let TestApp { cx: old_window, sb } = app;
    drop(old_window);
    drop(remote);
    let mut restarted = cx.new_app();
    let mut app = boot_app(&mut restarted, &sb);
    let online = host.read(|server| {
        app.update(|_, cx| Remote::loopback("finish-host".into(), ws.clone(), server, cx))
    });
    wait_until(&mut app, |app| {
        app.update(|_, cx| online.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| remote::switch_to_host(online.clone(), cx));
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "work.history"));
    let resume = format!("work.history.resume.{}", before.id);
    wait_until(&mut app, |app| app.find(resume.clone()).is_some());
    app.click(resume);
    assert_eq!(
        label(&mut app, "work.finish.start").as_deref(),
        Some("Go on")
    );
    app.click("work.finish.start");
    wait_until(&mut app, |_| {
        finish::list(&host_core, &ws)
            .is_ok_and(|r| r.first().is_some_and(|r| r.completed.is_some()))
    });
    let records = finish::list(&host_core, &ws).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, before.id);
    assert!(
        sessions::get(&host_core, &ws, &session)
            .unwrap()
            .archived
            .is_some()
    );
    assert!(
        finish::list(&sb.state, &local_workspace)
            .unwrap()
            .is_empty()
    );
}

#[gpui_kit::test]
fn local_has_no_host_chip_and_switcher_groups_hosts_and_opens_connect_sheet(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "local-app");
    });
    assert!(cx.find("title.host").is_none());
    assert_eq!(desc(cx, "workspaces").as_deref(), Some("local"));
    assert!(cx.find("shell.linkBanner").is_none());

    // Mod+O opens Places, with Connect a device… visible at open (no Back).
    cx.press("secondary-o");
    assert!(cx.find("places").is_some());
    assert!(cx.find("overlay.back").is_none());
    let connect_ix = (0..4usize)
        .find(|&i| label(cx, ("places.row", i)).as_deref() == Some("Connect a device…"))
        .expect("Connect a device… row visible at open");

    cx.press("escape");
    assert!(cx.find("places").is_none());

    // Clicking "Connect a device…" in Places opens Connect sheet directly.
    cx.click("workspaces");
    assert!(cx.find("places").is_some());
    cx.click(("places.row", connect_ix));
    assert!(cx.find("places").is_none());
    assert!(cx.find("remote.connect.sheet").is_some());
    assert!(cx.find("remote.connect.computer").is_some());

    cx.press("escape");
    assert!(cx.find("remote.connect.sheet").is_none());

    cx.press("secondary-shift-c");
    assert!(cx.find("remote.connect.sheet").is_none());
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
    settle(cx);
    assert!(cx.find("remote.connect.sheet").is_some());
    cx.press("escape");
    assert!(cx.find("remote.connect.sheet").is_none());
}

#[gpui_kit::test]
fn host_chip_and_banner_cover_connecting_direct_and_relayed_states(cx: &mut TestAppContext) {
    let (host, _host_dir, home) = boot_host(cx, |sb| {
        repo(sb, "host-app");
    });
    let mut cx = open_app_with(cx, |sb| {
        repo(sb, "local-app");
    });

    let held = Rc::new(RefCell::new(Vec::<Pipe>::new()));
    let hold = held.clone();
    let pending = cx.update(|_, cx| {
        let remote = Remote::connect(
            "pending-host".into(),
            "ws".into(),
            move || {
                let (client, server) = Pipe::pair();
                hold.borrow_mut().push(server);
                std::future::ready(Ok(client))
            },
            cx,
        );
        remote::register_host("Studio · linux".into(), remote.clone(), cx);
        remote
    });
    assert_eq!(
        cx.update(|_, cx| pending.read(cx).state().clone()),
        LinkState::Connecting
    );

    cx.press("secondary-o");
    assert_eq!(
        label(&mut cx, "places.machine.host.pending-host").as_deref(),
        Some("Studio · linux")
    );
    assert!(
        desc(&mut cx, "places.machine.host.pending-host")
            .unwrap_or_default()
            .contains("connecting")
    );
    cx.click(("places.row", 1usize));

    assert!(cx.find("title.host").is_none());
    assert_eq!(
        label(&mut cx, "workspaces").as_deref(),
        Some("Studio · linux · connecting…")
    );
    assert_eq!(desc(&mut cx, "workspaces").as_deref(), Some("connecting"));
    assert!(
        label(&mut cx, "shell.linkBanner")
            .unwrap_or_default()
            .contains("Connecting to Studio · linux")
    );
    assert!(cx.find("shell.hostDown").is_none());
    assert!(cx.find("shell.hostRevoked").is_none());

    cx.click("rail.overview");
    assert!(cx.find("overview.empty").is_none());
    assert!(cx.find("overview.newMission").is_none());

    let online = host.read(|server| {
        cx.update(|_, cx| {
            let remote = Remote::loopback("home-host".into(), home.clone(), server, cx);
            remote::register_host("Home · linux".into(), remote.clone(), cx);
            remote
        })
    });
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| online.read(cx).state() == &LinkState::Online)
    });
    cx.update(|_, cx| {
        remote::set_host_path(
            "home-host",
            Some(PathInfo {
                kind: PathKind::Direct,
                latency_ms: Some(9),
            }),
            cx,
        );
        remote::switch_to_host(online.clone(), cx);
    });
    settle(&cx);

    assert_eq!(
        label(&mut cx, "workspaces").as_deref(),
        Some("Home · linux / Default · 9 ms")
    );
    assert_eq!(desc(&mut cx, "workspaces").as_deref(), Some("direct"));
    assert!(
        cx.find("shell.linkBanner").is_none(),
        "direct has no banner"
    );

    // Host settings open via "⋯" menu on the machine header in Places.
    cx.click("workspaces");
    cx.click("places.machine.more.home-host");
    cx.update(|w, cx| assert!(ui::menu::pick("Manage devices…", w, cx)));
    assert!(
        cx.find("settings").is_some(),
        "Manage devices… in Places opens Settings"
    );
    cx.press("escape");
    assert!(cx.find("settings").is_none());

    cx.update(|_, cx| {
        remote::set_host_path(
            "home-host",
            Some(PathInfo {
                kind: PathKind::Relayed,
                latency_ms: Some(48),
            }),
            cx,
        );
    });
    settle(&cx);
    assert_eq!(
        label(&mut cx, "workspaces").as_deref(),
        Some("Home · linux / Default · relay · 48 ms")
    );
    assert_eq!(desc(&mut cx, "workspaces").as_deref(), Some("relayed"));
    assert!(cx.find("shell.linkBanner").is_none(), "relay has no banner");
    assert_tooltip(&mut cx, "workspaces", "Online · via relay 48 ms");

    cx.click("workspaces");
    assert!(
        desc(&mut cx, "places.machine.host.home-host")
            .unwrap_or_default()
            .contains("relay · 48 ms")
    );
    assert_tooltip(
        &mut cx,
        "places.machine.host.home-host",
        "Online · via relay 48 ms",
    );
    cx.click(("places.row", 0usize));
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().is_local())
    });
    assert_eq!(desc(&mut cx, "workspaces").as_deref(), Some("local"));
    assert!(cx.find("shell.linkBanner").is_none());
}

#[gpui_kit::test]
fn reconnecting_down_cached_read_and_retry_show_last_seen_and_live_work(cx: &mut TestAppContext) {
    let mut host_repo = String::new();
    let mut gate_file = std::path::PathBuf::new();
    let (host, _host_dir, home) = boot_host(cx, |sb| {
        host_repo = repo(sb, "host-app")
            .canonicalize()
            .unwrap()
            .display()
            .to_string();
        claude(sb, &detached_core::testutil::claude::fake());
        gate_file = sb.path("claude/down-gate");
    });
    let mut cx = open_app(cx);

    let online = Rc::new(Cell::new(true));
    let feeds = Rc::new(RefCell::new(
        Vec::<Task<detached_core::error::Result<()>>>::new(),
    ));
    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    let served = feeds.clone();
    let _accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let task = cx.update(|cx| calls::serve_local(cx, pipe));
                served.borrow_mut().push(task);
            }
        })
    });

    let flag = online.clone();
    let remote = cx.update(|_, cx| {
        let remote = Remote::connect(
            "home-drop".into(),
            home.clone(),
            move || {
                if !flag.get() {
                    return std::future::ready(Err(Error::Other("offline".into())));
                }
                std::future::ready(open_test_pipe(&tx))
            },
            cx,
        );
        remote::register_host("Home · linux".into(), remote.clone(), cx);
        remote::set_host_path(
            "home-drop",
            Some(PathInfo {
                kind: PathKind::Direct,
                latency_ms: Some(9),
            }),
            cx,
        );
        remote
    });
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    cx.update(|_, cx| remote::switch_to_host(remote.clone(), cx));
    settle(&cx);

    let _host_chat = host.update(|cx| {
        let chat = kernel::chat::local(
            home.clone(),
            detached_core::sessions::MAIN.into(),
            host_repo.clone(),
            0,
            vec![],
            cx,
        );
        chat.update(cx, |c, cx| {
            assert!(c.send("wait down-gate; say done", cx));
        });
        chat
    });
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| {
            let scope = Workspace::get(cx).scope().id();
            kernel::chat::all(scope, cx)
                .any(|c| c.read(cx).state(cx) == kernel::chat::State::Working)
        })
    });

    online.set(false);
    feeds.borrow_mut().clear();
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Reconnecting)
    });
    assert_eq!(
        label(&mut cx, "workspaces").as_deref(),
        Some("Home · linux / Default · reconnecting…")
    );
    assert_eq!(desc(&mut cx, "workspaces").as_deref(), Some("reconnecting"));
    let banner = label(&mut cx, "shell.linkBanner").unwrap_or_default();
    assert!(banner.contains("Reconnecting to Home · linux"), "{banner}");
    assert!(banner.contains("Reading cached chats"), "{banner}");
    assert!(cx.find("shell.linkBanner.retry").is_some());
    assert!(cx.find("shell.hostDown").is_none());

    cx.executor().advance_clock(Duration::from_secs(30));
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Down)
    });
    assert_eq!(
        label(&mut cx, "workspaces").as_deref(),
        Some("Home · linux / Default · down")
    );
    assert_tooltip(&mut cx, "workspaces", "Offline");
    assert!(cx.find("shell.hostDown").is_some());
    assert!(cx.find("shell.linkBanner").is_none());
    assert!(
        label(&mut cx, "shell.hostDown.lastSeen")
            .unwrap_or_default()
            .contains("Last seen")
    );
    assert!(
        label(&mut cx, "shell.hostDown.work")
            .unwrap_or_default()
            .contains("running turn")
    );

    // Blocking view pins Retry / Switch / Read cached chats at 720x480 with large text.
    compact_large_text(&mut cx);
    assert_reachable(&mut cx, "shell.hostDown.cached");
    assert_reachable(&mut cx, "shell.hostDown.switch");
    assert_reachable(&mut cx, "shell.hostDown.retry");

    cx.click("shell.hostDown.cached");
    assert!(cx.find("shell.hostDown").is_none());
    assert!(cx.find("shell.linkBanner").is_some());
    assert!(cx.find("shell.linkBanner.details").is_some());

    cx.click("shell.linkBanner.details");
    assert!(cx.find("shell.hostDown").is_some());

    online.set(true);
    cx.click("shell.hostDown.retry");
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    assert!(cx.find("shell.hostDown").is_none());
    assert!(cx.find("shell.linkBanner").is_none());
    assert_eq!(
        label(&mut cx, "workspaces").as_deref(),
        Some("Home · linux / Default · 9 ms")
    );

    let _ = std::fs::write(&gate_file, "");
}

#[gpui_kit::test]
fn revoked_device_shows_fingerprint_and_supports_pair_switch_and_remove(cx: &mut TestAppContext) {
    let (host, _host_dir, home) = boot_host(cx, |sb| {
        repo(sb, "host-app");
    });
    let mut cx = open_app(cx);
    let key = SecretKey::generate().public();
    let endpoint = key.to_string();
    let expected_fp = RelayIdentity::new(key).fingerprint.join(" · ");
    cx.update(|_, cx| remote::set_client_id(endpoint.clone(), cx));

    manage(&host, Command::SetEnabled(true));
    let Reply::Invite(invite) = manage(&host, Command::Invite) else {
        panic!("expected invite");
    };
    let (_accept, open_pipe) = host_device_pipe(&host, &endpoint);
    let pipe = cx.foreground_executor().block_test(open_pipe()).unwrap();
    let knock_task = cx.update(|_, cx| {
        let code = invite.code;
        cx.spawn(async move |cx| knock(pipe, code, "Office Mac".into(), cx).await)
    });
    let pairing = cx.foreground_executor().block_test(knock_task).unwrap();
    manage(
        &host,
        Command::Approve {
            knock: pairing.knock.id.clone(),
        },
    );
    cx.foreground_executor()
        .block_test(pairing.wait(std::future::ready(true)))
        .unwrap();

    let remote = cx.update(|_, cx| {
        let remote = Remote::connect("home-auth".into(), home.clone(), open_pipe, cx);
        remote::register_host("Home · linux".into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    cx.update(|_, cx| remote::switch_to_host(remote.clone(), cx));
    settle(&cx);
    assert_eq!(desc(&mut cx, "workspaces").as_deref(), Some("direct"));

    manage(&host, Command::Revoke { endpoint });
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Refused(Access::Revoked))
    });

    assert_eq!(
        label(&mut cx, "workspaces").as_deref(),
        Some("Home · linux · revoked")
    );
    assert_eq!(desc(&mut cx, "workspaces").as_deref(), Some("revoked"));
    assert!(cx.find("shell.hostRevoked").is_some());
    assert!(cx.find("shell.linkBanner").is_none());
    assert_eq!(
        label(&mut cx, "shell.hostRevoked.fingerprint").as_deref(),
        Some(expected_fp.as_str())
    );

    cx.click("shell.hostRevoked.pair");
    assert!(cx.find("remote.connect.sheet").is_some());
    cx.press("escape");
    assert!(cx.find("remote.connect.sheet").is_none());

    cx.click("shell.hostRevoked.switch");
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().is_local())
    });
    assert_eq!(desc(&mut cx, "workspaces").as_deref(), Some("local"));
    assert!(cx.find("shell.hostRevoked").is_none());

    // A revoked host in Places shows revoked at open and offers Remove.
    cx.click("workspaces");
    assert_eq!(
        label(&mut cx, "places.machine.host.home-auth").as_deref(),
        Some("Home · linux")
    );
    assert_eq!(
        desc(&mut cx, "places.machine.host.home-auth").as_deref(),
        Some("revoked")
    );
    cx.click(("places.row", 1usize));
    assert!(cx.find("places.host.remove.confirm").is_some());
    cx.click("places.host.remove.confirm");
    wait_until(&mut cx, |cx| {
        cx.find(("places.row", 1usize))
            .and_then(|e| e.label().map(str::to_owned))
            .as_deref()
            == Some("Connect a device…")
    });
    cx.press("escape");
}

#[gpui_kit::test]
fn protocol_mismatch_and_remote_off_render_clear_states(cx: &mut TestAppContext) {
    let (host, _host_dir, home) = boot_host(cx, |_| {});
    let mut cx = open_app(cx);

    let (_accept_off, off_pipe) = host_device_pipe(&host, "client-off");
    let off = cx.update(|_, cx| {
        let remote = Remote::connect("home-off".into(), home.clone(), off_pipe, cx);
        remote::register_host("Home · off".into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| off.read(cx).state() == &LinkState::Refused(Access::Off))
    });
    cx.update(|_, cx| remote::switch_to_host(off.clone(), cx));
    settle(&cx);
    assert_eq!(
        label(&mut cx, "workspaces").as_deref(),
        Some("Home · off · remote off")
    );
    assert!(cx.find("shell.hostRefused").is_some());
    cx.click("shell.hostRefused.switch");
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().is_local())
    });
    assert_eq!(desc(&mut cx, "workspaces").as_deref(), Some("local"));

    let old_version = Version {
        protocol: Version::current().protocol - 1,
        build: "0.7.0".into(),
    };
    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    let reply = old_version.clone();
    let _accept_old = cx.update(|_, cx| {
        cx.spawn(async move |_| {
            while let Some(mut pipe) = rx.next().await {
                let _ = pipe.rx.next().await;
                let _ = pipe.tx.send(frame(&reply)).await;
            }
        })
    });
    let mismatch = cx.update(|_, cx| {
        let remote = Remote::connect(
            "home-old".into(),
            "ws".into(),
            move || std::future::ready(open_test_pipe(&tx)),
            cx,
        );
        remote::register_host("Home · old".into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| matches!(mismatch.read(cx).state(), LinkState::Incompatible { .. }))
    });
    cx.update(|_, cx| remote::switch_to_host(mismatch.clone(), cx));
    settle(&cx);
    assert_eq!(
        label(&mut cx, "workspaces").as_deref(),
        Some("Home · old · version mismatch")
    );
    assert!(cx.find("shell.hostIncompatible").is_some());
    let versions = label(&mut cx, "shell.hostIncompatible.versions").unwrap_or_default();
    assert!(versions.contains(&Version::current().build), "{versions}");
    assert!(versions.contains("0.7.0"), "{versions}");
}

#[gpui_kit::test]
fn dropping_an_app_with_in_flight_remote_and_detached_tasks_does_not_panic(
    cx: &mut TestAppContext,
) {
    let (host, _profile, ws) = boot_host(cx, |sb| {
        repo(sb, "srv");
    });
    let mut secondary = cx.new_app();
    let mut app = open_app(&mut secondary);
    let remote = host.read(|server| {
        app.update(|_, cx| Remote::loopback("ephemeral-host".into(), ws.clone(), server, cx))
    });
    wait_until(&mut app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| {
        remote::switch_to_host(remote.clone(), cx);
        kernel::activity::Activity::global(cx).update(cx, |a, cx| {
            a.say("Transient toast while shutting down", false, cx);
        });
    });

    drop(app);
    drop(secondary);
    drop(remote);

    cx.executor().allow_parking();
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
}
