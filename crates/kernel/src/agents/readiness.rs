//! Agent readiness: one judge of why an agent cannot start, shared by pickers, Home, chat, Settings
//! and the host API.

use std::path::PathBuf;

use detached_core::adapters::{self, Catalog, Cli, Config, LoginStatus, Provider, Version};
use detached_core::chat_settings::Preset;
use detached_core::limits::{self, Snapshot};

use super::{Agents, Row, State};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hindrance {
    Off,
    Downloading { received: u64, total: Option<u64> },
    Verifying,
    Checking,
    NoCli(Option<String>),
    NoAdapter(&'static str),
    NeedsPath(PathBuf),
    BrokenCli(PathBuf),
    OldCli { version: Version, need: Version },
    BlockedCli(Version),
    LoggedOut,
}

impl Hindrance {
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::NoCli(_) | Self::NoAdapter(_))
    }

    /// Short label for menus and pickers.
    pub fn short(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Downloading { .. } | Self::Verifying => "installing",
            Self::Checking => "checking",
            Self::NoCli(_) => "not installed",
            Self::NoAdapter(_) => "no adapter",
            Self::NeedsPath(_) => "needs path",
            Self::BrokenCli(_) => "cannot run",
            Self::OldCli { .. } => "needs update",
            Self::BlockedCli(_) => "blocked",
            Self::LoggedOut => "not logged in",
        }
    }

    /// Full reason for Settings and the host API.
    pub fn why(&self, provider: &Provider) -> String {
        let part = provider.adapter().unwrap_or_default();
        match self {
            Self::Off => "Off in Settings".into(),
            Self::Downloading { .. } => format!("Downloading {part}"),
            Self::Verifying => format!("Verifying {part}"),
            Self::Checking => "Looking for it…".into(),
            Self::NoCli(Some(path)) => format!("Nothing at {path}"),
            Self::NoCli(None) => "Not installed".into(),
            Self::NoAdapter(part) => format!("Needs {part}"),
            Self::NeedsPath(_) => "Installed, enter its path".into(),
            Self::BrokenCli(path) => format!("{} printed no version", path.display()),
            Self::OldCli { version, need } => {
                format!("{version} is older than {need}: update {}", provider.cli)
            }
            Self::BlockedCli(version) => {
                format!("{version} does not work well here: update {}", provider.cli)
            }
            Self::LoggedOut => "Not logged in".into(),
        }
    }
}

impl Row {
    /// What the CLI's version allows, once one is found.
    pub fn verdict(&self, config: &Config, catalog: Option<&Catalog>) -> Option<Cli> {
        let version = self.cli.as_ref()?.version.as_ref()?;
        let entry = config
            .adapter(self.provider)
            .and_then(|_| self.entry(catalog));
        Some(adapters::check_cli_for(
            self.provider,
            entry,
            catalog,
            version,
        ))
    }
}

impl Agents {
    /// The version a new session of `provider` would run on, unless the catalog blocks it.
    pub(crate) fn usable(&self, provider: &Provider, config: &Config) -> Option<&Version> {
        let row = self.row(provider.id)?;
        let cli = row.cli.as_ref()?.version.as_ref()?;
        if row.verdict(config, self.catalog.as_ref()) != Some(Cli::Ok) {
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

    /// What keeps `provider` from working here.
    pub fn hindrance(&self, provider: &Provider, config: &Config) -> Option<Hindrance> {
        if !config.shows(provider) {
            return Some(Hindrance::Off);
        }
        let row = self.row(provider.id)?;
        match &row.state {
            State::Downloading { received, total } => {
                return Some(Hindrance::Downloading {
                    received: *received,
                    total: *total,
                });
            }
            State::Verifying => return Some(Hindrance::Verifying),
            State::Idle | State::Failed(_) => {}
        }
        if !self.loaded {
            return Some(Hindrance::Checking);
        }
        let Some(cli) = &row.cli else {
            return Some(Hindrance::NoCli(config.cli.get(provider.id).cloned()));
        };
        if cli.unreadable_shim {
            return Some(Hindrance::NeedsPath(cli.path.clone()));
        }
        if let Some(part) = config.adapter(provider)
            && row.installed.current.is_none()
        {
            return Some(Hindrance::NoAdapter(part));
        }
        let Some(version) = &cli.version else {
            return Some(Hindrance::BrokenCli(cli.path.clone()));
        };
        match row.verdict(config, self.catalog.as_ref()) {
            Some(Cli::Old(need)) => {
                return Some(Hindrance::OldCli {
                    version: version.clone(),
                    need,
                });
            }
            Some(Cli::Blocked) => return Some(Hindrance::BlockedCli(version.clone())),
            Some(Cli::Ok) | None => {}
        }
        if cli.login == LoginStatus::LoggedOut {
            return Some(Hindrance::LoggedOut);
        }
        None
    }

    /// Whether `provider` is on, looked for and cannot start for lack of a CLI or adapter.
    pub fn missing(&self, provider: &Provider, config: &Config) -> bool {
        if !config.shows(provider) || !self.loaded {
            return false;
        }
        let Some(row) = self.row(provider.id) else {
            return false;
        };
        let no_adapter = config.adapter(provider).is_some() && row.installed.current.is_none();
        row.cli.is_none() || no_adapter
    }

    /// Agents that can start work here (logged in first, else logged out), None while scanning.
    pub fn available(&self, config: &Config) -> Option<Vec<&'static Provider>> {
        let pick = |want: Option<Hindrance>| -> Vec<_> {
            self.rows
                .iter()
                .filter(|r| self.hindrance(r.provider, config) == want)
                .map(|r| r.provider)
                .collect()
        };
        self.loaded.then(|| {
            let ready = pick(None);
            if ready.is_empty() {
                pick(Some(Hindrance::LoggedOut))
            } else {
                ready
            }
        })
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
}
