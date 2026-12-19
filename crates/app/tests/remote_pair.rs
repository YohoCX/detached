use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::common::*;
use detached_app::remote::pair::{self, Invitation, InviteTarget};
use detached_app::remote::{self, fingerprint_for};
use detached_core::api;
use detached_remote::{Relays, SecretKey};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::{ElementId, Task, TestAppContext, VisualTestContext};
use kernel::activity::Activity;
use kernel::calls::{self, Pipe};
use kernel::remote::devices::{self, Access, Command, Knock, Reply};
use kernel::remote::{LinkState, Remote, knock};
use kernel::workspace::Workspace;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn has_saved_host(cx: &mut VisualTestContext, id: &str) -> bool {
    cx.settings(|s| {
        s.block::<serde_json::Value>("remote_hosts")
            .is_some_and(|hosts| hosts.get(id).is_some())
    })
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

fn make_invite(host: &TestAppContext, host_id: &str, workspace: &str) -> String {
    let Reply::Invite(invite) = manage(host, Command::Invite) else {
        panic!("expected invite");
    };
    let expires_at = invite
        .expires_at
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs());
    Invitation {
        name: "Home · linux".into(),
        host: host_id.into(),
        code: invite.code,
        workspace: workspace.into(),
        relays: vec!["https://relay.example.dev".into()],
        addrs: vec![],
        grants: vec![],
        expires_at,
    }
    .encode()
    .unwrap()
}

#[gpui_kit::test]
fn connect_sheet_decodes_names_compares_fingerprints_and_opens_synced_host(
    cx: &mut TestAppContext,
) {
    let (host, _host_dir, home) = boot_host(cx, |sb| {
        repo(sb, "host-app");
    });
    manage(&host, Command::SetEnabled(true));

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "local-app");
    });
    let host_key = SecretKey::generate().public().to_string();
    let client_key = SecretKey::generate().public().to_string();
    let host_fp = fingerprint_for(&host_key).join(" · ");
    let client_fp = fingerprint_for(&client_key).join(" · ");

    let (_accept, open_pipe) = host_device_pipe(&host, &client_key);
    app.update(|_, cx| {
        remote::set_client_id(client_key.clone(), cx);
        pair::set_pipe_opener(move |_| open_pipe(), cx);
    });

    let encoded = make_invite(&host, &host_key, &home);

    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
    settle(&app);
    assert!(app.find("remote.connect.sheet").is_some());

    app.click("remote.connect.code");
    app.input("invalid-code");
    app.click("remote.connect.continue");
    assert!(app.find("remote.connect.error").is_some());

    app.click("remote.connect.code");
    app.press("secondary-a");
    app.input(&encoded);
    app.click("remote.connect.continue");

    assert_eq!(
        label(&mut app, "remote.connect.hostName").as_deref(),
        Some("Home · linux")
    );
    assert_eq!(
        label(&mut app, "remote.connect.route").as_deref(),
        Some("relay.example.dev")
    );
    assert_eq!(
        label(&mut app, "remote.connect.hostFingerprint").as_deref(),
        Some(host_fp.as_str())
    );
    assert!(
        label(&mut app, "remote.connect.expiry")
            .unwrap_or_default()
            .contains("expires in")
    );

    app.click("remote.connect.name");
    app.press("secondary-a");
    app.input("Office MacBook Pro");
    app.click("remote.connect.knock");

    assert_eq!(
        label(&mut app, "remote.connect.fingerprint").as_deref(),
        Some(client_fp.as_str())
    );
    assert_eq!(
        label(&mut app, "remote.connect.hostFingerprint").as_deref(),
        Some(host_fp.as_str())
    );
    assert!(
        label(&mut app, "remote.connect.expiry")
            .unwrap_or_default()
            .contains("expires in")
    );

    wait_until(&mut app, |_| {
        host.read(|cx| {
            devices::snapshot(cx).is_some_and(|d| {
                d.pending
                    .iter()
                    .any(|k| k.endpoint == client_key && k.name == "Office MacBook Pro")
            })
        })
    });
    let knock_id = host.read(|cx| {
        devices::snapshot(cx)
            .unwrap()
            .pending
            .into_iter()
            .find(|k| k.endpoint == client_key)
            .unwrap()
            .id
    });
    manage(&host, Command::Approve { knock: knock_id });

    wait_until(&mut app, |cx| cx.find("remote.connect.open").is_some());
    assert!(
        label(&mut app, "remote.connect.synced")
            .unwrap_or_default()
            .contains("1 repository")
    );

    app.click("remote.connect.open");
    assert!(app.find("remote.connect.sheet").is_none());
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| !Workspace::get(cx).scope().id().is_local())
    });
    assert!(
        label(&mut app, "workspaces")
            .unwrap_or_default()
            .starts_with("Home · linux")
    );
    wait_until(&mut app, |cx| has_saved_host(cx, &host_key));
    manage(
        &host,
        Command::Revoke {
            endpoint: client_key,
        },
    );
    wait_until(&mut app, |cx| {
        cx.find("shell.hostRevoked").is_some() && !has_saved_host(cx, &host_key)
    });
}

#[gpui_kit::test]
fn cancelling_a_pending_pairing_withdraws_it_from_the_issuing_host(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let mut home = open_app(&mut host);
    enable_local(&mut home);
    let mut client = open_app(cx);
    let host_key = SecretKey::generate().public().to_string();
    let peer = SecretKey::generate().public().to_string();
    let workspace = home.workspace(|w, _| w.local_id().workspace.clone());
    let (_accept, pipe) = host_device_pipe(&host, &peer);
    client.update(|_, cx| {
        remote::set_client_id(peer.clone(), cx);
        pair::set_pipe_opener(move |_| pipe(), cx);
    });

    client.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
    settle(&client);
    client.click("remote.connect.code");
    client.input(&make_invite(&host, &host_key, &workspace));
    client.click("remote.connect.continue");
    client.click("remote.connect.knock");
    let pending = || host.read(|cx| devices::snapshot(cx).map(|s| s.pending));
    wait_until(&mut client, |_| {
        pending().is_some_and(|p| p.iter().any(|request| request.endpoint == peer))
    });
    let cancelled = pending().unwrap()[0].id.clone();
    client.click("remote.connect.cancel");
    wait_until(&mut client, |v| {
        v.find("remote.connect.knock").is_some() && pending().is_some_and(|p| p.is_empty())
    });
    assert!(host.read(|cx| devices::snapshot(cx).unwrap().paired.is_empty()));

    client.click("remote.connect.knock");
    wait_until(&mut client, |_| {
        pending().is_some_and(|p| {
            p.iter()
                .any(|request| request.endpoint == peer && request.id != cancelled)
        })
    });
}

#[gpui_kit::test]
fn re_pair_skips_approval_until_the_device_is_revoked(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let mut home = open_app(&mut host);
    enable_local(&mut home);
    let mut laptop = open_app(cx);
    let fallback_key = SecretKey::generate().public().to_string();
    let client_key = SecretKey::generate().public().to_string();
    let (_accept, open_pipe) = host_device_pipe(&host, &client_key);
    laptop.update(|_, cx| {
        remote::set_client_id(client_key.clone(), cx);
        pair::set_pipe_opener(move |_| open_pipe(), cx);
    });
    let issue = |home: &mut VisualTestContext| {
        home.update(|w, cx| {
            pair::open_invite_for(
                InviteTarget::Local {
                    name: "Home".into(),
                    host_id: Some(fallback_key.clone()),
                    workspace: Workspace::get(cx).local_id().workspace.clone(),
                },
                w,
                cx,
            );
        });
        wait_until(home, |cx| cx.find("remote.invite.code").is_some());
        label(home, "remote.invite.code").unwrap()
    };
    let connect = |laptop: &mut VisualTestContext, code: &str, name: &str| {
        laptop.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
        settle(laptop);
        laptop.click("remote.connect.code");
        laptop.input(code);
        laptop.click("remote.connect.continue");
        laptop.click("remote.connect.name");
        laptop.press("secondary-a");
        laptop.input(name);
        laptop.click("remote.connect.knock");
    };

    let code = issue(&mut home);
    let host_key = Invitation::decode(&code).unwrap().host;
    connect(&mut laptop, &code, "Mac");
    wait_until(&mut home, |cx| ready(cx, "remote.confirm.approve"));
    home.click("remote.confirm.approve");
    wait_until(&mut laptop, |cx| cx.find("remote.connect.open").is_some());
    laptop.click("remote.connect.open");
    wait_until(&mut laptop, |cx| has_saved_host(cx, &host_key));
    laptop.update(|w, cx| remote::remove_host(&host_key, w, cx));
    wait_until(&mut laptop, |cx| !has_saved_host(cx, &host_key));

    connect(&mut laptop, &issue(&mut home), "Office Mac");
    wait_until(&mut laptop, |cx| cx.find("remote.connect.open").is_some());
    wait_until(&mut home, |cx| cx.find("remote.invite.sheet").is_none());
    assert!(home.find("remote.confirm.sheet").is_none());
    let roster = host.read(|cx| devices::snapshot(cx).unwrap());
    assert!(roster.pending.is_empty());
    assert_eq!(
        roster.paired,
        std::collections::BTreeMap::from([(client_key.clone(), "Office Mac".into())])
    );
    laptop.click("remote.connect.open");
    wait_until(&mut laptop, |cx| has_saved_host(cx, &host_key));

    manage(
        &host,
        Command::Revoke {
            endpoint: client_key,
        },
    );
    wait_until(&mut laptop, |cx| !has_saved_host(cx, &host_key));
    laptop.update(|w, cx| remote::remove_host(&host_key, w, cx));
    connect(&mut laptop, &issue(&mut home), "Office Mac");
    wait_until(&mut home, |cx| cx.find("remote.confirm.approve").is_some());
    assert!(laptop.find("remote.connect.open").is_none());
    assert!(host.read(|cx| devices::snapshot(cx).unwrap().paired.is_empty()));
    home.click("remote.confirm.approve");
    wait_until(&mut laptop, |cx| cx.find("remote.connect.open").is_some());
}

#[gpui_kit::test]
fn paired_host_reconnects_after_restart_and_remove_survives_it(cx: &mut TestAppContext) {
    let direct = |sb: &Sandbox| {
        sb.state
            .set_block(
                remote::RELAY_BLOCK,
                Relays {
                    public: false,
                    owned: vec![],
                },
            )
            .unwrap();
    };
    let (host, _host_dir, workspace) = boot_host(cx, |sb| {
        direct(sb);
        repo(sb, "host-app");
    });
    host.update(|cx| remote::install(false, cx));
    manage(&host, Command::SetEnabled(true));
    let link = host
        .foreground_executor()
        .block_test(host.update(|cx| remote::host(cx)))
        .unwrap();
    let host_id = link.id().to_string();

    let mut first = cx.new_app();
    let TestApp { cx: mut app, sb } = open_app_with(&mut first, direct);
    app.update(|_, cx| remote::install(false, cx));
    wait_until(&mut app, |_| link.addr().ip_addrs().next().is_some());
    let mut invite = Invitation::decode(&make_invite(&host, &host_id, &workspace)).unwrap();
    invite.relays.clear();
    invite.addrs = link
        .addr()
        .ip_addrs()
        .map(|addr| addr.to_string())
        .collect();
    let code = invite.encode().unwrap();
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
    settle(&app);
    app.click("remote.connect.code");
    app.input(&code);
    app.click("remote.connect.continue");
    app.click("remote.connect.knock");
    let pending = || host.read(|cx| devices::snapshot(cx)?.pending.first().cloned());
    wait_until(&mut app, |_| pending().is_some());
    manage(
        &host,
        Command::Approve {
            knock: pending().unwrap().id,
        },
    );
    wait_until(&mut app, |cx| cx.find("remote.connect.open").is_some());
    app.click("remote.connect.open");
    wait_until(&mut app, |cx| {
        label(cx, "workspaces").is_some_and(|l| l.starts_with("Home · linux"))
    });
    wait_until(&mut app, |cx| has_saved_host(cx, &host_id));
    drop(app);
    first.quit();
    drop(first);

    let mut second = cx.new_app();
    let mut app = boot_app(&mut second, &sb);
    app.update(|_, cx| remote::install(false, cx));
    app.press("secondary-shift-h");
    let host_header = format!("places.machine.host.{host_id}");
    let host_more = format!("places.machine.more.{host_id}");
    wait_until(&mut app, |cx| {
        label(cx, host_header.clone()).as_deref() == Some("Home · linux")
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            remote::hosts(cx).iter().any(|host| {
                host.id == host_id
                    && host.state == LinkState::Online
                    && host.scope.workspace == workspace
                    && host.last_seen_at.is_some()
            })
        })
    });
    assert!(app.workspace(|w, _| w.scope().id().is_local()));
    app.click(host_more);
    app.update(|w, cx| assert!(ui::menu::pick("Remove host…", w, cx)));
    assert!(has_saved_host(&mut app, &host_id));
    app.click("places.host.remove.confirm");
    wait_until(&mut app, |cx| !has_saved_host(cx, &host_id));
    assert_eq!(
        label(&mut app, ("places.row", 1usize)).as_deref(),
        Some("Connect a device…")
    );
    drop(app);
    second.quit();
    drop(second);

    let mut third = cx.new_app();
    let mut app = boot_app(&mut third, &sb);
    app.update(|_, cx| remote::install(false, cx));
    settle(&third);
    app.press("secondary-shift-h");
    assert!(app.find("places").is_some());
    assert_eq!(
        label(&mut app, ("places.row", 1usize)).as_deref(),
        Some("Connect a device…")
    );
    assert!(!has_saved_host(&mut app, &host_id));
    host.foreground_executor().block_test(link.close());
}

#[gpui_kit::test]
fn invite_sheet_copies_code_renders_quad_qr_and_replaces_with_confirm_on_knock(
    cx: &mut TestAppContext,
) {
    let mut app = open_app(cx);
    enable_local(&mut app);

    let host_key = SecretKey::generate().public().to_string();
    let host_fp = fingerprint_for(&host_key).join(" · ");
    let joiner_key = SecretKey::generate().public().to_string();
    let joiner_fp = fingerprint_for(&joiner_key).join(" · ");

    app.update(|w, cx| {
        let workspace = Workspace::get(cx).local_id().workspace.clone();
        pair::open_invite_for(
            InviteTarget::Local {
                name: "Home · linux".into(),
                host_id: Some(host_key.clone()),
                workspace,
            },
            w,
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("remote.invite.code").is_some());

    let first_code = label(&mut app, "remote.invite.code").unwrap();
    let decoded = Invitation::decode(&first_code).unwrap();
    assert_eq!(decoded.host, host_key);
    assert_eq!(
        label(&mut app, "remote.invite.fingerprint").as_deref(),
        Some(host_fp.as_str())
    );
    assert!(
        label(&mut app, "remote.invite.expiry")
            .unwrap_or_default()
            .contains("expires in")
    );

    app.click("remote.invite.copy");
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(first_code.as_str())
    );

    let qr_bounds = app.find("remote.invite.qr").unwrap().bounds();
    let qr_quads = app.update(|w, cx| {
        let fg = ui::theme(cx).fg;
        let qr_bounds = qr_bounds.scale(w.scale_factor());
        w.painted_quads()
            .iter()
            .filter(|q| {
                q.background == fg.into()
                    && q.bounds.left() >= qr_bounds.left()
                    && q.bounds.top() >= qr_bounds.top()
                    && q.bounds.right() <= qr_bounds.right()
                    && q.bounds.bottom() <= qr_bounds.bottom()
            })
            .count()
    });
    assert!(
        qr_quads > 20,
        "expected quad-rendered QR modules, got {qr_quads}"
    );

    app.click("remote.invite.regenerate");
    wait_until(&mut app, |cx| {
        label(cx, "remote.invite.code").is_some_and(|c| c != first_code)
    });
    let second_code = label(&mut app, "remote.invite.code").unwrap();
    let second = Invitation::decode(&second_code).unwrap();

    let (client_pipe, server_pipe) = Pipe::pair();
    let _serve = app.update(|_, cx| calls::serve(cx, server_pipe, joiner_key.clone()));
    let knock_task = app.update(|_, cx| {
        let code = second.code.clone();
        cx.spawn(async move |cx| knock(client_pipe, code, "Office MacBook Pro".into(), cx).await)
    });
    let pairing = app.foreground_executor().block_test(knock_task).unwrap();

    wait_until(&mut app, |cx| cx.find("remote.confirm.sheet").is_some());
    assert!(app.find("remote.invite.sheet").is_none());
    assert!(app.find("overlay.back").is_none());
    assert_eq!(
        label(&mut app, "remote.confirm.name").as_deref(),
        Some("Office MacBook Pro")
    );
    assert_eq!(
        label(&mut app, "remote.confirm.fingerprint").as_deref(),
        Some(joiner_fp.as_str())
    );
    assert!(
        label(&mut app, "remote.confirm.access")
            .unwrap_or_default()
            .contains("Full equal access")
    );

    app.click("remote.confirm.approve");
    wait_until(&mut app, |cx| cx.find("remote.confirm.sheet").is_none());
    app.foreground_executor()
        .block_test(pairing.wait())
        .unwrap();
    assert_eq!(
        app.update(|_, cx| {
            devices::snapshot(cx).and_then(|d| d.paired.get(&joiner_key).cloned())
        })
        .as_deref(),
        Some("Office MacBook Pro")
    );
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
                Some(devices::InviteRoutes {
                    relays: vec!["https://relay.example.dev/".into()],
                    addrs: vec!["127.0.0.1:443".into()],
                    grants: vec![devices::AdmissionGrant {
                        url: "https://relay.example.dev/".into(),
                        id: "relay-key".into(),
                        grant: serde_json::json!({"payload":"opaque relay grant"}),
                    }],
                })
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
        .block_test(seed_pairing.wait())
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
    assert!(app.find("overlay.back").is_none());
    assert_eq!(
        label(&mut app, "remote.confirm.name").as_deref(),
        Some("Second Laptop")
    );

    app.click("remote.confirm.approve");
    wait_until(&mut app, |cx| cx.find("remote.confirm.sheet").is_none());
    app.foreground_executor()
        .block_test(pairing.wait())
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
            .block_test(pairing.wait())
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
        office.find("toast.action").is_none(),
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
        }) && label(app, "toast.action").as_deref() == Some("Revoke")
    });
    assert!(office.workspace(|w, _| w.scope().id().is_local()));
    office.click("toast.action");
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
    assert!(office.find("toast.action").is_none());
}

#[gpui_kit::test]
fn deny_on_confirm_sheet_rejects_the_knocking_peer(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    enable_local(&mut app);
    let host_key = SecretKey::generate().public().to_string();
    let joiner_key = SecretKey::generate().public().to_string();

    app.update(|w, cx| {
        let workspace = Workspace::get(cx).local_id().workspace.clone();
        pair::open_invite_for(
            InviteTarget::Local {
                name: "Home · linux".into(),
                host_id: Some(host_key.clone()),
                workspace,
            },
            w,
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("remote.invite.code").is_some());
    let decoded = Invitation::decode(&label(&mut app, "remote.invite.code").unwrap()).unwrap();

    let (client_pipe, server_pipe) = Pipe::pair();
    let _serve = app.update(|_, cx| calls::serve(cx, server_pipe, joiner_key.clone()));
    let knock_task = app.update(|_, cx| {
        let code = decoded.code.clone();
        cx.spawn(async move |cx| knock(client_pipe, code, "Stranger Laptop".into(), cx).await)
    });
    let pairing = app.foreground_executor().block_test(knock_task).unwrap();

    wait_until(&mut app, |cx| ready(cx, "remote.confirm.deny"));
    app.click("remote.confirm.deny");
    wait_until(&mut app, |cx| cx.find("remote.confirm.sheet").is_none());

    let denied = app
        .foreground_executor()
        .block_test(pairing.wait())
        .unwrap_err()
        .to_string();
    assert!(denied.to_ascii_lowercase().contains("denied"), "{denied}");
    assert!(app.update(|_, cx| {
        !devices::snapshot(cx)
            .unwrap()
            .paired
            .contains_key(&joiner_key)
    }));
}

#[gpui_kit::test]
fn deny_from_host_surfaces_on_connect_sheet(cx: &mut TestAppContext) {
    let (host, _host_dir, home) = boot_host(cx, |_| {});
    manage(&host, Command::SetEnabled(true));
    let mut app = open_app(cx);
    let host_key = SecretKey::generate().public().to_string();
    let client_key = SecretKey::generate().public().to_string();
    let (_accept, open_pipe) = host_device_pipe(&host, &client_key);
    app.update(|_, cx| {
        remote::set_client_id(client_key.clone(), cx);
        pair::set_pipe_opener(move |_| open_pipe(), cx);
    });
    let encoded = make_invite(&host, &host_key, &home);

    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
    settle(&app);
    app.click("remote.connect.code");
    app.input(&encoded);
    app.click("remote.connect.continue");
    app.click("remote.connect.knock");

    wait_until(&mut app, |_| {
        host.read(|cx| {
            devices::snapshot(cx)
                .is_some_and(|d| d.pending.iter().any(|k| k.endpoint == client_key))
        })
    });
    let knock_id = host.read(|cx| {
        devices::snapshot(cx)
            .unwrap()
            .pending
            .into_iter()
            .find(|k| k.endpoint == client_key)
            .unwrap()
            .id
    });
    manage(&host, Command::Deny { knock: knock_id });

    wait_until(&mut app, |cx| cx.find("remote.connect.error").is_some());
    let err = label(&mut app, "remote.connect.error").unwrap_or_default();
    assert!(err.to_ascii_lowercase().contains("denied"), "{err}");

    app.click("remote.connect.back");
    assert!(app.find("remote.connect.code").is_some());
}

#[gpui_kit::test]
fn invite_and_confirm_sheets_expire_after_five_minutes(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    enable_local(&mut app);
    let host_key = SecretKey::generate().public().to_string();
    let joiner_key = SecretKey::generate().public().to_string();

    app.update(|w, cx| {
        let workspace = Workspace::get(cx).local_id().workspace.clone();
        pair::open_invite_for(
            InviteTarget::Local {
                name: "Home · linux".into(),
                host_id: Some(host_key.clone()),
                workspace,
            },
            w,
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("remote.invite.code").is_some());

    app.executor().advance_clock(Duration::from_secs(301));
    wait_until(&mut app, |cx| cx.find("remote.invite.error").is_some());
    assert!(app.find("remote.invite.code").is_none());

    app.click("remote.invite.regenerate");
    wait_until(&mut app, |cx| cx.find("remote.invite.code").is_some());
    let decoded = Invitation::decode(&label(&mut app, "remote.invite.code").unwrap()).unwrap();

    let (client_pipe, server_pipe) = Pipe::pair();
    let _serve = app.update(|_, cx| calls::serve(cx, server_pipe, joiner_key.clone()));
    let knock_task = app.update(|_, cx| {
        let code = decoded.code.clone();
        cx.spawn(async move |cx| knock(client_pipe, code, "Timeout Mac".into(), cx).await)
    });
    let _pairing = app.foreground_executor().block_test(knock_task).unwrap();
    wait_until(&mut app, |cx| cx.find("remote.confirm.sheet").is_some());

    app.executor().advance_clock(Duration::from_secs(301));
    wait_until(&mut app, |cx| cx.find("remote.confirm.error").is_some());
    assert!(app.find("remote.confirm.approve").is_none());
    assert!(app.find("remote.confirm.newInvite").is_some());
}

#[gpui_kit::test]
fn connect_sheet_expires_while_waiting_for_approval(cx: &mut TestAppContext) {
    let (host, _host_dir, home) = boot_host(cx, |_| {});
    manage(&host, Command::SetEnabled(true));
    let mut app = open_app(cx);
    let host_key = SecretKey::generate().public().to_string();
    let client_key = SecretKey::generate().public().to_string();
    let (_accept, open_pipe) = host_device_pipe(&host, &client_key);
    app.update(|_, cx| {
        remote::set_client_id(client_key.clone(), cx);
        pair::set_pipe_opener(move |_| open_pipe(), cx);
    });
    let encoded = make_invite(&host, &host_key, &home);

    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
    settle(&app);
    app.click("remote.connect.code");
    app.input(&encoded);
    app.click("remote.connect.continue");
    app.click("remote.connect.knock");
    wait_until(&mut app, |_| {
        host.read(|cx| {
            devices::snapshot(cx)
                .is_some_and(|d| d.pending.iter().any(|k| k.endpoint == client_key))
        })
    });

    app.executor().advance_clock(Duration::from_secs(301));
    wait_until(&mut app, |cx| cx.find("remote.connect.error").is_some());
    let err = label(&mut app, "remote.connect.error").unwrap_or_default();
    assert!(err.to_ascii_lowercase().contains("expired"), "{err}");
}

#[gpui_kit::test]
fn escape_closes_pairing_sheets_with_one_sheet_even_when_inputs_are_focused(
    cx: &mut TestAppContext,
) {
    let mut app = open_app(cx);
    enable_local(&mut app);
    let host_key = SecretKey::generate().public().to_string();
    let joiner_key = SecretKey::generate().public().to_string();

    // Step 1 focused code input closes on Escape.
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
    settle(&app);
    app.click("remote.connect.code");
    app.input("dtch-inv-1:partial");
    app.press("escape");
    assert!(app.find("remote.connect.sheet").is_none());

    // Step 2 focused device name input closes on Escape.
    let fresh = Invitation {
        name: "Home · linux".into(),
        host: host_key.clone(),
        code: "1234abcd".repeat(8),
        workspace: "ws".into(),
        relays: vec![],
        addrs: vec![],
        grants: vec![],
        expires_at: Some(
            (SystemTime::now() + Duration::from_secs(300))
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        ),
    }
    .encode()
    .unwrap();
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
    settle(&app);
    app.click("remote.connect.code");
    app.input(&fresh);
    app.click("remote.connect.continue");
    assert!(app.find("remote.connect.name").is_some());
    app.click("remote.connect.name");
    app.input(" Extra");
    app.press("escape");
    assert!(app.find("remote.connect.sheet").is_none());

    // Invite replaced by Confirm stays a single sheet and closes on one Escape.
    app.update(|w, cx| {
        let workspace = Workspace::get(cx).local_id().workspace.clone();
        pair::open_invite_for(
            InviteTarget::Local {
                name: "Home · linux".into(),
                host_id: Some(host_key.clone()),
                workspace,
            },
            w,
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("remote.invite.code").is_some());
    let decoded = Invitation::decode(&label(&mut app, "remote.invite.code").unwrap()).unwrap();

    let (client_pipe, server_pipe) = Pipe::pair();
    let _serve = app.update(|_, cx| calls::serve(cx, server_pipe, joiner_key.clone()));
    let knock_task = app.update(|_, cx| {
        let code = decoded.code.clone();
        cx.spawn(async move |cx| knock(client_pipe, code, "Escape Mac".into(), cx).await)
    });
    let _pairing = app.foreground_executor().block_test(knock_task).unwrap();

    wait_until(&mut app, |cx| cx.find("remote.confirm.sheet").is_some());
    assert!(app.find("remote.invite.sheet").is_none());
    assert!(app.find("overlay.back").is_none());

    app.press("escape");
    assert!(app.find("remote.confirm.sheet").is_none());
    assert!(app.find("remote.invite.sheet").is_none());
}

#[gpui_kit::test]
fn a_large_invitation_keeps_the_complete_copyable_code(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    enable_local(&mut app);
    let host_key = SecretKey::generate().public().to_string();
    let name = "Long-test-device-".repeat(140);
    app.update(|w, cx| {
        let workspace = Workspace::get(cx).local_id().workspace.clone();
        pair::open_invite_for(
            InviteTarget::Local {
                name: name.clone(),
                host_id: Some(host_key.clone()),
                workspace,
            },
            w,
            cx,
        );
    });
    wait_until(&mut app, |cx| {
        cx.find("remote.invite.code").is_some() || cx.find("remote.invite.error").is_some()
    });
    assert!(
        app.find("remote.invite.error").is_none(),
        "a QR capacity error hid the valid invitation"
    );
    let code = label(&mut app, "remote.invite.code").unwrap();
    let decoded = Invitation::decode(&code).unwrap();
    assert_eq!(decoded.name, name);
    assert_eq!(decoded.host, host_key);
    assert!(app.find("remote.invite.qr").is_none());
    assert!(
        label(&mut app, "remote.invite.qrUnavailable").is_some_and(|s| s.contains("Copy code"))
    );
    app.click("remote.invite.copy");
    assert_eq!(app.read_from_clipboard().and_then(|c| c.text()), Some(code));
}

#[gpui_kit::test]
fn invite_copy_button_keeps_stable_width_at_130_percent(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    enable_local(&mut app);
    let host_key = SecretKey::generate().public().to_string();
    app.update(|w, cx| {
        let workspace = Workspace::get(cx).local_id().workspace.clone();
        pair::open_invite_for(
            InviteTarget::Local {
                name: "Home · linux".into(),
                host_id: Some(host_key),
                workspace,
            },
            w,
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("remote.invite.copy").is_some());
    let copy_before = app.find("remote.invite.copy").unwrap().bounds();
    let regen_before = app.find("remote.invite.regenerate").unwrap().bounds();

    app.click("remote.invite.copy");
    wait_until(&mut app, |cx| {
        label(cx, "remote.invite.copy").as_deref() == Some("Copied")
    });
    let copy_after = app.find("remote.invite.copy").unwrap().bounds();
    let regen_after = app.find("remote.invite.regenerate").unwrap().bounds();
    assert_eq!(copy_after.size.width, copy_before.size.width);
    assert_eq!(regen_after.left(), regen_before.left());
    assert_eq!(regen_after.top(), regen_before.top());
}

#[gpui_kit::test]
fn pairing_sheets_pin_footers_at_720x480_with_large_text(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    enable_local(&mut app);
    compact_large_text(&mut app);

    // Connect sheet
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
    wait_until(&mut app, |cx| cx.find("remote.connect.continue").is_some());
    assert_reachable(&mut app, "remote.connect.continue");
    app.press("escape");

    // Invite sheet (with QR + code + fingerprint cards)
    let host_key = SecretKey::generate().public().to_string();
    let workspace = app.update(|_, cx| Workspace::get(cx).local_id().workspace.clone());
    app.update(|w, cx| {
        pair::open_invite_for(
            InviteTarget::Local {
                name: "Home · linux".into(),
                host_id: Some(host_key),
                workspace: workspace.clone(),
            },
            w,
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("remote.invite.code").is_some());
    assert_reachable(&mut app, "remote.invite.close");

    // Confirm sheet
    let knock = Knock {
        id: "knock-reach".into(),
        name: "Field Laptop with a Long Name".into(),
        endpoint: SecretKey::generate().public().to_string(),
        expires_at: SystemTime::now() + Duration::from_secs(300),
    };
    app.update(|w, cx| {
        pair::open_confirm(
            InviteTarget::Local {
                name: "Home · linux".into(),
                host_id: None,
                workspace,
            },
            knock,
            w,
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("remote.confirm.approve").is_some());
    assert_reachable(&mut app, "remote.confirm.deny");
    assert_reachable(&mut app, "remote.confirm.approve");
}
