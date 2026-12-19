//! Plugins from a folder, a Git URL, or the signed catalog: themes, tabs, commands, MCP and docs
//! servers, installed as a copy or linked in memory for dev mode, global or a workspace's own.
//! Commands run only through `spec`, while on and accepted.

pub mod catalog;
pub mod check;
pub mod log;
pub mod mcp;

pub(crate) mod rpc;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::proc::{self, Proc};
use crate::settings::Settings;
use crate::state::{AppState, Cancel};
use crate::store::{self, Files, Links};

mod git;

pub use git::{
    GitCheckout, GitSource, GitUpdate, ManifestDiff, SectionDiff, check_git_update, fetch_git,
    fetch_git_update, install_git, update_git,
};

pub const BLOCK: &str = "plugins";
/// The most a plugin's folder holds, and a command prints.
const MAX: u64 = 8 << 20;
const TICK: Duration = Duration::from_millis(50);
pub const CMD_TIMEOUT: Duration = Duration::from_secs(60);
const WORKTREE_CMD_TIMEOUT: Duration = Duration::from_secs(300);
pub const MIN_POLL_SECS: u64 = 10;
pub const MIN_SCHEDULE_SECS: u64 = 60;

pub const HOOK_EVENTS: &[&str] = &[
    "session.started",
    "session.waiting",
    "session.finished",
    "mr.opened",
    "mr.merged",
    "pipeline.failed",
    "issue.transitioned",
    "branch.created",
    "council.finished",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub detached: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub themes: Vec<String>,
    #[serde(default)]
    pub tabs: Vec<Tab>,
    #[serde(default)]
    pub actions: Vec<GlobalAction>,
    #[serde(default)]
    pub schedules: Vec<Schedule>,
    pub worktree: Option<Worktree>,
    #[serde(default)]
    pub tracker: Option<DaemonDef>,
    #[serde(default)]
    pub mcp: Option<Mcp>,
    #[serde(default)]
    pub docs: Option<Docs>,
    #[serde(default)]
    pub secrets: Vec<Secret>,
    #[serde(default)]
    pub hooks: Vec<Hook>,
    #[serde(default)]
    pub settings: Vec<SettingDef>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaemonDef {
    #[serde(default)]
    pub run: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Docs {
    #[serde(default)]
    pub run: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exposure {
    #[default]
    Direct,
    Search,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginFilter {
    Exclude(BTreeSet<String>),
    Allow(BTreeSet<String>),
}

impl Default for PluginFilter {
    fn default() -> Self {
        Self::Exclude(BTreeSet::new())
    }
}

impl PluginFilter {
    pub fn allows(&self, id: &str) -> bool {
        match self {
            Self::Exclude(off) => !off.contains(id),
            Self::Allow(on) => on.contains(id),
        }
    }

    pub fn narrowed(&self, requested: Option<&[String]>) -> Self {
        match requested {
            None => self.clone(),
            Some(ids) => Self::Allow(ids.iter().filter(|id| self.allows(id)).cloned().collect()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mcp {
    pub run: Vec<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub always_confirm: Vec<String>,
    #[serde(default)]
    pub exposure: Exposure,
    #[serde(default)]
    pub binary: BTreeMap<String, Binary>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binary {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Secret {
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    pub id: String,
    pub on: Vec<String>,
    #[serde(default)]
    pub branches: Vec<String>,
    pub run: Vec<String>,
}

impl Hook {
    pub fn matches(&self, event: &str, branch: Option<&str>) -> bool {
        self.on.iter().any(|e| e == event)
            && (self.branches.is_empty()
                || branch.is_some_and(|b| self.branches.iter().any(|g| glob_match(g, b))))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingDef {
    pub key: String,
    pub title: String,
    pub kind: SettingKind,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub default: Option<SettingValue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    String,
    Bool,
    Enum,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingValue {
    Bool(bool),
    String(String),
}

impl SettingValue {
    pub fn as_str(&self) -> &str {
        match self {
            Self::String(s) => s,
            Self::Bool(true) => "true",
            Self::Bool(false) => "false",
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            Self::String(_) => None,
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        match value {
            Value::Bool(b) => Some(Self::Bool(*b)),
            Value::String(s) => Some(Self::String(s.clone())),
            _ => None,
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Self::Bool(b) => Value::Bool(*b),
            Self::String(s) => Value::String(s.clone()),
        }
    }
}

fn setting_values(raw: &BTreeMap<String, Value>) -> BTreeMap<String, SettingValue> {
    raw.iter()
        .filter_map(|(k, v)| Some((k.clone(), SettingValue::from_json(v)?)))
        .collect()
}

impl SettingDef {
    pub fn env_key(&self) -> String {
        format!("PLUGIN_OPT_{}", self.key.to_ascii_uppercase())
    }

    pub fn default_value(&self) -> SettingValue {
        if let Some(d) = &self.default
            && self.accepts(d)
        {
            return d.clone();
        }
        match self.kind {
            SettingKind::String => SettingValue::String(String::new()),
            SettingKind::Bool => SettingValue::Bool(false),
            SettingKind::Enum => {
                SettingValue::String(self.options.first().cloned().unwrap_or_default())
            }
        }
    }

    pub fn accepts(&self, value: &SettingValue) -> bool {
        match (self.kind, value) {
            (SettingKind::String, SettingValue::String(_)) => true,
            (SettingKind::Bool, SettingValue::Bool(_)) => true,
            (SettingKind::Enum, SettingValue::String(s)) => self.options.contains(s),
            _ => false,
        }
    }

    pub fn resolve(&self, saved: &BTreeMap<String, SettingValue>) -> SettingValue {
        saved
            .get(&self.key)
            .filter(|v| self.accepts(v))
            .cloned()
            .unwrap_or_else(|| self.default_value())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Worktree {
    pub install: Vec<String>,
    pub teardown: Vec<String>,
    pub profile: Option<String>,
    pub base: Option<String>,
    #[serde(default)]
    pub copies: Vec<String>,
    pub removes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    pub scope: Scope,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    pub id: String,
    pub title: String,
    pub source: Option<Vec<String>>,
    #[serde(default)]
    pub columns: Vec<(String, String)>,
    #[serde(default)]
    pub actions: Vec<Action>,
    pub tui: Option<Vec<String>>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub poll_secs: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub id: String,
    pub every_secs: u64,
    pub run: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub id: String,
    pub title: String,
    pub run: Vec<String>,
    pub confirm: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionOutput {
    #[default]
    Status,
    Notice,
    Clipboard,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlobalAction {
    pub id: String,
    pub title: String,
    pub run: Vec<String>,
    pub confirm: Option<String>,
    #[serde(default)]
    pub output: ActionOutput,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionContext {
    pub repo: Option<PathBuf>,
    pub branch: Option<String>,
    pub head: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoticeLevel {
    #[default]
    Info,
    #[serde(alias = "warning")]
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginNotice {
    #[serde(default)]
    pub level: NoticeLevel,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

impl Manifest {
    /// Every argv it lists.
    pub fn commands(&self) -> impl Iterator<Item = &Vec<String>> {
        self.tabs
            .iter()
            .flat_map(|t| (t.source.iter().chain(&t.tui)).chain(t.actions.iter().map(|a| &a.run)))
            .chain(self.actions.iter().map(|a| &a.run))
            .chain(self.worktree.iter().flat_map(|w| [&w.install, &w.teardown]))
            .chain(self.schedules.iter().map(|s| &s.run))
            .chain(self.tracker.iter().filter_map(|t| t.run.as_ref()))
            .chain(self.mcp.iter().map(|m| &m.run))
            .chain(self.hooks.iter().map(|h| &h.run))
            .chain(self.docs.iter().filter_map(|d| d.run.as_ref()))
    }

    pub fn docs_shares_mcp(&self) -> bool {
        match (&self.docs, &self.mcp) {
            (Some(d), Some(m)) => d.run.as_deref().is_none_or(|run| run == m.run.as_slice()),
            _ => false,
        }
    }

    pub fn mcp_prefix(&self) -> &str {
        self.mcp
            .as_ref()
            .and_then(|m| m.prefix.as_deref())
            .unwrap_or(&self.id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Scope {
    Global,
    Workspace(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Off,
    On,
    /// On, but its files are not the accepted ones.
    Consent,
    Broken(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plugin {
    /// Broken: only the id, the folder's name.
    pub manifest: Manifest,
    pub scope: Scope,
    pub dir: PathBuf,
    /// Of its files now; empty when they could not be read.
    pub hash: String,
    pub state: State,
    /// A global plugin the workspace's own install of its id hides.
    pub shadowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitSource>,
    /// Linked in memory for this session without copying or persisting.
    #[serde(default)]
    pub dev: bool,
    /// Installed or updated from the signed catalog.
    #[serde(default)]
    pub from_catalog: bool,
    /// Its entry records the folder, Git repo or catalog it was installed from.
    #[serde(default)]
    pub has_source: bool,
    #[serde(default)]
    pub settings: BTreeMap<String, SettingValue>,
}

#[derive(Default)]
pub(crate) struct DevRegistry(Mutex<BTreeMap<(Scope, String), DevEntry>>);

#[derive(Clone)]
struct DevEntry {
    dir: PathBuf,
    on: bool,
    hash: String,
    error: Option<String>,
    settings: BTreeMap<String, SettingValue>,
}

impl DevRegistry {
    fn get(&self, scope: &Scope, id: &str) -> Option<DevEntry> {
        self.0
            .lock()
            .unwrap()
            .get(&(scope.clone(), id.to_owned()))
            .cloned()
    }

    fn contains(&self, scope: &Scope, id: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .contains_key(&(scope.clone(), id.to_owned()))
    }

    fn set_on(&self, scope: &Scope, id: &str, on: bool) -> bool {
        let mut map = self.0.lock().unwrap();
        if let Some(entry) = map.get_mut(&(scope.clone(), id.to_owned())) {
            entry.on = on;
            true
        } else {
            false
        }
    }

    fn set_setting(&self, scope: &Scope, id: &str, key: String, value: SettingValue) -> bool {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(&(scope.clone(), id.to_owned())) {
            entry.settings.insert(key, value);
            true
        } else {
            false
        }
    }

    fn remove(&self, scope: &Scope, id: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .remove(&(scope.clone(), id.to_owned()))
            .is_some()
    }
}

pub type Row = serde_json::Map<String, Value>;

/// A tab's source or TUI by tab id, an action by tab and action id, or a schedule by id.
#[derive(Clone, Copy, Debug)]
pub enum Cmd<'a> {
    Source(&'a str),
    Action(&'a str, &'a str, Option<&'a Row>),
    GlobalAction(&'a str, &'a ActionContext),
    Tui(&'a str),
    Schedule(&'a str),
    Install,
    Teardown,
    Tracker,
    Mcp,
    Hook(&'a str),
    Docs,
}

#[derive(Debug)]
pub struct Output {
    pub stdout: Vec<u8>,
    /// Its tail.
    pub stderr: String,
    /// None when a signal ended it.
    pub code: Option<i32>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Block {
    global: BTreeMap<String, Entry>,
    workspaces: BTreeMap<String, BTreeMap<String, Entry>>,
    #[serde(flatten)]
    other: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Source {
    Folder(String),
    Git(GitSource),
}

impl Source {
    /// The plugin's files at `from`: a folder on this machine ships without the paths its git ignores.
    fn read(&self, from: &Path) -> Result<(Files, Links)> {
        match self {
            Source::Folder(s) if s != catalog::CATALOG_SOURCE => store::read_source(from, MAX),
            _ => store::read_capped(from, MAX),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    on: bool,
    /// The accepted one.
    #[serde(skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<Source>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    settings: BTreeMap<String, Value>,
    #[serde(flatten)]
    other: BTreeMap<String, Value>,
}

impl Block {
    fn entries(&mut self, scope: &Scope) -> &mut BTreeMap<String, Entry> {
        match scope {
            Scope::Global => &mut self.global,
            Scope::Workspace(ws) => self.workspaces.entry(ws.clone()).or_default(),
        }
    }
}

pub fn any_enabled(settings: &Settings) -> bool {
    settings.block::<Block>(BLOCK).is_some_and(|b| {
        b.global
            .values()
            .chain(b.workspaces.values().flat_map(|m| m.values()))
            .any(|e| e.on)
    })
}

/// The global plugins and, when `ws` is a workspace, its own.
pub fn list(state: &AppState, ws: Option<&str>) -> Result<Vec<Plugin>> {
    let mut all = scan(state, &Scope::Global)?;
    if let Some(ws) = ws
        .map(|ws| Scope::Workspace(ws.into()))
        .filter(|s| live(state, s))
    {
        let own = scan(state, &ws)?;
        for p in &mut all {
            p.shadowed = own.iter().any(|o| o.manifest.id == p.manifest.id);
        }
        all.extend(own);
    }
    Ok(all)
}

pub fn active(state: &AppState, ws: Option<&str>, id: &str) -> Result<Plugin> {
    list(state, ws)?
        .into_iter()
        .find(|p| p.manifest.id == id && !p.shadowed)
        .ok_or_else(|| other(format!("Plugin {id} is missing")))
}

pub fn provider(state: &AppState, ws: &str) -> Result<Option<Plugin>> {
    let all = list(state, Some(ws))?;
    Ok(all
        .into_iter()
        .filter(|p| !p.shadowed && p.manifest.worktree.is_some())
        .min_by_key(|p| (p.scope == Scope::Global, p.manifest.id.clone())))
}

impl Provider {
    pub fn load(&self, state: &AppState) -> Result<Plugin> {
        id(&self.id)?;
        let p = if let Some(dev) = state.plugin_dev.get(&self.scope, &self.id) {
            dev_plugin(&self.scope, &self.id, &dev)
        } else {
            plugin(state, &self.scope, &root(state, &self.scope)?, &self.id)
        };
        p.require_on()?;
        Ok(p)
    }
}

impl Plugin {
    pub fn require_on(&self) -> Result<()> {
        match &self.state {
            State::On => Ok(()),
            State::Off => Err(other(format!("{} is off", self.manifest.name))),
            State::Consent => Err(other(format!(
                "{} changed: review it first",
                self.manifest.name
            ))),
            State::Broken(e) => Err(other(format!("{}: {e}", self.manifest.id))),
        }
    }

    pub fn provider(&self) -> Provider {
        Provider {
            scope: self.scope.clone(),
            id: self.manifest.id.clone(),
        }
    }

    pub fn mcp_prefix(&self) -> &str {
        self.manifest.mcp_prefix()
    }

    pub fn setting_value(&self, def: &SettingDef) -> SettingValue {
        def.resolve(&self.settings)
    }
}

impl Action {
    pub fn needs_row(&self) -> bool {
        self.run
            .iter()
            .skip(1)
            .any(|a| KEY.captures_iter(a).any(|c| &c[1] != "plugin_dir"))
            || self.confirm.as_ref().is_some_and(|text| KEY.is_match(text))
    }

    pub fn confirmation(&self, row: Option<&Row>) -> Result<Option<String>> {
        let lookup = row_lookup(row, None);
        self.confirm
            .as_ref()
            .map(|text| substitute_with(text, &lookup))
            .transpose()
    }
}

impl GlobalAction {
    pub fn needs_repo(&self) -> bool {
        let uses_repo = |text: &str| {
            KEY.captures_iter(text)
                .any(|c| matches!(&c[1], "repo" | "branch" | "head"))
        };
        self.run.iter().skip(1).any(|a| uses_repo(a))
            || self.confirm.as_deref().is_some_and(uses_repo)
    }

    pub fn confirmation(&self, ctx: &ActionContext, plugin_dir: &Path) -> Result<Option<String>> {
        let lookup = context_lookup(ctx, plugin_dir);
        self.confirm
            .as_ref()
            .map(|text| substitute_with(text, &lookup))
            .transpose()
    }
}

pub fn resolve_context(state: &AppState, repo: Option<&Path>) -> ActionContext {
    let Some(path) = repo else {
        return ActionContext::default();
    };
    let env = state.env();
    let read = |args: &[&str]| {
        crate::git::runner::out(&env, path, args, crate::git::runner::Kind::Read)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    ActionContext {
        repo: Some(path.to_path_buf()),
        branch: read(&["symbolic-ref", "--quiet", "--short", "HEAD"]),
        head: read(&["rev-parse", "--verify", "--quiet", "HEAD"]),
    }
}

#[derive(Deserialize)]
struct NoticeEnvelope {
    notice: PluginNotice,
}

/// Parses an optional `{"notice": ...}` JSON object from stdout.
pub fn parse_notice(stdout: &[u8]) -> Option<PluginNotice> {
    let text = std::str::from_utf8(stdout).ok()?.trim();
    if !text.starts_with('{') {
        return None;
    }
    let notice = serde_json::from_str::<NoticeEnvelope>(text).ok()?.notice;
    let has_text = !notice.title.trim().is_empty()
        || notice.body.as_deref().is_some_and(|b| !b.trim().is_empty());
    has_text.then_some(notice)
}

pub fn rows(
    state: &AppState,
    ws: &str,
    id: &str,
    tab: &str,
    cwd: &Path,
    cancel: &Cancel,
) -> Result<Vec<Row>> {
    let p = active(state, Some(ws), id)?;
    rows_for(state, &p, tab, cwd, cancel)
}

pub fn rows_for(
    state: &AppState,
    plugin: &Plugin,
    tab: &str,
    cwd: &Path,
    cancel: &Cancel,
) -> Result<Vec<Row>> {
    let out = execute(state, plugin, Cmd::Source(tab), cwd, None, cancel)?.success()?;
    serde_json::from_slice(&out).map_err(|e| {
        other(format!(
            "Plugin source must print a JSON array of objects: {e}"
        ))
    })
}

impl Output {
    pub fn success(self) -> Result<Vec<u8>> {
        if self.code == Some(0) {
            return Ok(self.stdout);
        }
        let status = self
            .code
            .map_or("was stopped".into(), |code| format!("exited with {code}"));
        Err(other(format!(
            "Plugin command {status}. {}",
            self.stderr.trim()
        )))
    }
}

/// A copy of the folder `from` into `scope`, off.
pub fn install(state: &AppState, from: &Path, scope: &Scope) -> Result<Plugin> {
    let from = from.canonicalize()?;
    install_from(
        state,
        &from,
        scope,
        Source::Folder(from.display().to_string()),
    )
}

pub(crate) fn install_from(
    state: &AppState,
    from: &Path,
    scope: &Scope,
    source: Source,
) -> Result<Plugin> {
    let from = from.canonicalize()?;
    let (files, links) = source.read(&from)?;
    let m = manifest(&files, &links)?;
    let settings = crate::sessions::lock(state)?;
    let root = root(state, scope)?;
    let dir = root.join(&m.id);
    let lock = state.locks.get(&dir);
    let _guard = lock.lock().unwrap();
    if dir.try_exists()? || state.plugin_dev.contains(scope, &m.id) {
        return Err(other(format!("{} is already installed", m.id)));
    }
    fs::create_dir_all(&root)?;
    store::copy(&from, &dir, &files, &links)?;
    let entry = |e: &mut Option<Entry>| {
        *e = Some(Entry {
            source: Some(source),
            ..Default::default()
        })
    };
    if let Err(e) = change(&settings, scope, &m.id, entry) {
        _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(plugin(state, scope, &root, &m.id))
}

/// Links a local plugin folder in memory only (not copied, never persisted, active immediately).
pub fn add_dev(state: &AppState, from: &Path, scope: &Scope) -> Result<Plugin> {
    let root = root(state, scope)?;
    let from = crate::os::canonical(from)?;
    let (files, links) = store::read_source(&from, MAX)?;
    let m = manifest(&files, &links)?;
    let hash = store::hash(&files, &links);
    if root.join(&m.id).try_exists()? {
        return Err(other(format!("{} is already installed", m.id)));
    }
    let key = (scope.clone(), m.id.clone());
    {
        let mut map = state.plugin_dev.0.lock().unwrap();
        if let Some(existing) = map.get(&key)
            && existing.dir != from
        {
            return Err(other(format!(
                "{} is already linked from {}",
                m.id,
                existing.dir.display()
            )));
        }
        map.insert(
            key,
            DevEntry {
                dir: from.clone(),
                on: true,
                hash: hash.clone(),
                error: None,
                settings: BTreeMap::new(),
            },
        );
    }
    state.plugin_mcp.stop(scope, &m.id);
    mcp::clear_cache(state, scope, &m.id);
    log::line(
        state,
        scope,
        &m.id,
        &format!("dev linked {}", from.display()),
        &[],
    );
    Ok(Plugin {
        manifest: m,
        scope: scope.clone(),
        dir: from,
        hash,
        state: State::On,
        shadowed: false,
        git: None,
        dev: true,
        from_catalog: false,
        has_source: false,
        settings: BTreeMap::new(),
    })
}

/// Canonical directory paths of all currently linked dev plugins.
pub fn dev_dirs(state: &AppState) -> BTreeSet<String> {
    state
        .plugin_dev
        .0
        .lock()
        .unwrap()
        .values()
        .map(|entry| entry.dir.display().to_string())
        .collect()
}

/// Reloads dev plugins in `changed_dirs`, restarting any running MCP server whose files changed.
pub fn reload_dev(state: &AppState, changed_dirs: &BTreeSet<String>) -> bool {
    let targets: Vec<_> = {
        let map = state.plugin_dev.0.lock().unwrap();
        map.iter()
            .filter(|(_, entry)| changed_dirs.contains(&entry.dir.display().to_string()))
            .map(|((scope, id), entry)| (scope.clone(), id.clone(), entry.clone()))
            .collect()
    };
    let mut changed = false;
    for (scope, id, prev) in targets {
        let loaded = load_dev(&prev.dir, &id);
        let (new_hash, new_err) = match &loaded {
            Ok((_, hash)) => (hash.clone(), None),
            Err(e) => (String::new(), Some(e.to_string())),
        };
        if new_hash == prev.hash && new_err == prev.error {
            continue;
        }
        {
            let mut map = state.plugin_dev.0.lock().unwrap();
            let Some(entry) = map.get_mut(&(scope.clone(), id.clone())) else {
                continue;
            };
            if entry.dir != prev.dir {
                continue;
            }
            entry.hash = new_hash.clone();
            entry.error = new_err;
        }
        changed = true;
        let was_running = state.plugin_mcp.is_running(&scope, &id);
        state.plugin_rpc.stop(&scope, &id);
        state.plugin_mcp.stop(&scope, &id);
        mcp::clear_cache(state, &scope, &id);
        match loaded {
            Ok((m, hash)) => {
                log::line(state, &scope, &id, &format!("dev reload: {}", m.name), &[]);
                if was_running && prev.on && m.mcp.is_some() {
                    let plugin = Plugin {
                        manifest: m,
                        scope: scope.clone(),
                        dir: prev.dir,
                        hash,
                        state: State::On,
                        shadowed: false,
                        git: None,
                        dev: true,
                        from_catalog: false,
                        has_source: false,
                        settings: prev.settings,
                    };
                    match mcp::test(state, &plugin, &Cancel::default()) {
                        Ok(tools) => log::line(
                            state,
                            &scope,
                            &id,
                            &format!("dev restarted MCP server ({} tools)", tools.len()),
                            &[],
                        ),
                        Err(e) => {
                            let redact = log::redactions(state, &scope, &id);
                            log::line(
                                state,
                                &scope,
                                &id,
                                &format!("dev MCP restart error: {e}"),
                                &redact,
                            );
                        }
                    }
                }
            }
            Err(e) => {
                log::line(state, &scope, &id, &format!("dev reload error: {e}"), &[]);
            }
        }
    }
    changed
}

pub fn update(state: &AppState, p: &Plugin, from: &Path) -> Result<()> {
    if p.dev || state.plugin_dev.contains(&p.scope, &p.manifest.id) {
        return Err(other("Dev plugins reload directly from their folder"));
    }
    let from = from.canonicalize()?;
    replace_from(state, p, &from, Source::Folder(from.display().to_string()))
}

pub(crate) fn replace_from(
    state: &AppState,
    p: &Plugin,
    from: &Path,
    source: Source,
) -> Result<()> {
    if p.dev || state.plugin_dev.contains(&p.scope, &p.manifest.id) {
        return Err(other("Dev plugins reload directly from their folder"));
    }
    let dir = home(state, p)?;
    let from = from.canonicalize()?;
    let (files, links) = source.read(&from)?;
    if manifest(&files, &links)?.id != p.manifest.id {
        return Err(other(format!("Expected plugin {}", p.manifest.id)));
    }
    {
        let settings = crate::sessions::lock(state)?;
        let lock = state.locks.get(&dir);
        let _guard = lock.lock().unwrap();
        let parent = dir
            .parent()
            .ok_or_else(|| other("Plugin folder has no parent"))?;
        let staged = tempfile::Builder::new()
            .prefix(".update-")
            .tempdir_in(parent)?;
        let (new, old) = (staged.path().join("new"), staged.path().join("old"));
        store::copy(&from, &new, &files, &links)?;
        fs::rename(&dir, &old)?;
        if let Err(e) = fs::rename(&new, &dir) {
            fs::rename(&old, &dir)?;
            return Err(e.into());
        }
        if let Err(e) = change(&settings, &p.scope, &p.manifest.id, |entry| {
            entry.get_or_insert_default().source = Some(source);
        }) {
            fs::rename(&dir, new)?;
            fs::rename(&old, dir)?;
            return Err(e);
        }
    }
    state.plugin_rpc.stop(&p.scope, &p.manifest.id);
    state.plugin_mcp.stop(&p.scope, &p.manifest.id);
    Ok(())
}

/// Accepts `p`'s files as they were when it was listed; refused once they changed.
pub fn accept(state: &AppState, p: &Plugin) -> Result<()> {
    if p.dev || state.plugin_dev.contains(&p.scope, &p.manifest.id) {
        return Ok(());
    }
    let settings = crate::sessions::lock(state)?;
    let dir = home(state, p)?;
    let lock = state.locks.get(&dir);
    let _guard = lock.lock().unwrap();
    let (m, hash, _) = load(&dir)?;
    if hash != p.hash {
        return Err(other(format!("{} changed: review it again", m.name)));
    }
    change(&settings, &p.scope, &m.id, |e| {
        e.get_or_insert_default().hash = Some(hash)
    })
}

pub fn set_on(state: &AppState, p: &Plugin, on: bool) -> Result<()> {
    if state.plugin_dev.set_on(&p.scope, &p.manifest.id, on) {
        if !on {
            state.plugin_rpc.stop(&p.scope, &p.manifest.id);
            state.plugin_mcp.stop(&p.scope, &p.manifest.id);
        }
        return Ok(());
    }
    if p.dev {
        return Err(other("Dev plugin is no longer linked"));
    }
    {
        let settings = crate::sessions::lock(state)?;
        let dir = home(state, p)?;
        let lock = state.locks.get(&dir);
        let _guard = lock.lock().unwrap();
        if !dir.is_dir() {
            return Err(other("Plugin folder is missing"));
        }
        change(&settings, &p.scope, &p.manifest.id, |e| {
            e.get_or_insert_default().on = on
        })?;
    }
    if !on {
        state.plugin_rpc.stop(&p.scope, &p.manifest.id);
        state.plugin_mcp.stop(&p.scope, &p.manifest.id);
    }
    Ok(())
}

pub fn set_setting(state: &AppState, p: &Plugin, key: &str, value: SettingValue) -> Result<()> {
    if let Some(dev) = state.plugin_dev.get(&p.scope, &p.manifest.id) {
        let lock = state.locks.get(&dev.dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (m, _) = load_dev(&dev.dir, &p.manifest.id)?;
        let def = m
            .settings
            .iter()
            .find(|s| s.key == key)
            .ok_or_else(|| other(format!("{} has no setting {key}", m.name)))?;
        if !def.accepts(&value) {
            return Err(other(format!("Invalid value for setting {key}")));
        }
        if !state
            .plugin_dev
            .set_setting(&p.scope, &m.id, key.into(), value)
        {
            return Err(other("Dev plugin is no longer linked"));
        }
        state.plugin_rpc.stop(&p.scope, &m.id);
        state.plugin_mcp.stop(&p.scope, &m.id);
        return Ok(());
    }
    if p.dev {
        return Err(other("Dev plugin is no longer linked"));
    }
    let id = {
        let settings = crate::sessions::lock(state)?;
        let dir = home(state, p)?;
        let lock = state.locks.get(&dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (m, _, _) = load(&dir)?;
        let def = m
            .settings
            .iter()
            .find(|s| s.key == key)
            .ok_or_else(|| other(format!("{} has no setting {key}", m.name)))?;
        if !def.accepts(&value) {
            return Err(other(format!("Invalid value for setting {key}")));
        }
        change(&settings, &p.scope, &m.id, |e| {
            e.get_or_insert_default()
                .settings
                .insert(key.into(), value.to_json());
        })?;
        m.id
    };
    state.plugin_rpc.stop(&p.scope, &id);
    state.plugin_mcp.stop(&p.scope, &id);
    Ok(())
}

/// `PLUGIN_OPT_<KEY>` pairs for every declared setting of `manifest` in `scope`.
pub fn setting_env(state: &AppState, scope: &Scope, manifest: &Manifest) -> Vec<(String, String)> {
    let saved = match state.plugin_dev.get(scope, &manifest.id) {
        Some(dev) => dev.settings,
        None => setting_values(&entry(state, scope, &manifest.id).settings),
    };
    setting_env_from(&manifest.settings, &saved)
}

fn setting_env_from(
    defs: &[SettingDef],
    saved: &BTreeMap<String, SettingValue>,
) -> Vec<(String, String)> {
    defs.iter()
        .map(|def| (def.env_key(), def.resolve(saved).as_str().to_owned()))
        .collect()
}

/// Deletes the copy and its entry; the folder it came from stays.
pub fn remove(state: &AppState, p: &Plugin) -> Result<()> {
    if state.plugin_dev.remove(&p.scope, &p.manifest.id) {
        state.plugin_rpc.stop(&p.scope, &p.manifest.id);
        state.plugin_mcp.stop(&p.scope, &p.manifest.id);
        mcp::clear_cache(state, &p.scope, &p.manifest.id);
        log::line(state, &p.scope, &p.manifest.id, "dev unlinked", &[]);
        return Ok(());
    }
    if p.dev {
        return Err(other("Dev plugin is no longer linked"));
    }
    {
        let settings = crate::sessions::lock(state)?;
        let dir = home(state, p)?;
        let lock = state.locks.get(&dir);
        let _guard = lock.lock().unwrap();
        let trash = tempfile::tempdir_in(dir.parent().unwrap())?;
        let old = trash.path().join("plugin");
        fs::rename(&dir, &old)?;
        if let Err(e) = change(&settings, &p.scope, &p.manifest.id, |entry| *entry = None) {
            fs::rename(old, dir)?;
            return Err(e);
        }
    }
    state.plugin_rpc.stop(&p.scope, &p.manifest.id);
    state.plugin_mcp.stop(&p.scope, &p.manifest.id);
    mcp::clear_cache(state, &p.scope, &p.manifest.id);
    log::clear(state, &p.scope, &p.manifest.id);
    _ = crate::secrets::remove_plugin(state, &p.scope, &p.manifest.id);
    Ok(())
}

/// The process for `cmd`, from the manifest as the folder holds it now: refused unless the plugin
/// is on and its files are the accepted ones.
pub fn spec(state: &AppState, p: &Plugin, cmd: Cmd, cwd: &Path) -> Result<proc::Spec> {
    with_spec(state, p, cmd, cwd, Ok)
}

pub fn with_spec<T>(
    state: &AppState,
    p: &Plugin,
    cmd: Cmd<'_>,
    cwd: &Path,
    start: impl FnOnce(proc::Spec) -> Result<T>,
) -> Result<T> {
    with_spec_inner(state, p, cmd, cwd, &Cancel::default(), None, |spec, _| {
        start(spec)
    })
}

pub(super) fn mcp_spec(
    state: &AppState,
    p: &Plugin,
    cancel: &Cancel,
    stop: &Cancel,
) -> Result<(proc::Spec, Vec<String>)> {
    with_spec_inner(
        state,
        p,
        Cmd::Mcp,
        &p.dir,
        cancel,
        Some(stop),
        |spec, redact| Ok((spec, redact)),
    )
}

pub(super) fn docs_spec(
    state: &AppState,
    p: &Plugin,
    cancel: &Cancel,
    stop: &Cancel,
) -> Result<(proc::Spec, Vec<String>)> {
    with_spec_inner(
        state,
        p,
        Cmd::Docs,
        &p.dir,
        cancel,
        Some(stop),
        |spec, redact| Ok((spec, redact)),
    )
}

pub(super) fn verify_docs(state: &AppState, p: &Plugin) -> Result<()> {
    with_verified(state, p, |_, m, _| {
        let has = m
            .docs
            .as_ref()
            .is_some_and(|d| d.run.is_some() || m.mcp.is_some());
        if !has {
            return Err(other(format!("{} has no such command", m.name)));
        }
        Ok(())
    })
}

pub(super) fn verify_mcp(state: &AppState, p: &Plugin) -> Result<()> {
    with_verified(state, p, |_, m, _| {
        if m.mcp.is_none() {
            return Err(other(format!("{} has no such command", m.name)));
        }
        Ok(())
    })
}

fn with_verified<T>(
    state: &AppState,
    p: &Plugin,
    f: impl FnOnce(PathBuf, Manifest, BTreeMap<String, SettingValue>) -> Result<T>,
) -> Result<T> {
    if let Some(dev) = state.plugin_dev.get(&p.scope, &p.manifest.id) {
        let lock = state.locks.get(&dev.dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (m, _) = load_dev(&dev.dir, &p.manifest.id)?;
        if !dev.on {
            return Err(other(format!("{} is off", m.name)));
        }
        return f(dev.dir, m, dev.settings);
    }
    if p.dev {
        return Err(other(format!("{} is no longer linked", p.manifest.id)));
    }
    let dir = home(state, p)?;
    let lock = state.locks.get(&dir);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let (m, hash, _) = load(&dir)?;
    let entry = entry(state, &p.scope, &m.id);
    if !entry.on {
        return Err(other(format!("{} is off", m.name)));
    }
    if entry.hash.as_ref() != Some(&hash) || p.hash != hash {
        return Err(other(format!("{} changed: review it first", m.name)));
    }
    f(dir, m, setting_values(&entry.settings))
}

fn with_spec_inner<T>(
    state: &AppState,
    p: &Plugin,
    cmd: Cmd<'_>,
    cwd: &Path,
    cancel: &Cancel,
    stop: Option<&Cancel>,
    start: impl FnOnce(proc::Spec, Vec<String>) -> Result<T>,
) -> Result<T> {
    enum SpecReady<T> {
        Done(T),
        Binary {
            binary: Binary,
            args: Vec<OsString>,
            cwd: PathBuf,
            env: Vec<(String, OsString)>,
            redact: Vec<String>,
        },
    }
    let mut start = Some(start);
    let ready = with_verified(state, p, |dir, m, saved| {
        let none = || other(format!("{} has no such command", m.name));
        let tab = |id| m.tabs.iter().find(|tab| tab.id == id).ok_or_else(none);
        let plugin_dir = dir.to_string_lossy();
        let uses_mcp_run = matches!(cmd, Cmd::Mcp)
            || (matches!(cmd, Cmd::Docs) && m.docs.as_ref().is_some_and(|d| d.run.is_none()));
        let mcp_binary = if uses_mcp_run {
            m.mcp
                .as_ref()
                .and_then(|mcp| catalog::select_binary(&mcp.binary).cloned())
        } else {
            None
        };
        let argv = match cmd {
            Cmd::Source(t) => tab(t)?.source.clone(),
            Cmd::Tui(t) => tab(t)?.tui.clone(),
            Cmd::Action(t, a, row) => tab(t)?
                .actions
                .iter()
                .find(|x| x.id == a)
                .map(|a| fill(&a.run, row_lookup(row, Some(&plugin_dir))))
                .transpose()?,
            Cmd::GlobalAction(a, ctx) => m
                .actions
                .iter()
                .find(|x| x.id == a)
                .map(|a| fill(&a.run, context_lookup(ctx, &dir)))
                .transpose()?,
            Cmd::Schedule(s) => m
                .schedules
                .iter()
                .find(|x| x.id == s)
                .map(|x| x.run.clone()),
            Cmd::Install => m.worktree.map(|w| w.install),
            Cmd::Teardown => m.worktree.map(|w| w.teardown),
            Cmd::Tracker => m.tracker.and_then(|t| t.run),
            Cmd::Mcp => m.mcp.map(|m| m.run),
            Cmd::Docs => m.docs.and_then(|d| d.run.or_else(|| m.mcp.map(|m| m.run))),
            Cmd::Hook(h) => m.hooks.iter().find(|x| x.id == h).map(|h| h.run.clone()),
        };
        let argv = argv.ok_or_else(none)?;
        let daemon = matches!(cmd, Cmd::Mcp | Cmd::Docs);
        let mut env = env(state, matches!(cmd, Cmd::Tui(_)), &m.settings, &saved);
        let mut redact = Vec::new();
        if daemon && !m.secrets.is_empty() {
            let stored = crate::secrets::plugin_values(state, &p.scope, &m.id)?;
            redact = crate::processes::redactions(stored.values().map(String::as_str));
            let norm = |k: &str| {
                if cfg!(windows) {
                    k.to_ascii_uppercase()
                } else {
                    k.to_owned()
                }
            };
            for secret in &m.secrets {
                let value = stored
                    .get(&secret.name)
                    .filter(|v| !v.is_empty())
                    .or(secret.default.as_ref());
                let Some(value) = value else {
                    if secret.required {
                        return Err(other(format!("{} requires secret {}", m.name, secret.name)));
                    }
                    continue;
                };
                let k = norm(&secret.name);
                env.retain(|(existing, _)| existing != &k);
                env.push((k, value.into()));
            }
        }
        let path = env
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.as_os_str());
        let args = match cmd {
            Cmd::Action(..) | Cmd::GlobalAction(..) => {
                argv[1..].iter().map(OsString::from).collect()
            }
            Cmd::Mcp | Cmd::Docs | Cmd::Hook(_) => argv[1..]
                .iter()
                .map(|a| expand_plugin_dir(a, &dir))
                .collect(),
            _ => argv[1..]
                .iter()
                .map(|a| OsString::from(a.replace("{plugin_dir}", &plugin_dir)))
                .collect(),
        };
        let cwd = if daemon { dir.clone() } else { cwd.into() };
        if uses_mcp_run && argv[0] == "{binary}" {
            let binary = mcp_binary.ok_or_else(|| {
                other(format!(
                    "{} has no MCP binary for {}",
                    m.name,
                    crate::update::platform()
                ))
            })?;
            return Ok(SpecReady::Binary {
                binary,
                args,
                cwd,
                env,
                redact,
            });
        }
        let run = start
            .take()
            .ok_or_else(|| other("Plugin spec starter was already consumed"))?;
        let out = run(
            proc::Spec {
                program: program(&dir, &argv[0], path.unwrap_or_default())?,
                args,
                cwd,
                env,
                temporary_dir: None,
            },
            redact,
        )?;
        Ok(SpecReady::Done(out))
    })?;
    match ready {
        SpecReady::Done(out) => Ok(out),
        SpecReady::Binary {
            binary,
            args,
            cwd,
            env,
            redact,
        } => {
            let program = catalog::ensure_binary(state, &binary, cancel, stop)?;
            let run = start
                .take()
                .ok_or_else(|| other("Plugin spec starter was already consumed"))?;
            run(
                proc::Spec {
                    program,
                    args,
                    cwd,
                    env,
                    temporary_dir: None,
                },
                redact,
            )
        }
    }
}

pub fn has_enabled(settings: &crate::settings::Settings, ws: Option<&str>) -> bool {
    let Some(b) = settings.block::<Block>(BLOCK) else {
        return false;
    };
    b.global.values().any(|e| e.on)
        || ws
            .and_then(|w| b.workspaces.get(w))
            .is_some_and(|m| m.values().any(|e| e.on))
}

fn cmd_timeout(cmd: Cmd<'_>) -> Duration {
    match cmd {
        Cmd::Install | Cmd::Teardown => WORKTREE_CMD_TIMEOUT,
        _ => CMD_TIMEOUT,
    }
}

pub fn execute(
    state: &AppState,
    p: &Plugin,
    cmd: Cmd<'_>,
    cwd: &Path,
    confirmed: Option<(&Path, &[OsString])>,
    cancel: &Cancel,
) -> Result<Output> {
    execute_timed(state, p, cmd, cwd, confirmed, cmd_timeout(cmd), cancel)
}

fn execute_timed(
    state: &AppState,
    p: &Plugin,
    cmd: Cmd<'_>,
    cwd: &Path,
    confirmed: Option<(&Path, &[OsString])>,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<Output> {
    let started = Instant::now();
    let mut argv = String::new();
    let mut redact = Vec::new();
    let spawned = with_spec_inner(state, p, cmd, cwd, cancel, None, |spec, r| {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        if confirmed.is_some_and(|(program, args)| program != spec.program || args != spec.args) {
            return Err(other("Plugin command changed. Try again."));
        }
        argv = format_argv(&spec.program, &spec.args);
        redact = r;
        Proc::spawn(&spec)
    });
    let redactions = |existing: &[String]| {
        if existing.is_empty() {
            log::redactions(state, &p.scope, &p.manifest.id)
        } else {
            existing.to_vec()
        }
    };
    let process = match spawned {
        Ok(process) => process,
        Err(e) => {
            if !matches!(e, Error::Cancelled) {
                log::line(
                    state,
                    &p.scope,
                    &p.manifest.id,
                    &format!("error: {e}"),
                    &redactions(&redact),
                );
            }
            return Err(e);
        }
    };
    let result = collect(process, None, timeout, cancel);
    let ms = started.elapsed().as_millis();
    let r = redactions(&redact);
    match &result {
        Ok(out) => {
            let status = out
                .code
                .map_or_else(|| "stopped".into(), |c| format!("exit {c}"));
            log::line(
                state,
                &p.scope,
                &p.manifest.id,
                &format!("run {argv} -> {status} ({ms}ms)"),
                &r,
            );
            let stderr = out.stderr.trim();
            if !stderr.is_empty() {
                log::line(
                    state,
                    &p.scope,
                    &p.manifest.id,
                    &format!("stderr: {stderr}"),
                    &r,
                );
            }
        }
        Err(e) => {
            log::line(
                state,
                &p.scope,
                &p.manifest.id,
                &format!("run {argv} -> error ({ms}ms): {e}"),
                &r,
            );
        }
    }
    result
}

pub fn execute_hook(
    state: &AppState,
    p: &Plugin,
    hook: &str,
    cwd: &Path,
    stdin: Vec<u8>,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<Output> {
    let process = with_spec(state, p, Cmd::Hook(hook), cwd, |spec| {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        Proc::spawn(&spec)
    })?;
    collect(process, Some(stdin), timeout, cancel)
}

pub(super) fn format_argv(program: &Path, args: &[OsString]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(program.display().to_string());
    parts.extend(args.iter().map(|a| a.to_string_lossy().into_owned()));
    parts.join(" ")
}

/// Runs `spec` with stdin closed to its exit, or until `cancel`; past `MAX` of stdout it is ended.
pub fn run(spec: &proc::Spec, cancel: &Cancel) -> Result<Output> {
    collect(Proc::spawn(spec)?, None, CMD_TIMEOUT, cancel)
}

fn collect(
    mut p: Proc,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<Output> {
    match (stdin, p.stdin.take()) {
        (Some(input), Some(mut pipe)) => {
            std::thread::spawn(move || {
                _ = pipe.write_all(&input);
            });
        }
        (_, pipe) => drop(pipe),
    }
    let mut stdout = p.stdout.take().ok_or_else(|| other("No stdout"))?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = vec![];
        let read = (&mut stdout).take(MAX + 1).read_to_end(&mut out);
        _ = tx.send(read.map(|_| out));
    });
    let deadline = Instant::now() + timeout;
    let cancelled = || cancel.load(Ordering::SeqCst);
    let timed_out = || Instant::now() >= deadline;
    let read = loop {
        match rx.recv_timeout(TICK) {
            _ if cancelled() => break Err(Error::Cancelled),
            _ if timed_out() => break Err(other("Plugin command timed out")),
            Ok(read) => break read.map_err(Error::from),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break Err(other("No stdout")),
        }
    };
    let out = read.and_then(|out| match out.len() as u64 > MAX {
        true => Err(other(format!("It printed more than {} MB", MAX >> 20))),
        false => Ok(out),
    });
    if out.is_err() {
        p.kill();
    }
    let stdout = out?;
    let status = loop {
        if cancelled() {
            p.kill();
            return Err(Error::Cancelled);
        }
        if timed_out() {
            p.kill();
            return Err(other("Plugin command timed out"));
        }
        if let Some(status) = p.wait(TICK) {
            break status;
        }
    };
    Ok(Output {
        stdout,
        stderr: p.stderr_after_exit(),
        code: status.code(),
    })
}

pub struct HookRun<'a> {
    pub event: &'a str,
    pub hook: &'a str,
    pub exit: Option<i32>,
    pub duration_ms: u64,
    pub detail: Option<&'a str>,
}

pub fn log_hook_run(
    state: &AppState,
    scope: &Scope,
    plugin_id: &str,
    run: HookRun<'_>,
) -> Result<()> {
    let ts = chrono::DateTime::from_timestamp(crate::os::now(), 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| "0".into());
    let status = match run.exit {
        Some(code) => format!("exit {code}"),
        None => "failed".into(),
    };
    let line = match run.detail.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => format!(
            "{ts}  {}  {}  {status}  {}ms  {d}",
            run.event, run.hook, run.duration_ms
        ),
        None => format!(
            "{ts}  {}  {}  {status}  {}ms",
            run.event, run.hook, run.duration_ms
        ),
    };
    append_log(state, scope, plugin_id, &line)
}

pub fn append_log(state: &AppState, scope: &Scope, plugin_id: &str, line: &str) -> Result<()> {
    log::append_plain(state, scope, plugin_id, line)
}

pub fn read_log(state: &AppState, scope: &Scope, plugin_id: &str) -> Result<Vec<String>> {
    Ok(log::read(state, scope, plugin_id)?
        .lines()
        .map(String::from)
        .collect())
}

fn other(why: impl Into<String>) -> Error {
    Error::Other(why.into())
}

fn live(state: &AppState, scope: &Scope) -> bool {
    match scope {
        Scope::Global => true,
        Scope::Workspace(ws) => {
            valid(ws) && state.get_settings().workspaces.iter().any(|w| w.id == *ws)
        }
    }
}

fn root(state: &AppState, scope: &Scope) -> Result<PathBuf> {
    let dir = match scope {
        Scope::Global => state.config_dir.join("plugins"),
        Scope::Workspace(ws) if live(state, scope) => {
            state.data_dir.join("workspaces").join(ws).join("plugins")
        }
        Scope::Workspace(ws) => return Err(other(format!("No workspace {ws}"))),
    };
    store::real_root(&dir)
}

/// `p`'s folder, from its scope and id rather than `p.dir`.
fn home(state: &AppState, p: &Plugin) -> Result<PathBuf> {
    let id = &p.manifest.id;
    if Path::new(id).file_name() != Some(id.as_ref()) {
        return Err(other(format!("{id:?} is not a plugin")));
    }
    Ok(root(state, &p.scope)?.join(id))
}

fn scan(state: &AppState, scope: &Scope) -> Result<Vec<Plugin>> {
    let root = root(state, scope)?;
    let mut plugins = match fs::read_dir(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        dirs => {
            let names = dirs?.filter_map(|e| e.ok()?.file_name().into_string().ok());
            // A dot is no id's: the staging and trash folders of installs and removes.
            names
                .filter(|n| !n.starts_with('.'))
                .filter_map(|n| {
                    let dir = root.join(&n);
                    if fs::symlink_metadata(dir.join("plugin.toml")).is_err() {
                        let msg = format!("skipped {}: no plugin.toml", dir.display());
                        log::note_once(state, dir, &msg);
                        return None;
                    }
                    Some(plugin(state, scope, &root, &n))
                })
                .collect()
        }
    };
    let devs: Vec<_> = state
        .plugin_dev
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|((s, _), _)| s == scope)
        .map(|((_, id), entry)| (id.clone(), entry.clone()))
        .collect();
    for (id, entry) in devs {
        if !plugins.iter().any(|p| p.manifest.id == id) {
            plugins.push(dev_plugin(scope, &id, &entry));
        }
    }
    plugins.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    Ok(plugins)
}

fn dev_plugin(scope: &Scope, id: &str, entry: &DevEntry) -> Plugin {
    let (manifest, hash, state) = match load_dev(&entry.dir, id) {
        Ok((m, hash)) => {
            let state = if entry.on { State::On } else { State::Off };
            (m, hash, state)
        }
        Err(e) => (
            Manifest {
                id: id.into(),
                ..Default::default()
            },
            String::new(),
            State::Broken(e.to_string()),
        ),
    };
    Plugin {
        manifest,
        scope: scope.clone(),
        dir: entry.dir.clone(),
        hash,
        state,
        shadowed: false,
        git: None,
        dev: true,
        from_catalog: false,
        has_source: false,
        settings: entry.settings.clone(),
    }
}

fn load_dev(dir: &Path, expected_id: &str) -> Result<(Manifest, String)> {
    let (files, links) = store::read_source(dir, MAX)?;
    let m = manifest(&files, &links)?;
    if m.id != expected_id {
        return Err(other(format!(
            "plugin.toml id changed from {expected_id} to {}",
            m.id
        )));
    }
    Ok((m, store::hash(&files, &links)))
}

fn plugin(state: &AppState, scope: &Scope, root: &Path, name: &str) -> Plugin {
    let dir = root.join(name);
    let entry = entry(state, scope, name);
    let (manifest, hash, state) = match load(&dir) {
        Ok((m, hash, consent)) => {
            let state = match entry.on {
                false => State::Off,
                true if consent && entry.hash.as_ref() != Some(&hash) => State::Consent,
                true => State::On,
            };
            (m, hash, state)
        }
        Err(e) => {
            let m = Manifest {
                id: name.into(),
                ..Default::default()
            };
            (m, String::new(), State::Broken(e.to_string()))
        }
    };
    Plugin {
        manifest,
        scope: scope.clone(),
        dir,
        hash,
        state,
        shadowed: false,
        git: match &entry.source {
            Some(Source::Git(git)) => Some(git.clone()),
            _ => None,
        },
        dev: false,
        from_catalog: matches!(&entry.source, Some(Source::Folder(s)) if s == catalog::CATALOG_SOURCE),
        has_source: entry.source.is_some(),
        settings: setting_values(&entry.settings),
    }
}

fn entry(state: &AppState, scope: &Scope, id: &str) -> Entry {
    let block = state.get_settings().block::<Block>(BLOCK);
    (block.unwrap_or_default().entries(scope).remove(id)).unwrap_or_default()
}

/// Edits one entry; a workspace that is gone loses its entries here.
fn change(
    settings: &crate::sessions::Lock<'_>,
    scope: &Scope,
    id: &str,
    edit: impl FnOnce(&mut Option<Entry>),
) -> Result<()> {
    let s = settings.core.get_settings();
    if s.other.contains_key(BLOCK) && s.block::<Block>(BLOCK).is_none() {
        return Err(other("The plugins block of settings.json is not valid"));
    }
    let live: BTreeSet<_> = s.workspaces.into_iter().map(|w| w.id).collect();
    let apply = |b: &mut Block| {
        let entries = b.entries(scope);
        let mut e = entries.remove(id);
        edit(&mut e);
        entries.extend(e.map(|e| (id.to_string(), e)));
        b.workspaces
            .retain(|ws, e| live.contains(ws) && !e.is_empty());
    };
    settings.change_block(BLOCK, apply).map(drop)
}

/// The folder's manifest, hash and whether it needs consent; refused if its folder is not named by its id.
fn load(dir: &Path) -> Result<(Manifest, String, bool)> {
    let (files, links) = store::read_capped(dir, MAX)?;
    let m = manifest(&files, &links)?;
    if dir.file_name() != Some(m.id.as_ref()) {
        return Err(other(format!("Its folder is not named {}", m.id)));
    }
    let consent = needs_consent(&m, &files, &links);
    Ok((m, store::hash(&files, &links), consent))
}

fn needs_consent(m: &Manifest, files: &Files, links: &Links) -> bool {
    m.commands().next().is_some()
        || files.keys().chain(links.keys()).any(|path| {
            matches!(
                path.components().next(),
                Some(Component::Normal(s))
                    if s.eq_ignore_ascii_case("skills") || s.eq_ignore_ascii_case("playbooks")
            )
        })
}

fn manifest(files: &Files, links: &Links) -> Result<Manifest> {
    let text = files.get(Path::new("plugin.toml"));
    let text = text.ok_or_else(|| other("No plugin.toml in the folder"))?;
    let text = std::str::from_utf8(text).map_err(|_| other("plugin.toml is not UTF-8"))?;
    let bad = |e: toml::de::Error| other(format!("plugin.toml: {}", e.message()));
    let raw: toml::Table = toml::from_str(text).map_err(bad)?;
    let version = match raw.get("detached").and_then(toml::Value::as_integer) {
        Some(v @ (1 | 2)) => v,
        Some(3..) => return Err(other("This plugin needs a newer Detached")),
        _ => return Err(other("plugin.toml needs detached = 1 or 2")),
    };
    let m: Manifest = toml::from_str(text).map_err(bad)?;
    if let Some(t) = &m.tracker
        && t.run.is_none()
    {
        return Err(other("[tracker] needs run"));
    }
    if version < 2 && (m.mcp.is_some() || m.docs.is_some() || !m.secrets.is_empty()) {
        return Err(other("[mcp], [docs] and [[secrets]] require detached = 2"));
    }
    if let Some(profile) = m.worktree.as_ref().and_then(|w| w.profile.as_deref()) {
        crate::secrets::check_profile(profile)?;
    }
    let has = |rel: &Path| files.contains_key(rel) || links.contains_key(rel);
    id(&m.id)?;
    let mut tabs = BTreeSet::new();
    for t in &m.tabs {
        id(&t.id)?;
        if !tabs.insert(&t.id) {
            return Err(other(format!("Two tabs are {}", t.id)));
        }
        if t.source.is_some() == t.tui.is_some() {
            return Err(other(format!("Tab {} needs one of source and tui", t.id)));
        }
        if t.tui.is_some()
            && !(t.columns.is_empty()
                && t.actions.is_empty()
                && t.detail.is_none()
                && t.url.is_none()
                && t.poll_secs.is_none())
        {
            return Err(other(format!(
                "Tab {}: a TUI has no columns, actions, detail, url or poll_secs",
                t.id
            )));
        }
        if t.detail.as_deref().is_some_and(|f| f.trim().is_empty()) {
            return Err(other(format!("Tab {}: detail field cannot be empty", t.id)));
        }
        if t.url.as_deref().is_some_and(|f| f.trim().is_empty()) {
            return Err(other(format!("Tab {}: url field cannot be empty", t.id)));
        }
        if let Some(secs) = t.poll_secs
            && secs < MIN_POLL_SECS
        {
            return Err(other(format!(
                "Tab {}: poll_secs must be at least {MIN_POLL_SECS}",
                t.id
            )));
        }
        let mut actions = BTreeSet::new();
        for a in &t.actions {
            id(&a.id)?;
            if !actions.insert(&a.id) {
                return Err(other(format!("Tab {} has two actions {}", t.id, a.id)));
            }
        }
    }
    let mut global_actions = BTreeSet::new();
    for a in &m.actions {
        id(&a.id)?;
        if !global_actions.insert(&a.id) {
            return Err(other(format!("Two actions are {}", a.id)));
        }
        if tabs.contains(&a.id) {
            return Err(other(format!("Action {} has the same id as a tab", a.id)));
        }
    }
    let mut schedules = BTreeSet::new();
    for s in &m.schedules {
        id(&s.id)?;
        if !schedules.insert(&s.id) {
            return Err(other(format!("Two schedules are {}", s.id)));
        }
        if s.every_secs < MIN_SCHEDULE_SECS {
            return Err(other(format!(
                "Schedule {}: every_secs must be at least {MIN_SCHEDULE_SECS}",
                s.id
            )));
        }
    }
    if m.detached < 2 && !m.hooks.is_empty() {
        return Err(other("Hooks need detached = 2"));
    }
    let mut hooks = BTreeSet::new();
    for h in &m.hooks {
        id(&h.id)?;
        if !hooks.insert(&h.id) {
            return Err(other(format!("Two hooks are {}", h.id)));
        }
        if h.on.is_empty() {
            return Err(other(format!("Hook {} needs at least one event", h.id)));
        }
        for ev in &h.on {
            if !HOOK_EVENTS.contains(&ev.as_str()) {
                return Err(other(format!("Hook {}: unknown event {ev}", h.id)));
            }
        }
    }
    let mcp_run = m.mcp.as_ref().map(|mcp| &mcp.run);
    let has_mcp_binary = m.mcp.as_ref().is_some_and(|mcp| !mcp.binary.is_empty());
    for argv in m.commands() {
        let program = argv.first().ok_or_else(|| other("A command is empty"))?;
        if mcp_run.is_some_and(|r| std::ptr::eq(r, argv)) && program == "{binary}" {
            if !has_mcp_binary {
                return Err(other("{binary} requires [mcp.binary.<target>]"));
            }
            continue;
        }
        if program.contains('{') {
            return Err(other(format!(
                "{program}: a program cannot be a placeholder"
            )));
        }
        if bare(program) {
            continue;
        }
        let rel = inside(program)?;
        if cfg!(windows)
            && !rel
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(other(format!(
                "{program}: on Windows a program in the folder is an .exe"
            )));
        }
        if !has(&rel) {
            return Err(other(format!("{program} is not in the plugin's folder")));
        }
    }
    for theme in &m.themes {
        if !has(&inside(theme)?) {
            return Err(other(format!("{theme} is not in the plugin's folder")));
        }
    }
    let mut secret_names = BTreeSet::new();
    for secret in &m.secrets {
        crate::secrets::check_var_name(&secret.name)?;
        if secret.name.to_ascii_uppercase().starts_with("DETACHED_") {
            return Err(other(format!(
                "{}: plugin secrets cannot start with DETACHED_",
                secret.name
            )));
        }
        if !secret_names.insert(&secret.name) {
            return Err(other(format!("Two secrets are {}", secret.name)));
        }
        if secret.default.as_deref().is_some_and(|d| d.contains('\0')) {
            return Err(other(format!("{} contains a NUL byte.", secret.name)));
        }
    }
    let mut keys = BTreeSet::new();
    for s in &m.settings {
        setting_key(&s.key)?;
        if !keys.insert(&s.key) {
            return Err(other(format!("Two settings are {}", s.key)));
        }
        if s.title.trim().is_empty() {
            return Err(other(format!("Setting {} needs a title", s.key)));
        }
        match s.kind {
            SettingKind::String => {
                if !s.options.is_empty() {
                    return Err(other(format!("Setting {} cannot have options", s.key)));
                }
                if matches!(s.default, Some(SettingValue::Bool(_))) {
                    return Err(other(format!("Setting {} default must be a string", s.key)));
                }
            }
            SettingKind::Bool => {
                if !s.options.is_empty() {
                    return Err(other(format!("Setting {} cannot have options", s.key)));
                }
                if matches!(s.default, Some(SettingValue::String(_))) {
                    return Err(other(format!(
                        "Setting {} default must be a boolean",
                        s.key
                    )));
                }
            }
            SettingKind::Enum => {
                if s.options.is_empty() {
                    return Err(other(format!("Setting {} needs options", s.key)));
                }
                let mut opts = BTreeSet::new();
                for o in &s.options {
                    if o.is_empty() {
                        return Err(other(format!("Setting {} has an empty option", s.key)));
                    }
                    if !opts.insert(o) {
                        return Err(other(format!("Setting {} repeats option {o}", s.key)));
                    }
                }
                if let Some(d) = &s.default
                    && !s.accepts(d)
                {
                    return Err(other(format!(
                        "Setting {} default must be one of its options",
                        s.key
                    )));
                }
            }
        }
    }
    if let Some(mcp) = &m.mcp {
        if let Some(prefix) = &mcp.prefix
            && (!valid(prefix) || prefix.len() > mcp::MAX_PREFIX)
        {
            return Err(other(format!(
                "{prefix:?} is not an MCP prefix: a-z, 0-9 and -, at most {}",
                mcp::MAX_PREFIX
            )));
        }
        check_runner(&mcp.run, "[mcp]")?;
        let prefix = m.mcp_prefix();
        if let Some(tools) = &mcp.tools {
            for tool in tools {
                if tool.is_empty() {
                    return Err(other("An [mcp] tools entry cannot be empty"));
                }
                mcp::check_exposed_name(prefix, tool)?;
            }
        }
        for tool in &mcp.always_confirm {
            if tool.is_empty() {
                return Err(other("An [mcp] always_confirm entry cannot be empty"));
            }
        }
        for (target, bin) in &mcp.binary {
            if target.is_empty() {
                return Err(other("An [mcp.binary] target cannot be empty"));
            }
            if bin.url.is_empty() {
                return Err(other(format!("[mcp.binary.{target}] needs a url")));
            }
            if bin.size == 0 {
                return Err(other(format!(
                    "[mcp.binary.{target}] needs a non-zero size"
                )));
            }
            if !catalog::is_valid_sha256(&bin.sha256) {
                return Err(other(format!(
                    "[mcp.binary.{target}] needs a 64-char hex sha256"
                )));
            }
        }
    }
    if let Some(docs) = &m.docs {
        if let Some(run) = &docs.run {
            check_runner(run, "[docs]")?;
        } else if m.mcp.is_none() {
            return Err(other("[docs] needs run or an [mcp] server"));
        }
    }
    Ok(m)
}

fn expand_plugin_dir(arg: &str, dir: &Path) -> OsString {
    if let Some(rest) = arg.strip_prefix("{plugin_dir}") {
        if rest.is_empty() {
            return dir.as_os_str().to_os_string();
        }
        if let Some(rel) = rest.strip_prefix(['/', '\\']) {
            let mut out = dir.to_path_buf();
            for c in Path::new(rel).components() {
                out.push(c);
            }
            return out.into_os_string();
        }
    }
    if arg.contains("{plugin_dir}") {
        return OsString::from(arg.replace("{plugin_dir}", &dir.to_string_lossy()));
    }
    OsString::from(arg)
}

fn check_runner(argv: &[String], section: &str) -> Result<()> {
    let stem = argv
        .first()
        .and_then(|p| Path::new(p).file_stem())
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    if stem.eq_ignore_ascii_case("uvx") {
        let pkg = runner_pkg(
            &argv[1..],
            &["--from"],
            &[
                "--with",
                "--python",
                "-p",
                "--directory",
                "--index-url",
                "--extra-index-url",
            ],
        );
        let pinned = pkg.is_some_and(|s| {
            s.split_once("==")
                .is_some_and(|(n, v)| !n.is_empty() && !v.is_empty() && !v.contains('*'))
        });
        if !pinned {
            let base = pkg
                .and_then(|p| p.split(['=', '<', '>', '!', '~']).next())
                .filter(|n| !n.is_empty())
                .unwrap_or("package");
            return Err(other(format!(
                "Pin the uvx package version in {section} run (e.g. {base}==<version>)"
            )));
        }
    } else if stem.eq_ignore_ascii_case("npx") {
        let pkg = runner_pkg(&argv[1..], &["-p", "--package"], &["-c", "--call"]);
        let pinned = pkg.is_some_and(|s| {
            s.rsplit_once('@')
                .is_some_and(|(n, v)| !n.is_empty() && is_pinned_semver(v))
        });
        if !pinned {
            let base = pkg
                .map(|p| match p.rsplit_once('@') {
                    Some((n, _)) if !n.is_empty() => n,
                    _ => p,
                })
                .filter(|n| !n.is_empty() && *n != "@")
                .unwrap_or("package");
            return Err(other(format!(
                "Pin the npx package version in {section} run (e.g. {base}@<version>)"
            )));
        }
    }
    Ok(())
}

fn is_pinned_semver(v: &str) -> bool {
    let core = v.split_once(['-', '+']).map_or(v, |(c, _)| c);
    let mut parts = core.split('.');
    let digits =
        |p: Option<&str>| p.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    digits(parts.next())
        && digits(parts.next())
        && digits(parts.next())
        && parts.next().is_none()
        && !v
            .bytes()
            .any(|b| b.is_ascii_whitespace() || matches!(b, b'|' | b'<' | b'>' | b'*'))
}

fn runner_pkg<'a>(args: &'a [String], pkg_flags: &[&str], value_flags: &[&str]) -> Option<&'a str> {
    let mut positional = None;
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let arg = args[i].as_str();
        if !end_opts && arg == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if !end_opts {
            if let Some(val) = pkg_flags
                .iter()
                .find_map(|f| arg.strip_prefix(&format!("{f}=")))
            {
                return Some(val);
            }
            if pkg_flags.contains(&arg) {
                return args.get(i + 1).map(String::as_str);
            }
            if value_flags.contains(&arg) {
                i += 2;
                continue;
            }
            if arg.starts_with('-') {
                i += 1;
                continue;
            }
        }
        positional.get_or_insert(arg);
        i += 1;
    }
    positional
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut back) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            pi += 1;
            back = ti;
        } else if let Some(s) = star {
            pi = s + 1;
            back += 1;
            ti = back;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

pub(crate) fn setting_key(k: &str) -> Result<()> {
    let mut bytes = k.bytes();
    let ok = (1..=40).contains(&k.len())
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    match ok {
        true => Ok(()),
        false => Err(other(format!(
            "{k:?} is not a setting key: a-z, 0-9 and _, starting with a-z, at most 40"
        ))),
    }
}

pub(crate) fn id(id: &str) -> Result<()> {
    match valid(id) {
        true => Ok(()),
        false => Err(other(format!(
            "{id:?} is not an id: a-z, 0-9 and -, at most 40"
        ))),
    }
}

pub(crate) fn valid(id: &str) -> bool {
    let char = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (1..=40).contains(&id.len()) && id.bytes().all(char)
}

fn bare(program: &str) -> bool {
    Path::new(program).file_name() == Some(program.as_ref())
}

/// `path` relative to the plugin's folder, which it may not leave.
fn inside(path: &str) -> Result<PathBuf> {
    let mut rel = PathBuf::new();
    for c in Path::new(path).components() {
        match c {
            Component::Normal(c) => rel.push(c),
            Component::CurDir => {}
            _ => return Err(other(format!("{path} leaves the plugin's folder"))),
        }
    }
    Ok(rel)
}

/// A bare name on `path`, else the file in the plugin's folder.
fn program(dir: &Path, name: &str, path: &OsStr) -> Result<PathBuf> {
    if !bare(name) {
        return Ok(dir.join(inside(name)?));
    }
    let found = crate::env::which(name, &path.to_string_lossy());
    found.ok_or_else(|| other(format!("{name} is not on PATH")))
}

static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([A-Za-z0-9_-]+)\}").unwrap());

/// `run` with each `{key}` replaced once inside its argument; a value is never the program nor,
/// unless after a literal `--`, an option.
fn fill(run: &[String], lookup: impl Fn(&str) -> Result<String>) -> Result<Vec<String>> {
    let mut dashed = false;
    let mut argv = vec![run[0].clone()];
    for arg in &run[1..] {
        let Some(first) = KEY.find(arg) else {
            dashed |= arg == "--";
            argv.push(arg.clone());
            continue;
        };
        let check_option = &arg[first.start()..first.end()] != "{plugin_dir}";
        let filled = substitute_with(arg, &lookup)?;
        // Windows tools take `/x` as an option too.
        let option = filled.starts_with('-') || cfg!(windows) && filled.starts_with('/');
        if first.start() == 0 && check_option && option && !dashed {
            return Err(other(format!(
                "{filled} would be an option: put -- before {arg}"
            )));
        }
        argv.push(filled);
    }
    Ok(argv)
}

fn substitute_with(text: &str, lookup: &impl Fn(&str) -> Result<String>) -> Result<String> {
    if !KEY.is_match(text) {
        return Ok(text.into());
    }
    let mut err = None;
    let filled = KEY
        .replace_all(text, |c: &Captures| match lookup(&c[1]) {
            Ok(v) => v,
            Err(e) => {
                err.get_or_insert(e);
                String::new()
            }
        })
        .into_owned();
    if let Some(e) = err {
        return Err(e);
    }
    Ok(filled)
}

fn row_lookup<'a>(
    row: Option<&'a Row>,
    plugin_dir: Option<&'a str>,
) -> impl Fn(&str) -> Result<String> + 'a {
    move |key| {
        if let Some(dir) = plugin_dir
            && key == "plugin_dir"
        {
            return Ok(dir.to_string());
        }
        let row = row.ok_or_else(|| other("This action needs a row"))?;
        match row.get(key) {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(v @ (Value::Number(_) | Value::Bool(_))) => Ok(v.to_string()),
            _ => Err(other(format!(
                "The row's {key} is not a text, a number or a boolean"
            ))),
        }
    }
}

fn context_lookup<'a>(
    ctx: &'a ActionContext,
    plugin_dir: &'a Path,
) -> impl Fn(&str) -> Result<String> + 'a {
    move |key| match key {
        "repo" => ctx
            .repo
            .as_ref()
            .map(|p| p.display().to_string())
            .ok_or_else(|| other("This action needs a repository")),
        "branch" => {
            if ctx.repo.is_none() {
                return Err(other("This action needs a repository"));
            }
            ctx.branch
                .clone()
                .ok_or_else(|| other("The repository has no current branch"))
        }
        "head" => {
            if ctx.repo.is_none() {
                return Err(other("This action needs a repository"));
            }
            ctx.head
                .clone()
                .ok_or_else(|| other("The repository has no commits yet"))
        }
        "plugin_dir" => Ok(plugin_dir.display().to_string()),
        _ => Err(other(format!("Unknown placeholder {{{key}}}"))),
    }
}

/// What a defined process gets, the login env and core's, without any `DETACHED_*`, plus
/// `PLUGIN_OPT_<KEY>` for declared settings; a TUI also gets `TERM` and `COLORTERM`.
fn env(
    state: &AppState,
    tui: bool,
    defs: &[SettingDef],
    saved: &BTreeMap<String, SettingValue>,
) -> Vec<(String, OsString)> {
    let env = state.env();
    // Windows' names are case-blind: one spelling each, or the last of two would win.
    let key = |k: String| {
        if cfg!(windows) {
            k.to_ascii_uppercase()
        } else {
            k
        }
    };
    let parent = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v)));
    let login = env.login.iter().map(|(k, v)| (k.clone(), v.into()));
    let path = [("PATH".to_string(), env.path.clone().into())];
    let core = env.vars.iter().map(|(k, v)| (k.clone(), v.into()));
    let mut all: BTreeMap<String, OsString> = (parent.chain(login).chain(path).chain(core))
        .map(|(k, v)| (key(k), v))
        .collect();
    if tui {
        all.insert("TERM".into(), "xterm-256color".into());
        all.insert("COLORTERM".into(), "truecolor".into());
    }
    // Absolute entries only, so neither the program nor what it runs comes from the cwd.
    if let Some(path) = all.get_mut("PATH") {
        let dirs: Vec<_> = std::env::split_paths(path)
            .filter(|d| d.is_absolute())
            .collect();
        *path = std::env::join_paths(dirs).unwrap_or_default();
    }
    if cfg!(windows) {
        all.insert("NODEFAULTCURRENTDIRECTORYINEXEPATH".into(), "1".into());
    }
    all.retain(|k, _| !k.to_ascii_uppercase().starts_with("DETACHED_"));
    for (k, v) in setting_env_from(defs, saved) {
        all.insert(key(k), v.into());
    }
    all.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use serde_json::json;
    use std::env::consts::EXE_SUFFIX;
    use std::sync::Arc;

    const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/plugins");
    const HEAD: &str = "detached = 1\nid = \"p\"\nname = \"P\"\n";

    /// A sandbox whose PATH is `bin`, with `fake_pg` there as `pg-dev`.
    fn sandbox() -> Sandbox {
        let sb = Sandbox::new();
        let bin = sb.path("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(
            crate::testutil::fake_pg(),
            bin.join(format!("pg-dev{EXE_SUFFIX}")),
        )
        .unwrap();
        sb.state.env.write().unwrap().path = bin.display().to_string();
        sb
    }

    /// `src/<name>`, a copy of the fixture's folder `name`.
    fn fixture(sb: &Sandbox, name: &str) -> PathBuf {
        let from = Path::new(FIXTURE).join(name).canonicalize().unwrap();
        let (files, links) = store::read(&from, false).unwrap();
        fs::create_dir_all(sb.path("src")).unwrap();
        let to = sb.path("src").canonicalize().unwrap().join(name);
        store::copy(&from, &to, &files, &links).unwrap();
        to
    }

    /// `src/<id>` holding `plugin.toml` with `HEAD` under that id and `rest`.
    fn folder(sb: &Sandbox, id: &str, rest: &str) -> PathBuf {
        let dir = sb.path("src").join(id);
        let head = HEAD.replace("\"p\"", &format!("{id:?}"));
        put(&dir.join("plugin.toml"), &format!("{head}{rest}"));
        dir
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn find(sb: &Sandbox, ws: Option<&str>, scope: &Scope, id: &str) -> Plugin {
        let all = list(&sb.state, ws).unwrap();
        (all.into_iter()
            .find(|p| p.scope == *scope && p.manifest.id == id))
        .unwrap()
    }

    /// Installed globally from `from`, on and accepted.
    fn ready(sb: &Sandbox, from: &Path) -> Plugin {
        let p = install(&sb.state, from, &Scope::Global).unwrap();
        set_on(&sb.state, &p, true).unwrap();
        accept(&sb.state, &p).unwrap();
        find(sb, None, &Scope::Global, &p.manifest.id)
    }

    fn block(sb: &Sandbox) -> Value {
        sb.state
            .get_settings()
            .other
            .get(BLOCK)
            .cloned()
            .unwrap_or_default()
    }

    fn row(v: Value) -> Row {
        v.as_object().unwrap().clone()
    }

    fn go(sb: &Sandbox, p: &Plugin, cmd: Cmd) -> Result<Output> {
        run(&spec(&sb.state, p, cmd, sb.dir.path())?, &Cancel::default())
    }

    fn err<T>(r: Result<T>) -> String {
        r.err().expect("refused").to_string()
    }

    fn parse(toml: &str, files: &[&str]) -> Result<Manifest> {
        let mut all: Files = files.iter().map(|f| (PathBuf::from(f), vec![])).collect();
        all.insert("plugin.toml".into(), toml.into());
        manifest(&all, &Links::new())
    }

    #[test]
    fn update_keeps_the_install_on_and_requests_consent_to_the_new_copy() {
        let sb = sandbox();
        let src = fixture(&sb, "local-postgres");
        let installed = ready(&sb, &src);
        put(&src.join("themes/dusk.json"), r#"{"name":"Changed"}"#);
        update(&sb.state, &installed, &src).unwrap();
        let p = find(&sb, None, &Scope::Global, "local-postgres");
        assert_eq!(p.state, State::Consent);
        assert!(accept(&sb.state, &installed).is_err());
        assert!(go(&sb, &p, Cmd::Source("databases")).is_err());
        accept(&sb.state, &p).unwrap();
        assert_eq!(
            find(&sb, None, &Scope::Global, "local-postgres").state,
            State::On
        );
    }

    #[test]
    fn a_manifest_parses_whole_and_a_bad_one_is_refused_with_why() {
        let dir = Path::new(FIXTURE)
            .join("local-postgres")
            .canonicalize()
            .unwrap();
        let (files, links) = store::read(&dir, false).unwrap();
        let drop = Action {
            id: "drop".into(),
            title: "Drop".into(),
            run: ["pg-dev", "drop", "--", "{name}"].map(String::from).into(),
            confirm: Some("Drop {name}? Its data is gone.".into()),
        };
        let column = |k: &str, t: &str| (k.to_string(), t.to_string());
        let want = Manifest {
            detached: 1,
            id: "local-postgres".into(),
            name: "Local Postgres".into(),
            description: "Databases of pg-dev.".into(),
            version: "0.1.0".into(),
            worktree: None,
            tracker: None,
            mcp: None,
            docs: None,
            secrets: vec![],
            hooks: vec![],
            settings: vec![],
            themes: vec!["themes/dusk.json".into()],
            actions: vec![],
            schedules: vec![],
            tabs: vec![
                Tab {
                    id: "databases".into(),
                    title: "Databases".into(),
                    source: Some(["pg-dev", "list", "--json"].map(String::from).into()),
                    columns: vec![
                        column("name", "Database"),
                        column("owner", "User"),
                        column("size", "Size"),
                    ],
                    actions: vec![drop],
                    tui: None,
                    detail: None,
                    url: None,
                    poll_secs: None,
                },
                Tab {
                    id: "psql".into(),
                    title: "psql".into(),
                    source: None,
                    columns: vec![],
                    actions: vec![],
                    tui: Some(vec!["psql".into()]),
                    detail: None,
                    url: None,
                    poll_secs: None,
                },
            ],
        };
        assert_eq!(manifest(&files, &links).unwrap(), want);

        let tab =
            |id: &str, body: &str| format!("[[tabs]]\nid = \"{id}\"\ntitle = \"T\"\n{body}\n");
        let up = if cfg!(windows) {
            "bin/up.exe"
        } else {
            "bin/up"
        };
        let refused = [
            (format!("{HEAD}colour = 1"), "unknown field `colour`"),
            (HEAD.replace("= 1", "= 3"), "needs a newer Detached"),
            (HEAD.replace("detached = 1\n", ""), "needs detached = 1"),
            (
                HEAD.replace("\"p\"", "\"Bad_Id\""),
                "\"Bad_Id\" is not an id",
            ),
            (
                HEAD.replace("\"p\"", &format!("{:?}", "a".repeat(41))),
                "is not an id",
            ),
            (
                format!(
                    "{HEAD}{}{}",
                    tab("t", "tui = [\"a\"]"),
                    tab("t", "tui = [\"b\"]")
                ),
                "Two tabs are t",
            ),
            (
                format!("{HEAD}{}", tab("t", "source = [\"a\"]\ntui = [\"b\"]")),
                "needs one of source and tui",
            ),
            (
                format!("{HEAD}{}", tab("t", "")),
                "needs one of source and tui",
            ),
            (
                format!("{HEAD}{}", tab("T", "tui = [\"a\"]")),
                "\"T\" is not an id",
            ),
            (
                format!(
                    "{HEAD}{}[[tabs.actions]]\nid = \"a\"\ntitle = \"A\"\nrun = [\"{{name}}\"]\n",
                    tab("t", "source = [\"a\"]")
                ),
                "a program cannot be a placeholder",
            ),
            (
                format!("{HEAD}{}", tab("t", "source = [\"/bin/sh\"]")),
                "leaves the plugin's folder",
            ),
            (
                format!("{HEAD}{}", tab("t", "source = [\"../up\"]")),
                "leaves the plugin's folder",
            ),
            (
                format!("{HEAD}{}", tab("t", &format!("source = [\"{up}\"]"))),
                "is not in the plugin's folder",
            ),
            (
                format!("{HEAD}themes = [\"dusk.json\"]"),
                "dusk.json is not in the plugin's folder",
            ),
        ];
        for (toml, why) in refused {
            let got = err(parse(&toml, &[]));
            assert!(got.contains(why), "{toml}\n{got}");
        }
        let program = format!("{HEAD}{}", tab("t", &format!("source = [\"{up}\"]")));
        assert!(parse(&program, &[up]).is_ok());
    }

    #[test]
    fn v2_tab_fields_and_schedules_parse_validate_and_require_consent() {
        let toml = r#"
detached = 2
id = "ops"
name = "Ops"

[[tabs]]
id = "alerts"
title = "Alerts"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Alert"]]
detail = "notes"
url = "link"
poll_secs = 15

[[schedules]]
id = "check"
every_secs = 60
run = ["pg-dev", "args", "ok"]
"#;
        let m = parse(toml, &[]).unwrap();
        assert_eq!(m.detached, 2);
        assert_eq!(m.tabs[0].detail.as_deref(), Some("notes"));
        assert_eq!(m.tabs[0].url.as_deref(), Some("link"));
        assert_eq!(m.tabs[0].poll_secs, Some(15));
        assert_eq!(
            m.schedules,
            vec![Schedule {
                id: "check".into(),
                every_secs: 60,
                run: ["pg-dev", "args", "ok"].map(String::from).into(),
            }]
        );
        assert_eq!(m.commands().count(), 2);

        let v2 = "detached = 2\nid = \"p\"\nname = \"P\"\n";
        let tab = |body: &str| format!("{v2}[[tabs]]\nid = \"t\"\ntitle = \"T\"\n{body}\n");
        let sched = |id: &str, every: u64, run: &str| {
            format!("[[schedules]]\nid = \"{id}\"\nevery_secs = {every}\nrun = {run}\n")
        };
        let refused = [
            (
                tab("source = [\"a\"]\npoll_secs = 9"),
                "poll_secs must be at least 10",
            ),
            (tab("source = [\"a\"]\ndetail = \" \""), "detail field"),
            (tab("source = [\"a\"]\nurl = \"\""), "url field"),
            (
                tab("tui = [\"a\"]\ndetail = \"body\""),
                "a TUI has no columns",
            ),
            (tab("tui = [\"a\"]\nurl = \"link\""), "a TUI has no columns"),
            (tab("tui = [\"a\"]\npoll_secs = 10"), "a TUI has no columns"),
            (
                format!("{v2}{}", sched("s", 59, "[\"a\"]")),
                "every_secs must be at least 60",
            ),
            (
                format!(
                    "{v2}{}{}",
                    sched("s", 60, "[\"a\"]"),
                    sched("s", 60, "[\"b\"]")
                ),
                "Two schedules are s",
            ),
            (
                format!("{v2}{}", sched("Bad", 60, "[\"a\"]")),
                "\"Bad\" is not an id",
            ),
            (
                format!("{v2}{}", sched("s", 60, "[]")),
                "A command is empty",
            ),
        ];
        for (input, why) in refused {
            let got = err(parse(&input, &[]));
            assert!(got.contains(why), "{input}\n{got}");
        }

        let sb = sandbox();
        assert!(!any_enabled(&sb.state.get_settings()));
        let dir = folder(
            &sb,
            "sched-only",
            "[[schedules]]\nid = \"ping\"\nevery_secs = 60\nrun = [\"pg-dev\", \"args\", \"hi\"]\n",
        );
        let p = install(&sb.state, &dir, &Scope::Global).unwrap();
        assert!(!any_enabled(&sb.state.get_settings()));
        set_on(&sb.state, &p, true).unwrap();
        assert!(any_enabled(&sb.state.get_settings()));
        let pending = find(&sb, None, &Scope::Global, "sched-only");
        assert_eq!(pending.state, State::Consent);
        assert!(go(&sb, &pending, Cmd::Schedule("ping")).is_err());
        accept(&sb.state, &pending).unwrap();
        let active = find(&sb, None, &Scope::Global, "sched-only");
        assert_eq!(active.state, State::On);
        let out = go(&sb, &active, Cmd::Schedule("ping")).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
            json!(["hi"])
        );
        set_on(&sb.state, &active, false).unwrap();
        assert!(!any_enabled(&sb.state.get_settings()));
    }

    #[test]
    fn parse_notice_reads_optional_json_notices_from_stdout() {
        let ok = br#"{"notice":{"level":"warn","title":"CI failed","body":"job test","url":"https://ci.example/1"}}"#;
        assert_eq!(
            parse_notice(ok),
            Some(PluginNotice {
                level: NoticeLevel::Warn,
                title: "CI failed".into(),
                body: Some("job test".into()),
                url: Some("https://ci.example/1".into()),
            })
        );
        assert_eq!(parse_notice(b""), None);
        assert_eq!(parse_notice(b"plain output\n"), None);
        assert_eq!(parse_notice(br#"{"other": 1}"#), None);
        assert_eq!(parse_notice(br#"{"notice":{"title":"   "}}"#), None);
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_a_cmd_is_refused_as_a_path_and_not_found_as_a_bare_name() {
        let toml =
            format!("{HEAD}[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"bin/up.cmd\"]\n");
        assert!(err(parse(&toml, &["bin/up.cmd"])).contains("is an .exe"));
        let sb = sandbox();
        put(&sb.path("bin/tool.cmd"), "@echo hi\r\n");
        let dir = folder(
            &sb,
            "p",
            "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"tool\"]\n",
        );
        let p = ready(&sb, &dir);
        let got = err(spec(&sb.state, &p, Cmd::Source("t"), sb.dir.path()));
        assert!(got.contains("tool is not on PATH"), "{got}");
    }

    #[test]
    fn install_copies_the_folder_without_its_git_off_and_records_its_source() {
        let sb = sandbox();
        let src = fixture(&sb, "local-postgres");
        put(&src.join(".git/HEAD"), "ref: refs/heads/main\n");
        put(&src.join("bin/up"), "#!/bin/sh\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(src.join("bin/up"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let p = install(&sb.state, &src, &Scope::Global).unwrap();
        assert_eq!((p.state.clone(), p.shadowed), (State::Off, false));
        assert_eq!(
            p.dir,
            store::real_root(&sb.path("config/plugins/local-postgres")).unwrap()
        );
        assert!(!p.dir.join(".git").exists());
        assert_eq!(fs::read(p.dir.join("bin/up")).unwrap(), b"#!/bin/sh\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(p.dir.join("bin/up"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111);
        }
        let source = src.canonicalize().unwrap().display().to_string();
        assert_eq!(
            block(&sb),
            json!({"global": {"local-postgres": {"on": false, "source": source}}, "workspaces": {}})
        );
        let (files, links) = store::read_capped(&src.canonicalize().unwrap(), MAX).unwrap();
        assert_eq!(p.hash, store::hash(&files, &links));
    }

    #[test]
    fn a_second_install_of_an_id_and_a_folder_over_8_mb_are_refused_and_leave_nothing() {
        let sb = sandbox();
        let src = fixture(&sb, "local-postgres");
        let first = install(&sb.state, &src, &Scope::Global).unwrap();
        let again = err(install(&sb.state, &src, &Scope::Global));
        assert!(
            again.contains("local-postgres is already installed"),
            "{again}"
        );
        assert_eq!(
            fs::read_dir(first.dir.parent().unwrap()).unwrap().count(),
            1
        );

        let big = folder(&sb, "big", "");
        fs::write(big.join("blob"), vec![0; MAX as usize]).unwrap();
        assert!(err(install(&sb.state, &big, &Scope::Global)).contains("more than 8 MB"));
        assert!(!sb.path("config/plugins/big").exists());
        assert!(block(&sb)["global"].get("big").is_none());

        sb.state.set_block(BLOCK, 5).unwrap();
        let late = folder(&sb, "late", "");
        assert!(err(install(&sb.state, &late, &Scope::Global)).contains("is not valid"));
        assert!(!sb.path("config/plugins/late").exists());
    }

    #[test]
    fn keys_of_a_newer_build_in_the_block_survive_a_save() {
        let sb = sandbox();
        let p = install(&sb.state, &fixture(&sb, "local-postgres"), &Scope::Global).unwrap();
        let mut newer = block(&sb);
        newer["later"] = json!(2);
        newer["global"]["local-postgres"]["later"] = json!(1);
        sb.state.set_block(BLOCK, &newer).unwrap();
        set_on(&sb.state, &p, true).unwrap();
        newer["global"]["local-postgres"]["on"] = json!(true);
        assert_eq!(block(&sb), newer);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_and_a_special_file_are_refused_and_leave_nothing() {
        let sb = sandbox();
        let out = folder(&sb, "out", "");
        put(&sb.path("secret"), "s");
        std::os::unix::fs::symlink(sb.path("secret"), out.join("leak")).unwrap();
        assert!(err(install(&sb.state, &out, &Scope::Global)).contains("must lead inside"));
        let special = folder(&sb, "special", "");
        let fifo = std::ffi::CString::new(special.join("s").to_str().unwrap()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(err(install(&sb.state, &special, &Scope::Global)).contains("special files"));
        assert!(!sb.path("config/plugins").exists());
        assert_eq!(block(&sb), Value::Null);
    }

    #[test]
    fn a_workspace_sees_its_own_plugins_over_the_global_ones_and_no_other_s() {
        let sb = sandbox();
        let (a, b) = (
            sb.state.save_workspace("A".into(), None).unwrap(),
            sb.state.save_workspace("B".into(), None).unwrap(),
        );
        let src = fixture(&sb, "local-postgres");
        install(&sb.state, &src, &Scope::Global).unwrap();
        let own = install(&sb.state, &src, &Scope::Workspace(a.clone())).unwrap();
        assert_eq!(
            own.dir,
            store::real_root(&sb.path(&format!("data/workspaces/{a}/plugins/local-postgres")))
                .unwrap()
        );
        let seen = |ws: Option<&str>| -> Vec<_> {
            let all = list(&sb.state, ws).unwrap();
            all.into_iter().map(|p| (p.scope, p.shadowed)).collect()
        };
        assert_eq!(
            seen(Some(&a)),
            [(Scope::Global, true), (Scope::Workspace(a.clone()), false)]
        );
        assert_eq!(seen(Some(&b)), [(Scope::Global, false)]);
        assert_eq!(seen(None), [(Scope::Global, false)]);

        set_on(&sb.state, &own, true).unwrap();
        sb.state.remove_workspace(a.clone()).unwrap();
        assert_eq!(seen(Some(&a)), [(Scope::Global, false)]);
        assert!(
            err(spec(
                &sb.state,
                &own,
                Cmd::Source("databases"),
                sb.dir.path()
            ))
            .contains("No workspace")
        );
        assert!(block(&sb)["workspaces"].get(&a).is_some());
        set_on(
            &sb.state,
            &find(&sb, None, &Scope::Global, "local-postgres"),
            true,
        )
        .unwrap();
        assert_eq!(block(&sb)["workspaces"], json!({}));
    }

    #[test]
    fn a_command_runs_only_while_its_files_are_the_accepted_ones() {
        let sb = sandbox();
        let themes = folder(&sb, "themes", "themes = [\"t.json\"]\n");
        put(&themes.join("t.json"), "{}");
        let p = install(&sb.state, &themes, &Scope::Global).unwrap();
        set_on(&sb.state, &p, true).unwrap();
        assert_eq!(find(&sb, None, &Scope::Global, "themes").state, State::On);

        let src = fixture(&sb, "local-postgres");
        let p = install(&sb.state, &src, &Scope::Global).unwrap();
        let source = Cmd::Source("databases");
        let refused = |p: &Plugin, why: &str| {
            let got = err(spec(&sb.state, p, source, sb.dir.path()));
            assert!(got.contains(why), "{got}");
        };
        refused(&p, "Local Postgres is off");
        set_on(&sb.state, &p, true).unwrap();
        let p = find(&sb, None, &Scope::Global, "local-postgres");
        assert_eq!(p.state, State::Consent);
        refused(&p, "Local Postgres changed");
        accept(&sb.state, &p).unwrap();
        let seen = find(&sb, None, &Scope::Global, "local-postgres");
        assert_eq!(seen.state, State::On);
        assert!(spec(&sb.state, &seen, source, sb.dir.path()).is_ok());

        put(&p.dir.join("themes/dusk.json"), "{\"name\": \"Changed\"}");
        let changed = find(&sb, None, &Scope::Global, "local-postgres");
        assert_eq!(changed.state, State::Consent);
        refused(&seen, "Local Postgres changed");
        assert!(err(accept(&sb.state, &p)).contains("changed: review it again"));
        accept(&sb.state, &changed).unwrap();
        assert!(spec(&sb.state, &changed, source, sb.dir.path()).is_ok());

        set_on(&sb.state, &changed, false).unwrap();
        assert_eq!(
            find(&sb, None, &Scope::Global, "local-postgres").state,
            State::Off
        );
        refused(&changed, "Local Postgres is off");
        set_on(&sb.state, &changed, true).unwrap();
        assert_eq!(
            find(&sb, None, &Scope::Global, "local-postgres").state,
            State::On
        );
    }

    #[test]
    fn a_row_s_value_stays_one_argument_and_never_an_option_or_a_placeholder() {
        let sb = sandbox();
        let action = |id: &str, run: &str| {
            format!(
                "[[tabs.actions]]\nid = \"{id}\"\ntitle = \"A\"\nrun = [\"pg-dev\", \"args\", {run}]\n"
            )
        };
        let toml = [
            "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"pg-dev\", \"args\", \"{name}\"]\n"
                .to_string(),
            action("one", "\"{name}\""),
            action("bare", "\"{v}\""),
            action("dashed", "\"--\", \"{v}\""),
            action("inside", "\"--name={v}\""),
            action("two", "\"{v}\", \"{other}\""),
        ];
        let p = ready(&sb, &folder(&sb, "args", &toml.concat()));
        let args = |action: &str, row: Value| -> Result<Value> {
            let out = go(
                &sb,
                &p,
                Cmd::Action("t", action, Some(&super::tests::row(row))),
            )?;
            Ok(serde_json::from_slice(&out.stdout).unwrap())
        };
        assert_eq!(
            args("one", json!({"name": "a b; rm -rf /"})).unwrap(),
            json!(["a b; rm -rf /"])
        );
        assert_eq!(args("one", json!({"name": 7})).unwrap(), json!(["7"]));
        assert_eq!(args("one", json!({"name": true})).unwrap(), json!(["true"]));
        let option = err(args("bare", json!({"v": "--all"})));
        assert!(option.contains("--all would be an option"), "{option}");
        let slash = args("bare", json!({"v": "/all"}));
        match cfg!(windows) {
            true => assert!(err(slash).contains("/all would be an option")),
            false => assert_eq!(slash.unwrap(), json!(["/all"])),
        }
        assert_eq!(
            args("dashed", json!({"v": "--all"})).unwrap(),
            json!(["--", "--all"])
        );
        assert_eq!(
            args("inside", json!({"v": "--all"})).unwrap(),
            json!(["--name=--all"])
        );
        let nested = json!({"v": "{other}", "other": "x"});
        assert_eq!(args("two", nested).unwrap(), json!(["{other}", "x"]));
        for v in [
            json!({}),
            json!({"v": null}),
            json!({"v": [1]}),
            json!({"v": {"a": 1}}),
        ] {
            let got = err(args("bare", v));
            assert!(got.contains("The row's v is not"), "{got}");
        }
        assert!(err(go(&sb, &p, Cmd::Action("t", "one", None))).contains("needs a row"));
        let literal = go(&sb, &p, Cmd::Source("t")).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&literal.stdout).unwrap(),
            json!(["{name}"])
        );
    }

    #[test]
    fn a_bare_name_is_found_on_path_s_absolute_entries_alone() {
        let sb = sandbox();
        let p = ready(&sb, &fixture(&sb, "local-postgres"));
        let work = sb.path("work");
        fs::create_dir_all(&work).unwrap();
        fs::copy(
            crate::testutil::fake_pg(),
            work.join(format!("pg-dev{EXE_SUFFIX}")),
        )
        .unwrap();
        let pg = sb.path("bin").join(format!("pg-dev{EXE_SUFFIX}"));
        let program = || spec(&sb.state, &p, Cmd::Source("databases"), &work).map(|s| s.program);
        assert_eq!(program().unwrap(), pg);
        let path = |dirs: &[&Path]| std::env::join_paths(dirs).unwrap().into_string().unwrap();
        sb.state.env.write().unwrap().path = path(&[Path::new("."), &sb.path("bin")]);
        assert_eq!(program().unwrap(), pg);
        let spec = spec(&sb.state, &p, Cmd::Source("databases"), &work).unwrap();
        let child = spec.env.iter().find(|(k, _)| k == "PATH").unwrap();
        assert_eq!(
            child.1,
            sb.path("bin"),
            "the command's own PATH has no relative entry"
        );
        sb.state.env.write().unwrap().path = path(&[Path::new(".")]);
        assert!(err(program()).contains("pg-dev is not on PATH"));
    }

    #[test]
    fn a_command_gets_the_login_env_without_any_detached_name() {
        const CHILD: &str = "PLUGINS_ENV_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let name = "plugins::tests::a_command_gets_the_login_env_without_any_detached_name";
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name])
                .env(CHILD, "1")
                .env("DETACHED_SOCKET", "/tmp/owner.sock")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success() && text.contains("1 passed"),
                "{text}{stderr}"
            );
            return;
        }
        let sb = sandbox();
        {
            let mut env = sb.state.env.write().unwrap();
            let socket = ("DETACHED_SOCKET".to_string(), "/tmp/owner.sock".to_string());
            env.login = Arc::new(vec![("LOGIN_ONLY_TEST".into(), "1".into()), socket.clone()]);
            env.vars.push(socket);
        }
        let tabs = "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"pg-dev\", \"env\"]\n\
            [[tabs]]\nid = \"tui\"\ntitle = \"TUI\"\ntui = [\"pg-dev\", \"env\"]\n";
        let p = ready(&sb, &folder(&sb, "env", tabs));
        let names: Vec<String> =
            serde_json::from_slice(&go(&sb, &p, Cmd::Source("t")).unwrap().stdout).unwrap();
        assert!(names.iter().any(|n| n == "LOGIN_ONLY_TEST"), "{names:?}");
        assert!(names.iter().any(|n| n == CHILD), "{names:?}");
        assert!(
            names.iter().any(|n| n.eq_ignore_ascii_case("PATH")),
            "{names:?}"
        );
        assert!(
            !names
                .iter()
                .any(|n| n.to_ascii_uppercase().starts_with("DETACHED_")),
            "{names:?}"
        );
        let tui = spec(&sb.state, &p, Cmd::Tui("tui"), sb.dir.path()).unwrap();
        let get = |k: &str| tui.env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(
            (get("TERM").unwrap(), get("COLORTERM").unwrap()),
            ("xterm-256color".into(), "truecolor".into())
        );
    }

    #[test]
    fn run_returns_the_output_and_exit_and_ends_a_cancelled_or_flooding_command() {
        let sb = sandbox();
        let dbs = json!([{"name": "shop", "owner": "me", "size": 8192}, {"name": "blog", "owner": "me", "size": 0}]);
        fs::write(sb.path("bin/dbs.json"), dbs.to_string()).unwrap();
        let p = ready(&sb, &fixture(&sb, "local-postgres"));
        let listed = go(&sb, &p, Cmd::Source("databases")).unwrap();
        assert_eq!(
            (
                listed.code,
                serde_json::from_slice::<Value>(&listed.stdout).unwrap()
            ),
            (Some(0), dbs)
        );

        let drop = |name: &str| {
            go(
                &sb,
                &p,
                Cmd::Action("databases", "drop", Some(&row(json!({"name": name})))),
            )
            .unwrap()
        };
        let failed = drop("nosuch");
        assert_eq!(failed.code, Some(1));
        assert!(
            failed.stderr.contains("no database nosuch"),
            "{}",
            failed.stderr
        );
        assert_eq!(drop("shop").code, Some(0));
        let left: Value =
            serde_json::from_slice(&fs::read(sb.path("bin/dbs.json")).unwrap()).unwrap();
        assert_eq!(left, json!([{"name": "blog", "owner": "me", "size": 0}]));

        let sleep = ready(
            &sb,
            &folder(
                &sb,
                "sleep",
                "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"pg-dev\", \"sleep\"]\n",
            ),
        );
        let spec = spec(&sb.state, &sleep, Cmd::Source("t"), sb.dir.path()).unwrap();
        let cancel = Cancel::default();
        let pid = sb.path("bin/sleep.pid");
        let running = std::thread::scope(|s| {
            let r = s.spawn(|| run(&spec, &cancel));
            crate::testutil::eventually("fake_pg sleeps", || pid.exists());
            cancel.store(true, Ordering::SeqCst);
            r.join().unwrap()
        });
        assert!(matches!(running, Err(Error::Cancelled)), "{running:?}");
        let pid = fs::read_to_string(pid).unwrap().parse().unwrap();
        crate::testutil::eventually("fake_pg sleep ends", || !crate::testutil::alive(pid));

        fs::write(
            sb.path("bin/dbs.json"),
            json!([{"name": "x".repeat(MAX as usize)}]).to_string(),
        )
        .unwrap();
        assert!(err(go(&sb, &p, Cmd::Source("databases"))).contains("printed more than 8 MB"));
    }

    #[test]
    fn remove_deletes_the_copy_and_its_entry_and_keeps_the_source() {
        let sb = sandbox();
        let src = fixture(&sb, "local-postgres");
        let p = ready(&sb, &src);
        remove(&sb.state, &p).unwrap();
        assert!(!p.dir.exists());
        assert_eq!(fs::read_dir(p.dir.parent().unwrap()).unwrap().count(), 0);
        assert_eq!(block(&sb)["global"], json!({}));
        assert!(src.join("plugin.toml").is_file());
        assert!(list(&sb.state, None).unwrap().is_empty());
    }

    #[test]
    fn plugin_dir_expands_in_tracker_source_and_action_args() {
        let sb = sandbox();
        let body = "\
[tracker]
run = [\"pg-dev\", \"{plugin_dir}/tracker.py\"]
[[tabs]]
id = \"t\"
title = \"T\"
source = [\"pg-dev\", \"{plugin_dir}/list.py\"]
[[tabs.actions]]
id = \"ping\"
title = \"Ping\"
run = [\"pg-dev\", \"{plugin_dir}/ping.py\"]
[[tabs.actions]]
id = \"run\"
title = \"Run\"
run = [\"pg-dev\", \"{plugin_dir}/run.py\", \"{name}\"]
";
        let p = ready(&sb, &folder(&sb, "pdir", body));
        let dir = p.dir.to_string_lossy().into_owned();

        let tracker = spec(&sb.state, &p, Cmd::Tracker, sb.dir.path()).unwrap();
        assert_eq!(
            tracker.args,
            vec![OsString::from(format!("{dir}/tracker.py"))]
        );

        let source = spec(&sb.state, &p, Cmd::Source("t"), sb.dir.path()).unwrap();
        assert_eq!(source.args, vec![OsString::from(format!("{dir}/list.py"))]);

        assert!(!p.manifest.tabs[0].actions[0].needs_row());
        let ping = spec(&sb.state, &p, Cmd::Action("t", "ping", None), sb.dir.path()).unwrap();
        assert_eq!(ping.args, vec![OsString::from(format!("{dir}/ping.py"))]);

        assert!(p.manifest.tabs[0].actions[1].needs_row());
        // Row values containing {plugin_dir} must stay literal rather than expanding again.
        let r = row(json!({"name": "{plugin_dir}"}));
        let act = spec(
            &sb.state,
            &p,
            Cmd::Action("t", "run", Some(&r)),
            sb.dir.path(),
        )
        .unwrap();
        assert_eq!(
            act.args,
            vec![
                OsString::from(format!("{dir}/run.py")),
                OsString::from("{plugin_dir}"),
            ]
        );
    }

    #[test]
    fn mcp_and_secrets_manifest_rules_and_outline_example_parse() {
        const HEAD2: &str = "detached = 2\nid = \"p\"\nname = \"P\"\n";
        let outline_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/plugins/outline")
            .canonicalize()
            .unwrap();
        let (files, links) = store::read(&outline_dir, false).unwrap();
        let m = manifest(&files, &links).unwrap();
        assert_eq!(m.detached, 2);
        assert_eq!(m.id, "outline");
        let mcp = m.mcp.as_ref().unwrap();
        assert!(
            mcp.tools
                .as_ref()
                .unwrap()
                .contains(&"search_documents".into())
        );
        assert!(
            mcp.tools
                .as_ref()
                .unwrap()
                .contains(&"read_document".into())
        );
        assert!(
            !mcp.tools
                .as_ref()
                .unwrap()
                .iter()
                .any(|t| t.contains("delete") || t.contains("create"))
        );
        assert_eq!(m.commands().count(), 2);
        assert!(
            m.docs
                .as_ref()
                .and_then(|d| d.run.as_ref())
                .is_some_and(|r| r == &["python3", "{plugin_dir}/docs_provider.py"])
        );
        assert_eq!(m.secrets.len(), 2);
        assert_eq!(m.secrets[0].name, "OUTLINE_API_KEY");
        assert!(m.secrets[0].required);
        assert_eq!(m.secrets[1].name, "OUTLINE_API_URL");
        assert_eq!(
            m.secrets[1].default.as_deref(),
            Some("https://app.getoutline.com/api")
        );

        let refused = [
            (
                format!("{HEAD}[mcp]\nrun = [\"fake-mcp\"]\n"),
                "require detached = 2",
            ),
            (
                format!("{HEAD}[[secrets]]\nname = \"A\"\ntitle = \"A\"\n"),
                "require detached = 2",
            ),
            (
                format!("{HEAD2}[[secrets]]\nname = \"1BAD\"\ntitle = \"Bad\"\n"),
                "is not a variable name",
            ),
            (
                format!("{HEAD2}[[secrets]]\nname = \"DETACHED_X\"\ntitle = \"Bad\"\n"),
                "cannot start with DETACHED_",
            ),
            (
                format!(
                    "{HEAD2}[[secrets]]\nname = \"A\"\ntitle = \"A\"\n[[secrets]]\nname = \"A\"\ntitle = \"B\"\n"
                ),
                "Two secrets are A",
            ),
            (format!("{HEAD2}[mcp]\nrun = []\n"), "A command is empty"),
            (
                format!(
                    "{HEAD2}[mcp]\nrun = [\"fake-mcp\"]\nprefix = \"{}\"\n",
                    "a".repeat(17)
                ),
                "is not an MCP prefix",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"fake-mcp\"]\nprefix = \"Bad_Prefix\"\n"),
                "is not an MCP prefix",
            ),
            (
                "detached = 2\nid = \"very-long-plugin-identifier\"\nname = \"Long\"\n[mcp]\nrun = [\"fake-mcp\"]\ntools = [\"a_very_long_tool_name\"]\n"
                    .to_string(),
                "max 36",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"uvx\", \"mcp-outline\"]\n"),
                "Pin the uvx package version",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"uvx\", \"--from\", \"mcp-outline\", \"cmd\"]\n"),
                "Pin the uvx package version",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"uvx\", \"mcp-outline==1.*\"]\n"),
                "e.g. mcp-outline==<version>",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp\"]\n"),
                "e.g. my-mcp@<version>",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"npx\", \"-y\", \"@scope/pkg\"]\n"),
                "e.g. @scope/pkg@<version>",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"npx\", \"-y\", \"@scope/pkg@latest\"]\n"),
                "e.g. @scope/pkg@<version>",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@latest\"]\n"),
                "e.g. my-mcp@<version>",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.*\"]\n"),
                "e.g. my-mcp@<version>",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.x\"]\n"),
                "e.g. my-mcp@<version>",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.2.X\"]\n"),
                "e.g. my-mcp@<version>",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.2\"]\n"),
                "e.g. my-mcp@<version>",
            ),
            (
                format!("{HEAD2}[mcp]\nrun = [\"npx\", \"-p\", \"my-mcp\", \"cmd\"]\n"),
                "e.g. my-mcp@<version>",
            ),
        ];
        for (toml, why) in refused {
            let got = err(parse(&toml, &[]));
            assert!(got.contains(why), "{toml}\n{got}");
        }

        let accepted = [
            format!("{HEAD2}[mcp]\nrun = [\"uvx\", \"mcp-outline==1.11.0\"]\n"),
            format!(
                "{HEAD2}[mcp]\nrun = [\"uvx\", \"--from\", \"mcp-outline==1.11.0\", \"cmd\"]\n"
            ),
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"-y\", \"@scope/pkg@1.2.3\"]\n"),
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.0.0\"]\n"),
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"my-mcp@1.2.3-next.1\"]\n"),
            format!("{HEAD2}[mcp]\nrun = [\"npx\", \"-p\", \"my-mcp@1.0.0\", \"cmd\"]\n"),
            "detached = 2\nid = \"very-long-plugin-identifier\"\nname = \"Long\"\n[mcp]\nrun = [\"fake-mcp\"]\nprefix = \"short\"\ntools = [\"a_very_long_tool_name\"]\nalways_confirm = [\"a_very_long_tool_name\"]\n"
                .to_string(),
        ];
        for toml in accepted {
            assert!(parse(&toml, &[]).is_ok(), "{toml}");
        }
    }

    #[test]
    fn mcp_spec_expands_plugin_dir_uses_plugin_cwd_and_remove_clears_secrets() {
        let sb = sandbox();
        let dir = sb.path("src/dir-demo");
        put(
            &dir.join("plugin.toml"),
            "detached = 2\nid = \"dir-demo\"\nname = \"Dir Demo\"\n[mcp]\nrun = [\"pg-dev\", \"{plugin_dir}/server.py\", \"--root={plugin_dir}\"]\n[[secrets]]\nname = \"TOK\"\ntitle = \"Tok\"\n",
        );
        let p = ready(&sb, &dir);
        crate::secrets::save_plugin(
            &sb.state,
            &Scope::Global,
            "dir-demo",
            &[("TOK".into(), Some("secret-val".into()))],
        )
        .unwrap();
        let s = spec(&sb.state, &p, Cmd::Mcp, sb.dir.path()).unwrap();
        assert_eq!(s.cwd, p.dir);
        assert_eq!(s.args[0], p.dir.join("server.py").into_os_string());
        assert_eq!(
            s.args[1],
            OsString::from(format!("--root={}", p.dir.display()))
        );

        remove(&sb.state, &p).unwrap();
        assert!(
            crate::secrets::plugin_names(&sb.state, &Scope::Global, "dir-demo")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_skill_only_plugin_requires_consent_and_fixture_has_local_postgres_skill() {
        let sb = sandbox();
        let dir = folder(&sb, "docs-only", "");
        put(
            &dir.join("skills/find-docs/SKILL.md"),
            "---\ndescription: Find docs\n---\nSearch first.",
        );
        let p = install(&sb.state, &dir, &Scope::Global).unwrap();
        set_on(&sb.state, &p, true).unwrap();
        let listed = find(&sb, None, &Scope::Global, "docs-only");
        assert_eq!(listed.state, State::Consent);
        accept(&sb.state, &listed).unwrap();
        let accepted = find(&sb, None, &Scope::Global, "docs-only");
        assert_eq!(accepted.state, State::On);

        put(&accepted.dir.join("skills/find-docs/SKILL.md"), "Changed.");
        assert_eq!(
            find(&sb, None, &Scope::Global, "docs-only").state,
            State::Consent
        );

        for (id, rel) in [
            ("playbooks-only", "playbooks/ship.md"),
            ("caps-skills", "Skills/find-docs/SKILL.md"),
            ("caps-playbooks", "Playbooks/ship.md"),
        ] {
            let dir = folder(&sb, id, "");
            put(&dir.join(rel), "Content.");
            let p = install(&sb.state, &dir, &Scope::Global).unwrap();
            set_on(&sb.state, &p, true).unwrap();
            assert_eq!(find(&sb, None, &Scope::Global, id).state, State::Consent);
        }

        let fixture_src = fixture(&sb, "local-postgres");
        assert!(fixture_src.join("skills/local-postgres/SKILL.md").is_file());
    }

    #[test]
    fn global_actions_parse_validate_require_consent_and_substitute_with_injection_guard() {
        let v2 = r#"
detached = 2
id = "kit"
name = "Kit"

[[actions]]
id = "copy-ref"
title = "Copy Ref"
run = ["pg-dev", "args", "--", "{repo}", "{branch}", "{head}", "{plugin_dir}"]
output = "clipboard"

[[actions]]
id = "bare"
title = "Bare"
run = ["pg-dev", "args", "{branch}"]
confirm = "Run on {branch} at {head}?"
output = "notice"

[[actions]]
id = "inside"
title = "Inside"
run = ["pg-dev", "args", "--branch={branch}"]

[[actions]]
id = "dir-only"
title = "Dir Only"
run = ["pg-dev", "args", "{plugin_dir}/tool"]

[[actions]]
id = "unknown"
title = "Unknown"
run = ["pg-dev", "args", "{nope}"]
"#;
        let parsed = parse(v2, &[]).unwrap();
        assert_eq!(parsed.detached, 2);
        assert_eq!(parsed.actions.len(), 5);
        assert_eq!(parsed.actions[0].output, ActionOutput::Clipboard);
        assert_eq!(parsed.actions[1].output, ActionOutput::Notice);
        assert_eq!(parsed.actions[2].output, ActionOutput::Status);
        assert!(parsed.actions[0].needs_repo());
        assert!(parsed.actions[1].needs_repo());
        assert!(!parsed.actions[3].needs_repo());
        assert_eq!(parsed.commands().count(), 5);

        let refused = [
            (
                format!(
                    "{HEAD}[[actions]]\nid = \"a\"\ntitle = \"A\"\nrun = [\"pg-dev\"]\n\
                     [[actions]]\nid = \"a\"\ntitle = \"B\"\nrun = [\"pg-dev\"]\n"
                ),
                "Two actions are a",
            ),
            (
                format!(
                    "{HEAD}[[tabs]]\nid = \"dup\"\ntitle = \"T\"\ntui = [\"pg-dev\"]\n\
                     [[actions]]\nid = \"dup\"\ntitle = \"A\"\nrun = [\"pg-dev\"]\n"
                ),
                "Action dup has the same id as a tab",
            ),
            (
                format!(
                    "{HEAD}[[actions]]\nid = \"a\"\ntitle = \"A\"\nrun = [\"pg-dev\"]\noutput = \"file\"\n"
                ),
                "unknown variant `file`",
            ),
            (
                format!(
                    "{HEAD}[[actions]]\nid = \"a\"\ntitle = \"A\"\nrun = [\"{{plugin_dir}}/x\"]\n"
                ),
                "a program cannot be a placeholder",
            ),
        ];
        for (toml, why) in refused {
            let got = err(parse(&toml, &[]));
            assert!(got.contains(why), "{toml}\n{got}");
        }

        let sb = sandbox();
        // Keep system PATH so Windows git finds sh while pg-dev still resolves from bin.
        let old = std::env::var("PATH").unwrap();
        sb.state.env.write().unwrap().path = std::env::join_paths(
            std::iter::once(sb.path("bin")).chain(std::env::split_paths(&old)),
        )
        .unwrap()
        .into_string()
        .unwrap();
        let dir = sb.path("src/kit");
        put(&dir.join("plugin.toml"), v2);
        let installed = install(&sb.state, &dir, &Scope::Global).unwrap();
        set_on(&sb.state, &installed, true).unwrap();
        let pending = find(&sb, None, &Scope::Global, "kit");
        assert_eq!(pending.state, State::Consent);
        accept(&sb.state, &pending).unwrap();
        let p = find(&sb, None, &Scope::Global, "kit");
        assert_eq!(p.state, State::On);

        let repo = sb.clone_pair("app");
        let ctx = resolve_context(&sb.state, Some(&repo));
        assert_eq!(ctx.repo.as_deref(), Some(repo.as_path()));
        assert_eq!(ctx.branch.as_deref(), Some("main"));
        assert!(ctx.head.as_deref().is_some_and(|h| h.len() == 40));

        let out = go(&sb, &p, Cmd::GlobalAction("copy-ref", &ctx)).unwrap();
        let got: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            got,
            json!([
                "--",
                repo.display().to_string(),
                "main",
                ctx.head.as_deref().unwrap(),
                p.dir.display().to_string(),
            ])
        );
        assert_eq!(
            p.manifest.actions[1]
                .confirmation(&ctx, &p.dir)
                .unwrap()
                .as_deref(),
            Some(format!("Run on main at {}?", ctx.head.as_deref().unwrap()).as_str())
        );

        let evil = ActionContext {
            repo: Some(repo.clone()),
            branch: Some("--upload-pack=sh".into()),
            head: ctx.head.clone(),
        };
        assert!(
            err(spec(&sb.state, &p, Cmd::GlobalAction("bare", &evil), &repo))
                .contains("--upload-pack=sh would be an option")
        );
        let ok_dashed = go(&sb, &p, Cmd::GlobalAction("copy-ref", &evil)).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&ok_dashed.stdout).unwrap()[2],
            json!("--upload-pack=sh")
        );
        let ok_inside = go(&sb, &p, Cmd::GlobalAction("inside", &evil)).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&ok_inside.stdout).unwrap(),
            json!(["--branch=--upload-pack=sh"])
        );
        let slash = ActionContext {
            repo: Some(repo.clone()),
            branch: Some("/all".into()),
            head: ctx.head.clone(),
        };
        let slash_res = go(&sb, &p, Cmd::GlobalAction("bare", &slash));
        match cfg!(windows) {
            true => assert!(err(slash_res).contains("/all would be an option")),
            false => assert_eq!(
                serde_json::from_slice::<Value>(&slash_res.unwrap().stdout).unwrap(),
                json!(["/all"])
            ),
        }

        let nested = ActionContext {
            repo: Some(repo.clone()),
            branch: Some("{head}".into()),
            head: Some("abc123".into()),
        };
        let nested_out = go(&sb, &p, Cmd::GlobalAction("bare", &nested)).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&nested_out.stdout).unwrap(),
            json!(["{head}"])
        );

        let empty = ActionContext::default();
        assert!(err(go(&sb, &p, Cmd::GlobalAction("bare", &empty))).contains("needs a repository"));
        assert!(
            err(go(&sb, &p, Cmd::GlobalAction("unknown", &ctx))).contains("Unknown placeholder")
        );
        let detached = ActionContext {
            repo: Some(repo.clone()),
            branch: None,
            head: ctx.head.clone(),
        };
        assert!(
            err(go(&sb, &p, Cmd::GlobalAction("bare", &detached))).contains("no current branch")
        );
        let dir_only = go(&sb, &p, Cmd::GlobalAction("dir-only", &empty)).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&dir_only.stdout).unwrap(),
            json!([format!("{}/tool", p.dir.display())])
        );

        assert_eq!(
            parse_notice(
                br#"{"notice":{"level":"warn","title":"Heads up","body":"2 items","url":"https://example.com"},"extra":1}"#
            ),
            Some(PluginNotice {
                level: NoticeLevel::Warn,
                title: "Heads up".into(),
                body: Some("2 items".into()),
                url: Some("https://example.com".into()),
            })
        );
        assert_eq!(
            parse_notice(br#"{"notice":{"title":"Done"}}"#),
            Some(PluginNotice {
                level: NoticeLevel::Info,
                title: "Done".into(),
                body: None,
                url: None,
            })
        );
        assert_eq!(
            parse_notice(br#"{"notice":{"body":"Done"}}"#),
            Some(PluginNotice {
                level: NoticeLevel::Info,
                title: String::new(),
                body: Some("Done".into()),
                url: None,
            })
        );
        assert_eq!(parse_notice(b"plain text"), None);
        assert_eq!(parse_notice(br#"{"other":1}"#), None);
    }

    #[test]
    fn hooks_manifest_validation_consent_globs_stdin_timeout_and_log() {
        const V2: &str = "detached = 2\nid = \"p\"\nname = \"P\"\n";
        let valid_toml = format!(
            "{V2}[[hooks]]\nid = \"red-ci\"\non = [\"pipeline.failed\", \"mr.merged\"]\nbranches = [\"main\", \"release/*\"]\nrun = [\"pg-dev\", \"hook\", \"{{plugin_dir}}/events.jsonl\"]\n"
        );
        let m = parse(&valid_toml, &[]).unwrap();
        assert_eq!(m.detached, 2);
        assert_eq!(m.hooks.len(), 1);
        let h = &m.hooks[0];
        assert!(h.matches("pipeline.failed", Some("main")));
        assert!(h.matches("pipeline.failed", Some("release/1.0")));
        assert!(!h.matches("pipeline.failed", Some("feat/x")));
        assert!(!h.matches("pipeline.failed", None));
        assert!(!h.matches("mr.opened", Some("main")));
        assert!(m.commands().count() == 1);

        let refused = [
            (
                format!("{HEAD}[[hooks]]\nid = \"h\"\non = [\"mr.opened\"]\nrun = [\"pg-dev\"]\n"),
                "Hooks need detached = 2",
            ),
            (
                format!("{V2}[[hooks]]\nid = \"h\"\non = []\nrun = [\"pg-dev\"]\n"),
                "needs at least one event",
            ),
            (
                format!("{V2}[[hooks]]\nid = \"h\"\non = [\"bogus.event\"]\nrun = [\"pg-dev\"]\n"),
                "unknown event bogus.event",
            ),
            (
                format!(
                    "{V2}[[hooks]]\nid = \"h\"\non = [\"mr.opened\"]\nrun = [\"pg-dev\"]\n[[hooks]]\nid = \"h\"\non = [\"mr.merged\"]\nrun = [\"pg-dev\"]\n"
                ),
                "Two hooks are h",
            ),
            (
                format!("{V2}[[hooks]]\nid = \"h\"\non = [\"mr.opened\"]\nrun = []\n"),
                "A command is empty",
            ),
        ];
        for (toml, why) in refused {
            let got = err(parse(&toml, &[]));
            assert!(got.contains(why), "{toml}\n{got}");
        }

        let sb = Sandbox::new();
        let bin = sb.path("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(
            crate::testutil::fake_hook(),
            bin.join(format!("fake-hook{EXE_SUFFIX}")),
        )
        .unwrap();
        sb.state.env.write().unwrap().path = bin.display().to_string();
        let src = sb.path("src/hooker");
        let events = sb.path("events.jsonl");
        put(&src.join("reply.json"), r#"{"notice":{"title":"ok"}}"#);
        put(
            &src.join("plugin.toml"),
            &format!(
                r#"detached = 2
id = "hooker"
name = "Hooker"
[[hooks]]
id = "ci"
on = ["pipeline.failed"]
run = ["fake-hook", "record", {:?}, "{{plugin_dir}}/reply.json"]
[[hooks]]
id = "slow"
on = ["mr.opened"]
run = ["fake-hook", "sleep"]
"#,
                events.display().to_string()
            ),
        );
        let installed = install(&sb.state, &src, &Scope::Global).unwrap();
        set_on(&sb.state, &installed, true).unwrap();
        let pending = find(&sb, None, &Scope::Global, "hooker");
        assert_eq!(pending.state, State::Consent);
        assert!(
            execute_hook(
                &sb.state,
                &pending,
                "ci",
                sb.dir.path(),
                b"{}".to_vec(),
                Duration::from_secs(5),
                &Cancel::default(),
            )
            .is_err()
        );
        accept(&sb.state, &pending).unwrap();
        let on = find(&sb, None, &Scope::Global, "hooker");
        assert_eq!(on.state, State::On);

        let out = execute_hook(
            &sb.state,
            &on,
            "ci",
            sb.dir.path(),
            b"{\"event\":\"pipeline.failed\"}".to_vec(),
            Duration::from_secs(5),
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(out.code, Some(0));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            r#"{"notice":{"title":"ok"}}"#
        );
        let recorded = fs::read_to_string(&events).unwrap();
        assert_eq!(recorded.trim(), r#"{"event":"pipeline.failed"}"#);

        let timed = execute_hook(
            &sb.state,
            &on,
            "slow",
            sb.dir.path(),
            b"{}".to_vec(),
            Duration::from_millis(150),
            &Cancel::default(),
        );
        assert!(err(timed).contains("timed out"));

        append_log(&sb.state, &Scope::Global, "hooker", "line 1").unwrap();
        append_log(&sb.state, &Scope::Global, "hooker", "line 2").unwrap();
        assert_eq!(
            read_log(&sb.state, &Scope::Global, "hooker").unwrap(),
            vec!["line 1", "line 2"]
        );

        let example = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/plugins/slack-ci")
            .canonicalize()
            .unwrap();
        let (files, links) = store::read(&example, false).unwrap();
        let m = manifest(&files, &links).unwrap();
        assert_eq!(m.detached, 2);
        assert_eq!(m.id, "slack-ci");
        assert_eq!(m.hooks.len(), 1);
        assert_eq!(m.hooks[0].id, "red-ci");
        assert!(m.hooks[0].matches("pipeline.failed", Some("release/0.9")));
        assert!(!m.hooks[0].matches("pipeline.failed", Some("feat/x")));
    }

    #[test]
    fn tab_commands_expand_plugin_dir_without_letting_row_values_inject_it() {
        let sb = sandbox();
        let dir = folder(
            &sb,
            "tbl-dir",
            "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"pg-dev\", \"{plugin_dir}/items.py\"]\n\
             [[tabs.actions]]\nid = \"a\"\ntitle = \"A\"\nrun = [\"pg-dev\", \"{plugin_dir}/items.py\", \"--\", \"{name}\"]\n\
             [[tabs.actions]]\nid = \"b\"\ntitle = \"B\"\nrun = [\"pg-dev\", \"{plugin_dir}/items.py\"]\n",
        );
        let p = ready(&sb, &dir);
        assert!(p.manifest.tabs[0].actions[0].needs_row());
        assert!(!p.manifest.tabs[0].actions[1].needs_row());
        let items = OsString::from(format!("{}/items.py", p.dir.display()));
        let src = spec(&sb.state, &p, Cmd::Source("t"), sb.dir.path()).unwrap();
        assert_eq!(src.args, std::slice::from_ref(&items));
        let act = spec(
            &sb.state,
            &p,
            Cmd::Action("t", "a", Some(&row(json!({"name": "{plugin_dir}/secret"})))),
            sb.dir.path(),
        )
        .unwrap();
        assert_eq!(
            act.args,
            [
                items,
                OsString::from("--"),
                OsString::from("{plugin_dir}/secret"),
            ]
        );
    }

    #[test]
    fn dev_plugin_links_in_memory_without_persisting_and_logs_command_runs() {
        let sb = sandbox();
        // Folder name intentionally differs from manifest id.
        let dir = sb.path("workspace/custom-folder-name");
        put(
            &dir.join("plugin.toml"),
            r#"detached = 2
id = "dev-pg"
name = "Dev V1"

[[secrets]]
name = "API_KEY"
title = "Key"

[[tabs]]
id = "rows"
title = "Rows"
source = ["pg-dev", "args", "hello"]
"#,
        );
        crate::secrets::save_plugin(
            &sb.state,
            &Scope::Global,
            "dev-pg",
            &[("API_KEY".into(), Some("top-secret-token".into()))],
        )
        .unwrap();

        let p = add_dev(&sb.state, &dir, &Scope::Global).unwrap();
        assert!(p.dev);
        assert_eq!(p.state, State::On);
        assert!(!sb.path("config/plugins/dev-pg").exists());
        assert_eq!(block(&sb), Value::Null);

        let out = execute(
            &sb.state,
            &p,
            Cmd::Source("rows"),
            sb.dir.path(),
            None,
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(out.code, Some(0));
        let logged = log::read(&sb.state, &Scope::Global, "dev-pg").unwrap();
        assert!(logged.contains("run "), "{logged}");
        assert!(logged.contains("exit 0"), "{logged}");
        assert!(logged.contains("ms)"), "{logged}");

        // Editing plugin.toml reloads in place without requiring consent.
        put(
            &dir.join("plugin.toml"),
            r#"detached = 2
id = "dev-pg"
name = "Dev V2"

[[tabs]]
id = "rows"
title = "Rows"
source = ["pg-dev", "args", "updated"]
"#,
        );
        let dirs = dev_dirs(&sb.state);
        assert!(reload_dev(&sb.state, &dirs));
        let reloaded = find(&sb, None, &Scope::Global, "dev-pg");
        assert!(reloaded.dev);
        assert_eq!(reloaded.state, State::On);
        assert_eq!(reloaded.manifest.name, "Dev V2");
        assert!(
            execute(
                &sb.state,
                &reloaded,
                Cmd::Source("rows"),
                sb.dir.path(),
                None,
                &Cancel::default()
            )
            .is_ok()
        );

        // Removing a dev plugin unlinks it without deleting the folder.
        remove(&sb.state, &reloaded).unwrap();
        assert!(list(&sb.state, None).unwrap().is_empty());
        assert!(dir.join("plugin.toml").exists());
    }

    #[test]
    fn mcp_binary_manifest_validation() {
        let base = "detached = 2\nid = \"bin-demo\"\nname = \"Bin\"\n";
        let sha = "a".repeat(64);
        assert!(
            err(parse(
                &format!("{base}[mcp]\nrun = [\"{{binary}}\"]\n"),
                &[]
            ))
            .contains("[mcp.binary.<target>]")
        );
        assert!(
            err(parse(
                &format!(
                    "{base}[mcp]\nrun = [\"{{binary}}\"]\n[mcp.binary.linux-x86_64]\nurl = \"https://x/b\"\nsha256 = \"short\"\nsize = 10\n"
                ),
                &[],
            ))
            .contains("64-char hex sha256")
        );
        assert!(
            err(parse(
                &format!(
                    "{base}[mcp]\nrun = [\"{{binary}}\"]\n[mcp.binary.linux-x86_64]\nurl = \"https://x/b\"\nsha256 = \"{sha}\"\nsize = 0\n"
                ),
                &[],
            ))
            .contains("non-zero size")
        );
        assert!(
            err(parse(
                &format!(
                    "{base}[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"{{binary}}\"]\n[mcp]\nrun = [\"{{binary}}\"]\n[mcp.binary.linux-x86_64]\nurl = \"https://x/b\"\nsha256 = \"{sha}\"\nsize = 42\n"
                ),
                &[],
            ))
            .contains("cannot be a placeholder")
        );
        assert!(
            parse(
                &format!(
                    "{base}[mcp]\nrun = [\"{{binary}}\", \"--flag\"]\n[mcp.binary.linux-x86_64]\nurl = \"https://x/b\"\nsha256 = \"{sha}\"\nsize = 42\n"
                ),
                &[],
            )
            .is_ok()
        );
    }

    #[test]
    fn mcp_exposure_defaults_to_direct_and_accepts_search() {
        let default = parse(
            "detached = 2\nid = \"p\"\nname = \"P\"\n[mcp]\nrun = [\"fake-mcp\"]\n",
            &[],
        )
        .unwrap();
        assert_eq!(default.mcp.unwrap().exposure, Exposure::Direct);
        let search = parse(
            "detached = 2\nid = \"p\"\nname = \"P\"\n[mcp]\nrun = [\"fake-mcp\"]\nexposure = \"search\"\n",
            &[],
        )
        .unwrap();
        assert_eq!(search.mcp.unwrap().exposure, Exposure::Search);
        let bad = err(parse(
            "detached = 2\nid = \"p\"\nname = \"P\"\n[mcp]\nrun = [\"fake-mcp\"]\nexposure = \"lazy\"\n",
            &[],
        ));
        assert!(bad.contains("direct") && bad.contains("search"), "{bad}");
    }

    #[test]
    fn declarative_settings_validate_persist_and_reach_command_env() {
        let head2 = "detached = 2\nid = \"cfg\"\nname = \"Cfg\"\n";
        for (bad, why) in [
            (
                format!(
                    "{head2}[[settings]]\nkey = \"Bad-Key\"\ntitle = \"T\"\nkind = \"string\"\n"
                ),
                "not a setting key",
            ),
            (
                format!(
                    "{head2}[[settings]]\nkey = \"k\"\ntitle = \"A\"\nkind = \"string\"\n\
                     [[settings]]\nkey = \"k\"\ntitle = \"B\"\nkind = \"bool\"\n"
                ),
                "Two settings are k",
            ),
            (
                format!("{head2}[[settings]]\nkey = \"k\"\ntitle = \" \"\nkind = \"string\"\n"),
                "needs a title",
            ),
            (
                format!(
                    "{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"string\"\noptions = [\"a\"]\n"
                ),
                "cannot have options",
            ),
            (
                format!(
                    "{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"string\"\ndefault = true\n"
                ),
                "must be a string",
            ),
            (
                format!(
                    "{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"bool\"\ndefault = \"yes\"\n"
                ),
                "must be a boolean",
            ),
            (
                format!("{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"enum\"\n"),
                "needs options",
            ),
            (
                format!(
                    "{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"enum\"\noptions = [\"a\", \"a\"]\n"
                ),
                "repeats option a",
            ),
            (
                format!(
                    "{head2}[[settings]]\nkey = \"k\"\ntitle = \"T\"\nkind = \"enum\"\noptions = [\"a\"]\ndefault = \"b\"\n"
                ),
                "one of its options",
            ),
        ] {
            let got = err(parse(&bad, &[]));
            assert!(got.contains(why), "{bad}\n{got}");
        }

        let sb = sandbox();
        let src = sb.path("src/cfg");
        put(
            &src.join("plugin.toml"),
            r#"detached = 2
id = "cfg"
name = "Cfg"

[[settings]]
key = "default_query"
title = "Default filter"
kind = "string"
default = "assignee:me"

[[settings]]
key = "strict"
title = "Strict mode"
kind = "bool"
default = false

[[settings]]
key = "format"
title = "Format"
kind = "enum"
options = ["compact", "json"]
default = "compact"

[[tabs]]
id = "env"
title = "Env"
source = ["pg-dev", "env", "--values"]
"#,
        );
        let p = ready(&sb, &src);
        let read_env = |p: &Plugin| -> BTreeMap<String, String> {
            let out = go(&sb, p, Cmd::Source("env")).unwrap().success().unwrap();
            serde_json::from_slice(&out).unwrap()
        };
        let envs = read_env(&p);
        assert_eq!(
            envs.get("PLUGIN_OPT_DEFAULT_QUERY").map(String::as_str),
            Some("assignee:me")
        );
        assert_eq!(
            envs.get("PLUGIN_OPT_STRICT").map(String::as_str),
            Some("false")
        );
        assert_eq!(
            envs.get("PLUGIN_OPT_FORMAT").map(String::as_str),
            Some("compact")
        );

        assert!(set_setting(&sb.state, &p, "missing", SettingValue::Bool(true)).is_err());
        assert!(set_setting(&sb.state, &p, "strict", SettingValue::String("true".into())).is_err());
        assert!(set_setting(&sb.state, &p, "format", SettingValue::String("xml".into())).is_err());

        set_setting(
            &sb.state,
            &p,
            "default_query",
            SettingValue::String("state:open".into()),
        )
        .unwrap();
        set_setting(&sb.state, &p, "strict", SettingValue::Bool(true)).unwrap();
        set_setting(&sb.state, &p, "format", SettingValue::String("json".into())).unwrap();

        assert_eq!(
            block(&sb)["global"]["cfg"]["settings"],
            json!({
                "default_query": "state:open",
                "format": "json",
                "strict": true
            })
        );
        let reloaded = find(&sb, None, &Scope::Global, "cfg");
        let envs = read_env(&reloaded);
        assert_eq!(
            envs.get("PLUGIN_OPT_DEFAULT_QUERY").map(String::as_str),
            Some("state:open")
        );
        assert_eq!(
            envs.get("PLUGIN_OPT_STRICT").map(String::as_str),
            Some("true")
        );
        assert_eq!(
            envs.get("PLUGIN_OPT_FORMAT").map(String::as_str),
            Some("json")
        );
        assert_eq!(
            setting_env(&sb.state, &Scope::Global, &reloaded.manifest),
            vec![
                ("PLUGIN_OPT_DEFAULT_QUERY".into(), "state:open".into()),
                ("PLUGIN_OPT_STRICT".into(), "true".into()),
                ("PLUGIN_OPT_FORMAT".into(), "json".into()),
            ]
        );

        // Stale or invalid persisted setting falls back to default.
        let mut raw = block(&sb);
        raw["global"]["cfg"]["settings"]["format"] = json!("removed-option");
        sb.state.set_block(BLOCK, &raw).unwrap();
        let fallback = find(&sb, None, &Scope::Global, "cfg");
        assert_eq!(
            read_env(&fallback)
                .get("PLUGIN_OPT_FORMAT")
                .map(String::as_str),
            Some("compact")
        );

        // Unknown JSON value types from newer builds survive saves untouched and don't break loading.
        let mut raw = block(&sb);
        raw["global"]["cfg"]["settings"]["future_count"] = json!(42);
        raw["global"]["cfg"]["settings"]["future_list"] = json!(["a", "b"]);
        sb.state.set_block(BLOCK, &raw).unwrap();
        let with_unknown = find(&sb, None, &Scope::Global, "cfg");
        assert_eq!(with_unknown.state, State::On);
        set_setting(
            &sb.state,
            &with_unknown,
            "strict",
            SettingValue::Bool(false),
        )
        .unwrap();
        let after = block(&sb);
        assert_eq!(after["global"]["cfg"]["settings"]["strict"], json!(false));
        assert_eq!(
            after["global"]["cfg"]["settings"]["future_count"],
            json!(42)
        );
        assert_eq!(
            after["global"]["cfg"]["settings"]["future_list"],
            json!(["a", "b"])
        );
    }

    #[test]
    fn a_stray_folder_without_plugin_toml_is_skipped_and_logged_once() {
        let sb = sandbox();
        let plugins_root = sb.path("config/plugins");
        fs::create_dir_all(plugins_root.join("claude")).unwrap();
        fs::write(
            plugins_root.join("claude/blob"),
            vec![0u8; MAX as usize + 1],
        )
        .unwrap();
        put(&plugins_root.join("broken/plugin.toml"), "not valid toml =");

        let first = list(&sb.state, None).unwrap();
        let second = list(&sb.state, None).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);
        assert_eq!(first[0].manifest.id, "broken");
        assert!(matches!(first[0].state, State::Broken(_)));

        let logged = fs::read_to_string(log::scan_path(&sb.state)).unwrap();
        let lines: Vec<_> = logged.lines().collect();
        assert_eq!(lines.len(), 1, "{logged}");
        assert!(
            lines[0].contains("claude") && lines[0].contains("no plugin.toml"),
            "{logged}"
        );
    }

    #[test]
    fn gitignored_files_over_8_mb_do_not_block_install_update_or_dev_link() {
        let sb = sandbox();
        let src = folder(&sb, "slim", "");
        put(&src.join(".gitignore"), "node_modules/\n");
        fs::create_dir_all(src.join("node_modules/pkg")).unwrap();
        fs::write(
            src.join("node_modules/pkg/bundle.js"),
            vec![b'x'; MAX as usize + 1024],
        )
        .unwrap();

        let p = install(&sb.state, &src, &Scope::Global).unwrap();
        assert!(!p.dir.join("node_modules").exists());
        update(&sb.state, &p, &src).unwrap();
        assert!(!p.dir.join("node_modules").exists());

        let dev = folder(&sb, "slim-dev", "");
        put(&dev.join(".gitignore"), "node_modules/\n");
        put(&dev.join("sub/.gitignore"), "build/\n");
        fs::create_dir_all(dev.join("node_modules")).unwrap();
        fs::write(
            dev.join("node_modules/big.bin"),
            vec![0u8; MAX as usize + 1],
        )
        .unwrap();
        fs::create_dir_all(dev.join("sub/build")).unwrap();
        fs::write(dev.join("sub/build/out.bin"), vec![0u8; MAX as usize + 1]).unwrap();
        let linked = add_dev(&sb.state, &dev, &Scope::Global).unwrap();
        assert_eq!(linked.state, State::On);
        assert_eq!(find(&sb, None, &Scope::Global, "slim-dev").state, State::On);
    }

    #[test]
    fn an_installed_plugin_hashes_its_ignored_files_too() {
        let sb = sandbox();
        let tab = "[[tabs]]\nid = \"t\"\ntitle = \"T\"\nsource = [\"pg-dev\", \"env\"]\n";
        let src = folder(&sb, "kept", tab);
        put(&src.join(".gitignore"), "dist/\n");
        let p = ready(&sb, &src);
        assert_eq!(p.state, State::On);
        put(&p.dir.join("dist/run.js"), "changed");
        assert_eq!(
            find(&sb, None, &Scope::Global, "kept").state,
            State::Consent
        );
    }

    #[test]
    fn over_cap_error_names_the_three_biggest_subfolders() {
        let sb = sandbox();
        let heavy = folder(&sb, "heavy", "");
        // Any order of the walk sees assets, vendor and dist before the total passes 8 MB.
        for (rel, len) in [
            ("assets/a.bin", 4 << 20),
            ("vendor/v.bin", 3 << 20),
            ("dist/d.bin", 1 << 20),
            ("tiny/t.bin", 128 << 10),
        ] {
            let p = heavy.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, vec![0u8; len]).unwrap();
        }
        let msg = err(install(&sb.state, &heavy, &Scope::Global));
        assert!(msg.contains("more than 8 MB"), "{msg}");
        assert!(msg.contains("assets: 4.0 MB"), "{msg}");
        assert!(msg.contains("vendor: 3.0 MB"), "{msg}");
        assert!(msg.contains("dist: 1.0 MB"), "{msg}");
        assert!(!msg.contains("tiny"), "{msg}");
    }

    #[test]
    fn the_size_cap_stops_the_walk() {
        let sb = sandbox();
        let heavy = folder(&sb, "huge", "");
        for dir in ["a", "b"] {
            fs::create_dir_all(heavy.join(dir)).unwrap();
            fs::write(heavy.join(dir).join("big.bin"), vec![0u8; MAX as usize + 1]).unwrap();
        }
        let msg = err(install(&sb.state, &heavy, &Scope::Global));
        assert!(msg.contains("more than 8 MB"), "{msg}");
        assert!(
            msg.contains("a: 8.0 MB") != msg.contains("b: 8.0 MB"),
            "{msg}"
        );
    }

    #[test]
    fn execute_kills_command_past_timeout() {
        let sb = sandbox();
        let src = folder(
            &sb,
            "hang",
            "[[tabs]]\nid = \"slow\"\ntitle = \"Slow\"\nsource = [\"pg-dev\", \"sleep\"]\n",
        );
        let p = ready(&sb, &src);
        let pid_file = sb.path("bin/sleep.pid");
        let _ = fs::remove_file(&pid_file);
        let err = execute_timed(
            &sb.state,
            &p,
            Cmd::Source("slow"),
            sb.dir.path(),
            None,
            crate::testutil::scaled(Duration::from_millis(500)),
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
        let pid: u32 = fs::read_to_string(&pid_file)
            .expect("sleep.pid written before timeout")
            .trim()
            .parse()
            .unwrap();
        crate::testutil::eventually("timed-out plugin command killed", || {
            !crate::testutil::alive(pid)
        });
        assert_eq!(cmd_timeout(Cmd::Source("slow")), CMD_TIMEOUT);
        assert_eq!(cmd_timeout(Cmd::Install), WORKTREE_CMD_TIMEOUT);
        assert_eq!(cmd_timeout(Cmd::Teardown), WORKTREE_CMD_TIMEOUT);
    }
}
