//! What a plugin with files asks of Detached: environments, HTTP with secrets, private files.

mod allow;
mod env;
mod keep;
mod redact;
mod send;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value, json};

pub(crate) use allow::FILE as SECRET_HOSTS;
pub(crate) use allow::drop_secrets;
pub use allow::{SecretHost, list as secret_hosts, remove as remove_secret_host};
pub(crate) use env::repo_key;
pub use env::{names as environments, used_in};
pub use keep::keep as keep_variable;
#[cfg(test)]
pub(super) use send::Params as SendParams;

use super::files::{ReadResult, RunResult};
use super::{Plugin, Scope};
use crate::error::{Error, Result};
use crate::settings::repo_defaults::At;
use crate::state::{AppState, Cancel};
use crate::store::RepoStore;

const READ_CACHE_CAP: usize = 256;

/// Asks the owner whether a secret may go to an address. Watches the call's cancel itself.
pub type AskFn<'a> = dyn FnMut(&str, &str) -> Result<bool> + 'a;

enum Caller<'a> {
    /// The app reads a file that is open; nobody asked to send or write.
    Reading,
    Person,
    Agent {
        workspace: Option<&'a str>,
        ask: &'a mut AskFn<'a>,
    },
}

/// Answers `host/*` during one call of a plugin.
pub struct Host<'a> {
    state: &'a AppState,
    plugin: &'a Plugin,
    /// The open file, or the repository of the agent's chat.
    base: PathBuf,
    /// Where the environments were asked for; requests are sent from there.
    place: PathBuf,
    caller: Caller<'a>,
    workspace: Option<&'a str>,
    cancel: &'a Cancel,
    /// What stands for `⟦name⟧` on the person's screen.
    hidden: BTreeMap<String, String>,
}

impl<'a> Host<'a> {
    fn new(
        state: &'a AppState,
        plugin: &'a Plugin,
        at: At<'a>,
        cancel: &'a Cancel,
        caller: Caller<'a>,
    ) -> Self {
        Self {
            state,
            plugin,
            base: at.path.to_owned(),
            place: at.path.to_owned(),
            caller,
            workspace: at.workspace,
            cancel,
            hidden: BTreeMap::new(),
        }
    }

    fn at(&self) -> At<'_> {
        At {
            workspace: self.workspace,
            path: &self.place,
        }
    }

    pub fn reading(
        state: &'a AppState,
        plugin: &'a Plugin,
        file: impl Into<At<'a>>,
        cancel: &'a Cancel,
    ) -> Self {
        Self::new(state, plugin, file.into(), cancel, Caller::Reading)
    }

    /// The person runs a mark of `file`.
    pub fn person(
        state: &'a AppState,
        plugin: &'a Plugin,
        file: impl Into<At<'a>>,
        cancel: &'a Cancel,
    ) -> Self {
        Self::new(state, plugin, file.into(), cancel, Caller::Person)
    }

    pub fn agent(
        state: &'a AppState,
        plugin: &'a Plugin,
        repo: &'a Path,
        workspace: Option<&'a str>,
        cancel: &'a Cancel,
        ask: &'a mut AskFn<'a>,
    ) -> Self {
        let caller = Caller::Agent { workspace, ask };
        Self::new(
            state,
            plugin,
            At {
                workspace,
                path: repo,
            },
            cancel,
            caller,
        )
    }

    pub fn handle(&mut self, method: &str, params: Value) -> Result<Value> {
        if self.plugin.manifest.files.is_empty() {
            return Err(Error::Other("Only a plugin with [[files]] may ask".into()));
        }
        let reading = matches!(self.caller, Caller::Reading);
        match method {
            "host/environments" => {
                self.place = self.place_of(&params)?;
                let all = env::load_all(self.state, self.at())?;
                let all = all.into_iter().map(|env| {
                    let secrets: Vec<_> = env.secrets.into_keys().collect();
                    json!({"name": env.name, "values": env.values, "secrets": secrets, "places": env.places})
                });
                Ok(json!({ "environments": all.collect::<Vec<_>>() }))
            }
            "host/send" if reading => Err(Error::Other("Only a run sends requests".into())),
            "host/send" => {
                let _busy = self.state.plugin_files.enter(self.plugin, None);
                self.send(params)
            }
            "host/private/list" => self.private_list(&params),
            "host/private/write" if reading => Err(Error::Other("Only a run writes files".into())),
            "host/private/write" => self.private_write(&params),
            _ => Err(Error::Other("method not found".into())),
        }
    }

    /// Puts the values of secrets back, for the person's screen and nothing else.
    pub fn unmask(&self, result: &mut RunResult) {
        redact::unmask_run(result, &self.hidden);
    }

    /// `path` of the plugin, when it lies in the repository of the call or in one that an agent's
    /// workspace has.
    fn place_of(&self, params: &Value) -> Result<PathBuf> {
        let path = params["path"].as_str().filter(|path| !path.is_empty());
        // An open file stands for its folder.
        let folder = match self.base.is_dir() {
            true => &self.base,
            false => self.base.parent().unwrap_or(&self.base),
        };
        let Some(path) = path.map(|path| folder.join(path)) else {
            return Ok(self.base.clone());
        };
        if path == self.base {
            return Ok(path);
        }
        let key = env::repo_key(self.state, &path);
        if key == env::repo_key(self.state, &self.base) {
            // A private file has no environments of its own.
            let private = env::repo_root(&self.base).is_some()
                && crate::os::canonical(&path).is_ok_and(|path| path.starts_with(&key));
            return Ok(if private { self.base.clone() } else { path });
        }
        if let Caller::Agent { workspace, .. } = &self.caller {
            let settings = self.state.get_settings();
            let mut folders = (settings.workspaces.iter())
                .filter(|w| Some(w.id.as_str()) == *workspace)
                .flat_map(|w| &w.folders);
            if folders.any(|f| crate::os::canonical(Path::new(f)).is_ok_and(|f| key.starts_with(f)))
            {
                return Ok(path);
            }
        }
        Err(Error::Other(format!(
            "{} is outside of the repositories open here",
            path.display()
        )))
    }

    fn private_kind(&self) -> Result<&str> {
        let mut kinds = self.plugin.manifest.files.iter();
        kinds
            .find_map(|f| f.private.as_deref())
            .ok_or_else(|| Error::Other("The plugin has no private files".into()))
    }

    fn store(&self, params: &Value) -> Result<RepoStore> {
        let place = match params["path"].as_str().filter(|p| !p.is_empty()) {
            Some(_) => self.place_of(params)?,
            None => self.place.clone(),
        };
        let root = env::repo_root(&place)
            .ok_or_else(|| Error::Other("Private files need a git repository".into()))?;
        RepoStore::open(self.state, &root)
    }

    fn private_list(&self, params: &Value) -> Result<Value> {
        let files = self.store(params)?.list_private(self.private_kind()?)?;
        let files = files.into_iter().filter(|file| !file.overridden);
        let files: Vec<_> = files
            .map(|file| json!({"name": file.name, "path": file.path}))
            .collect();
        Ok(json!({ "files": files }))
    }

    fn private_write(&self, params: &Value) -> Result<Value> {
        let (Some(name), Some(text)) = (params["name"].as_str(), params["text"].as_str()) else {
            return Err(Error::Other(
                "host/private/write takes name and text".into(),
            ));
        };
        let kind = self.private_kind()?;
        let path = self
            .store(params)?
            .write_private(self.state, kind, name, text)?;
        Ok(json!({ "path": path }))
    }
}

type Key = (Scope, String);

fn key(plugin: &Plugin) -> Key {
    (plugin.scope.clone(), plugin.manifest.id.clone())
}

/// Plugins that wait for a server or the owner, and what they last read: a plugin serves one call at
/// a time, and other files must not wait for that.
#[derive(Default)]
pub struct FilesState {
    /// Each call that waits, with its question to the owner.
    busy: Mutex<HashMap<Key, Vec<Option<String>>>>,
    reads: Mutex<HashMap<(Key, PathBuf), ReadResult>>,
    /// Values for this time, by repository and environment.
    once: Mutex<HashMap<PathBuf, Kept>>,
}

type Kept = BTreeMap<String, BTreeMap<String, String>>;

pub struct Busy<'a> {
    files: &'a FilesState,
    key: Key,
    question: Option<String>,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        let mut busy = self.files.busy.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(all) = busy.get_mut(&self.key) {
            if let Some(at) = all.iter().position(|q| *q == self.question) {
                all.remove(at);
            }
            if all.is_empty() {
                busy.remove(&self.key);
            }
        }
    }
}

impl FilesState {
    /// Until the guard is dropped, `plugin` waits: with a `question` for the owner, else for a server.
    pub fn enter(&self, plugin: &Plugin, question: Option<String>) -> Busy<'_> {
        let key = key(plugin);
        let mut busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        busy.entry(key.clone()).or_default().push(question.clone());
        Busy {
            files: self,
            key,
            question,
        }
    }

    fn kept(&self, repo: &Path) -> Kept {
        let once = self.once.lock().unwrap_or_else(|e| e.into_inner());
        once.get(repo).cloned().unwrap_or_default()
    }

    /// `None` forgets the value.
    fn keep_once(&self, repo: PathBuf, environment: &str, name: &str, value: Option<&str>) {
        let mut once = self.once.lock().unwrap_or_else(|e| e.into_inner());
        let envs = once.entry(repo).or_default();
        let vars = envs.entry(environment.to_owned()).or_default();
        match value {
            Some(value) => drop(vars.insert(name.to_owned(), value.to_owned())),
            None => drop(vars.remove(name)),
        }
        envs.retain(|_, vars| !vars.is_empty());
    }

    pub(super) fn is_busy(&self, plugin: &Plugin) -> bool {
        let busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        busy.contains_key(&key(plugin))
    }

    /// What a call of `plugin` waits for the owner to answer.
    pub fn question(&self, plugin: &Plugin) -> Option<String> {
        let busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        busy.get(&key(plugin))?
            .iter()
            .flatten()
            .next_back()
            .cloned()
    }

    pub(super) fn remember_read(&self, plugin: &Plugin, path: &Path, read: ReadResult) {
        let mut reads = self.reads.lock().unwrap_or_else(|e| e.into_inner());
        if reads.len() >= READ_CACHE_CAP {
            reads.clear();
        }
        reads.insert((key(plugin), path.to_owned()), read);
    }

    pub(super) fn last_read(&self, plugin: &Plugin, path: &Path) -> Option<ReadResult> {
        let reads = self.reads.lock().unwrap_or_else(|e| e.into_inner());
        reads.get(&(key(plugin), path.to_owned())).cloned()
    }
}

/// Active plugin private kinds `(kind_name, default_extension)` in `ws`, sorted by kind name.
pub fn private_kinds(state: &AppState, ws: Option<&str>) -> Result<Vec<(String, Option<String>)>> {
    let mut kinds: BTreeMap<String, Option<String>> = BTreeMap::new();
    for plugin in super::list(state, ws)? {
        if plugin.shadowed || plugin.state != super::State::On {
            continue;
        }
        for handler in &plugin.manifest.files {
            if let Some(kind) = &handler.private {
                kinds
                    .entry(kind.clone())
                    .or_insert_with(|| handler.extensions.first().cloned());
            }
        }
    }
    Ok(kinds.into_iter().collect())
}
