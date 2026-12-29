use detached_remote::SecretKey;

use super::*;

#[test]
fn paired_hosts_round_trip_in_settings() {
    use detached_core::git::testutil::Sandbox;
    use detached_core::settings::Settings;

    let sb = Sandbox::new();
    let addr = EndpointAddr::new(SecretKey::generate().public())
        .with_relay_url("https://relay.example.dev".parse().unwrap())
        .with_ip_addr("192.0.2.1:4571".parse().unwrap())
        .with_ip_addr("[2001:db8::1]:4571".parse().unwrap());
    let id = addr.id.to_string();
    let host = SavedHost {
        name: "Home".into(),
        workspace: "dev".into(),
        addr: addr.clone(),
        last_seen_at: Some(1_800_000_000),
        workspaces: vec![("dev".into(), "Dev".into()), ("ops".into(), "Ops".into())],
        forwards: vec![(5432, 5433), (5173, 5173)],
    };
    sb.state.set_block("future_settings", "retained").unwrap();
    sb.state
        .change_block::<SavedHosts>(HOSTS_BLOCK, |hosts| {
            hosts.insert(id.clone(), host.clone());
        })
        .unwrap();
    let reloaded = Settings::load(&sb.state.config_dir);
    assert_eq!(
        reloaded.block::<SavedHosts>(HOSTS_BLOCK).unwrap(),
        BTreeMap::from([(id, host)])
    );
    // Old saves without `workspaces` or `forwards` still load with empty defaults.
    let legacy: SavedHost = serde_json::from_value(serde_json::json!({
        "name": "Legacy",
        "addr": addr,
        "workspace": "dev",
        "last_seen_at": null
    }))
    .unwrap();
    assert!(legacy.workspaces.is_empty());
    assert!(legacy.forwards.is_empty());
    assert_eq!(
        reloaded.block::<String>("future_settings").as_deref(),
        Some("retained")
    );
}

#[gpui_kit::test]
fn sibling_workspace_revocation_clears_host_state(cx: &mut gpui_kit::TestAppContext) {
    use detached_core::git::testutil::Sandbox;
    use kernel::calls::Pipe;
    use kernel::remote::devices;

    let (client_sb, host_sb) = (Sandbox::new(), Sandbox::new());
    let ws1 = host_sb.state.save_workspace("Dev".into(), None).unwrap();
    let ws2 = host_sb.state.save_workspace("Ops".into(), None).unwrap();
    std::fs::create_dir_all(&host_sb.state.data_dir).unwrap();
    std::fs::write(
        host_sb.state.data_dir.join("remote-devices.json"),
        r#"{"enabled":true,"revision":1,"paired":{},"revoked":["peer"]}"#,
    )
    .unwrap();

    let (
        Sandbox {
            dir: _hd,
            state: hs,
        },
        Sandbox {
            dir: _cd,
            state: cs,
        },
    ) = (host_sb, client_sb);
    let host = cx.new_app();
    host.executor().allow_parking();
    host.update(|cx| kernel::init(Arc::new(hs), cx));
    let loaded = host.update(|cx| devices::local(cx, devices::Command::List));
    host.foreground_executor().block_test(loaded).unwrap();

    cx.update(|cx| kernel::init(Arc::new(cs), cx));
    kernel::wait_until(cx, |cx| !kernel::invalidate::rescanning(cx));

    let addr = EndpointAddr::new(SecretKey::generate().public());
    let host_id = addr.id.to_string();
    let saved = SavedHost {
        name: "Home".into(),
        addr,
        workspace: ws1.clone(),
        last_seen_at: Some(1_800_000_000),
        workspaces: vec![(ws1.clone(), "Default".into())],
        forwards: vec![(5432, 5433)],
    };
    let primary = cx.update(|cx| {
        let remote = Remote::connect(
            host_id.clone(),
            ws1.clone(),
            || std::future::ready(Err(detached_core::error::Error::Other("offline".into()))),
            cx,
        );
        register_inner("Home".into(), remote.clone(), Some(saved), false, cx);
        remote
    });
    let hosts = cx.update(Hosts::global);
    hosts.update(cx, |hosts, _| {
        let rec = hosts.entries.get_mut(&host_id).unwrap();
        rec.workspaces.push((ws2.clone(), "Ops".into()));
        rec.last_work.push(LastWork {
            title: "Send letters".into(),
            detail: "running turn".into(),
        });
    });

    let host_async = host.read(|cx| cx.to_async());
    let sibling = cx.update(|cx| {
        let remote = Remote::connect(
            host_id.clone(),
            ws2.clone(),
            move || {
                let host_async = host_async.clone();
                async move {
                    let (client, server) = Pipe::pair();
                    host_async.update(|cx| {
                        kernel::calls::serve(cx, server, "peer".into()).detach();
                    });
                    Ok(client)
                }
            },
            cx,
        );
        hosts.update(cx, |hosts, cx| {
            hosts
                .entries
                .get_mut(&host_id)
                .unwrap()
                .hold(&host_id, remote.clone(), cx);
        });
        remote
    });

    kernel::wait_until(cx, |cx| {
        sibling.read(cx).state() == &LinkState::Refused(Access::Revoked)
    });
    cx.read(|cx| {
        assert_ne!(
            primary.read(cx).state(),
            &LinkState::Refused(Access::Revoked)
        );
        let rec = &hosts.read(cx).entries[&host_id];
        assert!(rec.addr.is_none());
        assert!(rec.revoked_at.is_some());
        assert!(rec.last_work.is_empty());
        assert!(rec.workspaces.is_empty());
        assert!(rec.forwards.is_empty());
    });
    cx.update(kernel::end);
    host.update(kernel::end);
}

#[gpui_kit::test]
fn malformed_remote_blocks_warn_and_keep_saved_hosts(cx: &mut gpui_kit::TestAppContext) {
    use detached_core::git::testutil::Sandbox;
    use detached_core::settings::Settings as CoreSettings;
    use kernel::activity::Activity;

    let Sandbox { dir: _dir, state } = Sandbox::new();
    let file = state.config_dir.join("settings.json");
    let broken = serde_json::json!({
        HOSTS_BLOCK: "broken",
        crate::remote::RELAY_BLOCK: "broken",
    });
    std::fs::create_dir_all(&state.config_dir).unwrap();
    std::fs::write(&file, broken.to_string()).unwrap();
    let state = detached_core::state::AppState::new(
        state.config_dir.clone(),
        CoreSettings::load(&state.config_dir),
        state.env(),
        state.tokens.clone(),
    );
    cx.update(|cx| {
        kernel::init(Arc::new(state), cx);
        crate::remote::install(false, cx);
    });
    kernel::wait_until(cx, Settings::ready);
    cx.run_until_parked();
    cx.read(|cx| {
        let titles: Vec<_> = Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .map(|n| n.title.as_str())
            .collect();
        for name in [HOSTS_BLOCK, crate::remote::RELAY_BLOCK] {
            let want = format!("Could not read \"{name}\" in settings.json");
            assert_eq!(
                titles.iter().filter(|t| **t == want).count(),
                1,
                "{titles:?}"
            );
        }
    });

    let addr = EndpointAddr::new(SecretKey::generate().public());
    let id = addr.id.to_string();
    let done = cx.update(|cx| {
        let remote = Remote::connect(
            id,
            "ws".into(),
            || std::future::ready(Err(detached_core::error::Error::Other("off".into()))),
            cx,
        );
        crate::remote::remember_host("Home".into(), addr, remote, cx);
        Hosts::global(cx).update(cx, |hosts, _| hosts.saves.done.take())
    });
    if let Some(done) = done {
        cx.foreground_executor().block_test(done).ok();
    }
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved[HOSTS_BLOCK], "broken");
    cx.update(kernel::end);
}
