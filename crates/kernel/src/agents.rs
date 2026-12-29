//! The ACP providers' adapters: a catalog check at launch and daily, which updates an installed
//! adapter once a new version is out of its cool-down and never installs a first one, and the Agents
//! page's install, rollback and CLI check.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use detached_core::adapters::{self, Catalog, Cli, Config, Entry, Installed, PROVIDERS, Provider};
use detached_core::adapters::{BLOCK, CouncilStart, LoginStatus, Version};
use detached_core::chat_settings::Preset;
use detached_core::error::{Error, Result};
use detached_core::limits::{self, Snapshot};
use detached_core::state::AppState;
use detached_core::update::Progress;
use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use crate::blocking;
use crate::calls::{Call, HostedPty, Reply, Scope, ScopeId, WriteOutcome, invalid, written};
use crate::pty::{Place, Ptys};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const VERSIONS: Duration = Duration::from_secs(10 * 60);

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
    /// Asked to look again while it looked.
    again: bool,
    loaded: bool,
    /// How many times an adapter was put in: a look begun before the last one saw less.
    puts: usize,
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
            again: false,
            loaded: false,
            puts: 0,
        }
    }
}

pub(crate) fn init(cx: &mut App) {
    let agents = cx.new(|_| Agents::new());
    cx.set_global(GlobalAgents(agents));
}

/// Checks the catalog now and then daily, and while agents run which versions are installed: a CLI
/// updates itself under them.
pub fn start(cx: &mut App) {
    let agents = Agents::global(cx);
    let versions = agents.clone();
    crate::spawn(cx, async move |cx| {
        loop {
            cx.background_executor().timer(VERSIONS).await;
            versions.update(cx, |a, cx| {
                if crate::session::all(cx).any(|s| s.read(cx).can_renew()) {
                    a.load_with(true, cx);
                }
            });
        }
    })
    .detach();
    crate::spawn(cx, async move |cx| {
        loop {
            agents.update(cx, |a, cx| a.check(cx));
            cx.background_executor().timer(DAY).await;
        }
    })
    .detach();
}

type Scan = Vec<(Installed, Option<CliInfo>, bool)>;

/// What is installed and which CLI each provider has, probed in parallel; one that is off is only
/// looked for, never run.
fn scan(core: &AppState, fresh: bool) -> (Scan, bool) {
    let settings = core.get_settings();
    let config: Config = settings.block(BLOCK).unwrap_or_default();
    let preset = Preset::read(&settings);
    let env = core.env();
    let probe = |p: &'static Provider| {
        let setting = config.cli.get(p.id).map(String::as_str);
        let (mut limits_updated, mut switched) = (false, false);
        let cli = adapters::find_cli(p, setting, &env).map(|path| {
            let ver = || core.cli_version(p, &path, &env, None, fresh).ok();
            let version = config.shows(p).then(ver).flatten();
            let login = version.as_ref().map_or(LoginStatus::Unknown, |_| {
                let (status, probed, limits) = adapters::login_probe(p, &path, &env);
                let saved = preset.providers.get(p.id).and_then(|c| c.account.as_ref());
                let account = probed.as_ref().or(saved);
                if probed.as_ref().is_some_and(|a| saved != Some(a)) {
                    switched = saved.is_some();
                    limits_updated |= limits::select(core, p.id, account).is_ok();
                }
                if !limits.is_empty() {
                    let _ = limits::select(core, p.id, account);
                    limits_updated |= limits::record(core, p.id, account, &limits).is_ok();
                }
                status
            });
            CliInfo {
                path,
                version,
                login,
            }
        });
        let installed = p.adapter().map(|a| adapters::installed(&core.data_dir, a));
        (
            (installed.unwrap_or_default(), cli, switched),
            limits_updated,
        )
    };
    let (rows, updated): (Vec<_>, Vec<_>) = std::thread::scope(|scope| {
        let probe = &probe;
        PROVIDERS
            .map(|p| scope.spawn(move || probe(p)))
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .unzip()
    });
    (rows, updated.into_iter().any(|u| u))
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

    /// The version a new session of `provider` would run on, unless the catalog blocks it.
    pub(crate) fn usable(&self, provider: &Provider, config: &Config) -> Option<&Version> {
        let row = self.row(provider.id)?;
        let cli = row.cli.as_ref()?.version.as_ref()?;
        let catalog = self.catalog.as_ref();
        if row.verdict(config, catalog) != Some(Cli::Ok)
            || adapters::check_own_cli(provider, catalog, cli) != Cli::Ok
        {
            return None;
        }
        match config.adapter(provider) {
            Some(_) => row.installed.current.as_ref(),
            None => Some(cli),
        }
    }

    /// Another agent than `provider` that is on, logged in and has something left of its limits.
    pub fn stand_in(
        &self,
        provider: &Provider,
        config: &Config,
        preset: &Preset,
        limits: &Snapshot,
    ) -> Option<&'static Provider> {
        let now = detached_core::os::now_ms();
        let ready = |r: &&Row| {
            let p = r.provider;
            p.id != provider.id
                && config.shows(p)
                && r.cli.as_ref().map(|c| c.login) == Some(LoginStatus::LoggedIn)
                && self.usable(p, config).is_some()
                && !limits::used_up(limits.current(p.id), preset.model(p.id), now)
        };
        self.rows.iter().find(ready).map(|r| r.provider)
    }

    /// Whether `provider` is on, looked for and not found.
    pub fn missing(&self, provider: &Provider, config: &Config) -> bool {
        self.loaded
            && config.shows(provider)
            && self.row(provider.id).is_some_and(|r| r.cli.is_none())
    }

    /// The agents found here that are off.
    pub fn off(&self, config: &Config) -> Vec<&'static Provider> {
        let found = self.rows.iter().filter(|r| r.cli.is_some());
        (found.map(|r| r.provider))
            .filter(|p| !config.shows(p))
            .collect()
    }

    pub fn logged_out(&self, provider: &Provider) -> bool {
        self.row(provider.id)
            .and_then(|r| r.cli.as_ref())
            .is_some_and(|c| c.login == LoginStatus::LoggedOut)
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

    fn apply(&mut self, rows: Scan, puts: usize, probe: Option<&'static Provider>, cx: &App) {
        let was_loaded = std::mem::replace(&mut self.loaded, true);
        fn ready(c: Option<&CliInfo>) -> Option<&CliInfo> {
            c.filter(|c| c.version.is_some() && c.login != LoginStatus::LoggedOut)
        }
        for (row, (inst, cli, switched)) in self.rows.iter_mut().zip(rows) {
            if puts == self.puts {
                row.installed = inst;
            }
            let was = std::mem::replace(&mut row.cli, cli);
            let now = ready(row.cli.as_ref());
            let logged_in = was.as_ref().map(|w| w.login) == Some(LoginStatus::LoggedOut);
            let force = now.is_some() && (switched || logged_in);
            let changed = was_loaded
                && now.is_some_and(|n| {
                    ready(was.as_ref()).is_none_or(|w| w.path != n.path || w.version != n.version)
                });
            if changed || force || probe.is_some_and(|p| p.id == row.provider.id) {
                crate::session::probe::start_provider_with(cx, row.provider, force).detach();
            }
        }
    }

    /// What was `installed` when `puts` adapters had been put in.
    fn found(&mut self, installed: impl IntoIterator<Item = Installed>, puts: usize) {
        if puts == self.puts {
            (self.rows.iter_mut().zip(installed)).for_each(|(row, it)| row.installed = it);
        }
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !self.loaded && !self.loading {
            self.load(cx);
        }
    }

    /// Reads what is installed and finds the CLIs, without the network.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.load_with(false, cx);
    }

    fn load_with(&mut self, fresh: bool, cx: &mut Context<Self>) {
        if self.loading {
            // The scan that runs may have looked before what this one is asked for.
            self.again = true;
            return;
        }
        self.loading = true;
        let puts = self.puts;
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
                a.apply(scan, puts, None, cx);
                if a.catalog.is_none() {
                    a.catalog = stored;
                }
                if limits_updated {
                    crate::invalidate::limits_changed(cx);
                }
                if std::mem::take(&mut a.again) {
                    a.load_with(true, cx);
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
        let puts = self.puts;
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
                a.found(installed, puts);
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
                a.puts += usize::from(done.is_ok());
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
        probe: Option<&'static Provider>,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Config) + Send + 'static,
    ) -> Task<Result<Reply>> {
        let core = crate::core(cx).clone();
        let puts = self.puts;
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
                            a.apply(scan, puts, probe, cx);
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
    /// Restarts the provider's chats that run on an older version than the installed one.
    Restart(String),
    Install(String, Version),
    Cancel {
        provider: String,
        op: u64,
    },
    Rollback(String),
    Cli(String, String),
    Enabled(String, bool),
    AltAdapter(String, bool),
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
                Edit::Restart(id) => crate::chat::renew_all(provider(&id)?, cx),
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
                    let p = provider(&id)?;
                    return Ok(agents.save(Some(p), cx, move |config| {
                        let path = path.trim();
                        if path.is_empty() {
                            config.cli.remove(p.id);
                        } else {
                            config.cli.insert(p.id.into(), path.into());
                        }
                    }));
                }
                Edit::Enabled(id, on) => {
                    let p = provider(&id)?;
                    return Ok(agents.save(on.then_some(p), cx, move |c| c.set_enabled(p, on)));
                }
                Edit::AltAdapter(id, on) => {
                    let p = provider(&id)?;
                    return Ok(agents.save(Some(p), cx, move |c| c.set_alt_adapter(p, on)));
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
            Some(adapters::installer(p).to_owned())
        } else {
            adapters::find_cli(p, setting, &env).map(|path| adapters::login(p, &path))
        }
        .ok_or_else(|| Error::Other(format!("{} command is unavailable", p.name)))?;
        let place = Place::new(workspace.clone(), cwd);
        let id = ptys.open_shell(place, None, env.display)?;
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
    /// Those of a machine whose agents were read.
    pub(crate) fn known<'a>(cx: &'a App, id: &ScopeId) -> Option<&'a Self> {
        if id.is_local() {
            return Some(Self::global(cx).read(cx));
        }
        Some(cx.try_global::<HostAgents>()?.0.get(id)?.read(cx))
    }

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
            let say = |cx: &mut App| crate::activity::say(e.to_string(), true, cx);
            cx.update(say);
            false
        },
    )
}

#[cfg(test)]
mod tests;
