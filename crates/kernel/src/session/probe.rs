use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use detached_core::adapters::{self, Config, PROVIDERS, Provider};
use detached_core::backend::{Event, Kind, Limit, Name, Opened, Spec, Update, probe_dir};
use detached_core::chat_settings::Preset;
use detached_core::error::{Error, Result};
use detached_core::limits;
use detached_core::state::AppState;
use gpui::{App, Task};

pub fn start(cx: &App) -> Task<()> {
    let probes = PROVIDERS.map(|provider| start_provider(cx, provider));
    cx.spawn(async move |_| {
        futures::future::join_all(probes).await;
    })
}

pub(crate) fn start_provider(cx: &App, provider: &'static Provider) -> Task<()> {
    start_provider_with(cx, provider, false)
}

pub(crate) fn start_provider_with(cx: &App, provider: &'static Provider, force: bool) -> Task<()> {
    let core = crate::core(cx).clone();
    let done = crate::blocking::run(cx, move || refresh(&core, provider, force));
    crate::spawn(cx, async move |cx| {
        if matches!(done.await, Ok(true)) {
            cx.update(crate::invalidate::limits_changed);
        }
    })
}

fn refresh(core: &AppState, provider: &'static Provider, force: bool) -> Result<bool> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let settings = core.get_settings();
    let config: Config = settings.block(adapters::BLOCK).unwrap_or_default();
    if !config.shows(provider) {
        return Ok(false);
    }
    let env = core.env();
    let path = config.cli.get(provider.id).map(String::as_str);
    let Some(adapters::ResolvedCli::Ready { path: cli, .. }) =
        adapters::resolve_cli(provider, path, &env)
    else {
        return Ok(false);
    };
    let name = config.backend(provider);
    let adapter = || {
        config
            .adapter(provider)
            .and_then(|name| adapters::installed(&core.data_dir, name).current)
    };
    let installed = match config.adapter(provider) {
        None => None,
        Some(_) => match adapter() {
            Some(version) => Some(version),
            None => return Ok(false),
        },
    };
    let version = core.cli_version(provider, &cli, &env, Some(deadline), true)?;
    let stamp = installed.as_ref().map_or_else(
        || version.to_string(),
        |adapter| format!("{version}:{adapter}"),
    );
    let preset = Preset::read(&core.get_settings());
    if !force
        && preset.providers.get(provider.id).is_some_and(|choices| {
            choices.cli.as_ref() == Some(&stamp) && !choices.models.is_empty()
        })
    {
        return Ok(false);
    }

    let dir = probe_dir()?;
    let folder = dir
        .path()
        .to_str()
        .ok_or_else(|| Error::Other("Invalid temp path".into()))?;
    let mut spec = Spec::new(provider, folder, Kind::Chat);
    spec.trusted = true;
    spec.open_deadline = Some(deadline);
    spec.temporary_dir = Some(Arc::new(dir));
    let (tx, rx) = mpsc::channel();
    let session = super::backend(name).open(
        core,
        &spec,
        Box::new(move |e| {
            if matches!(
                e,
                Event::Opened(_)
                    | Event::Update(Update::Commands(_) | Update::Limits { .. })
                    | Event::Closed
                    | Event::Exited(_)
            ) {
                let _ = tx.send(e);
            }
        }),
    )?;
    let Ok(Event::Opened(mut opened)) =
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    else {
        return Ok(false);
    };
    let mut windows = Vec::new();
    if name == Name::Acp && opened.commands.is_none() {
        let until = deadline.min(Instant::now() + Duration::from_secs(3));
        while let Ok(e) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            match e {
                Event::Update(Update::Commands(commands)) => {
                    opened.commands = Some(commands);
                    break;
                }
                Event::Update(Update::Limits { windows: w, .. }) => windows = w,
                Event::Closed | Event::Exited(_) => break,
                _ => {}
            }
        }
    }
    drop(session);
    while let Ok(e) = rx.try_recv() {
        if let Event::Update(Update::Limits { windows: w, .. }) = e {
            windows = w;
        }
    }
    if Instant::now() >= deadline {
        return Ok(false);
    }
    let now: Config = core
        .get_settings()
        .block(adapters::BLOCK)
        .unwrap_or_default();
    if now.backend(provider) != name || (installed.is_some() && adapter() != installed) {
        return Ok(false);
    }
    save_probe(core, provider, opened, windows, stamp, force)
}

fn save_probe(
    core: &AppState,
    provider: &'static Provider,
    opened: Opened,
    windows: Vec<Limit>,
    stamp: String,
    force: bool,
) -> Result<bool> {
    let account = opened.account.clone();
    let mut account_changed = false;
    Preset::save_cache(core, |preset| {
        let choices = preset.choices(provider.id);
        let complete = !opened.models.is_empty() && opened.commands.is_some();
        if !opened.models.is_empty() {
            choices.models = opened.models;
        }
        if let Some(effort) = opened.config.into_iter().find(|c| c.id == "effort")
            && choices.models.iter().all(|m| m.efforts.is_empty())
        {
            choices.efforts = effort.values;
        }
        if let Some(account) = opened.account {
            account_changed = choices.account.as_ref() != Some(&account);
            choices.account = Some(account);
        }
        if let Some(commands) = opened.commands {
            choices.commands = Some(commands);
        } else if choices.commands.is_none() && choices.cli.is_some() {
            // Older stamps also marked reports with zero commands.
            choices.commands = Some(Vec::new());
        }
        choices.cli = complete.then_some(stamp);
    })?;
    let mut limits_changed = false;
    if let Some(account) = account.as_ref() {
        limits_changed |=
            limits::select(core, provider.id, Some(account)).is_ok() && (account_changed || force);
    }
    if !windows.is_empty() {
        limits_changed |= limits::record(core, provider.id, account.as_ref(), &windows).is_ok();
    }
    Ok(limits_changed)
}

#[cfg(test)]
mod tests {
    use detached_core::adapters::{CLAUDE, CODEX};
    use detached_core::backend::Account;
    use gpui::TestAppContext;

    use super::*;
    use crate::session::tests::boot_on;

    fn run(cx: &mut TestAppContext) -> Preset {
        let task = cx.read(start);
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(task);
        crate::wait_until(cx, crate::settings::loaded);
        cx.read(|cx| {
            assert_eq!(crate::session::all(cx).count(), 0);
            assert!(detached_core::chat_index::index(crate::core(cx)).is_empty());
            Preset::read(crate::settings::Settings::get(cx))
        })
    }

    #[gpui::test]
    fn probes_claude_without_a_prompt_and_reuses_the_stamp(cx: &mut TestAppContext) {
        let cli = detached_core::testutil::claude::fake();
        let f = boot_on(cx, &cli, &[], &CLAUDE, |core| {
            core.change_block(adapters::BLOCK, |c: &mut Config| c.codex = false)
                .unwrap();
        });
        let config = f.dir.path().join("claude-config");
        let log = || std::fs::read_to_string(config.join("fake.log")).unwrap();
        let preset = run(cx);
        let choices = &preset.providers[CLAUDE.id];
        assert!(!choices.models.is_empty());
        assert!(choices.efforts.is_empty());
        assert!(
            choices
                .commands
                .as_ref()
                .unwrap()
                .iter()
                .any(|c| c.name == "review")
        );
        assert_eq!(choices.account.as_ref().unwrap().plan, "Anthropic API");
        assert_eq!(log(), "initialize\n");
        assert_eq!(run(cx), preset);
        assert_eq!(log(), "initialize\n");

        std::fs::write(config.join("fake-version"), "2.1.401").unwrap();
        let preset = run(cx);
        assert_eq!(preset.providers[CLAUDE.id].cli.as_deref(), Some("2.1.401"));
        assert_eq!(log(), "initialize\ninitialize\n");
    }

    #[gpui::test]
    fn probes_direct_codex_without_a_prompt_or_adapter(cx: &mut TestAppContext) {
        let f = crate::session::tests::boot_codex(cx);
        let preset = run(cx);
        let choices = &preset.providers[CODEX.id];
        assert_eq!(choices.cli.as_deref(), Some("0.166.0"));
        assert_eq!(choices.models.len(), 2);
        assert_eq!(choices.models[0].efforts, ["low", "medium", "high"]);
        assert_eq!(choices.account.as_ref().unwrap().plan, "Pro");
        assert!(choices.commands.as_ref().is_some_and(Vec::is_empty));
        let log = f.core.data_dir.join("codex-home/frames.jsonl");
        let first = std::fs::read_to_string(&log).unwrap();
        assert!(!first.contains(r#""turn/start""#));
        assert_eq!(run(cx), preset);
        assert_eq!(std::fs::read_to_string(log).unwrap(), first);
    }

    #[gpui::test]
    fn probes_the_codex_adapter_for_efforts_and_commands_without_a_prompt(cx: &mut TestAppContext) {
        let cli = detached_acp::testutil::fake();
        let home = tempfile::tempdir().unwrap();
        let log = home.path().join("fake.log");
        std::fs::write(&log, "").unwrap();
        let f = boot_on(
            cx,
            &cli,
            &[("CODEX_HOME", home.path().to_str().unwrap())],
            &CODEX,
            |core| {
                detached_acp::testutil::install(core, "1.0.0");
                core.change_block(adapters::BLOCK, |c: &mut Config| c.claude = false)
                    .unwrap();
            },
        );
        let preset = run(cx);
        let choices = &preset.providers[CODEX.id];
        assert!(!choices.models.is_empty());
        assert_eq!(choices.efforts, ["low", "medium", "high"]);
        assert!(
            choices
                .commands
                .as_ref()
                .unwrap()
                .iter()
                .any(|c| c.name == "compact")
        );
        assert_eq!(choices.cli.as_deref(), Some("2.1.400:1.0.0"));

        let account = Account {
            plan: "Pro".into(),
            email: None,
        };
        Preset::save(&f.core, |p| {
            p.choices(CODEX.id).account = Some(account.clone())
        })
        .unwrap();
        let report = home.path().join("fake-commands");
        let no_config = home.path().join("fake-no-config");
        detached_acp::testutil::install(&f.core, "1.0.1");
        std::fs::write(&report, "missing").unwrap();
        std::fs::write(&no_config, "").unwrap();
        let partial = run(cx);
        let partial = &partial.providers[CODEX.id];
        assert_eq!(partial.models, choices.models);
        assert_eq!(partial.efforts, choices.efforts);
        assert_eq!(partial.commands, choices.commands);
        assert_eq!(partial.account.as_ref(), Some(&account));
        assert!(partial.cli.is_none());

        std::fs::write(report, "empty").unwrap();
        let partial = run(cx);
        let partial = &partial.providers[CODEX.id];
        assert_eq!(partial.commands, Some(vec![]));
        assert!(partial.cli.is_none());

        std::fs::remove_file(no_config).unwrap();
        let retried = run(cx);
        let retried = &retried.providers[CODEX.id];
        assert_eq!(retried.commands, Some(vec![]));
        assert_eq!(retried.cli.as_deref(), Some("2.1.400:1.0.1"));
        assert_eq!(std::fs::read_to_string(log).unwrap(), "");
    }

    #[gpui::test]
    fn probes_antigravity_without_an_adapter_and_stamps_the_cli_version(cx: &mut TestAppContext) {
        use detached_core::adapters::ANTIGRAVITY;
        let cli = detached_acp::testutil::fake();
        let _f = boot_on(cx, &cli, &[], &ANTIGRAVITY, |core| {
            core.change_block(adapters::BLOCK, |c: &mut Config| {
                c.claude = false;
                c.codex = false;
                c.antigravity = true;
            })
            .unwrap();
        });
        let preset = run(cx);
        let choices = &preset.providers[ANTIGRAVITY.id];
        assert!(choices.models.iter().any(|m| m.value == "gemini-4-neon"));
        assert_eq!(choices.efforts, ["low", "medium", "high", "xhigh"]);
        assert_eq!(
            choices.account.as_ref().map(|a| a.plan.as_str()),
            Some("Google AI Pro")
        );
        assert_eq!(choices.cli.as_deref(), Some("2.1.400"));
    }
}
