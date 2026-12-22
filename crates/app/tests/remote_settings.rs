use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use crate::common::*;
use detached_app::remote::pair::Invitation;
use detached_app::remote::{self, PathInfo, RELAY_BLOCK, RelayProbe, fingerprint_for};
use detached_app::settings;
use detached_core::api;
use detached_core::error::{Error, Result};
use detached_core::settings::Settings as CoreSettings;
use detached_core::state::Cancel;
use detached_core::update::Install;
use detached_core::update::testutil::{Server, keys};
use detached_remote::{OwnedRelay, PathKind, Relays, SecretKey, enrollment_code};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, ScrollDelta, Task, TestAppContext, VisualTestContext, point, px};
use kernel::calls::{self, Pipe};
use kernel::remote::devices::{self, Access, Command, Reply};
use kernel::remote::{self as kremote, HostInfo, LinkState, NetEndpoint, Remote, knock};
use kernel::update::{HostInstaller, Update, serve_host};

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn click_in_settings(cx: &mut TestApp, id: impl Into<ElementId>) {
    let id = id.into();
    if let (Some(body), Some(el)) = (cx.find("settings.body"), cx.find(id.clone())) {
        let body = body.bounds();
        let target = el.bounds();
        if target.top() < body.top() || target.bottom() > body.bottom() {
            let dy = body.center().y - target.center().y;
            cx.update(|w, cx| {
                w.scroll("settings.body", ScrollDelta::Pixels(point(px(0.), dy)), cx);
                w.render_frame(cx);
            });
            wait_until(cx, |cx| {
                cx.find(id.clone())
                    .is_some_and(|el| el.visible() && body.contains(&el.bounds().center()))
            });
        }
    }
    cx.click(id);
}

fn boot_host(
    cx: &mut TestAppContext,
    seed: impl FnOnce(&Sandbox),
) -> (
    TestAppContext,
    tempfile::TempDir,
    std::path::PathBuf,
    String,
) {
    let host = cx.new_app();
    let sb = Sandbox::new();
    let folder = sb.path("repos");
    std::fs::create_dir(&folder).unwrap();
    api::add_folder(&sb.state, None, folder.display().to_string()).unwrap();
    seed(&sb);
    let config_dir = sb.state.config_dir.clone();
    let workspace = api::get_settings(&sb.state).workspaces[0].id.clone();
    let Sandbox { dir, state } = sb;
    let core = Arc::new(state);
    host.executor().allow_parking();
    host.update(|cx| kernel::init(core, cx));
    (host, dir, config_dir, workspace)
}

fn manage(host: &TestAppContext, command: Command) -> Reply {
    let task = host.update(|cx| devices::local(cx, command));
    host.foreground_executor().block_test(task).unwrap()
}

fn pair_device(host: &TestAppContext, app: &mut TestApp, endpoint: &str, name: &str) {
    let Reply::Invite(inv) = manage(host, Command::Invite) else {
        panic!("expected invite");
    };
    let (client_pipe, server_pipe) = Pipe::pair();
    let ep = endpoint.to_owned();
    let _serve = host.update(|cx| calls::serve(cx, server_pipe, ep));
    let name = name.to_owned();
    let task =
        app.update(|_, cx| cx.spawn(async move |cx| knock(client_pipe, inv.code, name, cx).await));
    let pairing = app.foreground_executor().block_test(task).unwrap();
    manage(
        host,
        Command::Approve {
            knock: pairing.knock.id.clone(),
        },
    );
    app.foreground_executor()
        .block_test(pairing.wait())
        .unwrap();
}

struct FakeInstaller {
    calls: Arc<Mutex<Vec<String>>>,
    fail_install: bool,
}

impl HostInstaller for FakeInstaller {
    fn install(&self, version: &str, _: &Cancel) -> Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("install:{version}"));
        if self.fail_install {
            Err(Error::Other("Fake package manager refused".into()))
        } else {
            Ok(())
        }
    }

    fn restart(&self) -> Result<()> {
        self.calls.lock().unwrap().push("restart".into());
        Ok(())
    }
}

#[gpui_kit::test]
fn first_setup_enables_remote_covers_relay_choices_pairs_own_server_and_invites(
    cx: &mut TestAppContext,
) {
    let mut app = open_app(cx);
    let config_dir = app.sb.state.config_dir.clone();
    let login_calls = Arc::new(Mutex::new(Vec::<bool>::new()));
    let enrolled = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));
    let relay_key = SecretKey::generate().public();
    let relay_fp = fingerprint_for(&relay_key.to_string());
    let relay_fp_text = relay_fp.join(" · ");

    let login_log = login_calls.clone();
    let enroll_log = enrolled.clone();
    app.update(|_, cx| {
        remote::set_start_at_login_runner(
            move |on| {
                login_log.lock().unwrap().push(on);
                Ok(())
            },
            cx,
        );
        remote::set_client_network(
            Some(NetEndpoint {
                udp_v4: true,
                mapping_varies_v4: Some(false),
                relay_latencies: [(
                    "https://euw1-1.relay.n0.iroh-canary.iroh.link/".into(),
                    Some(62),
                )]
                .into(),
                ..NetEndpoint::default()
            }),
            cx,
        );
        remote::set_relay_probe(
            move |_| {
                Ok(RelayProbe {
                    id: relay_key,
                    fingerprint: relay_fp.clone(),
                    latency_ms: 18,
                })
            },
            cx,
        );
        kremote::serve_relay_enroll(
            move |url, id, code, _| {
                enroll_log.lock().unwrap().push((url, id, code));
                Task::ready(Ok(()))
            },
            cx,
        );
        settings::open(cx, "remote");
    });

    wait_until(&mut app, |cx| cx.find("settings.remote.setup").is_some());
    assert_eq!(
        label(&mut app, "settings.remote.status").as_deref(),
        Some("Off")
    );

    app.click("settings.remote.setup");
    assert!(app.find("remote.setup.sheet").is_some());
    #[cfg(target_os = "linux")]
    {
        let switch = app.find("remote.setup.startAtLogin").unwrap();
        assert!(switch.visible());
        assert_eq!(switch.checked(), Some(true));
    }
    app.click("remote.setup.next");
    wait_until(&mut app, |cx| {
        cx.find("remote.setup.relay.public").is_some()
    });
    assert!(app.update(|_, cx| devices::snapshot(cx).is_some_and(|d| d.enabled)));
    if !cfg!(target_os = "linux") {
        assert!(login_calls.lock().unwrap().is_empty());
    } else {
        assert_eq!(*login_calls.lock().unwrap(), [true]);
    }
    assert!(
        label(&mut app, "remote.setup.relay.public")
            .unwrap_or_default()
            .contains("62 ms")
    );

    // Relay choice 1: Direct only (public relays off).
    app.click("remote.setup.publicSwitch");
    app.click("remote.setup.next");
    wait_until(&mut app, |cx| cx.find("remote.setup.inviteCode").is_some());
    let saved = CoreSettings::load(&config_dir)
        .block::<Relays>(RELAY_BLOCK)
        .unwrap();
    assert!(!saved.public && saved.owned.is_empty());

    // Back to Step 2 -> re-enable Public relays -> Step 3 Own server.
    app.click("remote.setup.back");
    wait_until(&mut app, |cx| {
        cx.find("remote.setup.publicSwitch").is_some()
    });
    app.click("remote.setup.publicSwitch");
    app.click("remote.setup.addOwn");
    wait_until(&mut app, |cx| cx.find("remote.setup.serverCode").is_some());

    let copy = "remote.setup.install.copy";
    let command = "remote.setup.install.cmd";
    assert_eq!(app.find(copy).unwrap().disabled(), Some(true));
    app.click("remote.setup.install.domain");
    app.input("tashkent.example.dev");
    for (format, tool) in [("docker", "docker run"), ("deb", "apt install")] {
        app.click(format!("remote.setup.install.{format}"));
        let shown = label(&mut app, command).unwrap();
        assert!(shown.contains(tool) && shown.contains("tashkent.example.dev"));
        assert_eq!(label(&mut app, copy).as_deref(), Some("Copy"));
        app.click(copy);
        assert_eq!(
            app.read_from_clipboard().and_then(|c| c.text()),
            Some(shown)
        );
        assert_eq!(label(&mut app, copy).as_deref(), Some("Copied"));
    }

    // Paste one-time code, check fingerprint, enroll and add server.
    let code = enrollment_code("tashkent.example.dev", &[0x42; 32]);
    app.click("remote.setup.serverCode");
    app.input(&code);
    app.click("remote.setup.serverCheck");
    wait_until(&mut app, |cx| {
        cx.find("remote.setup.serverFingerprint").is_some()
    });
    assert_eq!(
        label(&mut app, "remote.setup.serverFingerprint").as_deref(),
        Some(relay_fp_text.as_str())
    );
    app.click("remote.setup.pairServer");
    wait_until(&mut app, |cx| cx.find("remote.setup.inviteCode").is_some());

    assert_eq!(enrolled.lock().unwrap().len(), 1);
    assert_eq!(enrolled.lock().unwrap()[0].2, code);
    let saved = CoreSettings::load(&config_dir)
        .block::<Relays>(RELAY_BLOCK)
        .unwrap();
    assert!(saved.public);
    assert_eq!(saved.owned.len(), 1);
    assert_eq!(saved.owned[0].url.host_str(), Some("tashkent.example.dev"));

    // Step 4: Invite + knock + approve transitions to Step 5 Done.
    let encoded = label(&mut app, "remote.setup.inviteCode").unwrap();
    let decoded = Invitation::decode(&encoded).unwrap();
    let joiner_key = SecretKey::generate().public().to_string();
    let joiner_fp = fingerprint_for(&joiner_key).join(" · ");
    let (client_pipe, server_pipe) = Pipe::pair();
    let _serve = app.update(|_, cx| calls::serve(cx, server_pipe, joiner_key.clone()));
    let knock_task = app.update(|_, cx| {
        let code = decoded.code.clone();
        cx.spawn(async move |cx| knock(client_pipe, code, "Office MacBook Pro".into(), cx).await)
    });
    let pairing = app.foreground_executor().block_test(knock_task).unwrap();

    wait_until(&mut app, |cx| cx.find("remote.setup.knockName").is_some());
    assert_eq!(
        label(&mut app, "remote.setup.knockName").as_deref(),
        Some("Office MacBook Pro")
    );
    assert_eq!(
        label(&mut app, "remote.setup.knockFingerprint").as_deref(),
        Some(joiner_fp.as_str())
    );
    app.click("remote.setup.approve");
    wait_until(&mut app, |cx| cx.find("remote.setup.done").is_some());
    app.foreground_executor()
        .block_test(pairing.wait())
        .unwrap();

    assert!(
        label(&mut app, "remote.setup.summaryRelays")
            .unwrap_or_default()
            .contains("tashkent.example.dev")
    );
    assert_eq!(
        label(&mut app, "remote.setup.summaryDevices").as_deref(),
        Some("1 device paired · Office MacBook Pro")
    );
    app.click("remote.setup.done");
    assert!(app.find("remote.setup.sheet").is_none());
    #[cfg(target_os = "macos")]
    {
        wait_until(&mut app, |cx| ready(cx, "settings.remote.startAtLogin"));
        app.click("settings.remote.startAtLogin");
        wait_until(&mut app, |cx| {
            login_calls.lock().unwrap().as_slice() == [true]
                && ready(cx, "settings.remote.startAtLogin")
        });
        app.click("settings.remote.startAtLogin");
        wait_until(&mut app, |_| {
            login_calls.lock().unwrap().as_slice() == [true, false]
        });
    }
}

#[gpui_kit::test]
fn host_scoped_settings_covers_relays_path_diagnostics_and_devices(cx: &mut TestAppContext) {
    let (host, _host_dir, host_config, home) = boot_host(cx, |sb| {
        repo(sb, "host-app");
    });
    manage(&host, Command::SetEnabled(true));

    let host_key = SecretKey::generate().public().to_string();
    let client_key = SecretKey::generate().public().to_string();
    let other_key = SecretKey::generate().public().to_string();
    let server_key = SecretKey::generate().public();
    let server_fp = fingerprint_for(&server_key.to_string());
    let enrolled = Arc::new(Mutex::new(Vec::<String>::new()));
    let relay_latencies = BTreeMap::from([(
        "https://euw1-1.relay.n0.iroh-canary.iroh.link/".into(),
        Some(270),
    )]);

    let host_id_clone = host_key.clone();
    let enroll_log = enrolled.clone();
    let host_latencies = relay_latencies.clone();
    let host_checks = Rc::new(Cell::new(0));
    host.update(|cx| {
        kremote::serve_info(
            move |_| HostInfo {
                endpoint_id: Some(host_id_clone.clone()),
                version: "0.8.0".into(),
                service_active: true,
                network: NetEndpoint {
                    udp_v4: true,
                    mapping_varies_v4: Some(false),
                    relay_latencies: host_latencies.clone(),
                    ..NetEndpoint::default()
                },
            },
            cx,
        );
        let checks = host_checks.clone();
        let latencies = relay_latencies.clone();
        kremote::serve_network_check(
            move |_| {
                checks.set(checks.get() + 1);
                Task::ready(Ok(NetEndpoint {
                    udp_v4: true,
                    mapping_varies_v4: Some(false),
                    relay_latencies: latencies.clone(),
                    ..NetEndpoint::default()
                }))
            },
            cx,
        );
        kremote::serve_relay_enroll(
            move |url, _, _, _| {
                enroll_log.lock().unwrap().push(url);
                Task::ready(Ok(()))
            },
            cx,
        );
    });

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "local-app");
    });
    let local_config = app.sb.state.config_dir.clone();
    pair_device(&host, &mut app, &client_key, "Office MacBook Pro");
    pair_device(&host, &mut app, &other_key, "Backup ThinkPad");

    let (tx, mut rx) = mpsc::unbounded();
    let client_pipes = tx.clone();
    let peer = client_key.clone();
    // The shared executor can still poll tasks after the host is dropped.
    let _accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let peer = peer.clone();
                cx.update(|cx| calls::serve(cx, pipe, peer)).detach();
            }
        })
    });

    let remote = app.update(|_, cx| {
        remote::set_client_id(client_key.clone(), cx);
        remote::set_network_check(|cx| Task::ready(Ok(remote::client_network(cx))), cx);
        remote::set_direct_check(|_, _| Task::ready(Ok(String::new())), cx);
        remote::set_relay_probe(
            move |_| {
                Ok(RelayProbe {
                    id: server_key,
                    fingerprint: server_fp.clone(),
                    latency_ms: 24,
                })
            },
            cx,
        );
        remote::set_client_network(
            Some(NetEndpoint {
                udp_v4: true,
                mapping_varies_v4: Some(true),
                relay_latencies: relay_latencies.clone(),
                ..NetEndpoint::default()
            }),
            cx,
        );
        let remote = Remote::connect(
            host_key.clone(),
            home.clone(),
            move || std::future::ready(open_test_pipe(&client_pipes)),
            cx,
        );
        remote::register_host("Home · linux".into(), remote.clone(), cx);
        remote::set_host_path(
            &host_key,
            Some(PathInfo {
                kind: PathKind::Predicted,
                latency_ms: Some(33),
            }),
            cx,
        );
        remote::set_host_route(&host_key, Some("https://tashkent.example.dev/".into()), cx);
        remote
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| {
        remote::switch_to_host(remote.clone(), cx);
        settings::open(cx, "remote");
    });
    wait_until(&mut app, |cx| {
        cx.find("settings.remote.scopeChip").is_some()
    });

    // Scoped to Home · linux, identity + copy key + TTY recovery.
    assert!(
        label(&mut app, "settings.remote.scopeChip")
            .unwrap_or_default()
            .contains("Home · linux")
    );
    assert_eq!(
        label(&mut app, "settings.remote.hostFingerprint").as_deref(),
        Some(fingerprint_for(&host_key).join(" · ").as_str())
    );
    app.click("settings.remote.copyKey");
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(host_key.as_str())
    );
    assert!(app.find("settings.remote.tty.commands").is_none());
    app.click("settings.remote.tty");
    assert!(
        label(&mut app, "settings.remote.tty.commands")
            .unwrap_or_default()
            .contains("detached-cli pair")
    );

    // Path + Why? (predicted direct, then UDP-blocked relayed) + Test network.
    assert_eq!(
        label(&mut app, "settings.remote.path").as_deref(),
        Some("Direct · predicted port · 33 ms")
    );
    app.click("settings.remote.whyToggle");
    let why = label(&mut app, "settings.remote.whyBox").unwrap_or_default();
    assert!(why.contains("predictable pattern"));
    assert!(!why.contains("STUN") && !why.contains("RFC"));

    app.update(|_, cx| {
        remote::set_host_path(
            &host_key,
            Some(PathInfo {
                kind: PathKind::Relayed,
                latency_ms: Some(18),
            }),
            cx,
        );
        remote::set_host_route(&host_key, relay_latencies.keys().next().cloned(), cx);
        remote::set_client_network(
            Some(NetEndpoint {
                udp_v4: false,
                udp_v6: false,
                relay_latencies,
                ..NetEndpoint::default()
            }),
            cx,
        );
    });
    settle(&app);
    assert_eq!(
        label(&mut app, "settings.remote.path").as_deref(),
        Some("Relayed via euw1-1.relay.n0.iroh-canary.iroh.link · 18 ms")
    );
    assert!(
        label(&mut app, "settings.remote.whyBox")
            .unwrap_or_default()
            .contains("UDP is blocked")
    );

    app.click("settings.remote.testNetwork");
    wait_until(&mut app, |cx| cx.find("remote.netCheck.verdict").is_some());
    assert!(
        label(&mut app, "remote.netCheck.verdict")
            .unwrap_or_default()
            .contains("UDP is blocked here")
    );
    assert!(
        label(&mut app, "remote.netCheck.local")
            .unwrap_or_default()
            .contains("UDP blocked")
    );
    assert!(
        label(&mut app, "remote.netCheck.host")
            .unwrap_or_default()
            .contains("UDP open")
    );
    assert!(
        label(&mut app, "remote.netCheck.relay.public")
            .unwrap_or_default()
            .contains("270 ms")
    );
    app.click("remote.netCheck.close");
    assert!(app.find("remote.netCheck.sheet").is_none());

    app.update(|_, cx| {
        remote::set_host_route(
            &host_key,
            Some("https://euc1-1.relay.n0.iroh.link./".into()),
            cx,
        );
        remote::set_host_path(
            &host_key,
            Some(PathInfo {
                kind: PathKind::Relayed,
                latency_ms: Some(307),
            }),
            cx,
        );
        remote::set_client_network(
            Some(NetEndpoint {
                udp_v4: true,
                mapping_varies_v4: Some(true),
                ..NetEndpoint::default()
            }),
            cx,
        );
    });
    app.click("settings.remote.testNetwork");
    wait_until(&mut app, |cx| cx.find("remote.netCheck.verdict").is_some());
    assert!(
        label(&mut app, "remote.netCheck.verdict")
            .unwrap_or_default()
            .starts_with("Relayed via euc1-1.relay.n0.iroh.link: 307 ms")
    );
    assert_eq!(
        label(&mut app, "remote.netCheck.relay.public").as_deref(),
        Some("Public relays (n0) · euc1-1.relay.n0.iroh.link · 307 ms link RTT · in use")
    );

    assert_eq!(host_checks.get(), 2);
    let calls = Rc::new(Cell::new(0));
    let (complete, pending) = oneshot::channel();
    let pending = Cell::new(Some(pending));
    let (direct_done, direct_pending) = oneshot::channel();
    let direct_pending = Cell::new(Some(direct_pending));
    let checks = calls.clone();
    let expected_host = host_key.clone();
    app.update(|_, cx| {
        remote::set_network_check(
            move |cx| {
                checks.set(checks.get() + 1);
                let pending = pending.take().unwrap();
                cx.spawn(async move |_| Ok(pending.await.unwrap()))
            },
            cx,
        );
        remote::set_direct_check(
            move |id, cx| {
                assert_eq!(id, expected_host);
                let pending = direct_pending.take().unwrap();
                cx.spawn(async move |_| Ok(pending.await.unwrap()))
            },
            cx,
        );
    });
    app.click("remote.netCheck.rerun");
    wait_until(&mut app, |cx| {
        label(cx, "remote.netCheck.progress").as_deref() == Some("Measuring the network…")
    });
    assert_eq!(calls.get(), 1);
    assert!(app.find("remote.netCheck.verdict").is_none());
    wait_until(&mut app, |_| host_checks.get() == 3);
    complete.send(NetEndpoint::default()).unwrap();
    wait_until(&mut app, |cx| {
        label(cx, "remote.netCheck.progress").as_deref() == Some("Trying a direct path…")
    });
    let tried =
        "STUN no answer · nothing remembered · no QAD mapping · no windows · no direct path";
    direct_done.send(tried.to_string()).unwrap();
    wait_until(&mut app, |cx| {
        label(cx, "remote.netCheck.verdict")
            .is_some_and(|label| label.contains("UDP is blocked here"))
    });
    assert_eq!(
        label(&mut app, "remote.netCheck.direct").as_deref(),
        Some(tried)
    );
    app.click("remote.netCheck.close");

    // Add server from Settings -> saved on HOST only, not local.
    app.click("settings.remote.addServer");
    wait_until(&mut app, |cx| cx.find("remote.addServer.code").is_some());
    let code = enrollment_code("almaty.example.dev", &[0x99; 32]);
    app.click("remote.addServer.code");
    app.input(&code);
    app.click("remote.addServer.check");
    wait_until(&mut app, |cx| {
        cx.find("remote.addServer.fingerprint").is_some()
    });
    app.click("remote.addServer.confirm");
    wait_until(&mut app, |cx| cx.find("remote.addServer.sheet").is_none());
    wait_until(&mut app, |cx| {
        cx.find(("settings.remote.relay.owned", 0usize)).is_some()
    });
    assert_eq!(
        enrolled.lock().unwrap().as_slice(),
        ["https://almaty.example.dev/"]
    );
    let host_relays = CoreSettings::load(&host_config)
        .block::<Relays>(RELAY_BLOCK)
        .unwrap();
    assert!(host_relays.public);
    assert_eq!(host_relays.owned.len(), 1);
    assert!(
        CoreSettings::load(&local_config)
            .block::<Relays>(RELAY_BLOCK)
            .is_none()
    );

    // Own-server-only choice (Public relays off), then direct-only (remove own server).
    click_in_settings(&mut app, "settings.remote.relay.publicSwitch");
    wait_until(&mut app, |cx| {
        label(cx, "settings.remote.feedback").as_deref() == Some("Public relays (n0) turned off")
    });
    assert!(
        !CoreSettings::load(&host_config)
            .block::<Relays>(RELAY_BLOCK)
            .unwrap()
            .public
    );
    wait_until(&mut app, |cx| {
        cx.find("settings.remote.relay.publicSwitch")
            .and_then(|el| el.checked())
            == Some(false)
    });
    click_in_settings(&mut app, ("settings.remote.relay.remove", 0usize));
    wait_until(&mut app, |_| {
        CoreSettings::load(&host_config)
            .block::<Relays>(RELAY_BLOCK)
            .is_some_and(|r| r.owned.is_empty())
    });

    // Paired devices show This device marker and fingerprints.
    let this_idx = (0usize..2)
        .find(|&i| app.find(("settings.remote.device.thisDevice", i)).is_some())
        .expect("This device marker on paired client row");
    assert!(
        label(&mut app, ("settings.remote.device", this_idx))
            .unwrap_or_default()
            .contains(&fingerprint_for(&client_key).join(" · "))
    );

    // Leave a pipe queued for the executor's teardown pass.
    open_test_pipe(&tx).unwrap();
}

#[gpui_kit::test]
fn guarded_confirmations_protect_revoke_update_and_remote_off(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let calls = Arc::new(Mutex::new(Vec::new()));

    let (host, _host_dir, _, home) = boot_host(cx, |_| {});
    manage(&host, Command::SetEnabled(true));
    let installer_calls = calls.clone();
    host.update(|cx| {
        Update::global(cx).update(cx, |update, _| {
            update.install = Some(Install::Deb);
            update.feed.base = server.base.clone();
            update.feed.key = key;
        });
        serve_host(
            FakeInstaller {
                calls: installer_calls,
                fail_install: true,
            },
            cx,
        );
    });

    let mut app = open_app(cx);
    let host_key = SecretKey::generate().public().to_string();
    let client_key = SecretKey::generate().public().to_string();
    let other_key = SecretKey::generate().public().to_string();
    pair_device(&host, &mut app, &client_key, "Office MacBook Pro");
    pair_device(&host, &mut app, &other_key, "Lost Laptop");

    let (tx, mut rx) = mpsc::unbounded();
    let peer = client_key.clone();
    let _accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let peer = peer.clone();
                cx.update(|cx| calls::serve(cx, pipe, peer)).detach();
            }
        })
    });
    let remote = app.update(|_, cx| {
        remote::set_client_id(client_key.clone(), cx);
        let remote = Remote::connect(
            host_key.clone(),
            home.clone(),
            move || std::future::ready(open_test_pipe(&tx)),
            cx,
        );
        remote::register_host("Home · linux".into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| {
        remote::switch_to_host(remote.clone(), cx);
        settings::open(cx, "remote");
    });
    wait_until(&mut app, |cx| cx.find("settings.remote.update").is_some());

    // Revoke another device: cancel keeps it, confirm removes it.
    let other_idx = (0usize..2)
        .find(|&i| {
            label(&mut app, ("settings.remote.device", i))
                .is_some_and(|l| l.contains("Lost Laptop"))
        })
        .unwrap();
    click_in_settings(&mut app, ("settings.remote.device.revoke", other_idx));
    assert!(app.find("remote.danger.sheet").is_some());
    app.click("remote.danger.cancel");
    assert!(app.find("remote.danger.sheet").is_none());
    assert!(host.read(|cx| {
        devices::snapshot(cx)
            .unwrap()
            .paired
            .contains_key(&other_key)
    }));

    click_in_settings(&mut app, ("settings.remote.device.revoke", other_idx));
    app.click("remote.danger.confirm");
    wait_until(&mut app, |cx| {
        label(cx, "settings.remote.feedback").as_deref() == Some("Revoked Lost Laptop")
    });
    assert!(!host.read(|cx| {
        devices::snapshot(cx)
            .unwrap()
            .paired
            .contains_key(&other_key)
    }));

    // Update host: cancel does nothing, confirm invokes installer.
    click_in_settings(&mut app, "settings.remote.update");
    assert!(app.find("remote.danger.sheet").is_some());
    app.click("remote.danger.cancel");
    assert!(calls.lock().unwrap().is_empty());

    click_in_settings(&mut app, "settings.remote.update");
    app.click("remote.danger.confirm");
    wait_until(&mut app, |cx| {
        label(cx, "settings.remote.feedback")
            .is_some_and(|s| s.contains("Fake package manager refused"))
    });
    assert_eq!(*calls.lock().unwrap(), ["install:9.9.9"]);

    // Clear the async revocation toast so it does not cover Turn remote off.
    app.update(|_, cx| {
        kernel::activity::Activity::global(cx).update(cx, |a, cx| {
            let ids: Vec<_> = a.notices.iter().map(|n| n.id).collect();
            for id in ids {
                a.dismiss(id, cx);
            }
        });
    });

    // Turn remote off: cancel keeps remote on, confirm turns it off and drops link.
    click_in_settings(&mut app, "settings.remote.off");
    assert!(
        label(&mut app, "remote.danger.lead")
            .unwrap_or_default()
            .contains("cuts")
    );
    app.click("remote.danger.cancel");
    assert!(host.read(|cx| devices::snapshot(cx).unwrap().enabled));

    click_in_settings(&mut app, "settings.remote.off");
    app.click("remote.danger.confirm");
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Refused(Access::Off))
    });
    assert!(!host.read(|cx| devices::snapshot(cx).unwrap().enabled));
}

#[gpui_kit::test]
fn self_revoke_requires_confirmation_and_drops_to_revoked(cx: &mut TestAppContext) {
    let (host, _host_dir, _, home) = boot_host(cx, |_| {});
    manage(&host, Command::SetEnabled(true));

    let mut app = open_app(cx);
    let host_key = SecretKey::generate().public().to_string();
    let client_key = SecretKey::generate().public().to_string();
    pair_device(&host, &mut app, &client_key, "Office MacBook Pro");

    let (tx, mut rx) = mpsc::unbounded();
    let peer = client_key.clone();
    let _accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let peer = peer.clone();
                cx.update(|cx| calls::serve(cx, pipe, peer)).detach();
            }
        })
    });
    let remote = app.update(|_, cx| {
        remote::set_client_id(client_key.clone(), cx);
        let remote = Remote::connect(
            host_key.clone(),
            home.clone(),
            move || std::future::ready(open_test_pipe(&tx)),
            cx,
        );
        remote::register_host("Home · linux".into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| {
        remote::switch_to_host(remote.clone(), cx);
        settings::open(cx, "remote");
    });
    wait_until(&mut app, |cx| {
        cx.find(("settings.remote.device.thisDevice", 0usize))
            .is_some()
    });

    click_in_settings(&mut app, ("settings.remote.device.revoke", 0usize));
    assert!(
        label(&mut app, "remote.danger.lead")
            .unwrap_or_default()
            .contains("revoked state")
    );
    app.click("remote.danger.cancel");
    assert_eq!(
        app.update(|_, cx| remote.read(cx).state().clone()),
        LinkState::Online
    );

    click_in_settings(&mut app, ("settings.remote.device.revoke", 0usize));
    app.click("remote.danger.confirm");
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Refused(Access::Revoked))
    });
}

#[gpui_kit::test]
fn restart_host_requires_confirmation_and_recovers_when_host_returns(cx: &mut TestAppContext) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (host, _host_dir, _, home) = boot_host(cx, |_| {});
    manage(&host, Command::SetEnabled(true));
    let installer_calls = calls.clone();
    host.update(|cx| {
        serve_host(
            FakeInstaller {
                calls: installer_calls,
                fail_install: false,
            },
            cx,
        );
    });

    let mut app = open_app(cx);
    let host_key = SecretKey::generate().public().to_string();
    let client_key = SecretKey::generate().public().to_string();
    pair_device(&host, &mut app, &client_key, "Office MacBook Pro");

    let online = Rc::new(Cell::new(true));
    let feeds = Rc::new(RefCell::new(Vec::<Task<Result<()>>>::new()));
    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    let served = feeds.clone();
    let peer = client_key.clone();
    let _accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let peer = peer.clone();
                let task = cx.update(|cx| calls::serve(cx, pipe, peer));
                served.borrow_mut().push(task);
            }
        })
    });

    let flag = online.clone();
    let remote = app.update(|_, cx| {
        remote::set_client_id(client_key.clone(), cx);
        let remote = Remote::connect(
            host_key.clone(),
            home.clone(),
            move || {
                if !flag.get() {
                    return std::future::ready(Err(Error::Other("restarting".into())));
                }
                std::future::ready(open_test_pipe(&tx))
            },
            cx,
        );
        remote::register_host("Home · linux".into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| {
        remote::switch_to_host(remote.clone(), cx);
        settings::open(cx, "remote");
    });
    wait_until(&mut app, |cx| {
        cx.find("settings.remote.updateStatus").is_some_and(|row| {
            row.description()
                .is_some_and(|text| text.contains("is up to date"))
        })
    });

    // Cancel keeps host running.
    click_in_settings(&mut app, "settings.remote.restart");
    assert!(app.find("remote.danger.sheet").is_some());
    app.click("remote.danger.cancel");
    assert!(calls.lock().unwrap().is_empty());

    // Confirm triggers host restart.
    click_in_settings(&mut app, "settings.remote.restart");
    app.click("remote.danger.confirm");
    wait_until(&mut app, |cx| {
        *calls.lock().unwrap() == ["restart"]
            && label(cx, "settings.remote.feedback").as_deref()
                == Some("Restarting Home · linux — reconnecting automatically")
    });

    // Host drops while restarting, then comes back online.
    online.set(false);
    feeds.borrow_mut().clear();
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Reconnecting)
    });
    assert_eq!(
        label(&mut app, "settings.remote.status").as_deref(),
        Some("Reconnecting…")
    );

    online.set(true);
    app.update(|_, cx| remote.read(cx).retry());
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    wait_until(&mut app, |cx| {
        label(cx, "settings.remote.feedback").is_some_and(|s| s.contains("Home · linux is back"))
    });
    assert_eq!(
        label(&mut app, "settings.remote.status").as_deref(),
        Some("On")
    );
}

#[cfg(target_os = "linux")]
#[gpui_kit::test]
fn reopen_remote_setup_and_skip_without_reapplying_access(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let history = calls.clone();
    app.update(|_, cx| {
        remote::set_start_at_login_runner(
            move |enabled| {
                history.lock().unwrap().push(enabled);
                Err(Error::Other("Fixture denied start at login".into()))
            },
            cx,
        );
        settings::open(cx, "remote");
    });
    wait_until(&mut app, |cx| cx.find("settings.remote.setup").is_some());
    assert_eq!(
        label(&mut app, "settings.remote.status").as_deref(),
        Some("Off")
    );
    app.click("settings.remote.setup");
    assert_eq!(
        label(&mut app, "remote.setup.next").as_deref(),
        Some("Enable remote access")
    );
    app.press("escape");
    assert!(app.find("remote.setup.sheet").is_none());
    assert!(calls.lock().unwrap().is_empty());
    app.update(|_, cx| settings::open(cx, "remote"));
    wait_until(&mut app, |cx| cx.find("settings.remote.setup").is_some());
    assert_eq!(
        label(&mut app, "settings.remote.status").as_deref(),
        Some("Off")
    );
    app.click("settings.remote.setup");
    app.click("remote.setup.next");
    wait_until(&mut app, |cx| {
        cx.find("remote.setup.relay.public").is_some()
    });
    assert!(app.update(|_, cx| devices::snapshot(cx).unwrap().enabled));
    assert_eq!(*calls.lock().unwrap(), [true]);
    // Skip after a real refusal from the synthetic login runner.
    app.click("remote.setup.next");
    wait_until(&mut app, |cx| cx.find("remote.setup.inviteCode").is_some());
    app.click("remote.setup.skip");
    assert!(
        label(&mut app, "remote.setup.summaryLogin")
            .unwrap()
            .contains("Fixture denied start at login")
    );
    assert!(
        label(&mut app, "remote.setup.summaryDevices")
            .unwrap()
            .contains("None yet")
    );
    app.click("remote.setup.done");
    app.update(|_, cx| settings::open(cx, "remote"));
    wait_until(&mut app, |cx| {
        label(cx, "settings.remote.status").as_deref() == Some("On")
    });
    assert!(
        app.find("settings.remote.setup").is_some(),
        "Remote is enabled but Settings no longer offers a way to reopen the setup wizard"
    );
    app.click("settings.remote.setup");
    wait_until(&mut app, |cx| {
        cx.find("remote.setup.relay.public").is_some()
    });
    app.click("remote.setup.back");
    assert!(app.find("remote.setup.next").is_some());
    app.press("escape");
    app.update(|_, cx| settings::open(cx, "remote"));
    wait_until(&mut app, |cx| cx.find("settings.remote.setup").is_some());
    app.click("settings.remote.setup");
    wait_until(&mut app, |cx| {
        cx.find("remote.setup.relay.public").is_some()
    });
    assert_eq!(*calls.lock().unwrap(), [true]);
    assert!(
        app.update(|_, cx| devices::snapshot(cx).is_some_and(|s| s.enabled && s.paired.is_empty()))
    );
}

#[gpui_kit::test]
fn remote_sheets_and_host_cards_hold_layout_at_768px_and_130_percent(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let owned = [
            "https://very-long-self-hosted-relay-hostname-for-layout-stability-check.example.dev/",
            "https://relay-two.internal.example.dev/",
            "https://relay-three.internal.example.dev/",
            "https://relay-four.internal.example.dev/",
            "https://relay-five.internal.example.dev/",
            "https://relay-six.internal.example.dev/",
            "https://relay-seven.internal.example.dev/",
            "https://relay-eight.internal.example.dev/",
        ]
        .into_iter()
        .map(|url| OwnedRelay {
            url: url.parse().unwrap(),
            id: SecretKey::generate().public(),
        })
        .collect();
        sb.state
            .set_block(
                RELAY_BLOCK,
                Relays {
                    public: true,
                    owned,
                },
            )
            .unwrap();
    });
    app.simulate_resize(gpui_kit::size(px(960.), px(768.)));
    app.update(|_, cx| {
        #[cfg(target_os = "linux")]
        remote::set_start_at_login_runner(|_| Ok(()), cx);
        settings::open(cx, "remote");
    });
    wait_until(&mut app, |cx| cx.find("settings.remote.setup").is_some());

    app.click("settings.remote.setup");
    wait_until(&mut app, |cx| cx.find("remote.setup.next").is_some());
    let assert_footer_in_panel = |cx: &mut TestApp, id: &'static str| {
        let panel = cx.find("overlay.panel").unwrap().bounds();
        let btn = cx.find(id).unwrap().bounds();
        assert!(
            btn.bottom() <= panel.bottom() + px(1.),
            "{id} clipped outside panel: {btn:?} vs {panel:?}"
        );
    };
    assert_footer_in_panel(&mut app, "remote.setup.next");

    app.click("remote.setup.next");
    wait_until(&mut app, |cx| {
        cx.find("remote.setup.relay.public").is_some()
    });
    assert_footer_in_panel(&mut app, "remote.setup.next");

    reveal(&mut app, "overlay.sheet.body", "remote.setup.addOwn");
    app.click("remote.setup.addOwn");
    wait_until(&mut app, |cx| {
        cx.find("remote.setup.install.domain").is_some()
    });
    assert_footer_in_panel(&mut app, "remote.setup.pairServer");
    app.click("remote.setup.install.domain");
    app.input("relay.example.dev");
    wait_until(&mut app, |cx| cx.find("remote.setup.install.cmd").is_some());
    assert_footer_in_panel(&mut app, "remote.setup.pairServer");
    let deb_before = app.find("remote.setup.install.deb").unwrap().bounds();
    let copy_before = app.find("remote.setup.install.copy").unwrap().bounds();
    app.click("remote.setup.install.copy");
    wait_until(&mut app, |cx| {
        label(cx, "remote.setup.install.copy").as_deref() == Some("Copied")
    });
    assert_eq!(
        app.find("remote.setup.install.copy")
            .unwrap()
            .bounds()
            .size
            .width,
        copy_before.size.width
    );
    assert_eq!(
        app.find("remote.setup.install.deb")
            .unwrap()
            .bounds()
            .left(),
        deb_before.left()
    );

    app.click("remote.setup.back");
    wait_until(&mut app, |cx| {
        cx.find("remote.setup.relay.public").is_some()
    });
    app.click("remote.setup.next");
    wait_until(&mut app, |cx| cx.find("remote.setup.copyCode").is_some());
    assert_footer_in_panel(&mut app, "remote.setup.skip");
    let regen_before = app.find("remote.setup.regenerate").unwrap().bounds();
    let invite_copy_before = app.find("remote.setup.copyCode").unwrap().bounds();
    app.click("remote.setup.copyCode");
    wait_until(&mut app, |cx| {
        label(cx, "remote.setup.copyCode").as_deref() == Some("Copied")
    });
    assert_eq!(
        app.find("remote.setup.copyCode")
            .unwrap()
            .bounds()
            .size
            .width,
        invite_copy_before.size.width
    );
    assert_eq!(
        app.find("remote.setup.regenerate").unwrap().bounds().left(),
        regen_before.left()
    );

    app.click("remote.setup.skip");
    wait_until(&mut app, |cx| cx.find("remote.setup.done").is_some());
    assert_footer_in_panel(&mut app, "remote.setup.done");
    app.click("remote.setup.done");

    app.update(|_, cx| settings::open(cx, "remote"));
    wait_until(&mut app, |cx| cx.find("settings.remote.copyKey").is_some());
    let page = app.find("settings.remote").unwrap().bounds();
    let id_box = app.find("settings.remote.identity").unwrap().bounds();
    let conn_box = app.find("settings.remote.connection").unwrap().bounds();
    assert!(id_box.right() <= page.right() + px(1.));
    assert!(conn_box.right() <= page.right() + px(1.));
    let owned_remove = app
        .find(("settings.remote.relay.remove", 0usize))
        .unwrap()
        .bounds();
    assert!(
        owned_remove.right() <= page.right() + px(1.),
        "long owned relay row keeps Remove inside page: {owned_remove:?} vs {page:?}"
    );

    let copy_key_w = app
        .find("settings.remote.copyKey")
        .unwrap()
        .bounds()
        .size
        .width;
    app.click("settings.remote.copyKey");
    wait_until(&mut app, |cx| {
        label(cx, "settings.remote.copyKey").as_deref() == Some("Copied")
    });
    assert_eq!(
        app.find("settings.remote.copyKey")
            .unwrap()
            .bounds()
            .size
            .width,
        copy_key_w
    );

    let why_w = app
        .find("settings.remote.whyToggle")
        .unwrap()
        .bounds()
        .size
        .width;
    app.click("settings.remote.whyToggle");
    wait_until(&mut app, |cx| {
        label(cx, "settings.remote.whyToggle").as_deref() == Some("Hide")
    });
    assert_eq!(
        app.find("settings.remote.whyToggle")
            .unwrap()
            .bounds()
            .size
            .width,
        why_w
    );

    app.click("settings.remote.testNetwork");
    wait_until(&mut app, |cx| {
        cx.find("remote.netCheck.verdict").is_some() && cx.find("remote.netCheck.relays").is_some()
    });
    let panel = app.find("overlay.panel").unwrap().bounds();
    let relays = app.find("remote.netCheck.relays").unwrap().bounds();
    let close = app.find("remote.netCheck.close").unwrap().bounds();
    assert!(
        relays.bottom() > close.top(),
        "netCheck body must overflow into scroll so footer pinning is exercised: {relays:?} vs {close:?} in {panel:?}"
    );
    assert_footer_in_panel(&mut app, "remote.netCheck.close");
    assert_footer_in_panel(&mut app, "remote.netCheck.rerun");
    app.click("remote.netCheck.close");
}

#[gpui_kit::test]
fn remote_settings_sheets_pin_footers_at_720x480_with_large_text(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    let task = app.update(|_, cx| devices::local(cx, Command::SetEnabled(true)));
    app.foreground_executor().block_test(task).unwrap();
    compact_large_text(&mut app);

    app.update(|_, cx| settings::open(cx, "remote"));
    wait_until(&mut app, |cx| {
        cx.find("settings.remote.addServer").is_some()
    });

    click_in_settings(&mut app, "settings.remote.addServer");
    wait_until(&mut app, |cx| cx.find("remote.addServer.confirm").is_some());
    assert_reachable(&mut app, "remote.addServer.cancel");
    assert_reachable(&mut app, "remote.addServer.confirm");
    app.click("remote.addServer.cancel");
    wait_until(&mut app, |cx| cx.find("remote.addServer.sheet").is_none());

    click_in_settings(&mut app, "settings.remote.off");
    wait_until(&mut app, |cx| cx.find("remote.danger.confirm").is_some());
    assert_reachable(&mut app, "remote.danger.cancel");
    assert_reachable(&mut app, "remote.danger.confirm");
}

#[gpui_kit::test]
fn remote_access_stays_off_on_a_fresh_config(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    let data_dir = app.sb.state.data_dir.clone();
    app.update(|_, cx| {
        kernel::core(cx).run_startup_chores();
        remote::install(true, cx);
        settings::open(cx, "remote");
    });
    wait_until(&mut app, |cx| {
        cx.find("settings.remote.status").is_some()
            && cx.update(|_, cx| devices::snapshot(cx).is_some())
    });
    assert!(app.update(|_, cx| !devices::snapshot(cx).unwrap().enabled));
    assert_eq!(
        label(&mut app, "settings.remote.status").as_deref(),
        Some("Off")
    );
    assert_eq!(
        app.find("settings.remote.toggle").unwrap().checked(),
        Some(false)
    );
    assert!(!data_dir.join("remote-devices.json").exists());
}

#[gpui_kit::test]
fn remote_access_stays_off_on_a_migrated_config(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        sb.state
            .set_block("panels", serde_json::json!({ "cap": 2 }))
            .unwrap();
        sb.state
            .set_block(
                RELAY_BLOCK,
                Relays {
                    public: false,
                    owned: Vec::new(),
                },
            )
            .unwrap();
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"panel.panels": "Cmd+7"}"#,
        )
        .unwrap();
    });
    let config_dir = app.sb.state.config_dir.clone();
    let data_dir = app.sb.state.data_dir.clone();
    app.update(|_, cx| {
        assert!(kernel::core(cx).run_startup_chores());
        remote::install(true, cx);
        settings::open(cx, "remote");
    });
    wait_until(&mut app, |cx| {
        cx.find("settings.remote.status").is_some()
            && cx.update(|_, cx| devices::snapshot(cx).is_some())
    });
    let migrated = CoreSettings::load(&config_dir);
    assert!(!migrated.other.contains_key("panels"));
    assert!(migrated.other.contains_key("council"));
    assert!(app.update(|_, cx| !devices::snapshot(cx).unwrap().enabled));
    assert_eq!(
        label(&mut app, "settings.remote.status").as_deref(),
        Some("Off")
    );
    assert_eq!(
        app.find("settings.remote.toggle").unwrap().checked(),
        Some(false)
    );
    assert!(!data_dir.join("remote-devices.json").exists());
}
