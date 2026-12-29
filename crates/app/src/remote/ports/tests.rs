use std::cell::RefCell;
use std::net::{Ipv4Addr, TcpListener};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as SyncMutex};
use std::time::{Duration, Instant};

use detached_core::error::Error;
use detached_core::git::testutil::Sandbox;
use detached_remote::{EndpointAddr, Link, Relays, SecretKey};
use futures::channel::oneshot;
use gpui_kit::{App, TestAppContext};
use kernel::activity::Activity;
use kernel::settings::Settings;

use super::{ForwardState, get, parse_ready_port, set_forward_opener, start, stop};

#[test]
fn parses_loopback_and_wildcard_ports_from_ready_lines() {
    assert_eq!(
        parse_ready_port("Local: http://localhost:5173/"),
        Some(5173)
    );
    assert_eq!(
        parse_ready_port("ready at http://127.0.0.1:8080/api"),
        Some(8080)
    );
    assert_eq!(parse_ready_port("listening on 0.0.0.0:3000"), Some(3000));
    assert_eq!(parse_ready_port("serving on [::1]:4000"), Some(4000));
    assert_eq!(parse_ready_port("bound [::]:9090"), Some(9090));
    assert_eq!(parse_ready_port("LOCALHOST:80"), Some(80));
    assert_eq!(parse_ready_port("listening on 192.168.1.5:5432"), None);
    assert_eq!(parse_ready_port("connected to notlocalhost:5173"), None);
    assert_eq!(parse_ready_port("my-localhost:5173"), None);
    assert_eq!(
        parse_ready_port("notlocalhost:5173 and http://localhost:3000"),
        Some(3000)
    );
    assert_eq!(parse_ready_port("localhost:0"), None);
    assert_eq!(parse_ready_port("started ok"), None);
}

#[gpui_kit::test]
fn rebinding_or_restarting_a_forward_waits_for_the_old_listener_to_close(cx: &mut TestAppContext) {
    let Sandbox { dir: _dir, state } = Sandbox::new();
    cx.executor().allow_parking();
    cx.update(|cx| kernel::init(Arc::new(state), cx));
    kernel::wait_until(cx, |cx| {
        Settings::global(cx).read(cx).revision().is_some() && !kernel::invalidate::rescanning(cx)
    });

    let relays = Relays {
        public: false,
        owned: Vec::new(),
    };
    let (link, _incoming) = cx
        .foreground_executor()
        .block_test(Link::bind(SecretKey::generate(), relays, 1024 * 1024))
        .unwrap();
    let addr = EndpointAddr::new(SecretKey::generate().public());
    let host_id = addr.id.to_string();

    // Whether the last forward has closed.
    let last: Rc<RefCell<Option<Box<dyn Fn() -> bool>>>> = Rc::default();
    let gate: Rc<RefCell<Option<oneshot::Receiver<()>>>> = Rc::default();
    let entered = Arc::new(AtomicBool::new(false));
    let (opener_gate, opener_entered, opener_link, opener_addr) =
        (gate.clone(), entered.clone(), link.clone(), addr.clone());
    cx.update(|cx| {
        set_forward_opener(
            move |_host, remote, local, cx| {
                let last = last.clone();
                let first = last.borrow().is_none();
                assert!(
                    last.borrow().as_ref().is_none_or(|closed| closed()),
                    "new forward started before the old one closed"
                );
                let wait = opener_gate.borrow_mut().take();
                let entered = opener_entered.clone();
                let link = opener_link.clone();
                let target = Arc::new(SyncMutex::new(opener_addr.clone()));
                cx.spawn(async move |_| {
                    if let Some(rx) = wait {
                        entered.store(true, Ordering::SeqCst);
                        _ = rx.await;
                    }
                    loop {
                        let forward = link.forward(target.clone(), remote, local).await;
                        let forward = forward.map_err(|e| Error::Other(e.to_string()))?;
                        // A child that another test forks can hold the port for a moment.
                        if first || forward.local == local {
                            // The task that listens holds the sender.
                            let active = forward.active.clone();
                            last.replace(Some(Box::new(move || active.has_changed().is_err())));
                            return Ok(forward);
                        }
                        forward.close().await;
                    }
                })
            },
            cx,
        );
    });

    let wait_for = |cx: &mut TestAppContext, what: &str, ok: &dyn Fn(&App) -> bool| {
        let started = Instant::now();
        while !cx.read(ok) {
            assert!(
                started.elapsed() < detached_core::testutil::scaled(Duration::from_secs(5)),
                "{what}"
            );
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
            cx.run_until_parked();
        }
    };
    let wait_bound = |cx: &mut TestAppContext, remote: u16, what: &str| {
        wait_for(cx, what, &|cx| {
            let Some(f) = get(&host_id, remote, cx) else {
                return false;
            };
            matches!(f.state, ForwardState::Listening | ForwardState::Offline)
        });
    };
    let local_of = |cx: &TestAppContext, r| cx.read(|cx| get(&host_id, r, cx).unwrap().local);

    let any = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let first = any.local_addr().unwrap().port();
    drop(any);

    // Initial bind picks a free local port on both IPv4 and IPv6 loopback.
    cx.update(|cx| start(host_id.clone(), first, 0, false, cx));
    wait_bound(cx, first, "initial forward did not bind");
    let port = local_of(cx, first);
    let other_remote = if port == first { first ^ 1 } else { first };

    // 1. Stopping one remote and immediately forwarding another on the same local port.
    cx.update(|cx| {
        stop(&host_id, first, cx);
        start(host_id.clone(), other_remote, port, false, cx);
    });
    wait_bound(cx, other_remote, "replacement forward did not bind");
    assert_eq!(local_of(cx, other_remote), port);

    // 2. In-place rebind (`local == 0` replaces the active listener on `port`).
    cx.update(|cx| {
        stop(&host_id, other_remote, cx);
        start(host_id.clone(), port, 0, false, cx);
    });
    wait_bound(cx, port, "rebind onto remote == port did not bind");
    assert_eq!(local_of(cx, port), port);
    for _ in 0..5 {
        cx.update(|cx| start(host_id.clone(), port, 0, false, cx));
        wait_bound(cx, port, "in-place rebind did not bind");
        assert_eq!(local_of(cx, port), port);
    }

    // 3. Immediate stop + restart on the same remote and local port.
    cx.update(|cx| {
        stop(&host_id, port, cx);
        start(host_id.clone(), port, port, false, cx);
    });
    wait_bound(cx, port, "restarted forward did not bind");
    assert_eq!(local_of(cx, port), port);

    // 4. Overlapping rebind while the previous bind is still in flight.
    let (release_tx, release_rx) = oneshot::channel();
    *gate.borrow_mut() = Some(release_rx);
    cx.update(|cx| start(host_id.clone(), port, 0, false, cx));
    wait_for(cx, "first bind did not enter opener", &|_| {
        entered.load(Ordering::SeqCst)
    });
    cx.update(|cx| start(host_id.clone(), port, port, false, cx));
    _ = release_tx.send(());
    wait_bound(cx, port, "overlapping rebind did not bind");
    assert_eq!(local_of(cx, port), port);

    let fallback = cx.read(|cx| {
        Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .any(|n| n.title.contains("could not be used"))
    });
    assert!(!fallback, "rebind unexpectedly fell back to another port");

    cx.update(|cx| stop(&host_id, port, cx));
    cx.run_until_parked();
    cx.foreground_executor().block_test(link.close());
    cx.update(kernel::end);
}
