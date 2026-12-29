use std::net::TcpListener;

use crate::common::*;
use detached_app::remote;
use detached_app::remote::ports::{self, ForwardState};
use detached_core::processes::{self, Definition};
use detached_core::settings::Settings;
use detached_remote::SecretKey;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::{ElementId, Task, TestAppContext, VisualTestContext, px, size};
use kernel::activity::Activity;
use kernel::calls::{self, Pipe};
use kernel::proc;
use kernel::remote::devices::{self, Access, Command, Reply};
use kernel::remote::{LinkState, Remote, knock};

fn desc(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id)
        .and_then(|el| el.description().map(String::from))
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
fn saved_forward_comes_back_after_restart_and_falls_back_when_port_is_taken(
    cx: &mut TestAppContext,
) {
    let mut host_app = cx.new_app();
    let mut home = open_app_with(&mut host_app, |sb| {
        let api_repo = repo(sb, "api");
        seed_web_process(sb, &api_repo);
    });
    let ws_id = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let api_path = home.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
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
    let line = Line::to(&mut host_app);
    line.cut();
    let _link = restarted.update(|_, cx| {
        install_loopback_forwarder(client_link.clone(), host_addr.clone(), cx);
        let dial = line.dial();
        let open = move || std::future::ready(dial());
        let link = Remote::connect(host_id.clone(), ws_id.clone(), open, cx);
        remote::restore_hosts(cx);
        link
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
            .message()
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
    // The port one had is asked for again at the next start.
    settle(&restarted);
    let saved = Settings::load(&sb.state.config_dir).block::<serde_json::Value>("remote_hosts");
    let saved = saved.unwrap().to_string();
    assert!(saved.contains(&desired_local.to_string()), "{saved}");
    // Before the host reconnects, the pill shows offline state.
    assert_eq!(
        desc(&mut restarted, "ports.pill").as_deref(),
        Some("offline")
    );

    // Once the host reconnects, the restored forward becomes Listening and carries bytes.
    line.mend(&mut restarted);
    wait_until(&mut restarted, |cx| {
        cx.update(|_, cx| {
            ports::get(&host_id, web_port, cx).is_some_and(|f| f.state == ForwardState::Listening)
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
fn forwards_come_back_after_access_was_off_and_go_with_a_revoked_device(cx: &mut TestAppContext) {
    let mut host_app = cx.new_app();
    let mut home = open_app(&mut host_app);
    let ws_id = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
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

    manage(&host_app, Command::SetEnabled(false));
    wait_until(&mut client, |cx| {
        desc(cx, "ports.pill").as_deref() == Some("offline")
            && cx.update(|_, cx| remote.read(cx).state() == &LinkState::Refused(Access::Off))
    });
    // A new one is refused; the one there is stays, on the disk too.
    client.update(|_, cx| ports::start(host_id.clone(), remote_port + 1, 0, false, cx));
    settle(&client);
    assert_eq!(client.update(|_, cx| ports::total_count(cx)), 1);

    manage(&host_app, Command::SetEnabled(true));
    client.update(|_, cx| remote.read(cx).retry());
    wait_until(&mut client, |cx| {
        cx.find("ports.pill").is_some()
            && cx.update(|_, cx| {
                ports::get(&host_id, remote_port, cx)
                    .is_some_and(|f| f.state == ForwardState::Listening)
            })
    });
    let rebound_local = client.update(|_, cx| ports::get(&host_id, remote_port, cx).unwrap().local);
    assert_eq!(rebound_local, desired_local);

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
