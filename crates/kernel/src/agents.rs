//! The ACP providers' adapters: a catalog check at launch and daily, which updates an installed
//! adapter once a new version is out of its cool-down and never installs a first one, and the Agents
//! page's install, rollback and CLI check.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use detached_core::adapters::{self, Catalog, Cli, Config, Entry, Installed, PROVIDERS, Provider};
use detached_core::adapters::{BLOCK, CouncilStart, LoginStatus, Version};
use detached_core::error::{Error, Result};
use detached_core::state::AppState;
use detached_core::update::Progress;
use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use crate::activity::Activity;
use crate::blocking;
use crate::calls::{Call, HostedPty, Reply, Scope, ScopeId, WriteOutcome, invalid, written};
use crate::pty::Ptys;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

pub struct Agents {
    pub url: String,
    pub key: String,
    pub app: Version,
    target: String,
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
    pub install_op: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CliInfo {
    pub path: PathBuf,
    pub version: Option<Version>,
    pub login: LoginStatus,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

impl Agents {
    fn new() -> Self {
        let rows = PROVIDERS.iter().map(|&provider| Row {
            provider,
            installed: Installed::default(),
            cli: None,
            state: State::Idle,
            install_op: None,
        });
        Self {
            url: adapters::CATALOG_URL.into(),
            key: adapters::CATALOG_KEY.into(),
            app: adapters::app_version(),
            target: adapters::target(),
            catalog: None,
            error: None,
            checking: false,
            rows: rows.collect(),
            loading: false,
            loaded: false,
        }
    }
}

pub(crate) fn init(cx: &mut App) {
    let agents = cx.new(|_| Agents::new());
    cx.set_global(GlobalAgents(agents));
}

/// Checks now and then daily.
pub fn start(cx: &mut App) {
    let agents = Agents::global(cx);
    crate::spawn(cx, async move |cx| {
        loop {
            agents.update(cx, |a, cx| a.check(cx));
            cx.background_executor().timer(DAY).await;
        }
    })
    .detach();
}

type Scan = Vec<(Installed, Option<CliInfo>)>;

/// What is installed and which CLI each listed provider has, probed in parallel.
fn scan(core: &AppState, fresh: bool) -> (Scan, bool) {
    let settings = core.get_settings();
    let config: Config = settings.block(BLOCK).unwrap_or_default();
    let env = core.env();
    let probe = |p: &'static Provider| {
        let setting = config.cli.get(p.id).map(String::as_str);
        let cli = config
            .shows(p)
            .then(|| adapters::find_cli(p, setting, &env));
        let mut limits_updated = false;
        let cli = cli.flatten().map(|path| {
            let version = core.cli_version(p, &path, &env, None, fresh).ok();
            let login = version.as_ref().map_or(LoginStatus::Unknown, |_| {
                let (status, limits) = adapters::login_probe(p, &path, &env);
                if !limits.is_empty() {
                    let preset = detached_core::chat_settings::Preset::read(&settings);
                    let account = preset.providers.get(p.id).and_then(|c| c.account.as_ref());
                    let _ = detached_core::limits::select(core, p.id, account);
                    if detached_core::limits::record(core, p.id, account, &limits).is_ok() {
                        limits_updated = true;
                    }
                }
                status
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
        ((installed, cli), limits_updated)
    };
    let probe_ref = &probe;
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = PROVIDERS
            .iter()
            .map(|&p| scope.spawn(move || probe_ref(p)))
            .collect();
        handles
            .into_iter()
            .map(|h| match h.join() {
                Ok(row) => row,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    });
    let mut rows = Vec::with_capacity(results.len());
    let mut limits_updated = false;
    for (row, updated) in results {
        rows.push(row);
        limits_updated |= updated;
    }
    (rows, limits_updated)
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
        let newest = self
            .catalog
            .as_ref()?
            .entries_for(adapter, &self.app, &self.target);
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
        self.load_with(false, cx);
    }

    fn load_with(&mut self, fresh: bool, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let core = crate::core(cx).clone();
        let done = blocking::run(cx, move || {
            let stored = adapters::stored(&core.data_dir);
            let (rows, limits_updated) = scan(&core, fresh);
            (rows, limits_updated, stored)
        });
        crate::spawn_entity(cx, async move |this, cx| {
            let (scan, limits_updated, stored) = done.await;
            this.update(cx, |a, cx| {
                a.loading = false;
                a.apply(scan);
                if a.catalog.is_none() {
                    a.catalog = stored;
                }
                if limits_updated {
                    crate::invalidate::limits_changed(cx);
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
        crate::spawn_entity(cx, async move |this, cx| {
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
    #[cfg(test)]
    pub fn install(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if let Some(entry) = self.offer(id).cloned() {
            self.install_entry(id, entry, cx);
        }
    }

    fn install_entry(&mut self, id: &'static str, entry: Entry, cx: &mut Context<Self>) {
        let Some(row) = self.row_mut(id).filter(|r| !r.busy()) else {
            return;
        };
        let core = crate::core(cx).clone();
        let op = core.ops.id();
        row.install_op = Some(op);
        row.state = State::Downloading {
            received: 0,
            total: None,
        };
        cx.notify();
        let weak = cx.weak_entity();
        let done = blocking::stream(
            cx,
            move |send| {
                core.op(op, |cancel| {
                    adapters::install(&core.data_dir, &entry, cancel, send)
                })
            },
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
        crate::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            this.update(cx, |a, cx| {
                if let Some(row) = a.row_mut(id) {
                    row.install_op = None;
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
        if let Some(row) = self.row_mut(id) {
            row.state = State::Verifying;
        }
        cx.notify();
        let data = crate::core(cx).data_dir.clone();
        let done = blocking::run(cx, move || adapters::rollback(&data, name));
        self.finish(id, done, cx);
    }

    fn save(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Config) + Send + 'static,
    ) -> Task<Result<Reply>> {
        let core = crate::core(cx).clone();
        let done = blocking::run(cx, move || {
            core.change_block(BLOCK, edit)?;
            Ok(scan(&core, true))
        });
        crate::spawn_entity_or(
            cx,
            || Err(crate::app_closed()),
            async move |this, cx| {
                let done: Result<(Scan, bool)> = done.await;
                this.update(cx, |a, cx| {
                    let result = match done {
                        Ok((scan, limits_updated)) => {
                            a.apply(scan);
                            if limits_updated {
                                crate::invalidate::limits_changed(cx);
                            }
                            Ok(Reply::Written)
                        }
                        Err(e) => {
                            a.error = Some(e.to_string());
                            Err(e)
                        }
                    };
                    cx.notify();
                    result
                })
                .map_err(|_| Error::Cancelled)?
            },
        )
    }
}

#[derive(Serialize, Deserialize)]
pub enum Edit {
    Scan,
    Check,
    Install(String, Version),
    Cancel { provider: String, op: u64 },
    Rollback(String),
    Cli(String, String),
    Enabled(String, bool),
    CodexAdapter(bool),
    Council(CouncilStart),
    KeepAwake(detached_core::os::KeepAwake),
}

fn provider(id: &str) -> Result<&'static Provider> {
    PROVIDERS
        .iter()
        .copied()
        .find(|p| p.id == id)
        .ok_or_else(invalid)
}

pub(crate) fn edit(edit: Edit, cx: &mut App) -> Task<Result<Reply>> {
    let agents = Agents::global(cx);
    agents.update(cx, |agents, cx| {
        let run = || -> Result<Task<Result<Reply>>> {
            match edit {
                Edit::Scan => agents.load_with(true, cx),
                Edit::Check => agents.check(cx),
                Edit::Install(id, version) => {
                    let id = provider(&id)?.id;
                    let entry = agents
                        .offer(id)
                        .filter(|entry| entry.version == version)
                        .ok_or_else(|| {
                            Error::Other("The adapter offer changed. Check again.".into())
                        })?;
                    agents.install_entry(id, entry.clone(), cx);
                }
                Edit::Cancel { provider, op } => {
                    if agents.row(&provider).and_then(|row| row.install_op) != Some(op) {
                        return Err(Error::Other("The adapter install has ended".into()));
                    }
                    crate::core(cx).ops.cancel(op);
                }
                Edit::Rollback(id) => agents.rollback(provider(&id)?.id, cx),
                Edit::Cli(id, path) => {
                    let id = provider(&id)?.id;
                    return Ok(agents.save(cx, move |config| {
                        if path.trim().is_empty() {
                            config.cli.remove(id);
                        } else {
                            config.cli.insert(id.into(), path.trim().into());
                        }
                    }));
                }
                Edit::Enabled(id, on) => {
                    let provider = provider(&id)?;
                    return Ok(agents.save(cx, move |config| config.set_enabled(provider, on)));
                }
                Edit::CodexAdapter(on) => {
                    return Ok(agents.save(cx, move |config| config.codex_acp = on));
                }
                Edit::Council(start) => {
                    return Ok(save_council(cx, start));
                }
                Edit::KeepAwake(mode) => {
                    let core = crate::core(cx).clone();
                    return Ok(blocking::run(cx, move || {
                        core.set_block(detached_core::os::KeepAwake::BLOCK, mode)?;
                        Ok(Reply::Written)
                    }));
                }
            };
            Ok(Task::ready(Ok(Reply::Written)))
        };
        run().unwrap_or_else(|error| Task::ready(Err(error)))
    })
}

impl Scope {
    pub fn edit_agents(&self, cx: &App, edit: Edit) -> Task<Result<()>> {
        self.edit(cx, Call::EditAgents(edit), written)
    }

    pub fn open_agent_terminal(
        &self,
        cx: &App,
        cwd: PathBuf,
        id: String,
        install: bool,
    ) -> Task<WriteOutcome<HostedPty>> {
        self.open_hosted_pty(cx, Call::OpenAgentTerminal { cwd, id, install })
    }
}

pub(crate) fn open_terminal(
    cwd: PathBuf,
    id: String,
    install: bool,
    scope: &ScopeId,
    cx: &App,
) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    let ptys = Ptys::get(cx);
    let workspace = scope.workspace.clone();
    blocking::run(cx, move || {
        let p = provider(&id)?;
        let config: Config = core.get_settings().block(BLOCK).unwrap_or_default();
        if !config.shows(p) {
            return Err(Error::Other(format!("{} is disabled", p.name)));
        }
        let env = core.env();
        let setting = config.cli.get(p.id).map(String::as_str);
        let line = if install {
            adapters::installer(p).map(str::to_owned)
        } else {
            adapters::find_cli(p, setting, &env).map(|path| adapters::login(p, &path))
        }
        .ok_or_else(|| Error::Other(format!("{} command is unavailable", p.name)))?;
        let id = ptys.open_shell(workspace.clone(), cwd, None, env.display)?;
        if let Err(error) = ptys.type_line(id, line) {
            let _ = ptys.close(&workspace, id);
            return Err(error);
        }
        Ok(Reply::PtyOpened(id))
    })
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Projection {
    catalog: Option<Catalog>,
    error: Option<String>,
    checking: bool,
    loaded: bool,
    rows: Vec<RowView>,
    platform: Option<(Version, String)>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct RowView {
    installed: Installed,
    cli: Option<CliInfo>,
    state: State,
    install_op: Option<u64>,
}

impl Projection {
    pub(crate) fn capture(cx: &App) -> Self {
        let a = Agents::global(cx).read(cx);
        Self {
            catalog: a.catalog.clone(),
            error: a.error.clone(),
            checking: a.checking,
            loaded: a.loaded,
            platform: Some((a.app.clone(), a.target.clone())),
            rows: a
                .rows
                .iter()
                .map(|row| RowView {
                    installed: row.installed.clone(),
                    cli: row.cli.clone(),
                    state: row.state.clone(),
                    install_op: row.install_op,
                })
                .collect(),
        }
    }

    pub(crate) fn apply(self, id: &ScopeId, cx: &mut App) {
        Agents::in_scope(cx, id).update(cx, |a, cx| {
            a.catalog = self.catalog;
            a.error = self.error;
            a.checking = self.checking;
            a.loaded = self.loaded;
            if let Some(platform) = self.platform {
                (a.app, a.target) = platform;
            }
            for (row, view) in a.rows.iter_mut().zip(self.rows) {
                row.installed = view.installed;
                row.cli = view.cli;
                row.state = view.state;
                row.install_op = view.install_op;
            }
            cx.notify();
        });
    }
}

#[derive(Default)]
struct HostAgents(HashMap<ScopeId, Entity<Agents>>);

impl Global for HostAgents {}

impl Agents {
    pub fn in_scope(cx: &mut App, id: &ScopeId) -> Entity<Self> {
        if id.is_local() {
            return Self::global(cx);
        }
        if let Some(a) = cx.default_global::<HostAgents>().0.get(id) {
            return a.clone();
        }
        let a = cx.new(|_| Self::new());
        cx.global_mut::<HostAgents>()
            .0
            .insert(id.clone(), a.clone());
        a
    }

    pub(crate) fn clear(id: &ScopeId, cx: &mut App) {
        if let Some(agents) = cx.default_global::<HostAgents>().0.get(id).cloned() {
            agents.update(cx, |agents, cx| {
                *agents = Self::new();
                cx.notify();
            });
        }
    }
}

fn save_council(cx: &App, start: CouncilStart) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || {
        core.change_block(BLOCK, |c: &mut Config| c.council = start)
            .map(|_| Reply::Written)
    })
}

pub fn set_council(cx: &App, start: CouncilStart) -> Task<bool> {
    let saved = save_council(cx, start);
    crate::spawn_or(
        cx,
        || false,
        async move |cx| {
            let Err(e) = saved.await else { return true };
            let say = |cx: &mut App| {
                Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx))
            };
            cx.update(say);
            false
        },
    )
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
        let remote = host
            .read(|server| cx.update(|cx| Remote::loopback("home".into(), workspace, server, cx)));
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
        edit(cx, Edit::CodexAdapter(true));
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
            mirror.read(cx).row(CODEX.id).is_some_and(
                |r| matches!(r.state, State::Downloading { received, .. } if received > 0),
            )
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
}
