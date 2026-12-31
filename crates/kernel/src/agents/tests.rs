use detached_core::adapters::testutil::{Fixture, Member};
use detached_core::adapters::{CLAUDE, CODEX, Config, Provider};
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

#[gpui::test]
fn logging_in_to_another_account_updates_account_and_limits(cx: &mut TestAppContext) {
    use std::time::Duration;

    use detached_core::backend::Account;
    use detached_core::limits::{self, Limit};

    use crate::calls::Scope;
    use crate::resource::Interest;
    use crate::settings::Settings;

    let claude = detached_core::testutil::claude::fake();
    let f = crate::session::tests::boot_on(cx, &claude, &[], &CLAUDE, |core| {
        let config = Config {
            claude: true,
            codex: false,
            antigravity: false,
            cli: [
                (CLAUDE.id.into(), claude.display().to_string()),
                (CODEX.id.into(), "/nowhere/codex".into()),
            ]
            .into(),
            ..Config::default()
        };
        core.set_block(BLOCK, config).unwrap();
    });
    cx.executor().allow_parking();
    let cfg = f.dir.path().join("claude-config");
    let set_account = |email: &str, plan: &str| {
        let body = format!(r#"{{"account":{{"email":"{email}","subscriptionType":"{plan}"}}}}"#);
        std::fs::write(cfg.join("fake.json"), body).unwrap();
    };
    set_account("one@example.com", "pro");

    let scope = Scope::local(String::new());
    let exec = cx.foreground_executor().clone();
    let scan = |cx: &mut TestAppContext| {
        exec.block_test(cx.read(|cx| scope.edit_agents(cx, Edit::Scan)))
            .unwrap();
    };
    scan(cx);
    wait_until(cx, |cx| {
        let a = Agents::global(cx).read(cx);
        a.loaded() && !a.loading
    });
    exec.block_test(cx.read(|cx| crate::session::probe::start_provider(cx, &CLAUDE)));
    cx.update(crate::settings::refresh);

    let limits = cx.update(|cx| Interest::new(crate::session::limits::get(cx, scope.clone()), cx));
    let state = |cx: &App| {
        let settings = Settings::get(cx);
        let preset = Preset::read(settings);
        let email = preset
            .providers
            .get(CLAUDE.id)
            .and_then(|c| c.account.as_ref()?.email.clone());
        let snap = limits.read(cx).value.as_ref();
        let current = snap.map(|s| s.current(CLAUDE.id));
        let week = current.and_then(|w| w.iter().find(|l| l.name == "Week").map(|l| l.used));
        let now = detached_core::os::now_ms();
        let used_up = current.map(|w| limits::used_up(w, preset.model(CLAUDE.id), now));
        let config: Config = settings.block(BLOCK).unwrap_or_default();
        let offer = snap.and_then(|s| {
            Agents::global(cx)
                .read(cx)
                .stand_in(&CODEX, &config, &preset, s)
                .map(|p| p.id)
        });
        (email, week, used_up, offer)
    };
    let record = |email: &str, plan: &str, used: f64, select: bool, cx: &mut TestAppContext| {
        let account = Account {
            plan: plan.into(),
            email: Some(email.into()),
        };
        let now = detached_core::os::now_ms();
        let window = Limit {
            name: "Week".into(),
            used,
            resets: Some(now + 600_000),
            read_at: now,
            of: vec![],
            disabled: false,
        };
        if select {
            limits::select(&f.core, CLAUDE.id, Some(&account)).unwrap();
        }
        limits::record(&f.core, CLAUDE.id, Some(&account), &[window]).unwrap();
        cx.update(crate::invalidate::limits_changed);
    };
    record("one@example.com", "Claude Pro", 100., true, cx);
    record("two@example.com", "Claude Max", 15., false, cx);
    let wait = |cx: &mut TestAppContext, want: (_, _, _, _)| {
        crate::wait_on(cx, Duration::from_secs(10), state, |s| *s == want);
    };
    wait(
        cx,
        (Some("one@example.com".into()), Some(100.), Some(true), None),
    );

    let logged_out = cfg.join("fake-logged-out");
    std::fs::write(&logged_out, "").unwrap();
    scan(cx);
    wait_until(cx, |cx| {
        let a = Agents::global(cx).read(cx);
        !a.loading && a.logged_out(&CLAUDE)
    });
    std::fs::remove_file(&logged_out).unwrap();
    set_account("two@example.com", "max");
    scan(cx);
    wait(
        cx,
        (
            Some("two@example.com".into()),
            Some(15.),
            Some(false),
            Some(CLAUDE.id),
        ),
    );

    record("two@example.com", "Claude Max", 100., true, cx);
    wait(
        cx,
        (Some("two@example.com".into()), Some(100.), Some(true), None),
    );
    set_account("three@example.com", "pro");
    scan(cx);
    crate::wait_on(cx, Duration::from_secs(10), state, |s| {
        s.0.as_deref() == Some("three@example.com") && s.2 == Some(false) && s.3 == Some(CLAUDE.id)
    });
}

#[gpui::test]
fn a_look_begun_before_a_choice_was_saved_does_not_undo_it(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    let cli = dir.path().join("codex");
    std::fs::write(&cli, "").unwrap();
    let agents = cx.read(Agents::global);
    let old = cx.read(|cx| scan(crate::core(cx), false).0);
    let before = agents.read_with(cx, |a, _| a.seen());
    let path = cli.to_string_lossy().into_owned();
    let saved = agents.update(cx, |a, cx| {
        a.save(None, cx, move |c| _ = c.cli.insert(CODEX.id.into(), path))
    });
    saved.detach();
    let found = |a: &Agents| Some(a.row(CODEX.id)?.cli.as_ref()?.path.clone());
    wait_until(cx, |cx| found(agents.read(cx)).as_ref() == Some(&cli));
    agents.update(cx, |a, cx| a.apply(old, before, None, cx));
    agents.read_with(cx, |a, _| assert_eq!(found(a).as_ref(), Some(&cli)));
    wait_until(cx, |cx| !agents.read(cx).loading);
    agents.read_with(cx, |a, _| assert_eq!(found(a).as_ref(), Some(&cli)));
}

#[gpui::test]
fn missing_is_true_when_the_required_adapter_is_not_installed(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    let cli = dir.path().join("codex");
    std::fs::write(&cli, "").unwrap();
    let config = Config {
        cli: [(CODEX.id.into(), cli.to_string_lossy().into())].into(),
        codex: true,
        codex_acp: true,
        ..Config::default()
    };
    cx.read(|cx| crate::core(cx).set_block(BLOCK, &config))
        .unwrap();
    let agents = cx.read(Agents::global);
    agents.update(cx, |a, cx| a.load(cx));
    wait_until(cx, |cx| Agents::global(cx).read(cx).loaded());
    cx.read(|cx| {
        let a = agents.read(cx);
        assert!(a.missing(&CODEX, &config));
        let native = Config {
            codex_acp: false,
            ..config.clone()
        };
        assert!(!a.missing(&CODEX, &native));
    });
    for state in [
        State::Downloading {
            received: 0,
            total: None,
        },
        State::Verifying,
    ] {
        agents.update(cx, |a, _| a.row_mut(CODEX.id).unwrap().state = state);
        cx.read(|cx| assert!(agents.read(cx).missing(&CODEX, &config)));
    }
    let kept = Installed {
        current: "0.1.0".parse().ok(),
        ..Installed::default()
    };
    agents.update(cx, |a, cx| a.finish(CODEX.id, Task::ready(Ok(kept)), cx));
    wait_until(cx, |cx| {
        Agents::global(cx)
            .read(cx)
            .row(CODEX.id)
            .is_some_and(|r| r.installed.current.is_some())
    });
    assert_eq!(version(CODEX.id, cx).as_deref(), Some("0.1.0"));
    cx.read(|cx| assert!(!agents.read(cx).missing(&CODEX, &config)));
    agents.update(cx, |a, _| {
        a.row_mut(CODEX.id).unwrap().state = State::Downloading {
            received: 0,
            total: None,
        };
    });
    cx.read(|cx| assert!(!agents.read(cx).missing(&CODEX, &config)));
}

#[gpui::test]
fn hindrance_and_verdict_cover_every_readiness_state_including_catalog_blocked_codex(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::{Cli, CliRule, LoginStatus};

    let _dir = crate::boot(cx);
    let agents = cx.read(Agents::global);
    let ver = |s: &str| s.parse::<Version>().unwrap();
    let config = Config {
        claude: true,
        codex: true,
        codex_acp: false,
        antigravity: false,
        ..Config::default()
    };

    // Unloaded enabled agents report Checking, off agents report Off.
    cx.read(|cx| {
        let a = agents.read(cx);
        assert_eq!(a.hindrance(&CLAUDE, &config), Some(Hindrance::Checking));
        assert_eq!(
            a.hindrance(&CLAUDE, &config).map(|h| h.short()),
            Some("checking")
        );
        assert_eq!(
            a.hindrance(&detached_core::adapters::ANTIGRAVITY, &config),
            Some(Hindrance::Off)
        );
        assert!(a.available(&config).is_none());
    });

    // Loaded with no CLIs: NoCli, missing = true.
    agents.update(cx, |a, _| a.loaded = true);
    cx.read(|cx| {
        let a = agents.read(cx);
        assert_eq!(a.hindrance(&CLAUDE, &config), Some(Hindrance::NoCli(None)));
        assert!(a.missing(&CLAUDE, &config));
        assert!(a.available(&config).unwrap().is_empty());
    });

    // Custom missing path shows its path in why().
    let mut with_path = config.clone();
    with_path.cli.insert(CODEX.id.into(), "/nope/codex".into());
    cx.read(|cx| {
        let a = agents.read(cx);
        let h = a.hindrance(&CODEX, &with_path).unwrap();
        assert_eq!(h, Hindrance::NoCli(Some("/nope/codex".into())));
        assert_eq!(h.why(&CODEX), "Nothing at /nope/codex");
    });

    // Broken CLI (no version) is unusable and excluded from available(), not missing.
    agents.update(cx, |a, _| {
        a.row_mut(CLAUDE.id).unwrap().cli = Some(CliInfo {
            path: PathBuf::from("/bin/claude"),
            version: None,
            login: LoginStatus::Unknown,
            unreadable_shim: false,
        });
    });
    cx.read(|cx| {
        let a = agents.read(cx);
        assert!(matches!(
            a.hindrance(&CLAUDE, &config),
            Some(Hindrance::BrokenCli(_))
        ));
        assert!(!a.missing(&CLAUDE, &config));
        assert!(a.usable(&CLAUDE, &config).is_none());
        assert!(a.available(&config).unwrap().is_empty());
    });

    // Unreadable shim reports that the agent is installed but its path must be entered.
    agents.update(cx, |a, _| {
        a.row_mut(CLAUDE.id).unwrap().cli = Some(CliInfo {
            path: PathBuf::from("/npm/claude.cmd"),
            version: None,
            login: LoginStatus::Unknown,
            unreadable_shim: true,
        });
    });
    cx.read(|cx| {
        let a = agents.read(cx);
        let h = a.hindrance(&CLAUDE, &config).unwrap();
        assert_eq!(h, Hindrance::NeedsPath(PathBuf::from("/npm/claude.cmd")));
        assert_eq!(h.short(), "needs path");
        assert_eq!(h.why(&CLAUDE), "Installed, enter its path");
        assert!(!a.missing(&CLAUDE, &config));
        assert!(a.usable(&CLAUDE, &config).is_none());
        assert!(a.available(&config).unwrap().is_empty());
    });
    let old_wire = serde_json::json!({
        "path": "/bin/claude",
        "version": null,
        "login": "Unknown"
    });
    let parsed: CliInfo = serde_json::from_value(old_wire.clone()).unwrap();
    assert!(!parsed.unreadable_shim);
    assert_eq!(serde_json::to_value(&parsed).unwrap(), old_wire);

    // Direct Codex checks the signed catalog in Row::verdict, usable() and hindrance().
    let catalog = Catalog {
        serial: 1,
        adapters: vec![],
        cli: vec![CliRule {
            name: CODEX.cli.into(),
            min_cli: Some(ver("0.166.0")),
            blocked_cli: vec![ver("0.170.0")],
        }],
    };
    agents.update(cx, |a, _| {
        a.catalog = Some(catalog);
        a.row_mut(CODEX.id).unwrap().cli = Some(CliInfo {
            path: PathBuf::from("/bin/codex"),
            version: Some(ver("0.170.0")),
            login: LoginStatus::LoggedIn,
            unreadable_shim: false,
        });
    });
    cx.read(|cx| {
        let a = agents.read(cx);
        assert_eq!(
            a.row(CODEX.id)
                .unwrap()
                .verdict(&config, a.catalog.as_ref()),
            Some(Cli::Blocked)
        );
        assert!(a.usable(&CODEX, &config).is_none());
        assert_eq!(
            a.hindrance(&CODEX, &config),
            Some(Hindrance::BlockedCli(ver("0.170.0")))
        );
        assert!(a.available(&config).unwrap().is_empty());
    });

    // Logged-out agent is used only when no logged-in ready agent exists.
    agents.update(cx, |a, _| {
        a.row_mut(CLAUDE.id).unwrap().cli = Some(CliInfo {
            path: PathBuf::from("/bin/claude"),
            version: Some(ver("2.1.400")),
            login: LoginStatus::LoggedOut,
            unreadable_shim: false,
        });
        a.row_mut(CODEX.id).unwrap().cli = Some(CliInfo {
            path: PathBuf::from("/bin/codex"),
            version: Some(ver("0.180.0")),
            login: LoginStatus::LoggedIn,
            unreadable_shim: false,
        });
    });
    cx.read(|cx| {
        let a = agents.read(cx);
        assert_eq!(a.hindrance(&CLAUDE, &config), Some(Hindrance::LoggedOut));
        assert_eq!(a.hindrance(&CODEX, &config), None);
        let ids =
            |all: Option<Vec<&Provider>>| all.unwrap().iter().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids(a.available(&config)), [CODEX.id]);
        let only_claude = Config {
            codex: false,
            ..config.clone()
        };
        assert_eq!(ids(a.available(&only_claude)), [CLAUDE.id]);
    });
}

#[gpui::test]
fn a_failed_catalog_check_retries_in_ten_minutes_across_sleep(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let f = Fixture::new();
    let adapter = CODEX.adapter().unwrap();
    f.publish(1, &[f.entry(adapter, "0.1.0")]);
    let agents = cx.read(Agents::global);
    agents.update(cx, |a, _| {
        a.url = "://bad".into();
        a.key = f.key.clone();
    });
    cx.update(start);
    wait_until(cx, |cx| {
        let a = agents.read(cx);
        !a.checking && a.error.is_some()
    });
    cx.run_until_parked();
    agents.update(cx, |a, _| a.url = f.url());
    cx.update(|cx| clock::sleep(cx, clock::RETRY_FIRST));
    cx.executor().advance_clock(Duration::from_secs(60));
    wait_until(cx, |cx| {
        let a = agents.read(cx);
        !a.checking && a.error.is_none() && a.catalog.is_some()
    });
}

#[gpui::test]
fn a_failed_download_does_not_block_a_working_agent_and_clears_on_check(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    let f = Fixture::new();
    let adapter = CODEX.adapter().unwrap();
    f.publish(1, &[f.entry(adapter, "0.1.0")]);
    let cli = dir.path().join("codex");
    std::fs::write(&cli, "").unwrap();
    let config = Config {
        codex: true,
        codex_acp: true,
        cli: [(CODEX.id.into(), cli.to_string_lossy().into())].into(),
        ..Config::default()
    };
    cx.read(|cx| crate::core(cx).set_block(BLOCK, &config))
        .unwrap();
    let agents = cx.read(Agents::global);
    let ver = |s: &str| s.parse::<Version>().unwrap();
    agents.update(cx, |a, _| {
        a.loaded = true;
        (a.url, a.key) = ("://bad".into(), f.key.clone());
        let row = a.row_mut(CODEX.id).unwrap();
        row.cli = Some(CliInfo {
            path: cli.clone(),
            version: Some(ver("0.166.0")),
            login: LoginStatus::LoggedIn,
            unreadable_shim: false,
        });
        row.installed.current = Some(ver("0.1.0"));
        row.state = State::Failed("download failed".into());
    });

    // A failed download never hides readiness of a working agent or a missing adapter.
    cx.read(|cx| {
        let a = agents.read(cx);
        assert_eq!(a.hindrance(&CODEX, &config), None);
    });
    agents.update(cx, |a, _| {
        a.row_mut(CODEX.id).unwrap().installed.current = None
    });
    cx.read(|cx| {
        let a = agents.read(cx);
        assert_eq!(
            a.hindrance(&CODEX, &config),
            Some(Hindrance::NoAdapter(adapter))
        );
    });

    // A failed catalog check keeps the error; a scan keeps it while the adapter is still missing.
    check(cx);
    cx.read(|cx| {
        let a = agents.read(cx);
        assert_eq!(
            a.row(CODEX.id).unwrap().state,
            State::Failed("download failed".into())
        );
    });
    agents.update(cx, |a, cx| a.load_with(true, cx));
    wait_until(cx, |cx| !agents.read(cx).loading);
    cx.read(|cx| {
        let a = agents.read(cx);
        assert_eq!(
            a.row(CODEX.id).unwrap().state,
            State::Failed("download failed".into())
        );
    });

    // A succeeding catalog check clears the stale download error.
    agents.update(cx, |a, _| a.url = f.url());
    check(cx);
    cx.read(|cx| assert_eq!(agents.read(cx).row(CODEX.id).unwrap().state, State::Idle));

    // A scan clears the error when the agent no longer lacks an adapter.
    agents.update(cx, |a, cx| {
        a.row_mut(CODEX.id).unwrap().state = State::Failed("old failure".into());
        let direct = Config {
            codex_acp: false,
            ..config.clone()
        };
        crate::core(cx).set_block(BLOCK, &direct).unwrap();
        a.load_with(true, cx);
    });
    wait_until(cx, |cx| !agents.read(cx).loading);
    cx.read(|cx| assert_eq!(agents.read(cx).row(CODEX.id).unwrap().state, State::Idle));
}
