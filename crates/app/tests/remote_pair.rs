use std::sync::Arc;

use crate::common::*;
use detached_app::remote;
use detached_app::remote::pair::{self, Invitation, InviteTarget};
use detached_core::api;
use detached_remote::SecretKey;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::{Task, TestAppContext, VisualTestContext};
use kernel::activity::Activity;
use kernel::calls::{self, Pipe};
use kernel::remote::devices::{self, Access, Command, Reply};
use kernel::remote::{LinkState, Remote, knock};
use kernel::workspace::Workspace;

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
    impl Fn() -> detached_core::error::Result<Pipe> + Clone + use<>,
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
    (accept, move || open_test_pipe(&tx))
}

fn manage(host: &TestAppContext, command: Command) -> Reply {
    let task = host.update(|cx| devices::local(cx, command));
    host.foreground_executor().block_test(task).unwrap()
}

fn enable_local(cx: &mut VisualTestContext) {
    let task = cx.update(|_, cx| devices::local(cx, Command::SetEnabled(true)));
    cx.foreground_executor().block_test(task).unwrap();
}

#[gpui_kit::test]
fn paired_remote_client_can_invite_and_approve_a_new_device(cx: &mut TestAppContext) {
    let (host, _host_dir, home) = boot_host(cx, |_| {});
    manage(&host, Command::SetEnabled(true));
    let host_key = SecretKey::generate().public().to_string();
    let owner_key = SecretKey::generate().public().to_string();
    let joiner_key = SecretKey::generate().public().to_string();

    let mut app = open_app(cx);
    let (_accept_owner, owner_pipe) = host_device_pipe(&host, &owner_key);
    host.update(|cx| {
        devices::serve_invite_routes(
            |_, _, _| {
                Task::ready(Some(devices::InviteRoutes {
                    relays: vec!["https://relay.example.dev/".into()],
                    addrs: vec!["127.0.0.1:443".into()],
                    grants: vec![devices::AdmissionGrant {
                        url: "https://relay.example.dev/".into(),
                        id: "relay-key".into(),
                        grant: serde_json::json!({"payload":"opaque relay grant"}),
                    }],
                }))
            },
            cx,
        );
    });
    let Reply::Invite(seed_invite) = manage(&host, Command::Invite) else {
        panic!("expected invite");
    };
    let pipe = owner_pipe().unwrap();
    let seed_knock = app.update(|_, cx| {
        cx.spawn(async move |cx| knock(pipe, seed_invite.code, "Owner Mac".into(), cx).await)
    });
    let seed_pairing = app.foreground_executor().block_test(seed_knock).unwrap();
    manage(
        &host,
        Command::Approve {
            knock: seed_pairing.knock.id.clone(),
        },
    );
    app.foreground_executor()
        .block_test(seed_pairing.wait(std::future::ready(true)))
        .unwrap();

    let remote = app.update(|_, cx| {
        let open = owner_pipe.clone();
        let remote = Remote::connect(
            host_key.clone(),
            home.clone(),
            move || std::future::ready(open()),
            cx,
        );
        remote::register_host("Home · linux".into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });

    app.update(|w, cx| {
        pair::open_invite_for(
            InviteTarget::Remote {
                name: "Home · linux".into(),
                host_id: host_key.clone(),
                workspace: home.clone(),
                remote: remote.clone(),
            },
            w,
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("remote.invite.code").is_some());
    let decoded = Invitation::decode(&label(&mut app, "remote.invite.code").unwrap()).unwrap();
    assert_eq!(decoded.relays, ["https://relay.example.dev/"]);
    assert_eq!(decoded.addrs, ["127.0.0.1:443"]);
    assert_eq!(decoded.grants[0].id, "relay-key");

    let (_accept_joiner, joiner_pipe) = host_device_pipe(&host, &joiner_key);
    let pipe = joiner_pipe().unwrap();
    let knock_task = app.update(|_, cx| {
        let code = decoded.code.clone();
        cx.spawn(async move |cx| knock(pipe, code, "Second Laptop".into(), cx).await)
    });
    let pairing = app.foreground_executor().block_test(knock_task).unwrap();

    wait_until(&mut app, |cx| cx.find("remote.confirm.sheet").is_some());
    assert!(app.find("remote.invite.sheet").is_none());
    app.click("remote.confirm.approve");
    wait_until(&mut app, |cx| cx.find("remote.confirm.sheet").is_none());
    app.foreground_executor()
        .block_test(pairing.wait(std::future::ready(true)))
        .unwrap();
    assert_eq!(
        host.read(|cx| devices::snapshot(cx).and_then(|d| d.paired.get(&joiner_key).cloned()))
            .as_deref(),
        Some("Second Laptop")
    );
}

#[gpui_kit::test]
fn a_pair_broadcast_can_revoke_the_new_device_from_another_workspace(cx: &mut TestAppContext) {
    let (host, _dir, home) = boot_host(cx, |_| {});
    let mut office = open_app(cx);
    manage(&host, Command::SetEnabled(true));
    let pair = |app: &mut VisualTestContext,
                open: &dyn Fn() -> detached_core::error::Result<Pipe>,
                name: &str| {
        let Reply::Invite(invite) = manage(&host, Command::Invite) else {
            panic!("expected invitation");
        };
        let pipe = open().unwrap();
        let name = name.to_owned();
        let task =
            app.update(|_, cx| cx.spawn(async move |cx| knock(pipe, invite.code, name, cx).await));
        let pairing = app.foreground_executor().block_test(task).unwrap();
        manage(
            &host,
            Command::Approve {
                knock: pairing.knock.id.clone(),
            },
        );
        app.foreground_executor()
            .block_test(pairing.wait(std::future::ready(true)))
            .unwrap();
    };
    let (_accept_office, office_pipe) = host_device_pipe(&host, "office-key");
    pair(&mut office, &office_pipe, "Office");
    let office_remote = office.update(|_, cx| {
        Remote::connect(
            "home-key".into(),
            home.clone(),
            move || std::future::ready(office_pipe()),
            cx,
        )
    });
    wait_until(&mut office, |app| {
        app.update(|_, cx| office_remote.read(cx).state() == &LinkState::Online)
    });
    assert!(
        office.find("notice.act").is_none(),
        "the initial roster is silent"
    );

    let mut laptop_app = cx.new_app();
    let mut laptop = open_app(&mut laptop_app);
    let (_accept_laptop, laptop_pipe) = host_device_pipe(&host, "laptop-key");
    pair(&mut laptop, &laptop_pipe, "Laptop");
    let laptop_remote = laptop.update(|_, cx| {
        Remote::connect(
            "home-key".into(),
            home,
            move || std::future::ready(laptop_pipe()),
            cx,
        )
    });
    wait_until(&mut laptop, |app| {
        app.update(|_, cx| laptop_remote.read(cx).state() == &LinkState::Online)
    });
    wait_until(&mut office, |app| {
        app.update(|_, cx| {
            Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .any(|n| n.title == "New device paired: Laptop")
        }) && label(app, "notice.act").as_deref() == Some("Revoke")
    });
    assert!(office.workspace(|w, cx| w.view(cx).scope().id().is_local()));
    office.click("notice.act");
    wait_until(&mut laptop, |app| {
        app.update(|_, cx| laptop_remote.read(cx).state() == &LinkState::Refused(Access::Revoked))
    });
    wait_until(&mut office, |app| {
        app.update(|_, cx| {
            Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .any(|n| n.title == "Device revoked: Laptop")
        })
    });
    assert!(office.find("notice.act").is_none());
}

#[gpui_kit::test]
fn a_code_is_drawn_as_a_picture_while_it_fits_and_copied_whole(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    enable_local(&mut app);
    let host_key = SecretKey::generate().public().to_string();
    let invites = |app: &mut VisualTestContext, name: &str| {
        app.update(|w, cx| {
            let target = InviteTarget::Local {
                name: name.into(),
                host_id: Some(host_key.clone()),
                workspace: Workspace::get(cx).local_id().workspace.clone(),
            };
            pair::open_invite_for(target, w, cx);
        });
        wait_until(app, |cx| {
            let code = label(cx, "remote.invite.code").unwrap_or_default();
            Invitation::decode(&code).is_ok_and(|i| i.name == name)
        });
    };
    invites(&mut app, "Home");
    let at = app.find("remote.invite.qr").unwrap().bounds();
    let drawn = app.update(|w, cx| {
        let (at, ink) = (at.scale(w.scale_factor()), kit::colors(cx).t1.into());
        let quads = w.painted_quads();
        let mine = quads.iter().filter(|q| q.background == ink);
        mine.filter(|q| at.contains(&q.bounds.center())).count()
    });
    assert!(drawn > 20, "{drawn}");

    invites(&mut app, &"Long-test-device-".repeat(140));
    assert!(app.find("remote.invite.qr").is_none());
    assert!(label(&mut app, "remote.invite.qrUnavailable").is_some_and(|s| s.contains("copy it")));
    let code = label(&mut app, "remote.invite.code");
    app.click("remote.invite.copy");
    assert_eq!(app.read_from_clipboard().and_then(|c| c.text()), code);
}
