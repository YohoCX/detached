//! Plugins from a folder: a manifest's themes, tabs and commands, installed as a
//! copy, global or a workspace's own. A command runs only through `spec`, while the plugin is on
//! and its files hash to the ones the owner accepted.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::proc::{self, Proc};
use crate::state::{AppState, Cancel};
use crate::store::{self, Files, Links};

pub const BLOCK: &str = "plugins";
/// The most a plugin's folder holds, and a command prints.
const MAX: u64 = 8 << 20;
const TICK: Duration = Duration::from_millis(50);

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
    pub worktree: Option<Worktree>,
    #[serde(default)]
    pub settings: Vec<SettingDef>,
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub id: String,
    pub title: String,
    pub run: Vec<String>,
    pub confirm: Option<String>,
}

impl Manifest {
    /// Every argv it lists.
    pub fn commands(&self) -> impl Iterator<Item = &Vec<String>> {
        self.tabs
            .iter()
            .flat_map(|t| (t.source.iter().chain(&t.tui)).chain(t.actions.iter().map(|a| &a.run)))
            .chain(self.worktree.iter().flat_map(|w| [&w.install, &w.teardown]))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    #[serde(default)]
    pub settings: BTreeMap<String, SettingValue>,
}

pub type Row = serde_json::Map<String, Value>;

/// A tab's source or TUI by tab id, or an action by tab and action id, with the selected row.
#[derive(Clone, Copy, Debug)]
pub enum Cmd<'a> {
    Source(&'a str),
    Action(&'a str, &'a str, Option<&'a Row>),
    Tui(&'a str),
    Install,
    Teardown,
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

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    on: bool,
    /// The accepted one.
    #[serde(skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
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
        let p = plugin(state, &self.scope, &root(state, &self.scope)?, &self.id);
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

    pub fn setting_value(&self, def: &SettingDef) -> SettingValue {
        def.resolve(&self.settings)
    }
}

impl Action {
    pub fn needs_row(&self) -> bool {
        self.run.iter().skip(1).any(|a| KEY.is_match(a))
            || self.confirm.as_ref().is_some_and(|text| KEY.is_match(text))
    }

    pub fn confirmation(&self, row: Option<&Row>) -> Result<Option<String>> {
        self.confirm
            .as_ref()
            .map(|text| substitute(text, row))
            .transpose()
    }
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
    let (files, links) = store::read_capped(&from, MAX)?;
    let m = manifest(&files, &links)?;
    let settings = crate::sessions::lock(state)?;
    let root = root(state, scope)?;
    let dir = root.join(&m.id);
    let lock = state.locks.get(&dir);
    let _guard = lock.lock().unwrap();
    if dir.try_exists()? {
        return Err(other(format!("{} is already installed", m.id)));
    }
    fs::create_dir_all(&root)?;
    store::copy(&from, &dir, &files, &links)?;
    let source = Some(from.display().to_string());
    let entry = |e: &mut Option<Entry>| {
        *e = Some(Entry {
            source,
            ..Default::default()
        })
    };
    if let Err(e) = change(&settings, scope, &m.id, entry) {
        _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(plugin(state, scope, &root, &m.id))
}

pub fn update(state: &AppState, p: &Plugin, from: &Path) -> Result<()> {
    let dir = home(state, p)?;
    let from = from.canonicalize()?;
    let (files, links) = store::read_capped(&from, MAX)?;
    if manifest(&files, &links)?.id != p.manifest.id {
        return Err(other(format!("Expected plugin {}", p.manifest.id)));
    }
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
        entry.get_or_insert_default().source = Some(from.display().to_string());
    }) {
        fs::rename(&dir, new)?;
        fs::rename(&old, dir)?;
        return Err(e);
    }
    Ok(())
}

/// Accepts `p`'s files as they were when it was listed; refused once they changed.
pub fn accept(state: &AppState, p: &Plugin) -> Result<()> {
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
    let settings = crate::sessions::lock(state)?;
    let dir = home(state, p)?;
    let lock = state.locks.get(&dir);
    let _guard = lock.lock().unwrap();
    if !dir.is_dir() {
        return Err(other("Plugin folder is missing"));
    }
    change(&settings, &p.scope, &p.manifest.id, |e| {
        e.get_or_insert_default().on = on
    })
}

pub fn set_setting(state: &AppState, p: &Plugin, key: &str, value: SettingValue) -> Result<()> {
    let settings = crate::sessions::lock(state)?;
    let dir = home(state, p)?;
    let lock = state.locks.get(&dir);
    let _guard = lock.lock().unwrap();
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
    })
}

/// `PLUGIN_OPT_<KEY>` pairs for every declared setting of `manifest` in `scope`.
pub fn setting_env(state: &AppState, scope: &Scope, manifest: &Manifest) -> Vec<(String, String)> {
    let saved = setting_values(&entry(state, scope, &manifest.id).settings);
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
    let dir = home(state, p)?;
    let lock = state.locks.get(&dir);
    let _guard = lock.lock().unwrap();
    let (m, hash, _) = load(&dir)?;
    let entry = entry(state, &p.scope, &m.id);
    if !entry.on {
        return Err(other(format!("{} is off", m.name)));
    }
    if entry.hash.as_ref() != Some(&hash) || p.hash != hash {
        return Err(other(format!("{} changed: review it first", m.name)));
    }
    let none = || other(format!("{} has no such command", m.name));
    let tab = |id| m.tabs.iter().find(|tab| tab.id == id).ok_or_else(none);
    let argv = match cmd {
        Cmd::Source(t) => tab(t)?.source.clone(),
        Cmd::Tui(t) => tab(t)?.tui.clone(),
        Cmd::Action(t, a, row) => tab(t)?
            .actions
            .iter()
            .find(|x| x.id == a)
            .map(|a| fill(&a.run, row))
            .transpose()?,
        Cmd::Install => m.worktree.map(|w| w.install),
        Cmd::Teardown => m.worktree.map(|w| w.teardown),
    };
    let argv = argv.ok_or_else(none)?;
    let saved = setting_values(&entry.settings);
    let env = env(state, matches!(cmd, Cmd::Tui(_)), &m.settings, &saved);
    let path = env
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.as_os_str());
    start(proc::Spec {
        program: program(&dir, &argv[0], path.unwrap_or_default())?,
        args: argv[1..].iter().map(OsString::from).collect(),
        cwd: cwd.into(),
        env,
        temporary_dir: None,
    })
}

pub fn execute(
    state: &AppState,
    p: &Plugin,
    cmd: Cmd<'_>,
    cwd: &Path,
    confirmed: Option<(&Path, &[OsString])>,
    cancel: &Cancel,
) -> Result<Output> {
    let process = with_spec(state, p, cmd, cwd, |spec| {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        if confirmed.is_some_and(|(program, args)| program != spec.program || args != spec.args) {
            return Err(other("Plugin command changed. Try again."));
        }
        Proc::spawn(&spec)
    })?;
    collect(process, cancel)
}

/// Runs `spec` with stdin closed to its exit, or until `cancel`; past `MAX` of stdout it is ended.
pub fn run(spec: &proc::Spec, cancel: &Cancel) -> Result<Output> {
    collect(Proc::spawn(spec)?, cancel)
}

fn collect(mut p: Proc, cancel: &Cancel) -> Result<Output> {
    drop(p.stdin.take());
    let mut stdout = p.stdout.take().ok_or_else(|| other("No stdout"))?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = vec![];
        let read = (&mut stdout).take(MAX + 1).read_to_end(&mut out);
        _ = tx.send(read.map(|_| out));
    });
    let cancelled = || cancel.load(Ordering::SeqCst);
    let read = loop {
        match rx.recv_timeout(TICK) {
            _ if cancelled() => break Err(Error::Cancelled),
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
    let dirs = match fs::read_dir(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        dirs => dirs?,
    };
    let names = dirs.filter_map(|e| e.ok()?.file_name().into_string().ok());
    // A dot is no id's: the staging and trash folders of installs and removes.
    let mut names: Vec<_> = names.filter(|n| !n.starts_with('.')).collect();
    names.sort();
    Ok(names
        .iter()
        .map(|n| plugin(state, scope, &root, n))
        .collect())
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
    match raw.get("detached").and_then(toml::Value::as_integer) {
        Some(1 | 2) => {}
        Some(3..) => return Err(other("This plugin needs a newer Detached")),
        _ => return Err(other("plugin.toml needs detached = 1 or 2")),
    }
    let m: Manifest = toml::from_str(text).map_err(bad)?;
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
        if t.tui.is_some() && !(t.columns.is_empty() && t.actions.is_empty()) {
            return Err(other(format!(
                "Tab {}: a TUI has no columns or actions",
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
    for argv in m.commands() {
        let program = argv.first().ok_or_else(|| other("A command is empty"))?;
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
    Ok(m)
}

fn setting_key(k: &str) -> Result<()> {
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

fn id(id: &str) -> Result<()> {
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

/// `run` with each `{key}` replaced once by the row's value, inside its argument; a value is
/// never the program nor, unless after a literal `--`, an option.
fn fill(run: &[String], row: Option<&Row>) -> Result<Vec<String>> {
    let mut dashed = false;
    let mut argv = vec![run[0].clone()];
    for arg in &run[1..] {
        let Some(first) = KEY.find(arg) else {
            dashed |= arg == "--";
            argv.push(arg.clone());
            continue;
        };
        let filled = substitute(arg, row)?;
        // Windows tools take `/x` as an option too.
        let option = filled.starts_with('-') || cfg!(windows) && filled.starts_with('/');
        if first.start() == 0 && option && !dashed {
            return Err(other(format!(
                "{filled} would be an option: put -- before {arg}"
            )));
        }
        argv.push(filled);
    }
    Ok(argv)
}

fn substitute(text: &str, row: Option<&Row>) -> Result<String> {
    if !KEY.is_match(text) {
        return Ok(text.into());
    }
    let row = row.ok_or_else(|| other("This action needs a row"))?;
    let mut bad = None;
    let value = |c: &Captures| match row.get(&c[1]) {
        Some(Value::String(s)) => s.clone(),
        Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
        _ => {
            bad.get_or_insert_with(|| c[1].to_string());
            String::new()
        }
    };
    let filled = KEY.replace_all(text, value).into_owned();
    if let Some(key) = bad {
        return Err(other(format!(
            "The row's {key} is not a text, a number or a boolean"
        )));
    }
    Ok(filled)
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
            settings: vec![],
            themes: vec!["themes/dusk.json".into()],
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
                },
                Tab {
                    id: "psql".into(),
                    title: "psql".into(),
                    source: None,
                    columns: vec![],
                    actions: vec![],
                    tui: Some(vec!["psql".into()]),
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
}
