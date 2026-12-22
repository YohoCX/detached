use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::common::*;
use detached_app::remote::ports::{self, ForwardState};
use detached_app::{actions, remote};
use detached_core::api;
use detached_core::error::Error;
use detached_core::processes::{self, Definition};
use detached_core::settings::Settings;
use detached_remote::{EndpointAddr, Incoming, Link, Relays, SecretKey};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::{App, ElementId, Task, TestAppContext, VisualTestContext, px, size};
use kernel::activity::Activity;
use kernel::calls::{self, Pipe};
use kernel::proc;
use kernel::remote::devices::{self, Access, Command, Reply};
use kernel::remote::{LinkState, Remote, knock};
use kernel::workspace::Workspace;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|el| el.label().map(String::from))
}

fn desc(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id)
        .and_then(|el| el.description().map(String::from))
}

fn no_relays() -> Relays {
    Relays {
        public: false,
        owned: Vec::new(),
    }
}

fn loopback_links(cx: &mut TestAppContext) -> (Link, Link, EndpointAddr) {
    let (host, mut incoming) = cx
        .foreground_executor()
        .block_test(Link::bind(SecretKey::generate(), no_relays(), 1024 * 1024))
        .expect("host link binds");
    let (client, _client_in) = cx
        .foreground_executor()
        .block_test(Link::bind(SecretKey::generate(), no_relays(), 1024 * 1024))
        .expect("client link binds");
    let addr = host.addr();
    // Accept tunnels on a real OS thread so blocking TcpStream calls in tests do not starve it.
    std::thread::spawn(move || {
        futures::executor::block_on(async move {
            let mut tunnels = Vec::new();
            while let Some(item) = incoming.recv().await {
                if let Incoming::Tcp(req) = item {
                    tunnels.push(req.accept());
                }
            }
        });
    });
    (host, client, addr)
}

fn install_loopback_forwarder(
    client_link: Link,
    addr: EndpointAddr,
    cx: &mut App,
) -> Arc<Mutex<Vec<(u16, u16)>>> {
    let requested = Arc::new(Mutex::new(Vec::new()));
    let log = requested.clone();
    ports::set_forward_opener(
        move |_host_id, remote, local, cx| {
            log.lock().unwrap().push((remote, local));
            let link = client_link.clone();
            let target = Arc::new(Mutex::new(addr.clone()));
            cx.spawn(async move |_| {
                link.forward(target, remote, local)
                    .await
                    .map_err(|e| Error::Other(e.to_string()))
            })
        },
        cx,
    );
    requested
}

fn echo_round_trip(port: u16, payload: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect forwarded port");
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();
    stream.write_all(payload.as_bytes()).expect("write payload");
    stream.shutdown(Shutdown::Write).expect("half-close write");
    let mut reply = String::new();
    stream.read_to_string(&mut reply).expect("read echo reply");
    reply
}

fn seed_web_process(sb: &Sandbox, root: &std::path::Path) {
    let fake = detached_core::testutil::fake_pg();
    let def = Definition {
        name: "web".into(),
        command: format!("'{}' listen", fake.display()),
        ready: Some("^listening".into()),
        ..Default::default()
    };
    processes::save(&sb.state, root, &def).unwrap();
}

fn start_and_wait_web(home: &mut TestApp, repo_path: &str) -> u16 {
    let started = home.update(|_, cx| proc::start(cx, repo_path, "web", false));
    home.foreground_executor().block_test(started).unwrap();
    wait_until(home, |cx| {
        cx.update(|_, cx| proc::get(cx, repo_path, "web").is_some_and(|p| p.read(cx).ready))
    });
    home.update(|_, cx| {
        proc::get(cx, repo_path, "web")
            .unwrap()
            .read(cx)
            .log
            .iter()
            .find_map(|line| line.trim().strip_prefix("listening ")?.parse().ok())
            .expect("fake_pg listening port in log")
    })
}

fn stop_web(home: &mut TestApp, repo_path: &str) {
    let stopped = home.update(|_, cx| proc::stop(cx, repo_path, "web", false));
    home.foreground_executor().block_test(stopped).unwrap();
}

#[gpui_kit::test]
fn ports_screen_forwards_bytes_shows_pill_and_survives_workspace_switch(cx: &mut TestAppContext) {
    let mut host_app = cx.new_app();
    let mut ws2_id = String::new();
    let mut home = open_app_with(&mut host_app, |sb| {
        let api_repo = repo(sb, "api");
        seed_web_process(sb, &api_repo);
        let ops_dir = sb.path("ops");
        std::fs::create_dir(&ops_dir).unwrap();
        let ops_repo = ops_dir.join("ops");
        std::fs::create_dir(&ops_repo).unwrap();
        sb.git(&ops_repo, &["init", "-q"]);
        sb.commit(&ops_repo, "README.md", "ops\n", "initial");
        ws2_id = api::save_workspace(&sb.state, "Ops".into(), None).unwrap();
        api::add_folder(
            &sb.state,
            Some(ws2_id.clone()),
            ops_dir.display().to_string(),
        )
        .unwrap();
    });
    let ws1_id = home.workspace(|w, _| w.local_id().workspace.clone());
    let api_path = home.workspace(|w, _| w.repos()[0].path.clone());
    let web_port = start_and_wait_web(&mut home, &api_path);

    let (host_link, client_link, host_addr) = loopback_links(cx);
    let host_id = host_addr.id.to_string();

    let mut client = open_app(cx);
    client.simulate_resize(size(px(1400.), px(900.)));
    let (remote, requested) = host_app.read(|server| {
        client.update(|_, cx| {
            let requested = install_loopback_forwarder(client_link.clone(), host_addr.clone(), cx);
            let remote = Remote::loopback(host_id.clone(), ws1_id.clone(), server, cx);
            remote::remember_host("Home".into(), host_addr.clone(), remote.clone(), cx);
            (remote, requested)
        })
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    client.update(|_, cx| remote::switch_to_host(remote.clone(), cx));
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            let w = Workspace::get(cx);
            w.scope().id().workspace == ws1_id && !w.repos().is_empty()
        })
    });

    // Processes & Files screen shows the running process's port column.
    client.update(|w, cx| actions::dispatch(w, cx, "room.processes"));
    let proc_port_text = format!(":{web_port}");
    wait_until(&mut client, |cx| {
        cx.find("room.processes").is_some()
            && cx.find("room.proc.forward").is_some()
            && label(cx, "room.proc.forward")
                .as_deref()
                .is_some_and(|l| l.contains(&proc_port_text))
    });
    // Close Processes & Files, then open Ports from Places ("⋯" menu on Home machine).
    client.press("escape");
    client.update(|w, cx| actions::dispatch(w, cx, "workspace.switch"));
    let host_header = format!("places.machine.host.{host_id}");
    let host_more = format!("places.machine.more.{host_id}");
    wait_until(&mut client, |cx| {
        cx.find("places").is_some() && label(cx, host_header.clone()).as_deref() == Some("Home")
    });
    client.click(host_more);
    client.update(|w, cx| assert!(ui::menu::pick("Ports", w, cx)));
    wait_until(&mut client, |cx| cx.find("ports").is_some());

    let port_label = format!(":{web_port}");
    wait_until(&mut client, |cx| {
        (0..16usize).any(|i| label(cx, ("ports.row", i)).as_deref() == Some(port_label.as_str()))
    });
    let row_idx = (0..16usize)
        .find(|&i| label(&mut client, ("ports.row", i)).as_deref() == Some(port_label.as_str()))
        .unwrap();
    assert!(
        desc(&mut client, ("ports.row", row_idx))
            .as_deref()
            .is_some_and(|d| d.contains("web")),
        "expected owner web on port row"
    );

    // Forward the port via Enter; pill appears and bytes flow through the tunnel.
    for _ in 0..row_idx {
        client.press("j");
    }
    client.press("enter");
    wait_until(&mut client, |cx| {
        cx.find("ports.pill").is_some()
            && cx.update(|_, cx| {
                ports::get(&host_id, web_port, cx)
                    .is_some_and(|f| f.state == ForwardState::Listening)
            })
    });
    assert!(
        label(&mut client, "ports.pill")
            .as_deref()
            .is_some_and(|l| l.contains("⇄ 1"))
    );
    let local_port = client.update(|_, cx| ports::get(&host_id, web_port, cx).unwrap().local);
    assert_eq!(echo_round_trip(local_port, "hello tunnel"), "hello tunnel");

    // Edit local port with `e` and verify bytes go through the new local port.
    let custom_local = (1u16..=3)
        .map(|d| local_port.checked_add(d).unwrap_or(local_port - d))
        .find(|&p| p != web_port)
        .unwrap();
    requested.lock().unwrap().clear();
    client.press("e");
    wait_until(&mut client, |cx| cx.find("ports.edit.input").is_some());
    client.input(&custom_local.to_string());
    client.click("ports.edit.save");
    wait_until(&mut client, |cx| {
        requested.lock().unwrap().last() == Some(&(web_port, custom_local))
            && cx.update(|_, cx| {
                ports::get(&host_id, web_port, cx)
                    .is_some_and(|f| f.state == ForwardState::Listening)
            })
    });
    let edited_local = client.update(|_, cx| ports::get(&host_id, web_port, cx).unwrap().local);
    assert_eq!(echo_round_trip(edited_local, "edited port"), "edited port");
    client.press("escape");

    // Places machine header shows the host's forward count at open.
    client.update(|w, cx| actions::dispatch(w, cx, "workspace.switch"));
    wait_until(&mut client, |cx| {
        cx.find("places").is_some()
            && desc(cx, host_header.clone())
                .as_deref()
                .is_some_and(|d| d.contains("⇄1"))
    });
    client.press("escape");

    // Switch to the second workspace on the same host; the forward and pill survive.
    let ws2_remote = client.update(|_, cx| {
        let base_scope = remote.read(cx).scope().clone();
        Remote::workspace(&base_scope, ws2_id.clone(), cx)
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| ws2_remote.read(cx).state() == &LinkState::Online)
    });
    client.update(|_, cx| {
        remote::update_host_remote(ws2_remote.clone(), cx);
        remote::switch_to_host(ws2_remote.clone(), cx);
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().workspace == ws2_id)
    });
    assert!(client.find("ports.pill").is_some());
    assert_eq!(
        echo_round_trip(edited_local, "after workspace switch"),
        "after workspace switch"
    );

    // Stop the forward from Ports screen opened via leader P (`ports.open`) + `x`.
    let leader = if cfg!(target_os = "macos") {
        "cmd-shift-space"
    } else {
        "ctrl-shift-space"
    };
    client.press(leader);
    client.press("p");
    wait_until(&mut client, |cx| cx.find("ports").is_some());
    client.press("x");
    wait_until(&mut client, |cx| cx.find("ports.pill").is_none());
    assert_eq!(client.update(|_, cx| ports::total_count(cx)), 0);

    stop_web(&mut home, &api_path);
    cx.foreground_executor().block_test(host_link.close());
    cx.foreground_executor().block_test(client_link.close());
}

#[gpui_kit::test]
fn saved_forward_comes_back_after_restart_and_falls_back_when_port_is_taken(
    cx: &mut TestAppContext,
) {
    let mut host_app = cx.new_app();
    let mut ws2_id = String::new();
    let mut home = open_app_with(&mut host_app, |sb| {
        let api_repo = repo(sb, "api");
        seed_web_process(sb, &api_repo);
        ws2_id = api::save_workspace(&sb.state, "Ops".into(), None).unwrap();
    });
    let ws_id = home.workspace(|w, _| w.local_id().workspace.clone());
    let api_path = home.workspace(|w, _| w.repos()[0].path.clone());
    let web_port = start_and_wait_web(&mut home, &api_path);

    let (host_link, client_link, host_addr) = loopback_links(cx);
    let host_id = host_addr.id.to_string();

    let (sb, desired_local) = {
        let mut first_cx = cx.new_app();
        let mut client = open_app(&mut first_cx);
        let remote = host_app.read(|server| {
            client.update(|_, cx| {
                install_loopback_forwarder(client_link.clone(), host_addr.clone(), cx);
                let remote = Remote::loopback(host_id.clone(), ws_id.clone(), server, cx);
                remote::remember_host("Home".into(), host_addr.clone(), remote.clone(), cx);
                remote
            })
        });
        wait_until(&mut client, |cx| {
            cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
        });
        client.update(|_, cx| ports::start(host_id.clone(), web_port, 0, false, cx));
        wait_until(&mut client, |cx| {
            cx.update(|_, cx| {
                ports::get(&host_id, web_port, cx)
                    .is_some_and(|f| f.state == ForwardState::Listening)
            })
        });
        let desired_local =
            client.update(|_, cx| ports::get(&host_id, web_port, cx).unwrap().local);
        // Wait until the saved forward is flushed to settings.json on disk.
        let config_dir = client.sb.state.config_dir.clone();
        wait_until(&mut client, |_| {
            let reloaded = Settings::load(&config_dir);
            reloaded
                .block::<serde_json::Value>("remote_hosts")
                .is_some_and(|v| v.to_string().contains(&desired_local.to_string()))
        });
        (client.sb, desired_local)
    };

    // Wait for the dropped client's Tokio listener task to release `desired_local`, then hold it.
    let mut blocker = None;
    let mut restarted_app = cx.new_app();
    let mut restarted = boot_app(&mut restarted_app, &sb);
    wait_until(&mut restarted, |_| {
        if blocker.is_none() {
            blocker = TcpListener::bind(("127.0.0.1", desired_local)).ok();
        }
        blocker.is_some()
    });
    let _blocker = blocker.expect("reclaimed desired_local");
    restarted.simulate_resize(size(px(1400.), px(900.)));
    restarted.update(|_, cx| {
        install_loopback_forwarder(client_link.clone(), host_addr.clone(), cx);
        remote::restore_hosts(cx);
    });
    wait_until(&mut restarted, |cx| {
        cx.find("ports.pill").is_some()
            && cx.update(|_, cx| {
                ports::get(&host_id, web_port, cx)
                    .is_some_and(|f| f.local != 0 && f.local != desired_local)
            })
    });
    let fallback_local =
        restarted.update(|_, cx| ports::get(&host_id, web_port, cx).unwrap().local);
    let notice = restarted.update(|_, cx| {
        Activity::global(cx)
            .read(cx)
            .message
            .as_ref()
            .map(|m| m.text.clone())
    });
    assert!(
        notice
            .as_deref()
            .is_some_and(|t| t.contains(&desired_local.to_string())
                && t.contains(&fallback_local.to_string())),
        "expected fallback message mentioning {desired_local} -> {fallback_local}, got {notice:?}"
    );
    // Before the host reconnects, the pill shows offline state.
    assert_eq!(
        desc(&mut restarted, "ports.pill").as_deref(),
        Some("offline")
    );

    // Once the host reconnects, the restored forward becomes Listening and carries bytes.
    let reconnected = host_app.read(|server| {
        restarted.update(|_, cx| {
            let remote = Remote::loopback(host_id.clone(), ws2_id.clone(), server, cx);
            remote::update_host_remote(remote.clone(), cx);
            remote
        })
    });
    wait_until(&mut restarted, |cx| {
        cx.update(|_, cx| {
            reconnected.read(cx).state() == &LinkState::Online
                && ports::get(&host_id, web_port, cx)
                    .is_some_and(|f| f.state == ForwardState::Listening)
        })
    });
    assert_eq!(
        desc(&mut restarted, "ports.pill").as_deref(),
        Some("listening")
    );
    assert_eq!(
        echo_round_trip(fallback_local, "after restart"),
        "after restart"
    );

    // Removing the host tears down its forwards.
    restarted.update(|w, cx| remote::remove_host(&host_id, w, cx));
    wait_until(&mut restarted, |cx| cx.find("ports.pill").is_none());
    assert_eq!(restarted.update(|_, cx| ports::total_count(cx)), 0);

    stop_web(&mut home, &api_path);
    cx.foreground_executor().block_test(host_link.close());
    cx.foreground_executor().block_test(client_link.close());
}

#[gpui_kit::test]
fn ready_toast_appears_when_host_process_becomes_ready_and_forwards_on_click(
    cx: &mut TestAppContext,
) {
    let mut host_app = cx.new_app();
    let mut ws2_id = String::new();
    let mut home = open_app_with(&mut host_app, |sb| {
        let api_repo = repo(sb, "api");
        seed_web_process(sb, &api_repo);
        ws2_id = api::save_workspace(&sb.state, "Ops".into(), None).unwrap();
    });
    let ws_id = home.workspace(|w, _| w.local_id().workspace.clone());
    let api_path = home.workspace(|w, _| w.repos()[0].path.clone());

    let (host_link, client_link, host_addr) = loopback_links(cx);
    let host_id = host_addr.id.to_string();

    let mut client = open_app(cx);
    client.simulate_resize(size(px(1400.), px(900.)));
    let remote = host_app.read(|server| {
        client.update(|_, cx| {
            install_loopback_forwarder(client_link.clone(), host_addr.clone(), cx);
            let remote = Remote::loopback(host_id.clone(), ws_id.clone(), server, cx);
            remote::remember_host("Home".into(), host_addr.clone(), remote.clone(), cx);
            remote
        })
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    settle(&client);

    // Start the process on the host AFTER the client is online; wait for the ready toast.
    let web_port = start_and_wait_web(&mut home, &api_path);
    let expected_title = format!("web is listening on :{web_port}");
    wait_until(&mut client, |cx| {
        cx.find("notice.act").is_some()
            && cx.update(|_, cx| {
                Activity::global(cx)
                    .read(cx)
                    .notices
                    .iter()
                    .any(|n| n.title == expected_title)
            })
    });
    assert_eq!(
        label(&mut client, "notice.act").as_deref(),
        Some("Forward and open")
    );
    // Toast never forwards silently.
    assert_eq!(client.update(|_, cx| ports::total_count(cx)), 0);

    // Clicking the toast action forwards the port, shows the pill, opens the URL and echoes bytes.
    client.click("notice.act");
    wait_until(&mut client, |cx| {
        cx.find("ports.pill").is_some()
            && cx.update(|_, cx| {
                ports::get(&host_id, web_port, cx)
                    .is_some_and(|f| f.state == ForwardState::Listening)
            })
    });
    let local_port = client.update(|_, cx| ports::get(&host_id, web_port, cx).unwrap().local);
    assert_eq!(
        client.opened_url(),
        Some(format!("http://localhost:{local_port}"))
    );
    assert_eq!(echo_round_trip(local_port, "from toast"), "from toast");

    stop_web(&mut home, &api_path);
    cx.foreground_executor().block_test(host_link.close());
    cx.foreground_executor().block_test(client_link.close());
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
fn refused_host_tears_down_forwards_rejects_new_ones_and_clears_saved_on_revoke(
    cx: &mut TestAppContext,
) {
    let mut host_app = cx.new_app();
    let mut home = open_app(&mut host_app);
    let ws_id = home.workspace(|w, _| w.local_id().workspace.clone());
    let dummy_remote = TcpListener::bind("127.0.0.1:0").unwrap();
    let remote_port = dummy_remote.local_addr().unwrap().port();

    let (host_link, client_link, host_addr) = loopback_links(cx);
    let host_id = host_addr.id.to_string();
    let endpoint = SecretKey::generate().public().to_string();

    manage(&host_app, Command::SetEnabled(true));
    let Reply::Invite(invite) = manage(&host_app, Command::Invite) else {
        panic!("expected invite");
    };
    let (_accept, open_pipe) = host_device_pipe(&host_app, &endpoint);

    let mut client = open_app(cx);
    client.simulate_resize(size(px(1400.), px(900.)));
    let pipe = client
        .foreground_executor()
        .block_test(open_pipe())
        .unwrap();
    let knock_task = client.update(|_, cx| {
        let code = invite.code;
        cx.spawn(async move |cx| knock(pipe, code, "Office Mac".into(), cx).await)
    });
    let pairing = client.foreground_executor().block_test(knock_task).unwrap();
    manage(
        &host_app,
        Command::Approve {
            knock: pairing.knock.id.clone(),
        },
    );
    client
        .foreground_executor()
        .block_test(pairing.wait(std::future::ready(true)))
        .unwrap();

    let remote = client.update(|_, cx| {
        install_loopback_forwarder(client_link.clone(), host_addr.clone(), cx);
        let remote = Remote::connect(host_id.clone(), ws_id.clone(), open_pipe, cx);
        remote::remember_host("Home".into(), host_addr.clone(), remote.clone(), cx);
        remote
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });

    client.update(|_, cx| ports::start(host_id.clone(), remote_port, 0, false, cx));
    wait_until(&mut client, |cx| {
        cx.find("ports.pill").is_some()
            && cx.update(|_, cx| {
                ports::get(&host_id, remote_port, cx)
                    .is_some_and(|f| f.state == ForwardState::Listening)
            })
    });
    let desired_local = client.update(|_, cx| ports::get(&host_id, remote_port, cx).unwrap().local);
    let config_dir = client.sb.state.config_dir.clone();
    wait_until(&mut client, |_| {
        Settings::load(&config_dir)
            .block::<serde_json::Value>("remote_hosts")
            .is_some_and(|v| v.to_string().contains(&desired_local.to_string()))
    });

    // Turning remote access off drops active listeners and rejects new forwards.
    manage(&host_app, Command::SetEnabled(false));
    wait_until(&mut client, |cx| {
        cx.find("ports.pill").is_none()
            && cx.update(|_, cx| remote.read(cx).state() == &LinkState::Refused(Access::Off))
    });
    assert_eq!(client.update(|_, cx| ports::total_count(cx)), 0);
    wait_until(&mut client, |_| {
        TcpListener::bind(("127.0.0.1", desired_local)).is_ok()
    });
    client.update(|_, cx| ports::start(host_id.clone(), remote_port, desired_local, false, cx));
    settle(&client);
    assert!(client.update(|_, cx| ports::get(&host_id, remote_port, cx).is_none()));
    assert_eq!(client.update(|_, cx| ports::total_count(cx)), 0);

    // Re-enabling access lets the host reconnect and start the forward again.
    manage(&host_app, Command::SetEnabled(true));
    client.update(|_, cx| remote.read(cx).retry());
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    client.update(|_, cx| ports::start(host_id.clone(), remote_port, 0, false, cx));
    wait_until(&mut client, |cx| {
        cx.find("ports.pill").is_some()
            && cx.update(|_, cx| {
                ports::get(&host_id, remote_port, cx)
                    .is_some_and(|f| f.state == ForwardState::Listening)
            })
    });
    let rebound_local = client.update(|_, cx| ports::get(&host_id, remote_port, cx).unwrap().local);

    // Revoking the device drops the listener, clears saved forwards on disk, and rejects new ones.
    manage(&host_app, Command::Revoke { endpoint });
    wait_until(&mut client, |cx| {
        cx.find("ports.pill").is_none()
            && cx.update(|_, cx| remote.read(cx).state() == &LinkState::Refused(Access::Revoked))
    });
    assert_eq!(client.update(|_, cx| ports::total_count(cx)), 0);
    wait_until(&mut client, |_| {
        TcpListener::bind(("127.0.0.1", rebound_local)).is_ok()
    });
    wait_until(&mut client, |_| {
        Settings::load(&config_dir)
            .block::<serde_json::Value>("remote_hosts")
            .is_none_or(|v| !v.to_string().contains(&host_id))
    });
    client.update(|_, cx| ports::start(host_id.clone(), remote_port, desired_local, false, cx));
    settle(&client);
    assert!(client.update(|_, cx| ports::get(&host_id, remote_port, cx).is_none()));

    drop(dummy_remote);
    cx.foreground_executor().block_test(host_link.close());
    cx.foreground_executor().block_test(client_link.close());
}
