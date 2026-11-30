//! The ACP providers' adapters: a catalog check at launch and daily, which updates an installed
//! adapter once a new version is out of its cool-down and never installs a first one, and the Agents
//! page's install, rollback and CLI check.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use detached_core::adapters::{self, Catalog, Cli, Config, Entry, Installed, PROVIDERS, Provider};
use detached_core::adapters::{BLOCK, CouncilStart, LoginStatus, Version};
use detached_core::error::{Error, Result};
use detached_core::state::{AppState, Cancel};
use detached_core::update::Progress;
use gpui::{App, AppContext, Context, Entity, Global};

use crate::activity::Activity;
use crate::blocking;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

pub struct Agents {
    pub url: String,
    pub key: String,
    pub app: Version,
    /// The last catalog accepted, fetched or stored.
    pub catalog: Option<Catalog>,
    /// The last check's error; the catalog stays.
    pub error: Option<String>,
    pub checking: bool,
    /// One per provider, in `PROVIDERS`' order.
    pub rows: Vec<Row>,
    loading: bool,
    loaded: bool,
}

pub struct Row {
    pub provider: &'static Provider,
    pub installed: Installed,
    pub cli: Option<CliInfo>,
    pub state: State,
    cancel: Option<Cancel>,
}

#[derive(Debug, PartialEq)]
pub struct CliInfo {
    pub path: PathBuf,
    pub version: Option<Version>,
    pub login: LoginStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Downloading { received: u64, total: Option<u64> },
    Verifying,
    Failed(String),
}

impl Row {
    pub fn busy(&self) -> bool {
        matches!(self.state, State::Downloading { .. } | State::Verifying)
    }

    /// The catalog's entry of the version in use, whose `min_cli` and `blocked_cli` hold.
    pub fn entry<'a>(&self, catalog: Option<&'a Catalog>) -> Option<&'a Entry> {
        catalog?.entry(self.provider.adapter()?, self.installed.current.as_ref()?)
    }

    /// What the CLI's version allows, once one is found.
    pub fn verdict(&self, config: &Config, catalog: Option<&Catalog>) -> Option<Cli> {
        let version = self.cli.as_ref()?.version.as_ref()?;
        Some(match config.backend(self.provider) {
            detached_core::backend::Name::Codex => {
                adapters::check_own_cli(self.provider, None, version)
            }
            _ if self.provider.has_adapter() => {
                adapters::check_cli(self.provider, self.entry(catalog), version)
            }
            _ => adapters::check_own_cli(self.provider, catalog, version),
        })
    }
}

struct GlobalAgents(Entity<Agents>);

impl Global for GlobalAgents {}

pub(crate) fn init(cx: &mut App) {
    let rows = PROVIDERS.iter().map(|&provider| Row {
        provider,
        installed: Installed::default(),
        cli: None,
        state: State::Idle,
        cancel: None,
    });
    let agents = cx.new(|_| Agents {
        url: adapters::CATALOG_URL.into(),
        key: adapters::CATALOG_KEY.into(),
        app: adapters::app_version(),
        catalog: None,
        error: None,
        checking: false,
        rows: rows.collect(),
        loading: false,
        loaded: false,
    });
    cx.set_global(GlobalAgents(agents));
}

/// Checks now and then daily.
pub fn start(cx: &mut App) {
    let agents = Agents::global(cx);
    cx.spawn(async move |cx| {
        loop {
            agents.update(cx, |a, cx| a.check(cx));
            cx.background_executor().timer(DAY).await;
        }
    })
    .detach();
}

type Scan = Vec<(Installed, Option<CliInfo>)>;

/// What is installed and which CLI each listed provider has.
fn scan(core: &AppState) -> Scan {
    let config: Config = core.get_settings().block(BLOCK).unwrap_or_default();
    let env = core.env();
    PROVIDERS
        .iter()
        .map(|p| {
            let setting = config.cli.get(p.id).map(String::as_str);
            let cli = config
                .shows(p)
                .then(|| adapters::find_cli(p, setting, &env));
            let cli = cli.flatten().map(|path| {
                let version = adapters::cli_version(p, &path, &env).ok();
                let login = version.as_ref().map_or(LoginStatus::Unknown, |_| {
                    adapters::login_status(p, &path, &env)
                });
                CliInfo {
                    path,
                    version,
                    login,
                }
            });
            let installed = p.adapter().map_or_else(Installed::default, |a| {
                adapters::installed(&core.data_dir, a)
            });
            (installed, cli)
        })
        .collect()
}

impl Agents {
    pub fn global(cx: &App) -> Entity<Agents> {
        cx.global::<GlobalAgents>().0.clone()
    }

    pub fn row(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.provider.id == id)
    }

    fn row_mut(&mut self, id: &str) -> Option<&mut Row> {
        self.rows.iter_mut().find(|r| r.provider.id == id)
    }

    /// The newest entry the provider's adapter can install by hand, cool-down or not.
    pub fn offer(&self, id: &str) -> Option<&Entry> {
        let adapter = self.row(id)?.provider.adapter()?;
        let newest = self.catalog.as_ref()?.entries(adapter, &self.app);
        newest.into_iter().next()
    }

    fn apply(&mut self, rows: Scan) {
        self.loaded = true;
        for (row, (installed, cli)) in self.rows.iter_mut().zip(rows) {
            (row.installed, row.cli) = (installed, cli);
        }
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !self.loaded {
            self.load(cx);
        }
    }

    /// Reads what is installed and finds the CLIs, without the network.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let core = crate::core(cx).clone();
        let done = blocking::run(cx, move || {
            let stored = adapters::stored(&core.data_dir);
            (scan(&core), stored)
        });
        cx.spawn(async move |this, cx| {
            let (scan, stored) = done.await;
            this.update(cx, |a, cx| {
                a.loading = false;
                a.apply(scan);
                if a.catalog.is_none() {
                    a.catalog = stored;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Fetches the catalog and schedules updates for installed adapters past their cool-down.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        self.checking = true;
        cx.notify();
        let core = crate::core(cx).clone();
        let (url, key) = (self.url.clone(), self.key.clone());
        let done = blocking::run(cx, move || {
            let fetched = adapters::fetch(&url, &key, &core.data_dir);
            let catalog = fetched.as_ref().ok().cloned();
            let stored = catalog.or_else(|| adapters::stored(&core.data_dir));
            let config: Config = core.get_settings().block(BLOCK).unwrap_or_default();
            let installed = PROVIDERS.map(|p| {
                p.adapter().map_or_else(Installed::default, |a| {
                    adapters::installed(&core.data_dir, a)
                })
            });
            (fetched.err(), stored, config, installed)
        });
        cx.spawn(async move |this, cx| {
            let (error, catalog, config, installed) = done.await;
            this.update(cx, |a, cx| {
                a.checking = false;
                a.error = error.map(|e| e.to_string());
                a.catalog = catalog.or(a.catalog.take());
                for (row, installed) in a.rows.iter_mut().zip(installed) {
                    row.installed = installed;
                }
                let today = adapters::today();
                let due: Vec<_> = (a.rows.iter())
                    .filter(|r| !r.busy())
                    .filter(|r| config.shows(r.provider))
                    .filter_map(|r| {
                        let adapter = config.adapter(r.provider)?;
                        let catalog = a.catalog.as_ref()?;
                        let e = catalog.auto(adapter, &a.app, &r.installed, today)?;
                        Some((r.provider.id, e.clone()))
                    })
                    .collect();
                for (id, entry) in due {
                    a.install_entry(id, entry, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Installs the newest version at once.
    pub fn install(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if let Some(entry) = self.offer(id).cloned() {
            self.install_entry(id, entry, cx);
        }
    }

    fn install_entry(&mut self, id: &'static str, entry: Entry, cx: &mut Context<Self>) {
        let Some(row) = self.row_mut(id).filter(|r| !r.busy()) else {
            return;
        };
        let cancel = Cancel::default();
        row.cancel = Some(cancel.clone());
        row.state = State::Downloading {
            received: 0,
            total: None,
        };
        cx.notify();
        let data = crate::core(cx).data_dir.clone();
        let weak = cx.weak_entity();
        let done = blocking::stream(
            cx,
            move |send| adapters::install(&data, &entry, &cancel, send),
            move |batch: Vec<Progress>, cx| {
                let state = match batch.last() {
                    Some(Progress::Received(received, total)) => State::Downloading {
                        received: *received,
                        total: *total,
                    },
                    _ => State::Verifying,
                };
                weak.update(cx, |a, cx| {
                    if let Some(row) = a.row_mut(id) {
                        row.state = state;
                    }
                    cx.notify();
                })
                .ok();
            },
        );
        self.finish(id, done, cx);
    }

    fn finish(
        &mut self,
        id: &'static str,
        done: gpui::Task<Result<Installed>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |a, cx| {
                if let Some(row) = a.row_mut(id) {
                    row.cancel = None;
                    row.state = match done {
                        Ok(kept) => {
                            row.installed = kept;
                            crate::session::probe::start_provider(cx, row.provider).detach();
                            State::Idle
                        }
                        Err(Error::Cancelled) => State::Idle,
                        Err(e) => State::Failed(e.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Makes the kept version current again.
    pub fn rollback(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let Some(name) = self
            .row(id)
            .filter(|r| !r.busy())
            .and_then(|r| r.provider.adapter())
        else {
            return;
        };
        let data = crate::core(cx).data_dir.clone();
        let done = blocking::run(cx, move || adapters::rollback(&data, name));
        self.finish(id, done, cx);
    }

    pub fn cancel(&self, id: &str) {
        if let Some(c) = self.row(id).and_then(|r| r.cancel.as_ref()) {
            c.store(true, Ordering::Relaxed);
        }
    }

    /// Uses the CLI at `path` for the provider, or the one on PATH when it is empty.
    pub fn set_cli(&mut self, id: &'static str, path: String, cx: &mut Context<Self>) {
        self.save(cx, move |config| {
            match path.trim() {
                "" => config.cli.remove(id),
                path => config.cli.insert(id.into(), path.into()),
            };
        });
    }

    pub fn set_codex_acp(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.save(cx, move |config| config.codex_acp = enabled);
    }

    pub fn set_enabled(
        &mut self,
        provider: &'static Provider,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.save(cx, move |config| config.set_enabled(provider, enabled));
    }

    fn save(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Config) + Send + 'static) {
        let core = crate::core(cx).clone();
        let done = blocking::run(cx, move || {
            core.change_block(BLOCK, edit)?;
            Ok(scan(&core))
        });
        cx.spawn(async move |this, cx| {
            let done: Result<Scan> = done.await;
            this.update(cx, |a, cx| {
                match done {
                    Ok(scan) => a.apply(scan),
                    Err(e) => a.error = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// Sets whether agents may start a Council; the settings snapshot follows. A failure is said
/// through Activity, and the task's answer is whether it saved.
pub fn set_council(cx: &App, start: CouncilStart) -> gpui::Task<bool> {
    let core = crate::core(cx).clone();
    let saved = blocking::run(cx, move || {
        core.change_block(BLOCK, |c: &mut Config| c.council = start)
            .map(drop)
    });
    cx.spawn(async move |cx| {
        let Err(e) = saved.await else { return true };
        let say =
            |cx: &mut App| Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx));
        cx.update(say);
        false
    })
}

#[cfg(test)]
mod tests {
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
    fn a_check_installs_no_first_adapter_and_updates_one_past_its_cool_down(
        cx: &mut TestAppContext,
    ) {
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
            a.install(CLAUDE.id, cx);
            a.install(CODEX.id, cx);
        });
        wait_until(cx, |cx| {
            let a = Agents::global(cx).read(cx);
            a.row(CODEX.id).unwrap().installed.current.is_some()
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
            Preset::read(&crate::core(cx).get_settings()).providers[CODEX.id]
                .cli
                .clone()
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
}
