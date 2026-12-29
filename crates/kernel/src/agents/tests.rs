use detached_core::adapters::testutil::{Fixture, Member};
use detached_core::adapters::{CLAUDE, CODEX, Config};
use detached_core::chat_settings::Preset;
use gpui::TestAppContext;

use super::*;
use crate::wait_until;

fn version(id: &str, cx: &mut TestAppContext) -> Option<String> {
    cx.read(|cx| {
        let a = Agents::global(cx).read(cx);
        let current = a.row(id)?.installed.current.as_ref();
        current.map(|v| v.to_string())
    })
}

fn check(cx: &mut TestAppContext) {
    let agents = cx.read(Agents::global);
    agents.update(cx, |a, cx| a.check(cx));
    wait_until(cx, |cx| {
        let a = Agents::global(cx).read(cx);
        !a.checking && a.rows.iter().all(|r| !r.busy())
    });
}

#[gpui::test]
fn a_check_installs_no_first_adapter_and_updates_one_past_its_cool_down(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    let f = Fixture::new();
    let cli = dir.path().join("codex");
    std::fs::write(&cli, "").unwrap();
    let set = |codex, cx: &mut TestAppContext| {
        let config = Config {
            cli: [(CODEX.id.into(), cli.to_string_lossy().into())].into(),
            codex,
            codex_acp: true,
            ..Config::default()
        };
        cx.read(|cx| crate::core(cx).set_block(BLOCK, config))
            .unwrap();
    };
    set(true, cx);
    let agents = cx.read(Agents::global);
    agents.update(cx, |a, _| (a.url, a.key) = (f.url(), f.key.clone()));
    let adapter = CODEX.adapter().unwrap();
    f.publish(1, &[f.entry(adapter, "0.1.0")]);
    check(cx);
    assert_eq!(version(CODEX.id, cx), None);
    cx.read(|cx| assert!(Agents::global(cx).read(cx).error.is_none()));
    agents.update(cx, |a, cx| {
        assert!(a.offer(CLAUDE.id).is_none());
        let entry = a.offer(CODEX.id).unwrap().clone();
        a.install_entry(CODEX.id, entry, cx);
    });
    wait_until(cx, |cx| {
        let a = Agents::global(cx).read(cx);
        a.row(CODEX.id)
            .is_some_and(|r| r.installed.current.is_some())
    });
    let mut fresh = f.entry(adapter, "0.3.0");
    fresh.published = adapters::today();
    f.publish(2, &[f.entry(adapter, "0.2.0"), fresh]);
    check(cx);
    assert_eq!(version(CODEX.id, cx).as_deref(), Some("0.2.0"));
    assert_eq!(version(CLAUDE.id, cx), None);
    cx.read(|cx| {
        let a = Agents::global(cx).read(cx);
        assert_eq!(a.offer(CODEX.id).unwrap().version.to_string(), "0.3.0");
        assert!(a.offer(CLAUDE.id).is_none());
        assert_eq!(a.row(CODEX.id).unwrap().cli, None);
    });
    set(false, cx);
    f.publish(3, &[f.entry(adapter, "0.2.5")]);
    check(cx);
    assert_eq!(version(CODEX.id, cx).as_deref(), Some("0.2.0"));
}

#[gpui::test]
fn adapter_updates_and_rollbacks_refresh_a_warm_chat_cache(cx: &mut TestAppContext) {
    let fake = detached_acp::testutil::fake();
    let home = tempfile::tempdir().unwrap();
    let _fixture = crate::session::tests::boot_on(
        cx,
        &fake,
        &[("CODEX_HOME", home.path().to_str().unwrap())],
        &CODEX,
        |core| detached_acp::testutil::install(core, "1.0.0"),
    );
    let task = cx.read(|cx| crate::session::probe::start_provider(cx, &CODEX));
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(task);
    let stamp = |cx: &App| {
        Preset::read(&crate::core(cx).get_settings())
            .providers
            .get(CODEX.id)
            .and_then(|p| p.cli.clone())
    };
    assert_eq!(cx.read(stamp).as_deref(), Some("2.1.400:1.0.0"));
    let f = Fixture::new();
    let adapter_name = CODEX.adapter().unwrap();
    let exe = format!("{adapter_name}{}", std::env::consts::EXE_SUFFIX);
    let adapter = Member::file(&exe, &std::fs::read(fake).unwrap());
    f.publish(1, &[f.entry_with(adapter_name, "1.0.1", &[adapter])]);
    let agents = cx.read(Agents::global);
    agents.update(cx, |a, _| (a.url, a.key) = (f.url(), f.key.clone()));
    check(cx);
    wait_until(cx, |cx| stamp(cx).as_deref() == Some("2.1.400:1.0.1"));
    agents.update(cx, |a, cx| a.rollback(CODEX.id, cx));
    wait_until(cx, |cx| stamp(cx).as_deref() == Some("2.1.400:1.0.0"));
}

#[gpui::test]
fn a_remote_install_and_its_progress_belong_to_the_host(cx: &mut TestAppContext) {
    use crate::remote::{LinkState, Remote};
    use crate::settings::Settings;
    use crate::workspace::Workspace;

    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let _host = crate::boot(&mut host);
    let f = Fixture::new();
    let adapter = CODEX.adapter().unwrap();
    let entry = f.entry(adapter, "1.0.0");
    let version = entry.version.clone();
    f.publish(1, &[entry]);
    let workspace = host.update(|cx| {
        Agents::global(cx).update(cx, |agents, _| {
            (agents.url, agents.key) = (f.url(), f.key.clone());
        });
        Workspace::get(cx).local_id().workspace.clone()
    });
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), workspace, server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let (scope, mirror) = cx.update(|cx| {
        let scope = remote.read(cx).scope().clone();
        let mirror = Agents::in_scope(cx, scope.id());
        (scope, mirror)
    });
    let foreground = cx.foreground_executor().clone();
    let edit = |cx: &mut TestAppContext, edit| {
        let task = cx.update(|cx| scope.edit_agents(cx, edit));
        foreground.block_test(task).unwrap();
    };
    edit(cx, Edit::AltAdapter(CODEX.id.into(), true));
    wait_until(cx, |cx| {
        Settings::in_scope(cx, scope.id())
            .and_then(|s| s.block::<Config>(BLOCK))
            .is_some_and(|config| config.codex_acp)
    });
    assert!(!cx.read(|cx| {
        Settings::get(cx)
            .block::<Config>(BLOCK)
            .unwrap_or_default()
            .codex_acp
    }));
    edit(cx, Edit::Check);
    wait_until(cx, |cx| mirror.read(cx).offer(CODEX.id).is_some());
    let release = f.server.hold_path(&format!("/{adapter}-{version}.tar.gz"));
    edit(cx, Edit::Install(CODEX.id.into(), version.clone()));
    wait_until(cx, |cx| {
        mirror
            .read(cx)
            .row(CODEX.id)
            .is_some_and(|r| matches!(r.state, State::Downloading { received, .. } if received > 0))
    });
    cx.read(|cx| {
        let agents = Agents::global(cx).read(cx);
        assert_eq!(agents.row(CODEX.id).unwrap().state, State::Idle);
    });
    release.send(()).unwrap();
    wait_until(cx, |cx| {
        mirror
            .read(cx)
            .row(CODEX.id)
            .is_some_and(|r| r.installed.current.as_ref() == Some(&version) && !r.busy())
    });
    let installed = |cx: &App| adapters::installed(&crate::core(cx).data_dir, adapter).current;
    assert_eq!(host.read(installed), Some(version));
    assert!(cx.read(installed).is_none());
}

#[gpui::test]
fn a_scan_asked_for_while_one_runs_is_not_lost(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    let cli = dir.path().join("claude");
    std::fs::write(&cli, "").unwrap();
    let set = |cli: &std::path::Path, cx: &mut TestAppContext| {
        let config = Config {
            cli: [(CLAUDE.id.into(), cli.to_string_lossy().into())].into(),
            ..Config::default()
        };
        cx.read(|cx| crate::core(cx).set_block(BLOCK, config))
            .unwrap();
    };
    set(&cli, cx);
    let agents = cx.read(Agents::global);
    agents.update(cx, |a, cx| a.load(cx));
    set(&dir.path().join("gone"), cx);
    agents.update(cx, |a, cx| a.load(cx));
    wait_until(cx, |cx| {
        let a = Agents::global(cx).read(cx);
        a.loaded() && !a.loading
    });
    cx.read(|cx| {
        let a = Agents::global(cx).read(cx);
        assert_eq!(a.row(CLAUDE.id).unwrap().cli, None);
    });
}

#[gpui::test]
fn a_look_begun_before_an_install_does_not_take_it_away(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let agents = cx.read(Agents::global);
    let kept = Installed {
        current: "0.1.0".parse().ok(),
        ..Installed::default()
    };
    agents.update(cx, |a, cx| {
        a.load(cx);
        a.finish(CODEX.id, Task::ready(Ok(kept)), cx);
    });
    wait_until(cx, |cx| {
        let a = Agents::global(cx).read(cx);
        a.loaded() && !a.loading
    });
    assert_eq!(version(CODEX.id, cx).as_deref(), Some("0.1.0"));
}

#[gpui::test]
fn an_agent_that_is_off_is_found_and_not_run(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    let cli = dir.path().join("codex");
    std::fs::write(&cli, "").unwrap();
    let config = Config {
        cli: [
            (CODEX.id.into(), cli.to_string_lossy().into()),
            ("antigravity".into(), "/nowhere/agy".into()),
        ]
        .into(),
        ..Config::default()
    };
    cx.read(|cx| crate::core(cx).set_block(BLOCK, &config))
        .unwrap();
    let agents = cx.read(Agents::global);
    agents.update(cx, |a, cx| a.load(cx));
    wait_until(cx, |cx| Agents::global(cx).read(cx).loaded());
    cx.read(|cx| {
        let a = agents.read(cx);
        assert_eq!(
            a.off(&config).iter().map(|p| p.id).collect::<Vec<_>>(),
            [CODEX.id]
        );
        let found = a.row(CODEX.id).unwrap().cli.as_ref().unwrap();
        assert_eq!((&found.path, &found.version), (&cli, &None));
    });
}

#[gpui::test]
fn enabling_changing_cli_installing_or_switching_backend_probes_the_agent(cx: &mut TestAppContext) {
    use detached_core::adapters::ANTIGRAVITY;

    use crate::calls::Scope;

    let claude_fake = detached_core::testutil::claude::fake();
    let codex_fake = detached_core::testutil::codex::fake();
    let acp_fake = detached_acp::testutil::fake();
    let f = crate::session::tests::boot_on(cx, &acp_fake, &[], &ANTIGRAVITY, |core| {
        let codex_home = core.data_dir.join("codex-home");
        let claude_cfg = core.data_dir.join("claude-config");
        std::fs::create_dir_all(&codex_home).unwrap();
        std::fs::create_dir_all(&claude_cfg).unwrap();
        let mut env = core.env.write().unwrap();
        env.vars
            .retain(|(k, _)| k != "CODEX_HOME" && k != "CLAUDE_CONFIG_DIR");
        env.vars
            .push(("CODEX_HOME".into(), codex_home.display().to_string()));
        env.vars
            .push(("CLAUDE_CONFIG_DIR".into(), claude_cfg.display().to_string()));
        drop(env);
        let config = Config {
            claude: false,
            codex: true,
            antigravity: false,
            cli: [
                (ANTIGRAVITY.id.into(), acp_fake.display().to_string()),
                (CODEX.id.into(), "/nowhere/codex".into()),
                (CLAUDE.id.into(), "/nowhere/claude".into()),
            ]
            .into(),
            ..Config::default()
        };
        core.set_block(BLOCK, config).unwrap();
    });
    cx.executor().allow_parking();
    let scope = Scope::local(String::new());
    let foreground = cx.foreground_executor().clone();
    let edit = |cx: &mut TestAppContext, edit: Edit| {
        let task = cx.read(|cx| scope.edit_agents(cx, edit));
        foreground.block_test(task).unwrap();
    };
    let choices = |id: &'static str, cx: &App| {
        Preset::read(&crate::core(cx).get_settings())
            .providers
            .get(id)
            .cloned()
    };

    edit(cx, Edit::Enabled(ANTIGRAVITY.id.into(), true));
    wait_until(cx, |cx| {
        choices(ANTIGRAVITY.id, cx)
            .is_some_and(|c| c.models.iter().any(|m| m.value == "gemini-4-neon"))
    });

    edit(
        cx,
        Edit::Cli(CODEX.id.into(), codex_fake.display().to_string()),
    );
    wait_until(cx, |cx| {
        choices(CODEX.id, cx)
            .is_some_and(|c| c.cli.as_deref() == Some("0.166.0") && !c.models.is_empty())
    });

    detached_acp::testutil::install_as(&f.core, CODEX.adapter().unwrap(), &acp_fake, "1.0.0");
    edit(cx, Edit::AltAdapter(CODEX.id.into(), true));
    wait_until(cx, |cx| {
        choices(CODEX.id, cx).is_some_and(|c| {
            c.cli.as_deref() == Some("0.166.0:1.0.0")
                && c.commands
                    .as_ref()
                    .is_some_and(|cmds| cmds.iter().any(|cmd| cmd.name == "compact"))
        })
    });

    let installed_claude = f
        .dir
        .path()
        .join(format!("claude-cli{}", std::env::consts::EXE_SUFFIX));
    edit(
        cx,
        Edit::Cli(CLAUDE.id.into(), installed_claude.display().to_string()),
    );
    edit(cx, Edit::Enabled(CLAUDE.id.into(), true));
    edit(cx, Edit::Scan);
    wait_until(cx, |cx| {
        let a = Agents::global(cx).read(cx);
        a.loaded() && !a.loading
    });
    assert!(cx.read(|cx| choices(CLAUDE.id, cx).is_none_or(|c| c.models.is_empty())));
    std::fs::copy(&claude_fake, &installed_claude).unwrap();
    edit(cx, Edit::Scan);
    wait_until(cx, |cx| {
        choices(CLAUDE.id, cx).is_some_and(|c| !c.models.is_empty())
    });
}
