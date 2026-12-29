//! Plugins from a folder, a Git URL, or the signed catalog: themes, tabs, commands, MCP and docs
//! servers, installed as a copy or linked in memory for dev mode, global or a workspace's own.
//! Commands run only through `spec`, while on and accepted.

pub mod catalog;
pub mod check;
mod dev;
pub mod files;
mod git;
pub mod host;
pub mod log;
pub mod mcp;
mod pipe;
pub(crate) mod rpc;
mod run;
mod schema;
mod validate;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::settings::Settings;
use crate::state::AppState;
use crate::store::{self, Files, Links};

pub(crate) use dev::DevRegistry;
pub use dev::{add_dev, dev_dirs, reload_dev};
use dev::{dev_plugin, load_dev};
pub use git::{
    GitCheckout, GitSource, GitUpdate, ManifestDiff, SectionDiff, check_git_update, fetch_git,
    fetch_git_update, install_git,
};
pub use pipe::HostFn;
pub use run::{Cmd, Output, Row, execute, execute_hook, rows, rows_for, run, spec, with_spec};
use run::{docs_spec, expand_plugin_dir, format_argv, mcp_spec, program, verify_docs, verify_mcp};
use schema::setting_values;
pub use schema::{
    Action, ActionContext, ActionOutput, Binary, DaemonDef, Docs, Exposure, FileHandler,
    GlobalAction, HOOK_EVENTS, Hook, MIN_POLL_SECS, MIN_SCHEDULE_SECS, Manifest, Mcp, NoticeLevel,
    PluginFilter, PluginInbox, PluginNotice, PluginOutput, Schedule, Secret, SettingDef,
    SettingKind, SettingValue, TAB_ICONS, Tab, Worktree,
};
use validate::{MAX_FILE_EXT_LEN, MAX_FILE_EXTENSIONS, valid_file_ext, valid_file_name};
use validate::{
    bare, check_runner, consent_files, inside, manifest, manifest_to_install, needs_consent,
};
pub(crate) use validate::{id, setting_key, valid};

pub const BLOCK: &str = "plugins";
/// The most a plugin's folder holds, and a command prints.
const MAX: u64 = 8 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    pub scope: Scope,
    pub id: String,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub playbooks: Vec<String>,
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

pub fn has_enabled(settings: &crate::settings::Settings, ws: Option<&str>) -> bool {
    let Some(b) = settings.block::<Block>(BLOCK) else {
        return false;
    };
    b.global.values().any(|e| e.on)
        || ws
            .and_then(|w| b.workspaces.get(w))
            .is_some_and(|m| m.values().any(|e| e.on))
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

/// A copy of the folder `from` into `scope`, off.
pub fn install(state: &AppState, from: &Path, scope: &Scope) -> Result<Plugin> {
    let from = crate::os::canonical(from)?;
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
    let from = crate::os::canonical(from)?;
    let (files, links) = source.read(&from)?;
    let m = manifest_to_install(&files, &links)?;
    let settings = crate::settings::lock(state)?;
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

pub fn update(state: &AppState, p: &Plugin, from: &Path) -> Result<()> {
    if p.dev || state.plugin_dev.contains(&p.scope, &p.manifest.id) {
        return Err(other("Dev plugins reload directly from their folder"));
    }
    let from = crate::os::canonical(from)?;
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
    let from = crate::os::canonical(from)?;
    let (files, links) = source.read(&from)?;
    if manifest_to_install(&files, &links)?.id != p.manifest.id {
        return Err(other(format!("Expected plugin {}", p.manifest.id)));
    }
    // Windows moves no folder that a program runs in.
    state.plugin_rpc.stop(&p.scope, &p.manifest.id);
    state.plugin_mcp.stop(&p.scope, &p.manifest.id);
    {
        let settings = crate::settings::lock(state)?;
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
    let settings = crate::settings::lock(state)?;
    let dir = home(state, p)?;
    let lock = state.locks.get(&dir);
    let _guard = lock.lock().unwrap();
    let loaded = load(&dir)?;
    if loaded.hash != p.hash {
        return Err(other(format!(
            "{} changed: review it again",
            loaded.manifest.name
        )));
    }
    change(&settings, &p.scope, &loaded.manifest.id, |e| {
        e.get_or_insert_default().hash = Some(loaded.hash)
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
        let settings = crate::settings::lock(state)?;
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
        let m = load_dev(&dev.dir, &p.manifest.id)?.manifest;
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
        mcp::clear_cache(state, &p.scope, &m.id);
        return Ok(());
    }
    if p.dev {
        return Err(other("Dev plugin is no longer linked"));
    }
    let id = {
        let settings = crate::settings::lock(state)?;
        let dir = home(state, p)?;
        let lock = state.locks.get(&dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let m = load(&dir)?.manifest;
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
    mcp::clear_cache(state, &p.scope, &id);
    Ok(())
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
    let dir = home(state, p)?;
    fs::symlink_metadata(&dir)?;
    if valid(&p.manifest.id) {
        crate::secrets::remove_plugin(state, &p.scope, &p.manifest.id)?;
    }
    // Windows moves no folder that a program runs in.
    state.plugin_rpc.stop(&p.scope, &p.manifest.id);
    state.plugin_mcp.stop(&p.scope, &p.manifest.id);
    {
        let settings = crate::settings::lock(state)?;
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
    Ok(())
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
struct OutputEnvelope {
    #[serde(default)]
    notice: Option<PluginNotice>,
    #[serde(default)]
    inbox: Option<PluginInbox>,
}

/// Parses optional `{"notice": ..., "inbox": ...}` JSON from stdout.
pub fn parse_output(stdout: &[u8]) -> PluginOutput {
    let Some(text) = std::str::from_utf8(stdout).ok().map(str::trim) else {
        return PluginOutput::default();
    };
    if !text.starts_with('{') {
        return PluginOutput::default();
    }
    let Ok(env) = serde_json::from_str::<OutputEnvelope>(text) else {
        return PluginOutput::default();
    };
    let notice = env.notice.filter(|n| {
        !n.title.trim().is_empty() || n.body.as_deref().is_some_and(|b| !b.trim().is_empty())
    });
    let inbox = env.inbox.filter(|i| !i.text.trim().is_empty());
    PluginOutput { notice, inbox }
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
    let ts =
        crate::utc::from_secs(crate::os::now()).map_or_else(|| "0".into(), crate::utc::format_utc);
    let status = match run.exit {
        Some(code) => format!("exit {code}"),
        None => "failed".into(),
    };
    let (event, hook, detail) = (run.event, run.hook, run.detail.unwrap_or_default().trim());
    if run.exit != Some(0) {
        let redact = log::redactions(state, scope, plugin_id);
        let text = format!("{event} {hook} {status}: {}", crate::logger::last(detail));
        log::tell(plugin_id, &text, &redact);
    }
    let line = format!(
        "{ts}  {event}  {hook}  {status}  {}ms  {detail}",
        run.duration_ms
    );
    append_log(state, scope, plugin_id, line.trim_end())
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

fn plugin(state: &AppState, scope: &Scope, root: &Path, name: &str) -> Plugin {
    let dir = root.join(name);
    let entry = entry(state, scope, name);
    let (manifest, hash, state, skills, playbooks) = match load(&dir) {
        Ok(l) => {
            let state = match entry.on {
                false => State::Off,
                true if l.consent && entry.hash.as_ref() != Some(&l.hash) => State::Consent,
                true => State::On,
            };
            (l.manifest, l.hash, state, l.skills, l.playbooks)
        }
        Err(e) => {
            let m = Manifest {
                id: name.into(),
                ..Default::default()
            };
            (
                m,
                String::new(),
                State::Broken(e.to_string()),
                Vec::new(),
                Vec::new(),
            )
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
        skills,
        playbooks,
    }
}

fn entry(state: &AppState, scope: &Scope, id: &str) -> Entry {
    let block = state.get_settings().block::<Block>(BLOCK);
    (block.unwrap_or_default().entries(scope).remove(id)).unwrap_or_default()
}

/// Edits one entry; a workspace that is gone loses its entries here.
fn change(
    settings: &crate::settings::Lock<'_>,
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

struct Loaded {
    manifest: Manifest,
    hash: String,
    consent: bool,
    skills: Vec<String>,
    playbooks: Vec<String>,
}

/// The folder's manifest, hash and whether it needs consent; refused if its folder is not named by its id.
fn load(dir: &Path) -> Result<Loaded> {
    let (files, links) = store::read_capped(dir, MAX)?;
    let m = manifest(&files, &links)?;
    if dir.file_name() != Some(m.id.as_ref()) {
        return Err(other(format!("Its folder is not named {}", m.id)));
    }
    let consent = needs_consent(&m, &files, &links);
    let (skills, playbooks) = consent_files(&files, &links);
    Ok(Loaded {
        manifest: m,
        hash: store::hash(&files, &links),
        consent,
        skills,
        playbooks,
    })
}
