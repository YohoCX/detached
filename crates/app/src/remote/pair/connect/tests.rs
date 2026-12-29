use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use detached_core::git::testutil::Sandbox;
use detached_remote::SecretKey;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::{App, Entity, Task, TestAppContext, VisualTestContext};
use kernel::calls::{self, Pipe};
use kernel::remote::devices::{self, Access, Command, Reply};
use kernel::remote::{LinkState, Remote, Version};
use serde_json::json;

use super::*;
use crate::remote::pair::set_pipe_opener;
use crate::remote::{register_host, set_client_id};

fn frame(value: &serde_json::Value) -> Vec<u8> {
    let body = serde_json::to_vec(value).unwrap();
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    out
}

fn reply_once(
    value: serde_json::Value,
    kept: &RefCell<Vec<mpsc::Receiver<Vec<u8>>>>,
) -> detached_core::error::Result<Pipe> {
    let (client, mut server) = Pipe::pair();
    server.tx.try_send(frame(&value)).unwrap();
    kept.borrow_mut().push(server.rx);
    Ok(client)
}

fn boot_host(cx: &mut TestAppContext) -> (TestAppContext, tempfile::TempDir, [String; 2]) {
    let mut host = cx.new_app();
    let sb = Sandbox::new();
    let ws1 = sb.state.save_workspace("First".into(), None).unwrap();
    let ws2 = sb.state.save_workspace("Second".into(), None).unwrap();
    let Sandbox { dir, state } = sb;
    host.executor().allow_parking();
    host.update(|cx| kernel::init(Arc::new(state), cx));
    kernel::wait_until(&mut host, |cx| {
        kernel::settings::Settings::global(cx)
            .read(cx)
            .revision()
            .is_some()
            && !kernel::invalidate::rescanning(cx)
    });
    let enable = host.update(|cx| devices::local(cx, Command::SetEnabled(true)));
    host.foreground_executor().block_test(enable).unwrap();
    (host, dir, [ws1, ws2])
}

fn boot_client(cx: &mut TestAppContext, id: &str) -> tempfile::TempDir {
    let Sandbox { dir, state } = Sandbox::new();
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        crate::actions::init(cx);
        kernel::ui_state::install(Default::default(), cx);
        cx.set_global(kernel::plugins::CatalogSource {
            url: String::new(),
            key: String::new(),
        });
        kernel::init(Arc::new(state), cx);
        crate::register(cx);
        set_client_id(id.to_owned(), cx);
    });
    kernel::wait_until(cx, |cx| {
        kernel::settings::Settings::global(cx)
            .read(cx)
            .revision()
            .is_some()
            && !kernel::invalidate::rescanning(cx)
    });
    dir
}

fn host_pipe(
    host: &TestAppContext,
    endpoint: String,
    incompatible: Rc<Cell<bool>>,
    kept: Rc<RefCell<Vec<mpsc::Receiver<Vec<u8>>>>>,
) -> (
    Task<()>,
    impl Fn() -> detached_core::error::Result<Pipe> + Clone + 'static,
) {
    let (tx, mut rx) = mpsc::unbounded();
    let serve = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let endpoint = endpoint.clone();
                cx.update(|cx| calls::serve(cx, pipe, endpoint)).detach();
            }
        })
    });
    let open = move || {
        if incompatible.get() {
            let mut old = Version::current();
            old.protocol -= 1;
            return reply_once(json!(old), &kept);
        }
        let (client, server) = Pipe::pair();
        tx.unbounded_send(server).unwrap();
        Ok(client)
    };
    (serve, open)
}

fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    limit: Duration,
    done: impl Fn(&App) -> bool,
) {
    let started = Instant::now();
    loop {
        if cx.read(&done) {
            return;
        }
        cx.run_until_parked();
        if cx.read(&done) {
            return;
        }
        assert!(
            started.elapsed() < detached_core::testutil::scaled(limit),
            "timed out waiting for {what}"
        );
        let tick = cx.executor().timer(Duration::from_millis(10));
        cx.foreground_executor().block_test(tick);
    }
}

fn reach_max_backoff(cx: &mut VisualTestContext) {
    for secs in [31, 2, 4, 8, 16, 1] {
        cx.executor().advance_clock(Duration::from_secs(secs));
        cx.run_until_parked();
    }
}

fn invite_and_approve(
    host: &TestAppContext,
    host_id: &str,
    workspace: &str,
    sheet: &Entity<ConnectSheet>,
    cx: &mut VisualTestContext,
) {
    let Reply::Invite(invite) = host
        .foreground_executor()
        .block_test(host.update(|cx| devices::local(cx, Command::Invite)))
        .unwrap()
    else {
        panic!("expected invite");
    };
    let invitation = Invitation {
        name: "Home".into(),
        host: host_id.to_owned(),
        code: invite.code,
        workspace: workspace.to_owned(),
        relays: vec![],
        addrs: vec![],
        grants: vec![],
        expires_at: None,
        ttl: None,
    };
    sheet.update(cx, |s, cx| s.knock(invitation, "Laptop".into(), cx));
    wait_until(cx, "pending knock words", Duration::from_secs(5), |cx| {
        matches!(
            sheet.read(cx).step,
            ConnectStep::Waiting {
                status: WaitStatus::Words { .. } | WaitStatus::OwnWords(_),
                ..
            }
        ) && host.read(|cx| devices::snapshot(cx).is_some_and(|d| !d.pending.is_empty()))
    });
    let knock_id = host.read(|cx| {
        devices::snapshot(cx)
            .and_then(|d| d.pending.first().map(|k| k.id.clone()))
            .unwrap()
    });
    let approve = host.update(|cx| devices::local(cx, Command::Approve { knock: knock_id }));
    host.foreground_executor().block_test(approve).unwrap();
    sheet.update(cx, |s, cx| s.say(true, cx));
    wait_until(cx, "approval sync", Duration::from_secs(5), |cx| {
        matches!(
            sheet.read(cx).step,
            ConnectStep::Waiting {
                status: WaitStatus::Syncing,
                ..
            } | ConnectStep::Connected { .. }
        )
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn re_pairing_wakes_incompatible_and_revoked_links_of_that_host_only(cx: &mut TestAppContext) {
    let (host, _host_dir, [ws1, ws2]) = boot_host(cx);
    let host_id = SecretKey::generate().public().to_string();
    let other_id = SecretKey::generate().public().to_string();
    let client_id = SecretKey::generate().public().to_string();
    let _client_dir = boot_client(cx, &client_id);

    let kept = Rc::new(RefCell::new(Vec::new()));
    let incompatible = Rc::new(Cell::new(true));
    let (_serve, open_host) =
        host_pipe(&host, client_id.clone(), incompatible.clone(), kept.clone());
    let other_opens = Rc::new(Cell::new(0usize));
    let opens = other_opens.clone();
    let kept_other = kept.clone();
    let open_other = move || {
        opens.set(opens.get() + 1);
        reply_once(json!({"refused": "Off"}), &kept_other)
    };

    let (r1, r2, other) = cx.update(|cx| {
        let open1 = open_host.clone();
        let open2 = open_host.clone();
        let r1 = Remote::connect(
            host_id.clone(),
            ws1.clone(),
            move || std::future::ready(open1()),
            cx,
        );
        let r2 = Remote::connect(
            host_id.clone(),
            ws2.clone(),
            move || std::future::ready(open2()),
            cx,
        );
        let other = Remote::connect(
            other_id.clone(),
            ws1.clone(),
            move || std::future::ready(open_other()),
            cx,
        );
        register_host("Home".into(), r1.clone(), cx);
        register_host("Off".into(), other.clone(), cx);
        let open_pair = open_host.clone();
        set_pipe_opener(move |_| open_pair(), cx);
        (r1, r2, other)
    });

    let (base, cx) = cx.add_window_view(|w, cx| {
        let sheet = cx.new(|cx| ConnectSheet::new(w, cx));
        gpui_kit::base::Root::new(sheet, w, cx)
    });
    let sheet = cx.update(|_, cx| {
        base.read(cx)
            .view()
            .clone()
            .downcast::<ConnectSheet>()
            .unwrap()
    });
    wait_until(
        cx,
        "initial incompatible and off",
        Duration::from_secs(5),
        |cx| {
            matches!(r1.read(cx).state(), LinkState::Incompatible { .. })
                && matches!(r2.read(cx).state(), LinkState::Incompatible { .. })
                && other.read(cx).state() == &LinkState::Refused(Access::Off)
        },
    );
    reach_max_backoff(cx);
    other_opens.set(0);

    incompatible.set(false);
    invite_and_approve(&host, &host_id, &ws1, &sheet, cx);
    assert!(
        cx.read(
            |cx| !matches!(r1.read(cx).state(), LinkState::Incompatible { .. })
                && !matches!(r2.read(cx).state(), LinkState::Incompatible { .. })
        ),
        "re-pairing left existing Incompatible links parked"
    );
    wait_until(
        cx,
        "online after incompatible",
        Duration::from_secs(5),
        |cx| {
            matches!(sheet.read(cx).step, ConnectStep::Connected { .. })
                && r1.read(cx).state() == &LinkState::Online
                && r2.read(cx).state() == &LinkState::Online
        },
    );
    assert_eq!(other_opens.get(), 0, "must not wake an Access::Off host");

    let revoke = host.update(|cx| {
        devices::local(
            cx,
            Command::Revoke {
                endpoint: client_id.clone(),
            },
        )
    });
    host.foreground_executor().block_test(revoke).unwrap();
    wait_until(cx, "revoked links", Duration::from_secs(5), |cx| {
        r1.read(cx).state() == &LinkState::Refused(Access::Revoked)
            && r2.read(cx).state() == &LinkState::Refused(Access::Revoked)
    });
    reach_max_backoff(cx);
    other_opens.set(0);

    let before = cx.background_executor.now();
    invite_and_approve(&host, &host_id, &ws1, &sheet, cx);
    wait_until(cx, "online after revoke", Duration::from_secs(5), |cx| {
        matches!(sheet.read(cx).step, ConnectStep::Connected { .. })
            && r1.read(cx).state() == &LinkState::Online
            && r2.read(cx).state() == &LinkState::Online
    });
    assert!(
        cx.background_executor.now().duration_since(before) < Duration::from_secs(5),
        "re-pairing waited on revoked backoff instead of retrying immediately"
    );
    assert_eq!(other_opens.get(), 0, "must not wake an Access::Off host");

    cx.update(|_, cx| kernel::end(cx));
    host.update(kernel::end);
}
