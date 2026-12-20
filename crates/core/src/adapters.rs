//! Agent adapters from the signed catalog `adapters.json`, installed under
//! `data/adapters/<name>/<version>/` with the version before kept for rollback, and the check of the
//! user's own CLI they run.

use std::collections::{BTreeMap, HashMap};
use std::env::consts::EXE_SUFFIX;
use std::fs::{self, File};
use std::io::{Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Days, NaiveDate};
pub use semver::Version;
use serde::{Deserialize, Serialize};

use crate::backend;
use crate::env::{Env, which};
use crate::error::{Error, Result};
use crate::hash::Sha256;
use crate::os;
use crate::proc::{self, probe_output as cli_probe, pty::CommandBuilder};
use crate::state::{AppState, Cancel};
use crate::update::{self, Progress};

#[cfg(any(test, feature = "testutil"))]
pub mod testutil;

/// The asset of the rolling `adapters` release that adapters.yml publishes.
pub const CATALOG_URL: &str =
    "https://github.com/YohoCX/detached/releases/download/adapters/adapters.json";
/// The catalog key's public half, which `make adapters-sign` prints when it makes the key; not the
/// update key.
pub const CATALOG_KEY: &str = "RWT9xIvsiSrasBAM7IXWjh5ZEzilkKJ6Hq8BtB6hhAL3Zze7BJF9rs95";
/// Days after its `published` date before a version installs on its own.
pub const COOL_DOWN: u64 = 3;

/// Settings' block for the agents.
pub const BLOCK: &str = "agents";

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    /// A CLI's path by provider id, in place of the one on PATH.
    pub cli: BTreeMap<String, String>,
    pub claude: bool,
    pub codex: bool,
    pub codex_acp: bool,
    pub antigravity: bool,
    /// Whether a chat's agent may start a Council or worker.
    pub council: CouncilStart,
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CouncilStart {
    #[default]
    Ask,
    Free,
    Never,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            cli: BTreeMap::new(),
            claude: true,
            codex: false,
            codex_acp: false,
            antigravity: false,
            council: CouncilStart::default(),
            other: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn shows(&self, provider: &Provider) -> bool {
        match provider.id {
            "claude" => self.claude,
            "codex" => self.codex,
            "antigravity" => self.antigravity,
            _ => true,
        }
    }

    pub fn backend(&self, provider: &Provider) -> backend::Name {
        if provider.id == CODEX.id && !self.codex_acp {
            backend::Name::Codex
        } else {
            provider.backend()
        }
    }

    pub fn adapter(&self, provider: &Provider) -> Option<&'static str> {
        if self.backend(provider) == backend::Name::Acp {
            provider.adapter()
        } else {
            None
        }
    }

    pub fn set_enabled(&mut self, provider: &Provider, enabled: bool) {
        match provider.id {
            "claude" => self.claude = enabled,
            "codex" => self.codex = enabled,
            "antigravity" => self.antigravity = enabled,
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    Direct,
    AcpAdapter {
        name: &'static str,
        cli_var: &'static str,
    },
    AcpCli {
        args: &'static [&'static str],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoTrust {
    /// Skips untrusted repo settings and runs with user settings until trusted.
    IsolateUntrusted,
    /// Self-loads repo settings, so a chat runs only once the repo is trusted.
    RequireTrust,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeletePolicy {
    Remove,
    KeepExternal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullMode {
    Wire(&'static str),
    CliFlag(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostToolMatch {
    None,
    InputServer,
    NamePrefix,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeSpec {
    pub mode: backend::Mode,
    pub wire: &'static str,
    pub about: &'static str,
}

pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    pub launch: Launch,
    pub repo_trust: RepoTrust,
    pub delete: DeletePolicy,
    pub cli: &'static str,
    /// A floor; the catalog entry in use may raise it.
    pub min_cli: Version,
    /// Run in a terminal tab, the CLI's name first.
    pub login: &'static [&'static str],
    /// The vendor's installer as typed in a shell: Unix, then Windows.
    pub installer: Option<[&'static str; 2]>,
    /// Passed from the app's env when set: the login, cloud and proxy variables the provider
    /// documents.
    pub env: &'static [&'static str],
    /// The files a session loads only once their items are trusted, as globs from a tree's root.
    pub trust: &'static [&'static str],
    pub modes: &'static [ModeSpec],
    pub full: FullMode,
    pub host_tool: HostToolMatch,
}

impl Provider {
    pub const fn backend(&self) -> backend::Name {
        match self.launch {
            Launch::Direct => backend::Name::Direct,
            Launch::AcpAdapter { .. } | Launch::AcpCli { .. } => backend::Name::Acp,
        }
    }

    pub const fn adapter(&self) -> Option<&'static str> {
        match self.launch {
            Launch::AcpAdapter { name, .. } => Some(name),
            Launch::Direct | Launch::AcpCli { .. } => None,
        }
    }

    pub const fn has_adapter(&self) -> bool {
        self.adapter().is_some()
    }

    pub const fn cli_var(&self) -> Option<&'static str> {
        match self.launch {
            Launch::AcpAdapter { cli_var, .. } => Some(cli_var),
            Launch::Direct | Launch::AcpCli { .. } => None,
        }
    }

    pub const fn acp_args(&self) -> &'static [&'static str] {
        match self.launch {
            Launch::AcpCli { args } => args,
            Launch::Direct | Launch::AcpAdapter { .. } => &[],
        }
    }

    pub const fn full_flag(&self) -> Option<&'static str> {
        match self.full {
            FullMode::CliFlag(flag) => Some(flag),
            FullMode::Wire(_) => None,
        }
    }

    pub fn mode(&self, id: &str) -> Option<&'static ModeSpec> {
        let want = backend::Mode::parse(id)?;
        self.modes.iter().find(|m| m.mode == want)
    }

    pub fn wire_mode(&self, id: &str) -> Option<&'static str> {
        let want = backend::Mode::parse(id)?;
        if let Some(m) = self.modes.iter().find(|m| m.mode == want) {
            return Some(m.wire);
        }
        match (want, self.full) {
            (backend::Mode::Full, FullMode::Wire(wire)) => Some(wire),
            _ => None,
        }
    }

    pub fn canonical_mode(&self, wire: &str) -> String {
        if let Some(m) = self.modes.iter().find(|m| m.wire == wire) {
            return m.mode.as_str().into();
        }
        if matches!(self.full, FullMode::Wire(w) if w == wire) {
            return backend::Mode::Full.as_str().into();
        }
        backend::Mode::parse(wire).map_or_else(|| wire.into(), |m| m.as_str().into())
    }
}

pub static CLAUDE: Provider = Provider {
    id: "claude",
    name: "Claude Agent",
    launch: Launch::Direct,
    repo_trust: RepoTrust::IsolateUntrusted,
    delete: DeletePolicy::Remove,
    cli: "claude",
    min_cli: Version::new(2, 1, 322),
    login: &["claude", "/login"],
    installer: Some([
        "curl -fsSL https://claude.ai/install.sh | bash",
        "irm https://claude.ai/install.ps1 | iex",
    ]),
    env: &[
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_CODE_TMPDIR",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "AWS_PROFILE",
        "AWS_REGION",
        "CLOUD_ML_REGION",
        "ANTHROPIC_VERTEX_PROJECT_ID",
        "CLAUDE_CODE_USE_FOUNDRY",
        "ANTHROPIC_FOUNDRY_RESOURCE",
        "ANTHROPIC_FOUNDRY_BASE_URL",
        "ANTHROPIC_FOUNDRY_API_KEY",
        "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
        "HTTPS_PROXY",
        "NO_PROXY",
        "NODE_EXTRA_CA_CERTS",
    ],
    trust: &[
        ".claude/settings.json",
        ".claude/settings.local.json",
        ".claude/skills/*/SKILL.md",
        ".claude/commands/**",
        ".claude/agents/**",
        ".mcp.json",
    ],
    modes: &[
        ModeSpec {
            mode: backend::Mode::Auto,
            wire: "auto",
            about: "A classifier approves or blocks each action, and asks you when it can't tell",
        },
        ModeSpec {
            mode: backend::Mode::Edits,
            wire: "acceptEdits",
            about: "File edits run; other actions that need approval ask you",
        },
        ModeSpec {
            mode: backend::Mode::Plan,
            wire: "plan",
            about: "Explores and plans without changing files",
        },
        ModeSpec {
            mode: backend::Mode::Ask,
            wire: "default",
            about: "Anything that needs approval asks you",
        },
    ],
    full: FullMode::Wire("bypassPermissions"),
    host_tool: HostToolMatch::None,
};

pub static CODEX: Provider = Provider {
    id: "codex",
    name: "Codex",
    launch: Launch::AcpAdapter {
        name: "codex-acp",
        cli_var: "CODEX_PATH",
    },
    repo_trust: RepoTrust::RequireTrust,
    delete: DeletePolicy::KeepExternal,
    cli: "codex",
    min_cli: Version::new(0, 166, 0),
    login: &["codex", "login"],
    installer: None,
    env: &["CODEX_HOME"],
    trust: &[".codex/**", ".agents/skills/*/SKILL.md"],
    modes: &[
        ModeSpec {
            mode: backend::Mode::Auto,
            wire: "agent",
            about: "Edits the workspace; asks only for actions detected as potentially unsafe",
        },
        ModeSpec {
            mode: backend::Mode::Edits,
            wire: "workspace-write",
            about: "Edits the workspace; asks before writing outside it or using the network",
        },
        ModeSpec {
            mode: backend::Mode::Ask,
            wire: "read-only",
            about: "Asks before editing files or using the network",
        },
        ModeSpec {
            mode: backend::Mode::Full,
            wire: "agent-full-access",
            about: "Any file and the network, without asking",
        },
    ],
    full: FullMode::Wire("agent-full-access"),
    host_tool: HostToolMatch::InputServer,
};

pub static ANTIGRAVITY: Provider = Provider {
    id: "antigravity",
    name: "Antigravity",
    launch: Launch::AcpCli { args: &["acp"] },
    repo_trust: RepoTrust::RequireTrust,
    delete: DeletePolicy::KeepExternal,
    cli: "agy",
    min_cli: Version::new(1, 5, 0),
    login: &["agy", "acp", "--login"],
    installer: None,
    env: &[
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "GOOGLE_CLOUD_PROJECT",
        "GOOGLE_APPLICATION_CREDENTIALS",
        "HTTPS_PROXY",
        "NO_PROXY",
    ],
    trust: &[".agents/**", ".agent/**", "_agents/**", "_agent/**"],
    modes: &[
        ModeSpec {
            mode: backend::Mode::Auto,
            wire: "auto",
            about: "Approves edits and safe commands; asks before irreversible actions",
        },
        ModeSpec {
            mode: backend::Mode::Edits,
            wire: "accept-edits",
            about: "File edits in the workspace run; other actions ask you",
        },
        ModeSpec {
            mode: backend::Mode::Plan,
            wire: "plan",
            about: "Explores and plans without changing files",
        },
        ModeSpec {
            mode: backend::Mode::Ask,
            wire: "default",
            about: "Asks before edits and commands, per your permission settings",
        },
    ],
    full: FullMode::CliFlag("--dangerously-skip-permissions"),
    host_tool: HostToolMatch::NamePrefix,
};

pub static PROVIDERS: [&Provider; 3] = [&CLAUDE, &CODEX, &ANTIGRAVITY];

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Catalog {
    /// Rises with every signing; an older catalog is refused.
    pub serial: u64,
    pub adapters: Vec<Entry>,
    /// The CLIs the host drives without an adapter, Claude's.
    #[serde(default)]
    pub cli: Vec<CliRule>,
}

/// A directly driven CLI's floor and its blocked versions.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct CliRule {
    pub name: String,
    #[serde(default)]
    pub min_cli: Option<Version>,
    #[serde(default)]
    pub blocked_cli: Vec<Version>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Entry {
    pub name: String,
    pub version: Version,
    pub published: NaiveDate,
    pub min_app: Version,
    #[serde(default)]
    pub max_app: Option<Version>,
    #[serde(default)]
    pub min_cli: Option<Version>,
    #[serde(default)]
    pub blocked_cli: Vec<Version>,
    /// By `target()`.
    pub artifacts: HashMap<String, Artifact>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Artifact {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

impl Catalog {
    /// `name`'s entries this app and platform can run, newest first.
    pub fn entries(&self, name: &str, app: &Version) -> Vec<&Entry> {
        self.entries_for(name, app, &target())
    }

    pub fn entries_for(&self, name: &str, app: &Version, target: &str) -> Vec<&Entry> {
        let mut entries: Vec<_> = (self.adapters.iter())
            .filter(|e| e.name == name && e.min_app <= *app)
            .filter(|e| e.max_app.as_ref().is_none_or(|max| app <= max))
            .filter(|e| e.artifacts.contains_key(target))
            .collect();
        entries.sort_by(|a, b| b.version.cmp(&a.version));
        entries
    }

    pub fn entry(&self, name: &str, version: &Version) -> Option<&Entry> {
        let mut all = self.adapters.iter();
        all.find(|e| e.name == name && e.version == *version)
    }

    /// What a check installs on its own for an installed adapter: the newest entry out of its
    /// cool-down, when it is newer than both kept versions, so a rollback is not undone.
    pub fn auto(
        &self,
        name: &str,
        app: &Version,
        kept: &Installed,
        today: NaiveDate,
    ) -> Option<&Entry> {
        kept.current.as_ref()?;
        let settled = (self.entries(name, app).into_iter())
            .find(|e| e.published + Days::new(COOL_DOWN) <= today)?;
        let newer = |v: &Option<Version>| v.as_ref().is_none_or(|v| settled.version > *v);
        (newer(&kept.current) && newer(&kept.previous)).then_some(settled)
    }
}

/// This build's version, which an entry's `min_app` and `max_app` bound.
pub fn app_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the crate's version is semver")
}

pub fn today() -> NaiveDate {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    DateTime::from_timestamp(secs.as_secs() as i64, 0)
        .unwrap_or_default()
        .date_naive()
}

/// The key of this machine's build in an entry's artifacts: `macos-aarch64`, `windows-x86_64`,
/// `linux-x86_64-gnu`.
pub fn target() -> String {
    let platform = update::platform();
    match cfg!(target_os = "linux") {
        true if cfg!(target_env = "musl") => format!("{platform}-musl"),
        true => format!("{platform}-gnu"),
        false => platform,
    }
}

/// The catalog at `url` once its signature by `key` holds and its serial is not below the last one
/// accepted, which it then replaces in `data`.
pub fn fetch(url: &str, key: &str, data: &Path) -> Result<Catalog> {
    if key.is_empty() {
        return Err(Error::Other(
            "This build has no adapters catalog key".into(),
        ));
    }
    let json = update::get(url)?;
    let signature = update::get(&format!("{url}.minisig"))?;
    update::verify(&json, &String::from_utf8_lossy(&signature), key)?;
    let catalog: Catalog = serde_json::from_slice(&json)?;
    if let Some(last) = stored(data).filter(|c| c.serial > catalog.serial) {
        return Err(Error::Other(format!(
            "The adapters catalog's serial {} is older than {}",
            catalog.serial, last.serial
        )));
    }
    let dir = data.join("adapters");
    fs::create_dir_all(&dir)?;
    crate::store::atomic(&dir.join("catalog.json"), &json)?;
    Ok(catalog)
}

/// The last catalog `fetch` accepted.
pub fn stored(data: &Path) -> Option<Catalog> {
    let json = fs::read(data.join("adapters/catalog.json")).ok()?;
    serde_json::from_slice(&json).ok()
}

/// The version in use and the one kept for rollback.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Installed {
    pub current: Option<Version>,
    pub previous: Option<Version>,
}

fn folder(data: &Path, name: &str) -> PathBuf {
    data.join("adapters").join(name)
}

pub fn installed(data: &Path, name: &str) -> Installed {
    let json = fs::read(folder(data, name).join("installed.json"));
    json.ok()
        .and_then(|j| serde_json::from_slice(&j).ok())
        .unwrap_or_default()
}

/// The adapter's executable in its version's folder.
pub fn exe(data: &Path, name: &str, version: &Version) -> PathBuf {
    let dir = folder(data, name).join(version.to_string());
    dir.join(format!("{name}{EXE_SUFFIX}"))
}

/// Installs `entry` as the current version, the one before kept, older ones removed. The archive is
/// checked against the entry's size and sha256 before it is unpacked, and the folder goes in by a
/// rename; a failure leaves nothing.
pub fn install(
    data: &Path,
    entry: &Entry,
    cancel: &Cancel,
    progress: &dyn Fn(Progress),
) -> Result<Installed> {
    install_with(data, entry, cancel, progress, || {})
}

fn install_with(
    data: &Path,
    entry: &Entry,
    cancel: &Cancel,
    progress: &dyn Fn(Progress),
    on_lock: impl FnOnce(),
) -> Result<Installed> {
    let name = &entry.name;
    if !PROVIDERS.iter().any(|p| p.adapter() == Some(name.as_str())) {
        return Err(Error::Other(format!("{name} is not an agent adapter")));
    }
    let artifact = entry.artifacts.get(&target()).ok_or_else(|| {
        Error::Other(format!(
            "{name} {} has no build for {}",
            entry.version,
            target()
        ))
    })?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let dir = folder(data, name);
    let to = dir.join(entry.version.to_string());
    let downloaded = if to.is_dir() {
        None
    } else {
        let mut file = tempfile::tempfile()?;
        download(artifact, &mut file, cancel, progress)?;
        file.rewind()?;
        Some(file)
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let _lock = lock(data, name)?;
    on_lock();
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    fs::create_dir_all(&dir)?;
    if !to.is_dir() {
        let file = match downloaded {
            Some(file) => file,
            None => {
                let mut file = tempfile::tempfile()?;
                download(artifact, &mut file, cancel, progress)?;
                file.rewind()?;
                file
            }
        };
        let unpacked = tempfile::Builder::new()
            .prefix(".install")
            .tempdir_in(&dir)?;
        unpack(file, unpacked.path(), cancel)?;
        let exe = format!("{name}{EXE_SUFFIX}");
        if !unpacked.path().join(&exe).is_file() {
            return Err(Error::Other(format!("The archive has no {exe}")));
        }
        fs::rename(unpacked.path(), &to)?;
    }
    let mut kept = installed(data, name);
    if kept.current.as_ref() != Some(&entry.version) {
        kept.previous = kept.current.replace(entry.version.clone());
    }
    save(&dir, &kept)?;
    prune(&dir, &kept);
    Ok(kept)
}

/// Makes the kept version current again, and the current one the kept.
pub fn rollback(data: &Path, name: &str) -> Result<Installed> {
    rollback_with(data, name, || {})
}

fn rollback_with(data: &Path, name: &str, on_lock: impl FnOnce()) -> Result<Installed> {
    let _lock = lock(data, name)?;
    on_lock();
    let mut kept = installed(data, name);
    let Some(previous) = kept.previous.take() else {
        return Err(Error::Other(format!(
            "{name} has no version to roll back to"
        )));
    };
    kept.previous = kept.current.replace(previous);
    save(&folder(data, name), &kept)?;
    Ok(kept)
}

fn lock(data: &Path, name: &str) -> Result<File> {
    // Sibling of `adapters/<name>/` so `prune` and version listings never see it.
    crate::store::file_lock(&data.join("adapters").join(format!(".{name}.lock")))
}

fn save(dir: &Path, kept: &Installed) -> Result<()> {
    crate::store::atomic(&dir.join("installed.json"), &serde_json::to_vec(kept)?)
}

/// Removes all but the kept versions, a quit's leftovers too; on Windows a version a session still
/// runs stays until the next install.
fn prune(dir: &Path, kept: &Installed) {
    let keep: Vec<_> = [&kept.current, &kept.previous]
        .into_iter()
        .flatten()
        .map(|v| v.to_string())
        .collect();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name != "installed.json" && !keep.contains(&name) {
            let _ = fs::remove_dir_all(e.path()).or_else(|_| fs::remove_file(e.path()));
        }
    }
}

fn download(
    artifact: &Artifact,
    file: &mut File,
    cancel: &Cancel,
    progress: &dyn Fn(Progress),
) -> Result<()> {
    let url = &artifact.url;
    let (mut hash, mut received) = (Sha256::new(), 0u64);
    let wrong = |what: &str| Err(Error::Other(format!("{url}: wrong {what}")));
    update::stream(
        url,
        || cancel.load(Ordering::Relaxed),
        |chunk| {
            received += chunk.len() as u64;
            if received > artifact.size {
                return wrong("size");
            }
            hash.update(chunk);
            file.write_all(chunk)?;
            progress(Progress::Received(received, Some(artifact.size)));
            Ok(())
        },
    )?;
    progress(Progress::Verifying);
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    if received != artifact.size {
        return wrong("size");
    }
    if hash.finalize_hex() != artifact.sha256.to_ascii_lowercase() {
        return wrong("sha256");
    }
    Ok(())
}

/// Unpacks a `.tar.gz` into `to`, refusing any entry that is not a plain file or folder inside it,
/// and any provider's CLI, which Detached never ships.
fn unpack(file: File, to: &Path, cancel: &Cancel) -> Result<()> {
    let run = || -> Result<()> {
        let reader = update::CancelReader::new(file, cancel);
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(reader));
        for entry in archive.entries()? {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let mut entry = entry?;
            let path = entry.path()?.into_owned();
            let kind = entry.header().entry_type();
            let inside =
                (path.components()).all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
            if !inside || !(kind.is_file() || kind.is_dir()) {
                return Err(Error::Other(format!(
                    "The archive's {} leaves its folder",
                    path.display()
                )));
            }
            let file = path.file_name().unwrap_or_default();
            if kind.is_file() && PROVIDERS.iter().any(|p| *file == *cli_file(p)) {
                return Err(Error::Other(format!(
                    "The archive ships {}",
                    path.display()
                )));
            }
            entry.unpack_in(to)?;
        }
        Ok(())
    };
    match run() {
        Err(_) if cancel.load(Ordering::Relaxed) => Err(Error::Cancelled),
        other => other,
    }
}

fn cli_file(p: &Provider) -> String {
    format!("{}{EXE_SUFFIX}", p.cli)
}

/// What the user's CLI's version allows.
#[derive(Clone, Debug, PartialEq)]
pub enum Cli {
    Ok,
    /// Below this version: the provider's floor or the entry's `min_cli`.
    Old(Version),
    /// In the entry's `blocked_cli`: a chat warns, an isolated participant refuses.
    Blocked,
}

/// Checks the CLI's `version` against `entry`, the catalog's entry of the adapter in use.
pub fn check_cli(provider: &Provider, entry: Option<&Entry>, version: &Version) -> Cli {
    let blocked = entry.map_or(&[][..], |e| &e.blocked_cli);
    check(
        provider,
        entry.and_then(|e| e.min_cli.as_ref()),
        blocked,
        version,
    )
}

/// Checks a CLI the host drives itself against the catalog's `cli` list.
pub fn check_own_cli(provider: &Provider, catalog: Option<&Catalog>, version: &Version) -> Cli {
    let rule = catalog.and_then(|c| c.cli.iter().find(|r| r.name == provider.cli));
    let blocked = rule.map_or(&[][..], |r| &r.blocked_cli);
    check(
        provider,
        rule.and_then(|r| r.min_cli.as_ref()),
        blocked,
        version,
    )
}

fn check(provider: &Provider, raised: Option<&Version>, blocked: &[Version], v: &Version) -> Cli {
    let need = raised.filter(|r| **r > provider.min_cli);
    let need = need.unwrap_or(&provider.min_cli).clone();
    if *v < need {
        Cli::Old(need)
    } else if blocked.contains(v) {
        Cli::Blocked
    } else {
        Cli::Ok
    }
}

/// The configured CLI, the first in an absolute PATH directory, or the installer's default.
pub fn find_cli(provider: &Provider, setting: Option<&str>, env: &Env) -> Option<PathBuf> {
    if let Some(path) = setting.filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(path)).filter(|p| p.is_file());
    }
    let home = env.vars.iter().find(|(k, _)| k == "HOME");
    let home = home.map(|(_, v)| PathBuf::from(v)).or_else(os::home_dir);
    which(provider.cli, &env.path).or_else(|| {
        let local = home?.join(".local/bin").join(cli_file(provider));
        local.is_file().then_some(local)
    })
}

pub fn resume_arg(provider: &Provider) -> Option<&'static str> {
    match provider.id {
        "claude" | "antigravity" => Some("--resume"),
        "codex" => Some("resume"),
        _ => None,
    }
}

pub fn resume_command(core: &AppState, provider: &Provider, id: &str) -> Result<CommandBuilder> {
    let arg = resume_arg(provider)
        .ok_or_else(|| Error::Other(format!("{} cannot resume in a terminal.", provider.name)))?;
    if id.is_empty() || id.starts_with('-') {
        return Err(Error::Other("Invalid conversation id.".into()));
    }
    let config: Config = core.get_settings().block(BLOCK).unwrap_or_default();
    let env = core.env();
    let setting = config.cli.get(provider.id).map(String::as_str);
    let cli = find_cli(provider, setting, &env).ok_or_else(|| {
        Error::Other(format!(
            "{} has no CLI: see the Agents page.",
            provider.name
        ))
    })?;
    let mut command = CommandBuilder::new(cli);
    command.args([arg, id]);
    for (key, value) in proc::env(provider.env, proc::parent(&env)) {
        command.env(key, value);
    }
    Ok(command)
}

/// How long `--version` may take when the caller names no deadline.
const CLI_PROBE: Duration = Duration::from_secs(10);

/// The version `exe --version` prints.
pub fn cli_version(provider: &Provider, exe: &Path, env: &Env) -> Result<Version> {
    cli_version_until(provider, exe, env, None)
}

pub fn cli_version_until(
    provider: &Provider,
    exe: &Path,
    env: &Env,
    deadline: Option<Instant>,
) -> Result<Version> {
    let mut cmd = cli_command(provider, exe, env, &["--version"]);
    let left = deadline.map_or(CLI_PROBE, |d| d.saturating_duration_since(Instant::now()));
    let out = cli_probe(&mut cmd, left)
        .map_err(|e| Error::Other(format!("{} --version failed: {e}", provider.name)))?;
    parse_version(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| Error::Other(format!("{} printed no version", exe.display())))
}

fn cli_command(provider: &Provider, exe: &Path, env: &Env, args: &[&str]) -> Command {
    let mut cmd = Command::new(exe);
    crate::os::group(&mut cmd)
        .args(args)
        .env_clear()
        .envs(crate::proc::env(provider.env, crate::proc::parent(env)))
        .stdin(Stdio::null());
    cmd
}

fn parse_version(text: &str) -> Option<Version> {
    text.split_whitespace().find_map(|w| Version::parse(w).ok())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginStatus {
    LoggedIn,
    LoggedOut,
    Unknown,
}

pub fn login_status(provider: &Provider, cli: &Path, env: &Env) -> LoginStatus {
    login_probe(provider, cli, env).0
}

pub fn login_probe(
    provider: &Provider,
    cli: &Path,
    env: &Env,
) -> (LoginStatus, Vec<backend::Limit>) {
    let args: &[&str] = match provider.id {
        "claude" => &["auth", "status", "--json"],
        "codex" => &["login", "status"],
        "antigravity" => &["usage", "--json"],
        _ => return (LoginStatus::Unknown, vec![]),
    };
    match cli_probe(
        &mut cli_command(provider, cli, env, args),
        Duration::from_secs(5),
    ) {
        Ok(out) => {
            let status = parse_login_status(provider, out.status.code(), &out.stdout, &out.stderr);
            let limits = if provider.id == ANTIGRAVITY.id && out.status.success() {
                parse_antigravity_limits(&out.stdout, crate::os::now_ms()).unwrap_or_default()
            } else {
                vec![]
            };
            (status, limits)
        }
        Err(_) => (LoginStatus::Unknown, vec![]),
    }
}

pub fn antigravity_usage(
    cli: &Path,
    vars: &[(String, std::ffi::OsString)],
    wait: Duration,
) -> Result<Vec<backend::Limit>> {
    let mut cmd = Command::new(cli);
    crate::os::group(&mut cmd)
        .args(["usage", "--json"])
        .env_clear()
        .envs(vars.iter().map(|(k, v)| (k.as_str(), v.as_os_str())))
        .stdin(Stdio::null());
    let out = cli_probe(&mut cmd, wait)?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        let msg = msg.trim();
        return Err(Error::Other(if msg.is_empty() {
            "Antigravity usage exited with an error.".into()
        } else {
            msg.into()
        }));
    }
    parse_antigravity_limits(&out.stdout, crate::os::now_ms())
        .ok_or_else(|| Error::Other("Antigravity usage returned unreadable JSON.".into()))
}

pub fn parse_antigravity_limits(bytes: &[u8], read_at: u64) -> Option<Vec<backend::Limit>> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if v["status"]
        .as_str()
        .is_some_and(|s| !s.eq_ignore_ascii_case("SUCCESS"))
    {
        return None;
    }
    let root = v
        .get("command")
        .and_then(|c| c.get("data"))
        .or_else(|| v.get("data"))
        .unwrap_or(&v);
    let mut out: Vec<backend::Limit> = vec![];
    let push =
        |out: &mut Vec<backend::Limit>, name: String, used: f64, source: &serde_json::Value| {
            let name = name.trim();
            if !name.is_empty() && !out.iter().any(|l| l.name == name) {
                out.push(backend::Limit {
                    name: name.into(),
                    used,
                    resets: agy_reset(source, read_at),
                    read_at,
                });
            }
        };
    if let Some(groups) = root["groups"].as_array() {
        let mut used_primary = false;
        for group in groups {
            let Some(buckets) = group["buckets"].as_array() else {
                continue;
            };
            let group_name =
                agy_str(group, &["displayName", "name", "label", "id"]).unwrap_or_default();
            let primary = !used_primary
                && (groups.len() == 1
                    || group_name.eq_ignore_ascii_case("gemini")
                    || group_name.eq_ignore_ascii_case("gemini models"));
            let before = out.len();
            for bucket in buckets {
                let Some(used) = agy_used(bucket) else {
                    continue;
                };
                let cadence = agy_cadence(bucket);
                let bucket_label = agy_str(bucket, &["displayName", "label", "bucketId", "id"]);
                let mut name = if primary && matches!(cadence.as_deref(), Some("5h" | "Week")) {
                    cadence.unwrap_or_default()
                } else if !group_name.is_empty() {
                    match cadence.as_deref() {
                        None | Some("Week") => group_name.clone(),
                        Some(w) => format!("{group_name} {w}"),
                    }
                } else {
                    cadence
                        .or_else(|| bucket_label.clone())
                        .unwrap_or_else(|| "Limit".into())
                };
                if out.iter().any(|l| l.name == name)
                    && let Some(suffix) = bucket_label.as_deref()
                    && !suffix.eq_ignore_ascii_case(&name)
                {
                    name = format!("{name} {suffix}");
                }
                push(&mut out, name, used, bucket);
            }
            if primary && out.len() > before {
                used_primary = true;
            }
        }
    }
    if out.is_empty()
        && let Some(buckets) = root["buckets"].as_array()
    {
        for bucket in buckets {
            let Some(used) = agy_used(bucket) else {
                continue;
            };
            let id = agy_str(bucket, &["bucketId", "id"]).unwrap_or_default();
            let cadence = agy_cadence(bucket);
            let label = agy_str(bucket, &["displayName", "label"]);
            let name = if id.is_empty() || id.to_ascii_lowercase().starts_with("gemini") {
                cadence.or(label).unwrap_or(id)
            } else {
                label.or(cadence).unwrap_or(id)
            };
            push(&mut out, name, used, bucket);
        }
    }
    if out.is_empty() {
        let models = root["models"]
            .as_array()
            .or_else(|| root["clientModelConfigs"].as_array())
            .or_else(|| root["cascadeModelConfigData"]["clientModelConfigs"].as_array());
        for model in models.into_iter().flatten() {
            let quota = model
                .get("quotaInfo")
                .or_else(|| model.get("quota_info"))
                .unwrap_or(model);
            let Some(used) = agy_used(quota) else {
                continue;
            };
            let name = agy_str(model, &["displayName", "label", "name", "modelId", "id"])
                .or_else(|| agy_str(&model["modelOrAlias"], &["model"]))
                .unwrap_or_default();
            push(&mut out, name, used, quota);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn agy_str(v: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| v.get(*k)?.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn agy_f64(v: &serde_json::Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| v.get(*k)?.as_f64())
}

fn agy_used(v: &serde_json::Value) -> Option<f64> {
    if let Some(f) = agy_f64(v, &["remainingFraction", "remaining_fraction"]) {
        return Some((1.0 - f.clamp(0.0, 1.0)) * 100.0);
    }
    if let Some(p) = agy_f64(v, &["remainingPercentage", "remaining_percentage"]) {
        return Some(100.0 - p.clamp(0.0, 100.0));
    }
    if let Some(f) = agy_f64(v, &["usedFraction", "used_fraction"]) {
        return Some(f.clamp(0.0, 1.0) * 100.0);
    }
    agy_f64(v, &["usedPercentage", "used_percentage", "utilization"]).map(|p| p.clamp(0.0, 100.0))
}

fn agy_cadence(v: &serde_json::Value) -> Option<String> {
    for k in ["window", "bucketId", "id", "displayName", "label"] {
        let Some(raw) = v.get(k).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let lower = raw.trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "5h" | "five_hour" | "5-hour")
            || lower.ends_with("-5h")
            || lower.ends_with("_5h")
        {
            return Some("5h".into());
        }
        if matches!(lower.as_str(), "weekly" | "week" | "7d" | "seven_day")
            || lower.ends_with("-weekly")
            || lower.ends_with("_weekly")
        {
            return Some("Week".into());
        }
    }
    agy_str(v, &["window"])
}

fn agy_reset(v: &serde_json::Value, read_at: u64) -> Option<u64> {
    for k in ["resetTime", "reset_time", "resetsAt", "resets_at"] {
        if let Some(s) = v.get(k).and_then(serde_json::Value::as_str)
            && let Ok(dt) = s.parse::<DateTime<chrono::Utc>>()
        {
            let ms = dt.timestamp_millis();
            return (ms > 0).then_some(ms as u64);
        }
        if let Some(n) = v.get(k).and_then(serde_json::Value::as_u64)
            && n > 0
        {
            return Some(if n > 10_000_000_000 {
                n
            } else {
                n.saturating_mul(1000)
            });
        }
    }
    agy_f64(v, &["resetsInSeconds", "resets_in_seconds"])
        .filter(|&s| s.is_finite() && s > 0.0)
        .map(|s| read_at.saturating_add((s * 1000.0) as u64))
}

fn parse_login_status(
    provider: &Provider,
    code: Option<i32>,
    stdout: &[u8],
    stderr: &[u8],
) -> LoginStatus {
    use LoginStatus::{LoggedIn, LoggedOut, Unknown};

    let says = |text: &str| {
        [stdout, stderr]
            .iter()
            .any(|bytes| String::from_utf8_lossy(bytes).contains(text))
    };
    match (provider.id, code) {
        ("claude", Some(_)) => match serde_json::from_slice::<serde_json::Value>(stdout)
            .ok()
            .and_then(|value| value["loggedIn"].as_bool())
        {
            Some(true) => LoggedIn,
            Some(false) => LoggedOut,
            None => Unknown,
        },
        ("codex" | "antigravity", Some(0)) => LoggedIn,
        ("codex", _) if says("Not logged in") => LoggedOut,
        ("antigravity", _) if says("Please sign in") => LoggedOut,
        _ => Unknown,
    }
}

/// The login as a line to type into the terminal's shell, with the CLI found in place of its name.
pub fn login(provider: &Provider, cli: &Path) -> String {
    let quote = |s: &str| match cfg!(windows) {
        true => format!("'{}'", s.replace('\'', "''")),
        false => format!("'{}'", s.replace('\'', r"'\''")),
    };
    let mut line = quote(&cli.to_string_lossy());
    if cfg!(windows) {
        line.insert_str(0, "& ");
    }
    for arg in &provider.login[1..] {
        line.push(' ');
        line.push_str(arg);
    }
    line
}

/// The provider's installer as a line for this OS's shell.
pub fn installer(provider: &Provider) -> Option<&'static str> {
    provider.installer.map(|i| i[usize::from(cfg!(windows))])
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::testutil::{self, Fixture};
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_hung_cli_version_fails_at_its_deadline_naming_the_cli() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("hung");
        fs::write(&exe, "#!/bin/sh\nexec /bin/sleep 60\n").unwrap();
        fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let until = Instant::now() + crate::testutil::scaled(Duration::from_millis(300));
        let e = cli_version_until(&CLAUDE, &exe, &Env::default(), Some(until)).unwrap_err();
        assert!(e.to_string().contains("Claude"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_timed_out_probe_kills_a_descendant_holding_its_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("child");
        let mut cmd = Command::new("sh");
        crate::os::group(&mut cmd)
            .args(["-c", "sleep 60 & echo $! > \"$1\"", "probe"])
            .arg(&file);
        assert!(cli_probe(&mut cmd, crate::testutil::scaled(Duration::from_secs(2))).is_err());
        let pid = fs::read_to_string(file).unwrap();
        let until = Instant::now() + crate::testutil::scaled(Duration::from_secs(10));
        loop {
            let out = Command::new("ps")
                .args(["-o", "stat=", "-p", pid.trim()])
                .output()
                .unwrap();
            let state = String::from_utf8_lossy(&out.stdout);
            if state.trim().is_empty() || state.trim_start().starts_with('Z') {
                break;
            }
            assert!(
                Instant::now() < until,
                "probe descendant is still running: {state}"
            );
        }
    }

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn data() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn fetched(f: &Fixture, data: &Path) -> Result<Catalog> {
        fetch(&f.url(), &f.key, data)
    }

    fn left(data: &Path, name: &str) -> Vec<String> {
        let dir = fs::read_dir(folder(data, name)).into_iter().flatten();
        let mut names: Vec<_> = (dir.flatten())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn version_checks_use_the_provider_environment() {
        const CHILD: &str = "DETACHED_TEST_VERSION_ENV";
        let path = "adapters::tests::version_checks_use_the_provider_environment";
        if std::env::var_os(CHILD).is_none() {
            let out = Command::new(std::env::current_exe().unwrap())
                .args([path, "--exact", "--nocapture"])
                .env(CHILD, "1")
                .env("GITHUB_TOKEN", "inherited-test-value")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
            return;
        }

        let cli = crate::testutil::claude::fake();
        let dir = data();
        let log = dir.path().join("fake-version-env");
        fs::write(&log, "").unwrap();
        fs::write(dir.path().join("fake-version"), "2.1.401").unwrap();
        let env = Env {
            path: dir.path().display().to_string(),
            vars: vec![
                ("CLAUDE_CONFIG_DIR".into(), dir.path().display().to_string()),
                ("CODEX_HOME".into(), dir.path().display().to_string()),
            ],
            ..Env::default()
        };
        let until = Instant::now() + Duration::from_secs(10);
        assert_eq!(
            cli_version_until(&CLAUDE, &cli, &env, Some(until)).unwrap(),
            v("2.1.401")
        );
        let names = fs::read_to_string(log).unwrap();
        assert!(names.lines().any(|name| name == "PATH"));
        assert!(names.lines().any(|name| name == "CLAUDE_CONFIG_DIR"));
        assert!(
            !names
                .lines()
                .any(|name| matches!(name, "GITHUB_TOKEN" | "CODEX_HOME"))
        );
    }

    fn put(data: &Path, entry: &Entry) -> Result<Installed> {
        install(data, entry, &Cancel::default(), &|_| {})
    }

    #[test]
    fn a_signed_catalog_lists_this_platforms_newest_entry_first() {
        let f = Fixture::new();
        let adapter = CODEX.adapter().unwrap();
        f.publish(1, &[f.entry(adapter, "0.1.0"), f.entry(adapter, "0.2.0")]);
        let d = data();
        let catalog = fetched(&f, d.path()).unwrap();
        let entries = catalog.entries(adapter, &app_version());
        let versions: Vec<_> = entries.iter().map(|e| e.version.to_string()).collect();
        assert_eq!(versions, ["0.2.0", "0.1.0"]);
        assert_eq!(stored(d.path()).unwrap().serial, 1);
    }

    #[test]
    fn the_committed_catalog_parses() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../adapters/adapters.json");
        serde_json::from_slice::<Catalog>(&fs::read(path).unwrap()).unwrap();
    }

    #[test]
    fn a_bad_signature_or_an_older_serial_is_refused_and_the_stored_catalog_stays() {
        let f = Fixture::new();
        let d = data();
        f.publish(5, &[]);
        fetched(&f, d.path()).unwrap();
        let stored_json = fs::read(d.path().join("adapters/catalog.json")).unwrap();
        f.publish(4, &[f.entry(CODEX.adapter().unwrap(), "0.1.0")]);
        let err = fetched(&f, d.path()).unwrap_err().to_string();
        assert!(err.contains("older than 5"), "{err}");
        f.publish_signed_by(&testutil::other_signer(), 6, &[]);
        let err = fetched(&f, d.path()).unwrap_err().to_string();
        assert!(err.starts_with("signature: "), "{err}");
        assert!(fetch(&f.url(), "", d.path()).is_err());
        let after = fs::read(d.path().join("adapters/catalog.json")).unwrap();
        assert_eq!(after, stored_json);
        f.publish(5, &[]);
        fetched(&f, d.path()).unwrap();
    }

    #[test]
    fn a_wrong_size_or_sha256_is_refused_and_leaves_nothing() {
        let f = Fixture::new();
        let d = data();
        let adapter = CODEX.adapter().unwrap();
        let good = f.entry(adapter, "0.1.0");
        let mut entry = good.clone();
        let a = entry.artifacts.get_mut(&target()).unwrap();
        a.size -= 1;
        let err = put(d.path(), &entry).unwrap_err().to_string();
        assert!(err.ends_with("wrong size"), "{err}");
        entry.artifacts.get_mut(&target()).unwrap().size += 2;
        assert!(
            put(d.path(), &entry)
                .unwrap_err()
                .to_string()
                .ends_with("wrong size")
        );
        entry = good.clone();
        entry.artifacts.get_mut(&target()).unwrap().sha256 = "0".repeat(64);
        let err = put(d.path(), &entry).unwrap_err().to_string();
        assert!(err.ends_with("wrong sha256"), "{err}");
        assert!(left(d.path(), adapter).is_empty());
        assert_eq!(installed(d.path(), adapter), Installed::default());
        put(d.path(), &good).unwrap();
    }

    #[test]
    fn an_entry_leaving_its_folder_is_refused_and_leaves_nothing() {
        let f = Fixture::new();
        let d = data();
        let adapter = CODEX.adapter().unwrap();
        let evil = [
            testutil::Member::file("../escaped", b"x"),
            testutil::Member::file("/detached-escaped", b"x"),
            testutil::Member::link("licenses", "/etc"),
        ];
        for member in evil {
            let entry = f.entry_with(adapter, "0.1.0", &[member]);
            let err = put(d.path(), &entry).unwrap_err().to_string();
            assert!(err.ends_with("leaves its folder"), "{err}");
            assert!(left(d.path(), adapter).is_empty());
        }
    }

    #[test]
    fn no_claude_cli_is_downloaded_or_shipped() {
        let f = Fixture::new();
        let d = data();
        let adapter = CODEX.adapter().unwrap();
        let cli = cli_file(&CLAUDE);
        let entry = f.entry_with(
            adapter,
            "0.1.0",
            &[testutil::Member::file(&format!("bin/{cli}"), b"cli")],
        );
        let err = put(d.path(), &entry).unwrap_err().to_string();
        assert!(err.contains("ships bin/"), "{err}");
        let entry = f.entry("claude", "2.1.400");
        assert!(
            put(d.path(), &entry)
                .unwrap_err()
                .to_string()
                .contains("not an agent adapter")
        );
        assert!(!d.path().join("adapters/claude").exists());
        assert!(left(d.path(), adapter).is_empty());
    }

    #[test]
    fn a_version_inside_its_cool_down_does_not_auto_install() {
        let f = Fixture::new();
        let adapter = CODEX.adapter().unwrap();
        let mut new = f.entry(adapter, "0.2.0");
        new.published = day("2026-11-14");
        let catalog = Catalog {
            cli: vec![],
            serial: 1,
            adapters: vec![f.entry(adapter, "0.1.0"), new],
        };
        let kept = Installed {
            current: Some(v("0.0.9")),
            previous: None,
        };
        let pick = |today| catalog.auto(adapter, &app_version(), &kept, day(today));
        assert_eq!(pick("2026-11-16").unwrap().version, v("0.1.0"));
        assert_eq!(pick("2026-11-17").unwrap().version, v("0.2.0"));
        let none = Installed::default();
        assert!(
            catalog
                .auto(adapter, &app_version(), &none, day("2026-12-01"))
                .is_none()
        );
    }

    #[test]
    fn an_entry_outside_min_app_and_max_app_is_ignored() {
        let f = Fixture::new();
        let adapter = CODEX.adapter().unwrap();
        let app = v("0.5.0");
        let with = |version: &str, min: &str, max: Option<&str>| {
            let mut e = f.entry(adapter, version);
            (e.min_app, e.max_app) = (v(min), max.map(v));
            e
        };
        let catalog = Catalog {
            cli: vec![],
            serial: 1,
            adapters: vec![
                with("0.4.0", "0.6.0", None),
                with("0.3.0", "0.1.0", Some("0.4.9")),
                with("0.2.0", "0.5.0", Some("0.5.0")),
                f.entry("other-acp", "9.0.0"),
            ],
        };
        let found: Vec<_> = (catalog.entries(adapter, &app).iter())
            .map(|e| e.version.to_string())
            .collect();
        assert_eq!(found, ["0.2.0"]);
        let mut other = f.entry(adapter, "0.9.0");
        other.artifacts =
            HashMap::from([("plan9-mips".into(), other.artifacts[&target()].clone())]);
        let catalog = Catalog {
            cli: vec![],
            serial: 1,
            adapters: vec![other],
        };
        assert!(catalog.entries(adapter, &app).is_empty());
    }

    #[test]
    fn two_versions_sit_side_by_side_and_rollback_points_at_the_kept_one() {
        let f = Fixture::new();
        let d = data();
        let name = CODEX.adapter().unwrap();
        let [one, two, three] = ["0.1.0", "0.2.0", "0.3.0"].map(|x| f.entry(name, x));
        let seen = RefCell::new(vec![]);
        install(d.path(), &one, &Cancel::default(), &|p| {
            seen.borrow_mut().push(p)
        })
        .unwrap();
        assert_eq!(seen.borrow().last(), Some(&Progress::Verifying));
        put(d.path(), &two).unwrap();
        assert_eq!(left(d.path(), name), ["0.1.0", "0.2.0", "installed.json"]);
        assert!(exe(d.path(), name, &v("0.1.0")).is_file());
        let kept = rollback(d.path(), name).unwrap();
        assert_eq!(kept.current, Some(v("0.1.0")));
        assert_eq!(kept.previous, Some(v("0.2.0")));
        assert_eq!(installed(d.path(), name), kept);
        assert!(exe(d.path(), name, kept.current.as_ref().unwrap()).is_file());
        let catalog = Catalog {
            cli: vec![],
            serial: 1,
            adapters: vec![one.clone(), two.clone()],
        };
        let late = day("2030-01-01");
        assert!(catalog.auto(name, &app_version(), &kept, late).is_none());
        put(d.path(), &three).unwrap();
        assert_eq!(left(d.path(), name), ["0.1.0", "0.3.0", "installed.json"]);
        assert!(rollback(d.path(), name).is_ok());
        assert!(rollback(d.path(), "other-acp").is_err());
    }

    #[test]
    fn a_cancelled_install_leaves_nothing() {
        let f = Fixture::new();
        let d = data();
        let adapter = CODEX.adapter().unwrap();
        let cancel = Cancel::new(true.into());
        let entry = f.entry(adapter, "0.1.0");
        let done = install(d.path(), &entry, &cancel, &|_| {});
        assert!(matches!(done, Err(Error::Cancelled)));
        assert!(left(d.path(), adapter).is_empty());
    }

    #[test]
    fn qa20_cancelling_at_verification_keeps_the_installed_adapter() {
        let f = Fixture::new();
        let d = data();
        let name = CODEX.adapter().unwrap();
        let current = f.entry(name, "0.1.0");
        let update = f.entry(name, "0.2.0");
        let kept = put(d.path(), &current).unwrap();
        let cancel = Cancel::default();
        let result = install(d.path(), &update, &cancel, &|progress| {
            if matches!(progress, Progress::Verifying) {
                cancel.store(true, Ordering::SeqCst);
            }
        });
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        assert_eq!(installed(d.path(), name), kept);
        assert!(!exe(d.path(), name, &v("0.2.0")).exists());
        assert_eq!(left(d.path(), name), ["0.1.0", "installed.json"]);
    }

    #[test]
    fn cancelling_a_slow_adapter_download_and_unpack_cleans_up_staging() {
        let f = Fixture::new();
        let d = data();
        let name = CODEX.adapter().unwrap();
        let entry = f.entry(name, "0.1.0");
        let (started, release) = f
            .server
            .hold_path_notified(&format!("/{name}-0.1.0.tar.gz"));
        let cancel = Cancel::default();
        let root = d.path().to_path_buf();
        let flag = cancel.clone();
        let handle = std::thread::spawn(move || install(&root, &entry, &flag, &|_| {}));
        started.recv().unwrap();
        cancel.store(true, Ordering::SeqCst);
        let result = handle.join().unwrap();
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        drop(release);
        assert!(left(d.path(), name).is_empty());

        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&testutil::archive(&[testutil::Member::file(
            &format!("{name}{EXE_SUFFIX}"),
            b"#!/bin/sh\n",
        )]))
        .unwrap();
        file.rewind().unwrap();
        let out = tempfile::tempdir().unwrap();
        let cancelled = Cancel::new(true.into());
        let err = unpack(file, out.path(), &cancelled).unwrap_err();
        assert!(matches!(err, Error::Cancelled), "{err}");
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_min_cli_check_refuses_a_cli_below_the_entry_or_the_floor_and_a_blocked_one() {
        let f = Fixture::new();
        let mut entry = f.entry(CODEX.adapter().unwrap(), "0.1.0");
        let check = |e: Option<&Entry>, cli| check_cli(&CODEX, e, &v(cli));
        assert_eq!(check(None, "0.165.9"), Cli::Old(v("0.166.0")));
        assert_eq!(check(None, "0.166.0"), Cli::Ok);
        entry.min_cli = Some(v("0.150.0"));
        assert_eq!(check(Some(&entry), "0.165.9"), Cli::Old(v("0.166.0")));
        entry.min_cli = Some(v("0.170.0"));
        assert_eq!(check(Some(&entry), "0.169.9"), Cli::Old(v("0.170.0")));
        entry.blocked_cli = vec![v("0.170.1")];
        assert_eq!(check(Some(&entry), "0.170.1"), Cli::Blocked);
        assert_eq!(check(Some(&entry), "0.170.2"), Cli::Ok);
    }

    #[test]
    fn a_cli_version_is_the_first_word_that_parses() {
        assert_eq!(
            parse_version("2.1.322 (Claude Agent)\n"),
            Some(v("2.1.322"))
        );
        assert_eq!(parse_version("codex-cli 0.166.0"), Some(v("0.166.0")));
        assert_eq!(parse_version("command not found"), None);
    }

    #[test]
    fn login_status_uses_claudes_json_and_codexs_exit_code_and_output() {
        use LoginStatus::{LoggedIn, LoggedOut, Unknown};

        assert_eq!(
            parse_login_status(&CLAUDE, Some(0), br#"{"loggedIn":true}"#, b""),
            LoggedIn
        );
        assert_eq!(
            parse_login_status(&CLAUDE, Some(1), br#"{"loggedIn":false}"#, b""),
            LoggedOut
        );
        for stdout in ["invalid JSON", "{}", r#"{"loggedIn":"false"}"#] {
            assert_eq!(
                parse_login_status(&CLAUDE, Some(0), stdout.as_bytes(), b""),
                Unknown
            );
        }
        assert_eq!(parse_login_status(&CODEX, Some(0), b"", b""), LoggedIn);
        assert_eq!(
            parse_login_status(&CODEX, Some(1), b"", b"Not logged in\n"),
            LoggedOut
        );
        assert_eq!(
            parse_login_status(&CODEX, Some(1), b"Not logged in\n", b""),
            LoggedOut
        );
        assert_eq!(
            parse_login_status(&CODEX, Some(1), b"", b"Error loading configuration"),
            Unknown
        );
        assert_eq!(
            parse_login_status(&ANTIGRAVITY, Some(0), br#"{"status":"SUCCESS"}"#, b""),
            LoggedIn
        );
        let out = b"Error: Please sign in to view account usage.\n";
        assert_eq!(
            parse_login_status(&ANTIGRAVITY, Some(1), b"", out),
            LoggedOut
        );
        assert_eq!(
            parse_login_status(&ANTIGRAVITY, Some(1), b"", b"timeout"),
            Unknown
        );
        assert_eq!(parse_login_status(&CODEX, None, b"", b""), Unknown);
    }

    #[test]
    fn the_login_runs_the_found_cli_with_the_manifests_arguments() {
        let line = login(&CLAUDE, Path::new("/a b/it's/claude"));
        match cfg!(windows) {
            true => assert_eq!(line, "& '/a b/it''s/claude' /login"),
            false => assert_eq!(line, r"'/a b/it'\''s/claude' /login"),
        }
        assert!(login(&CODEX, Path::new("codex")).ends_with("'codex' login"));
    }

    #[test]
    fn terminal_resume_passes_the_id_as_one_argument_to_the_configured_cli() {
        let sb = crate::git::testutil::Sandbox::new();
        let cli = std::env::current_exe().unwrap();
        let config = Config {
            cli: [&CLAUDE, &CODEX, &ANTIGRAVITY]
                .map(|p| (p.id.into(), cli.display().to_string()))
                .into(),
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
        for (provider, arg) in [
            (&CLAUDE, "--resume"),
            (&CODEX, "resume"),
            (&ANTIGRAVITY, "--resume"),
        ] {
            let command = resume_command(&sb.state, provider, "session-42").unwrap();
            let args = command.get_argv();
            assert_eq!(Path::new(&args[0]), cli.as_path());
            assert_eq!(args[1..], [arg, "session-42"]);
        }
        assert!(resume_command(&sb.state, &CLAUDE, "--help").is_err());
        assert!(resume_command(&sb.state, &ANTIGRAVITY, "--help").is_err());
    }

    #[test]
    fn antigravity_usage_parser_handles_groups_buckets_and_model_quotas() {
        let now = 1_700_000_000_000u64;
        let grouped = br#"{
            "status": "SUCCESS",
            "groups": [
                {
                    "displayName": "Gemini Models",
                    "buckets": [
                        {"bucketId": "gemini-5h", "window": "5h", "remainingFraction": 0.69, "resetTime": "2026-12-16T15:00:00Z"},
                        {"bucketId": "gemini-weekly", "window": "weekly", "remainingFraction": 0.53, "resetTime": "2026-12-21T08:00:00Z"}
                    ]
                },
                {
                    "displayName": "Claude and GPT models",
                    "buckets": [
                        {"bucketId": "3p-5h", "window": "5h", "remainingFraction": 1.0, "resetTime": "1970-01-01T00:00:00Z"},
                        {"bucketId": "3p-weekly", "window": "weekly", "remainingFraction": 0.75, "resetsInSeconds": 3600}
                    ]
                }
            ]
        }"#;
        let limits = parse_antigravity_limits(grouped, now).unwrap();
        assert_eq!(limits.len(), 4);
        assert_eq!(limits[0].name, "5h");
        assert!((limits[0].used - 31.0).abs() < 1e-6);
        assert!(limits[0].resets.is_some());
        assert_eq!(limits[1].name, "Week");
        assert!((limits[1].used - 47.0).abs() < 1e-6);
        assert_eq!(limits[2].name, "Claude and GPT models 5h");
        assert_eq!(limits[2].resets, None);
        assert_eq!(limits[3].name, "Claude and GPT models");
        assert!((limits[3].used - 25.0).abs() < 1e-6);
        assert_eq!(limits[3].resets, Some(now + 3_600_000));

        let wrapped = br#"{
            "command": {
                "data": {
                    "groups": [{
                        "name": "Gemini",
                        "buckets": [
                            {"id": "gemini-weekly", "remaining_fraction": 0.8, "reset_time": "2026-12-21T08:00:00Z"}
                        ]
                    }]
                }
            }
        }"#;
        let limits = parse_antigravity_limits(wrapped, now).unwrap();
        assert_eq!(limits.len(), 1);
        assert_eq!(limits[0].name, "Week");
        assert!((limits[0].used - 20.0).abs() < 1e-6);

        let models = br#"{
            "status": "SUCCESS",
            "clientModelConfigs": [
                {"label": "Gemini 4 Neon", "quotaInfo": {"remainingFraction": 0.4, "resetTime": "2026-12-16T15:00:00Z"}},
                {"label": "Gemini 4 Hydrogen", "quotaInfo": {"remainingFraction": 0.9}}
            ]
        }"#;
        let limits = parse_antigravity_limits(models, now).unwrap();
        assert_eq!(limits.len(), 2);
        assert_eq!(limits[0].name, "Gemini 4 Neon");
        assert!((limits[0].used - 60.0).abs() < 1e-6);
        assert_eq!(limits[1].name, "Gemini 4 Hydrogen");
        assert!((limits[1].used - 10.0).abs() < 1e-6);

        assert_eq!(
            parse_antigravity_limits(br#"{"status":"ERROR"}"#, now),
            None
        );
        assert_eq!(parse_antigravity_limits(br#"{}"#, now), None);
        assert_eq!(
            parse_antigravity_limits(br#"{"status":"SUCCESS","groups":[]}"#, now),
            None
        );
        assert_eq!(parse_antigravity_limits(b"not json", now), None);

        // Non-primary group with colliding weekly + unlabelled buckets and duplicate bucket names.
        let dup_groups = br#"{
            "status": "SUCCESS",
            "groups": [
                {
                    "displayName": "Gemini Models",
                    "buckets": [{"bucketId": "gemini-5h", "window": "5h", "remainingFraction": 0.5}]
                },
                {
                    "displayName": "Claude and GPT models",
                    "buckets": [
                        {"bucketId": "3p-weekly", "window": "weekly", "remainingFraction": 0.75},
                        {"bucketId": "3p-extra", "remainingFraction": 0.6},
                        {"remainingFraction": 0.4}
                    ]
                }
            ]
        }"#;
        let limits = parse_antigravity_limits(dup_groups, now).unwrap();
        let names: Vec<_> = limits.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "5h",
                "Claude and GPT models",
                "Claude and GPT models 3p-extra"
            ]
        );

        let dup_buckets = br#"{
            "buckets": [
                {"bucketId": "gemini-5h", "remainingFraction": 0.8},
                {"bucketId": "gemini-5h", "remainingFraction": 0.2},
                {"displayName": "Flash", "remainingFraction": 0.9},
                {"displayName": "Flash", "remainingFraction": 0.1}
            ]
        }"#;
        let limits = parse_antigravity_limits(dup_buckets, now).unwrap();
        let names: Vec<_> = limits.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["5h", "Flash"]);
    }

    #[test]
    fn a_cli_path_in_the_settings_wins_and_a_missing_one_finds_nothing() {
        let d = data();
        let bin = d.path().join("bin");
        fs::create_dir(&bin).unwrap();
        fs::write(bin.join(cli_file(&CLAUDE)), "").unwrap();
        let mine = d.path().join("mine");
        fs::write(&mine, "").unwrap();
        let env = Env {
            path: bin.to_string_lossy().into(),
            vars: vec![("HOME".into(), d.path().to_string_lossy().into())],
            ..Env::default()
        };
        assert_eq!(
            find_cli(&CLAUDE, None, &env),
            Some(bin.join(cli_file(&CLAUDE)))
        );
        assert_eq!(find_cli(&CLAUDE, mine.to_str(), &env), Some(mine));
        assert_eq!(find_cli(&CLAUDE, Some("/nowhere/claude"), &env), None);
        assert_eq!(find_cli(&CODEX, None, &env), None);
        let local = d.path().join(".local/bin");
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join(cli_file(&CODEX)), "").unwrap();
        assert_eq!(
            find_cli(&CODEX, None, &env),
            Some(local.join(cli_file(&CODEX)))
        );
    }

    #[test]
    fn cli_discovery_skips_relative_path_entries() {
        let relative = tempfile::tempdir_in(".").unwrap();
        let absolute = data();
        let bin = cli_file(&CLAUDE);
        let relative = Path::new(relative.path().file_name().unwrap());
        fs::write(relative.join(&bin), "").unwrap();
        let installed = absolute.path().join(&bin);
        fs::write(&installed, "").unwrap();
        let env = Env {
            path: std::env::join_paths([Path::new(""), relative, absolute.path()])
                .unwrap()
                .into_string()
                .unwrap(),
            ..Env::default()
        };
        assert_eq!(find_cli(&CLAUDE, None, &env), Some(installed));
    }

    const LOGINS: [&str; 3] = [
        ".claude/.credentials.json",
        ".claude.json",
        ".codex/auth.json",
    ];

    /// The host's whole adapter flow, which `the_host_never_opens_the_login` runs in a child under a
    /// temp HOME.
    #[test]
    #[ignore = "run by the_host_never_opens_the_login"]
    fn login_flow() {
        let f = Fixture::new();
        let d = data();
        let adapter = CODEX.adapter().unwrap();
        f.publish(1, &[f.entry(adapter, "0.1.0")]);
        let catalog = fetched(&f, d.path()).unwrap();
        put(d.path(), catalog.entries(adapter, &app_version())[0]).unwrap();
        let cli = testutil::fake_cli(d.path(), "2.1.400");
        let env = Env::default();
        let found = find_cli(&CLAUDE, cli.to_str(), &env).unwrap();
        let version = cli_version(&CLAUDE, &found, &env).unwrap();
        assert_eq!(check_own_cli(&CLAUDE, Some(&catalog), &version), Cli::Ok);
        assert!(login(&CLAUDE, &found).ends_with("/login"));
    }

    /// Whether `login_flow` passed, with its output when it did not.
    fn run_login_flow(home: &Path) -> std::result::Result<(), String> {
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "adapters::tests::login_flow",
                "--exact",
                "--ignored",
                "--quiet",
            ])
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
            .env("CODEX_HOME", home.join(".codex"))
            .output()
            .unwrap();
        match out.status.success() {
            true => Ok(()),
            false => Err(String::from_utf8_lossy(&out.stdout).into()),
        }
    }

    /// A writer blocked on each login FIFO wakes only when a reader opens it.
    #[cfg(unix)]
    #[test]
    fn the_host_never_opens_the_login() {
        use std::os::unix::fs::OpenOptionsExt;
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;
        let home = data();
        let (opened, done) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let fifos: Vec<_> = LOGINS.iter().map(|l| home.path().join(l)).collect();
        let writers: Vec<_> = (fifos.iter().cloned())
            .map(|fifo| {
                fs::create_dir_all(fifo.parent().unwrap()).unwrap();
                let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
                // SAFETY: a NUL-terminated path.
                assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
                let (opened, done) = (opened.clone(), done.clone());
                std::thread::spawn(move || {
                    let _writer = fs::OpenOptions::new().write(true).open(&fifo);
                    if !done.load(Ordering::SeqCst) {
                        opened.store(true, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        let flow = run_login_flow(home.path());
        done.store(true, Ordering::SeqCst);
        let release = |fifo: &PathBuf| {
            let mut o = fs::OpenOptions::new();
            o.read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(fifo)
                .unwrap()
        };
        let readers: Vec<_> = fifos.iter().map(release).collect();
        writers.into_iter().for_each(|w| w.join().unwrap());
        drop(readers);
        flow.unwrap();
        assert!(!opened.load(Ordering::SeqCst), "the host opened a login");
    }

    /// Each login file is held with no sharing, so any open by the host fails the flow.
    #[cfg(windows)]
    #[test]
    fn the_host_never_opens_the_login() {
        use std::os::windows::fs::OpenOptionsExt;
        let home = data();
        let held: Vec<_> = (LOGINS.iter())
            .map(|l| {
                let file = home.path().join(l);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                let mut o = fs::OpenOptions::new();
                o.read(true).write(true).create(true).share_mode(0);
                let held = o.open(&file).unwrap();
                assert!(fs::read(&file).is_err(), "the share mode holds");
                held
            })
            .collect();
        run_login_flow(home.path()).unwrap();
        drop(held);
    }

    #[test]
    fn concurrent_installs_serialize_unpack_and_prune() {
        let f = Fixture::new();
        let d = data();
        let name = CODEX.adapter().unwrap();
        let one = f.entry(name, "0.1.0");
        let two = f.entry(name, "0.2.0");
        let three = f.entry(name, "0.3.0");
        let four = f.entry(name, "0.4.0");
        let five = f.entry(name, "0.5.0");
        put(d.path(), &one).unwrap();
        let lock_path = d.path().join("adapters").join(format!(".{name}.lock"));
        let path = d.path();
        let wait = std::time::Duration::from_secs(5);
        let assert_locked = || {
            let probe = File::options()
                .read(true)
                .write(true)
                .open(&lock_path)
                .unwrap();
            assert!(probe.try_lock().is_err());
        };

        let guard = lock(path, name).unwrap();
        let (verifying_tx, verifying_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let two_ref = &two;
        std::thread::scope(|s| {
            let t = s.spawn(move || {
                install(path, two_ref, &Cancel::default(), &|p| {
                    if matches!(p, Progress::Verifying) {
                        verifying_tx.send(()).unwrap();
                    }
                })
                .unwrap();
                done_tx.send(()).unwrap();
            });
            verifying_rx.recv_timeout(wait).unwrap();
            assert!(done_rx.try_recv().is_err());
            drop(guard);
            done_rx.recv_timeout(wait).unwrap();
            t.join().unwrap();
        });
        assert_eq!(installed(path, name).current, Some(v("0.2.0")));
        assert!(exe(path, name, &v("0.2.0")).is_file());
        assert_eq!(left(path, name), ["0.1.0", "0.2.0", "installed.json"]);

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (verifying_tx, verifying_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let (three_ref, four_ref) = (&three, &four);
        std::thread::scope(|s| {
            let first = s.spawn(move || {
                install_with(path, three_ref, &Cancel::default(), &|_| {}, || {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                })
                .unwrap();
            });
            entered_rx.recv().unwrap();
            assert_locked();
            let second = s.spawn(move || {
                install(path, four_ref, &Cancel::default(), &|p| {
                    if matches!(p, Progress::Verifying) {
                        verifying_tx.send(()).unwrap();
                    }
                })
                .unwrap();
                done_tx.send(()).unwrap();
            });
            verifying_rx.recv_timeout(wait).unwrap();
            assert!(done_rx.try_recv().is_err());
            release_tx.send(()).unwrap();
            done_rx.recv_timeout(wait).unwrap();
            first.join().unwrap();
            second.join().unwrap();
        });
        let kept = installed(path, name);
        assert_eq!(kept.current, Some(v("0.4.0")));
        assert_eq!(kept.previous, Some(v("0.3.0")));
        assert!(exe(path, name, &v("0.3.0")).is_file());
        assert!(exe(path, name, &v("0.4.0")).is_file());
        assert_eq!(left(path, name), ["0.3.0", "0.4.0", "installed.json"]);

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (verifying_tx, verifying_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let five_ref = &five;
        std::thread::scope(|s| {
            let rb = s.spawn(move || {
                rollback_with(path, name, || {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                })
                .unwrap();
            });
            entered_rx.recv().unwrap();
            assert_locked();
            let inst = s.spawn(move || {
                install(path, five_ref, &Cancel::default(), &|p| {
                    if matches!(p, Progress::Verifying) {
                        verifying_tx.send(()).unwrap();
                    }
                })
                .unwrap();
                done_tx.send(()).unwrap();
            });
            verifying_rx.recv_timeout(wait).unwrap();
            assert!(done_rx.try_recv().is_err());
            release_tx.send(()).unwrap();
            done_rx.recv_timeout(wait).unwrap();
            rb.join().unwrap();
            inst.join().unwrap();
        });
        let kept = installed(path, name);
        assert_eq!(kept.current, Some(v("0.5.0")));
        assert_eq!(kept.previous, Some(v("0.3.0")));
        assert_eq!(left(path, name), ["0.3.0", "0.5.0", "installed.json"]);
    }
}
