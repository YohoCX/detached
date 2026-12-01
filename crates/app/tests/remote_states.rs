mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use detached_app::remote::{self, PathInfo};
use detached_core::api;
use detached_core::error::Error;
use detached_remote::{PathKind, RelayIdentity, SecretKey};
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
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
) -> impl Fn() -> std::future::Ready<detached_core::error::Result<Pipe>> + Clone + use<> {
    let (tx, mut rx) = mpsc::unbounded();
    let endpoint = endpoint.to_owned();
    host.update(|cx| {
        cx.spawn(async move |cx| {
            while let Some(pipe) = rx.next().await {
                let endpoint = endpoint.clone();
                cx.update(|cx| calls::serve(cx, pipe, endpoint)).detach();
            }
        })
        .detach();
    });
    move || {
        let (client, server) = Pipe::pair();
        std::future::ready(
            tx.unbounded_send(server)
                .map(|_| client)
                .map_err(|_| Error::Other("closed".into())),
        )
    }
}

fn manage(host: &TestAppContext, command: Command) -> Reply {
    let task = host.update(|cx| devices::local(cx, command));
    host.foreground_executor().block_test(task).unwrap()
}

#[gpui_kit::test]
fn local_has_no_host_chip_and_switcher_groups_hosts_and_opens_connect_sheet(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "local-app");
    });
    assert!(cx.find("title.host").is_none());
    assert!(cx.find("shell.linkBanner").is_none());

    cx.press("secondary-shift-h");
    assert!(cx.find("workspaces.popup").is_some());
    assert!(cx.find("workspaces.localHeader").is_some());
    assert!(cx.find("workspaces.remoteHeader").is_some());
    assert_eq!(
        label(cx, "workspaces.connect").as_deref(),
        Some("Connect to a host…")
    );

    cx.press("escape");
    assert!(cx.find("workspaces.popup").is_none());

    cx.click("workspaces");
    cx.click("workspaces.connect");
    assert!(cx.find("workspaces.popup").is_none());
    assert!(cx.find("remote.connect.sheet").is_some());
    assert!(cx.find("remote.connect.fingerprint").is_some());

    cx.press("escape");
    assert!(cx.find("remote.connect.sheet").is_none());

    cx.press("secondary-shift-c");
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

    cx.press("secondary-shift-h");
    assert_eq!(
        label(&mut cx, ("workspaces.host", 0usize)).as_deref(),
        Some("Studio · linux")
    );
    assert!(
        desc(&mut cx, ("workspaces.host", 0usize))
            .unwrap_or_default()
            .contains("connecting")
    );
    cx.click(("workspaces.host", 0usize));

    assert_eq!(
        label(&mut cx, "title.host").as_deref(),
        Some("Studio · linux · connecting…")
    );
    assert_eq!(desc(&mut cx, "title.host").as_deref(), Some("connecting"));
    assert!(
        label(&mut cx, "shell.linkBanner")
            .unwrap_or_default()
            .contains("Connecting to Studio · linux")
    );
    assert!(cx.find("shell.hostDown").is_none());
    assert!(cx.find("shell.hostRevoked").is_none());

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
        label(&mut cx, "title.host").as_deref(),
        Some("Home · linux · 9 ms")
    );
    assert_eq!(desc(&mut cx, "title.host").as_deref(), Some("direct"));
    assert!(
        cx.find("shell.linkBanner").is_none(),
        "direct has no banner"
    );

    cx.click("title.host");
    assert!(cx.find("settings").is_some(), "host chip opens Settings");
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
        label(&mut cx, "title.host").as_deref(),
        Some("Home · linux · relay · 48 ms")
    );
    assert_eq!(desc(&mut cx, "title.host").as_deref(), Some("relayed"));
    assert!(cx.find("shell.linkBanner").is_none(), "relay has no banner");

    cx.click("workspaces");
    assert!(
        desc(&mut cx, ("workspaces.host", 1usize))
            .unwrap_or_default()
            .contains("via relay 48 ms")
    );
    cx.click(("workspaces.row", 0usize));
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().is_local())
    });
    assert!(
        cx.find("title.host").is_none(),
        "local workspace has no host chip"
    );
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
    host.update(|cx| {
        cx.spawn(async move |cx| {
            while let Some(pipe) = rx.next().await {
                let task = cx.update(|cx| calls::serve_local(cx, pipe));
                served.borrow_mut().push(task);
            }
        })
        .detach();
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
                let (client, server) = Pipe::pair();
                tx.unbounded_send(server).unwrap();
                std::future::ready(Ok(client))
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
        label(&mut cx, "title.host").as_deref(),
        Some("Home · linux · reconnecting…")
    );
    assert_eq!(desc(&mut cx, "title.host").as_deref(), Some("reconnecting"));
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
        label(&mut cx, "title.host").as_deref(),
        Some("Home · linux · down")
    );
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
        label(&mut cx, "title.host").as_deref(),
        Some("Home · linux · 9 ms")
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
    let open_pipe = host_device_pipe(&host, &endpoint);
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
    cx.foreground_executor().block_test(pairing.wait()).unwrap();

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
    assert!(cx.find("title.host").is_some());

    manage(&host, Command::Revoke { endpoint });
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Refused(Access::Revoked))
    });

    assert_eq!(
        label(&mut cx, "title.host").as_deref(),
        Some("Home · linux · revoked")
    );
    assert_eq!(desc(&mut cx, "title.host").as_deref(), Some("revoked"));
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
    assert!(cx.find("title.host").is_none());
    assert!(cx.find("shell.hostRevoked").is_none());

    cx.click("workspaces");
    cx.click(("workspaces.host", 0usize));
    assert!(cx.find("shell.hostRevoked").is_some());

    cx.click("shell.hostRevoked.remove");
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().is_local())
    });
    assert!(cx.find("title.host").is_none());
    cx.click("workspaces");
    assert!(cx.find(("workspaces.host", 0usize)).is_none());
}

#[gpui_kit::test]
fn protocol_mismatch_and_remote_off_render_clear_states(cx: &mut TestAppContext) {
    let (host, _host_dir, home) = boot_host(cx, |_| {});
    let mut cx = open_app(cx);

    let off_pipe = host_device_pipe(&host, "client-off");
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
        label(&mut cx, "title.host").as_deref(),
        Some("Home · off · remote off")
    );
    assert!(cx.find("shell.hostRefused").is_some());
    cx.click("shell.hostRefused.switch");
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().is_local())
    });
    assert!(cx.find("title.host").is_none());

    let old_version = Version {
        protocol: Version::current().protocol - 1,
        build: "0.7.0".into(),
    };
    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    let reply = old_version.clone();
    cx.update(|_, cx| {
        cx.spawn(async move |_| {
            while let Some(mut pipe) = rx.next().await {
                let _ = pipe.rx.next().await;
                let _ = pipe.tx.send(frame(&reply)).await;
            }
        })
        .detach();
    });
    let mismatch = cx.update(|_, cx| {
        let remote = Remote::connect(
            "home-old".into(),
            "ws".into(),
            move || {
                let (client, server) = Pipe::pair();
                tx.unbounded_send(server).unwrap();
                std::future::ready(Ok(client))
            },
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
        label(&mut cx, "title.host").as_deref(),
        Some("Home · old · version mismatch")
    );
    assert!(cx.find("shell.hostIncompatible").is_some());
    let versions = label(&mut cx, "shell.hostIncompatible.versions").unwrap_or_default();
    assert!(versions.contains(&Version::current().build), "{versions}");
    assert!(versions.contains("0.7.0"), "{versions}");
}
