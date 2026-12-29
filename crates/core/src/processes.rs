//! Defined processes: a repo's definitions, a store kind, and their runs on a PTY with the login
//! environment and their env profile, the log plain text with the profile's values redacted.

use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::proc::pty::{self, CommandBuilder, Pty, PtySize};
use crate::secrets;
use crate::settings::repo_defaults::{self, At};
use crate::state::{AppState, Cancel};
use crate::store::{self, Item, Kind, RepoStore, Scope};

mod check;
pub mod gate;
mod lines;
mod run;
pub mod scripts;

pub use check::start as start_check;

const EXT: &str = ".toml";
pub use crate::redact::REDACTED;
pub(crate) use crate::redact::{redact_str, redactions};
use lines::Lines;

/// What is left to agents of a process: all of it until a person closes it. In a file "off" is what
/// nobody chose up to 0.11.3, and a person's is `CLOSED`; a computer on 0.11.3 is told "off".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agents {
    #[serde(rename = "off", alias = "closed")]
    Closed,
    /// Read its log.
    Read,
    /// Also start, stop and restart it.
    #[default]
    Start,
}

const UNSET: &str = "agents = \"off\"\n";
const CLOSED: &str = "agents = \"closed\"\n";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Definition {
    #[serde(skip)]
    pub name: String,
    pub command: String,
    /// Relative to the repo; empty is the repo.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub folder: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// A regex: the first line of output it matches makes the process ready.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ready: Option<String>,
    pub agents: Agents,
}

impl Definition {
    /// Refuses agents what a person closed to them.
    pub fn allows(&self, agents: Agents) -> Result<()> {
        if self.agents >= agents {
            return Ok(());
        }
        let what = match agents {
            Agents::Start => "start, stop or restart it",
            _ => "read its log",
        };
        Err(Error::Other(format!(
            "The owner closed {} to agents: they may not {what}.",
            self.name
        )))
    }
}

/// Why a definition cannot run. Other machines read it as its words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Unusable {
    NotAccepted,
    Broken(String),
}

const NOT_ACCEPTED: &str = "Accept it on the Sharing page first.";

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAccepted => NOT_ACCEPTED,
            Self::Broken(why) => why,
        })
    }
}

impl From<String> for Unusable {
    fn from(why: String) -> Self {
        match why == NOT_ACCEPTED {
            true => Self::NotAccepted,
            false => Self::Broken(why),
        }
    }
}

impl From<Error> for Unusable {
    fn from(why: Error) -> Self {
        Self::Broken(why.to_string())
    }
}

impl From<Unusable> for String {
    fn from(why: Unusable) -> Self {
        why.to_string()
    }
}

/// A definition as the repo's store lists it; one that does not load says why.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub item: Item,
    pub def: std::result::Result<Definition, Unusable>,
}

/// `repo`'s definitions, each the one that overrides the others of its name.
pub fn list<'a>(state: &AppState, repo: impl Into<At<'a>>) -> Result<Vec<Entry>> {
    let repo = repo.into();
    let store = RepoStore::open(state, repo.path)?;
    let found = store
        .list(state, Kind::Processes)?
        .into_iter()
        .filter_map(|entry| match entry {
            Ok(item) if !item.overridden && item.name.ends_with(EXT) => {
                let name = item.name.strip_suffix(EXT).unwrap_or(&item.name).to_owned();
                let def = load(&item).map(|d| Definition {
                    name: name.clone(),
                    ..d
                });
                Some(Entry { name, item, def })
            }
            Err(fault) if !fault.overridden && fault.name.ends_with(EXT) => {
                let name = fault
                    .name
                    .strip_suffix(EXT)
                    .unwrap_or(&fault.name)
                    .to_owned();
                let item = Item {
                    kind: fault.kind,
                    name: fault.name,
                    scope: fault.scope,
                    path: fault.path,
                    hash: String::new(),
                    trusted: false,
                    overridden: false,
                };
                Some(Entry {
                    name,
                    item,
                    def: Err(Unusable::Broken(fault.reason)),
                })
            }
            _ => None,
        })
        .collect();
    Ok(repo_defaults::with_check(state, repo, found))
}

pub(crate) fn load(item: &Item) -> std::result::Result<Definition, Unusable> {
    if !item.trusted {
        return Err(Unusable::NotAccepted);
    }
    let (files, links) = store::read(&item.path, false)?;
    match files.get(Path::new("")) {
        Some(text) if store::hash(&files, &links) == item.hash => {
            from_file(text).map_err(|e| Unusable::Broken(misread(&item.name, text, &e)))
        }
        Some(_) => Err(Unusable::Broken("It changed while loading.".into())),
        None => Err(Unusable::Broken("A definition is one file.".into())),
    }
}

fn from_file(text: &[u8]) -> std::result::Result<Definition, toml::de::Error> {
    let mut def: Definition = toml::from_slice(text)?;
    let words: toml::Table = toml::from_slice(text)?;
    if words.get("agents").and_then(|word| word.as_str()) == Some("off") {
        def.agents = Agents::default();
    }
    Ok(def)
}

/// The error in one line, without the drawing of the text it stands in.
fn misread(name: &str, text: &[u8], e: &toml::de::Error) -> String {
    let before = &text[..e.span().map_or(0, |at| at.start)];
    let line = before.iter().filter(|b| **b == b'\n').count() + 1;
    format!("{name}, line {line}: {}", e.message())
}

/// The definition `name` of `repo`, once it loads.
pub fn get<'a>(state: &AppState, repo: impl Into<At<'a>>, name: &str) -> Result<Definition> {
    let entry =
        entry(state, repo, name)?.ok_or_else(|| Error::Other(format!("No process \"{name}\".")))?;
    entry.def.map_err(|e| Error::Other(format!("{name}: {e}")))
}

pub fn entry<'a>(state: &AppState, repo: impl Into<At<'a>>, name: &str) -> Result<Option<Entry>> {
    Ok(list(state, repo)?.into_iter().find(|e| e.name == name))
}

fn definition_file(def: &Definition) -> Result<store::Files> {
    check(def)?;
    let mut text = toml::to_string(def).map_err(|e| Error::Other(e.to_string()))?;
    // The last field, so nothing of the command can be taken for it.
    if let Some(rest) = text.strip_suffix(UNSET) {
        text = format!("{rest}{CLOSED}");
    }
    Ok([(PathBuf::new(), text.into_bytes())].into())
}

/// Creates a definition only if its name is free in both repo scopes.
pub fn create<'a>(state: &AppState, repo: impl Into<At<'a>>, def: &Definition) -> Result<()> {
    let repo = repo.into();
    crate::knowledge::require_writable(state, repo.path)?;
    let files = definition_file(def)?;
    let store = RepoStore::open(state, repo.path)?;
    let name = format!("{}{EXT}", def.name);
    let lock = state.locks.get(&store.local);
    let _guard = lock.lock().unwrap();
    for scope in [Scope::Local, Scope::Shared] {
        let path = store.path(state, Kind::Processes, scope, &name)?;
        if path.try_exists()? {
            return Err(Error::ProcessExists(def.name.clone()));
        }
    }
    if repo_defaults::own_check(state, repo, &store, def)? {
        return Ok(());
    }
    match store.write_locked(state, Kind::Processes, &name, &files) {
        Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(Error::ProcessExists(def.name.clone()))
        }
        result => result,
    }
}

/// Writes `def` over the one of its name, or as a new item where the repo's Sharing page puts them.
pub fn save<'a>(state: &AppState, repo: impl Into<At<'a>>, def: &Definition) -> Result<()> {
    put(state, repo.into(), None, def)
}

/// Writes `def`, made from `was`, unless somebody changed the definition since; when only `agents`
/// is new, it is set on what stands now.
pub fn change<'a>(
    state: &AppState,
    repo: impl Into<At<'a>>,
    was: &Definition,
    def: &Definition,
) -> Result<()> {
    put(state, repo.into(), Some(was), def)
}

fn put(state: &AppState, repo: At, was: Option<&Definition>, def: &Definition) -> Result<()> {
    crate::knowledge::require_writable(state, repo.path)?;
    let store = RepoStore::open(state, repo.path)?;
    let name = format!("{}{EXT}", def.name);
    let lock = state.locks.get(&store.local);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut def = def.clone();
    if let Some(was) = was {
        let agents = def.agents;
        let with = |of: &Definition| Definition {
            agents,
            ..of.clone()
        };
        let only_agents = agents != was.agents && def == with(was);
        match entry(state, repo, &def.name)?.map(|e| e.def) {
            Some(Err(Unusable::NotAccepted)) => {}
            Some(Ok(now)) if only_agents => def = with(&now),
            Some(Ok(now)) if now == *was => {}
            _ => {
                return Err(Error::Other(format!(
                    "{} changed meanwhile, so nothing was saved.",
                    def.name
                )));
            }
        }
    }
    let files = definition_file(&def)?;
    match find(state, &store, &def.name)? {
        Some(item) if !item.trusted => Err(Error::Other(format!(
            "Accept {} on the Sharing page before changing it.",
            item.path.display()
        ))),
        Some(item) => {
            store::atomic(&item.path, &files[Path::new("")])?;
            store::remember(state, &item.path, &store::hash(&files, &Default::default()))
        }
        None if repo_defaults::own_check(state, repo, &store, &def)? => Ok(()),
        None => store.write_locked(state, Kind::Processes, &name, &files),
    }
}

pub fn remove<'a>(state: &AppState, repo: impl Into<At<'a>>, name: &str) -> Result<()> {
    let repo = repo.into();
    crate::knowledge::require_writable(state, repo.path)?;
    let store = RepoStore::open(state, repo.path)?;
    let lock = state.locks.get(&store.local);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    match find(state, &store, name)? {
        Some(item) if !item.trusted => Err(Error::Other(format!(
            "Accept {} on the Sharing page before removing it.",
            item.path.display()
        ))),
        Some(item) => {
            store::no_links(&item.path)?;
            if std::fs::symlink_metadata(&item.path)?.is_dir() {
                std::fs::remove_dir_all(&item.path)?;
            } else {
                std::fs::remove_file(&item.path)?;
            }
            store::revoke(state, &item.path.to_string_lossy())
        }
        None if name == gate::NAME && repo_defaults::no_check(state, repo)? => Ok(()),
        None => Err(Error::Other(format!("No process \"{name}\"."))),
    }
}

fn find(state: &AppState, store: &RepoStore, name: &str) -> Result<Option<Item>> {
    store.find(state, Kind::Processes, &format!("{name}{EXT}"))
}

pub fn check(def: &Definition) -> Result<()> {
    let bad = |e: String| Err(Error::Other(e));
    let named = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    if def.name.is_empty() || def.name.starts_with('.') || !def.name.chars().all(named) {
        return bad(format!(
            "\"{}\" is not a process name: letters, digits, '.', '_' or '-'.",
            def.name
        ));
    }
    if def.command.trim().is_empty() {
        return bad("A process needs a command.".into());
    }
    let inside = Path::new(&def.folder)
        .components()
        .all(|c| matches!(c, Component::Normal(_)));
    if !inside {
        return bad(format!("The folder {} must stay in the repo.", def.folder));
    }
    if let Some(r) = &def.ready {
        Regex::new(r).map_err(|e| Error::Other(format!("The readiness pattern: {e}")))?;
    }
    Ok(())
}

/// What a run reports, from threads of its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Line(String),
    /// A line not ended yet, a question say; the next `Open` or `Line` takes its place.
    Open(String),
    /// A line matched the readiness pattern; once.
    Ready,
    /// The leader's code, None after a signal; once what it started has ended too, and after the
    /// lines that were in the PTY.
    Exit(Option<i32>),
}

/// A process running on its PTY; dropped, it hangs up on it.
pub struct Run {
    pty: Arc<Mutex<Option<Pty>>>,
    stopper: Stopper,
    given: Option<Given>,
    ready_pattern: bool,
    /// The batch file cmd reads the command from while it runs.
    #[cfg(windows)]
    _script: tempfile::TempPath,
}

/// The values a run got from its environment.
#[derive(Clone)]
pub struct Given {
    pub profile: String,
    values: Arc<Vec<(String, String)>>,
    workspace: Option<String>,
    repo: PathBuf,
}

impl Given {
    /// Whether a run started now would get other values.
    pub fn is_old(&self, state: &AppState) -> bool {
        let at = At {
            workspace: self.workspace.as_deref(),
            path: &self.repo,
        };
        secrets::values_for(state, &self.profile, at).ok().as_ref() != Some(&*self.values)
    }
}

/// What stops a run, from any thread, while the run stays where it is.
#[derive(Clone)]
pub struct Stopper {
    pid: u32,
    ended: Arc<(Mutex<bool>, Condvar)>,
    #[cfg(unix)]
    session: Arc<crate::os::Session>,
    #[cfg(windows)]
    job: Arc<crate::proc::job::Job>,
}

/// Runs `def` of `repo` with the login environment and its profile; `out` gets what it prints.
pub fn start<'a>(
    state: &AppState,
    repo: impl Into<At<'a>>,
    def: &Definition,
    out: impl Fn(Output) + Send + Sync + 'static,
) -> Result<Run> {
    start_run(state, repo.into(), def, None, false, out)
}

pub fn start_local<'a>(
    state: &AppState,
    repo: impl Into<At<'a>>,
    def: &Definition,
    out: impl Fn(Output) + Send + Sync + 'static,
) -> Result<Run> {
    start_run(state, repo.into(), def, None, true, out)
}

fn start_run(
    state: &AppState,
    repo: At,
    def: &Definition,
    cancel: Option<&Cancel>,
    local_git: bool,
    out: impl Fn(Output) + Send + Sync + 'static,
) -> Result<Run> {
    check(def)?;
    let values = match &def.profile {
        Some(p) => secrets::values_for(state, p, repo)?,
        None => vec![],
    };
    let ready = def.ready.as_deref().map(Regex::new).transpose();
    let ready = ready.map_err(|e| Error::Other(e.to_string()))?;
    let cwd = repo.path.join(&def.folder);
    if !cwd.is_dir() {
        return Err(Error::Other(format!("{} is not a folder.", cwd.display())));
    }
    let env = state.env();
    // portable-pty quotes each argument as the C runtime reads it, which cmd does not: cmd runs
    // the command as a batch file's line, so it expands every variable itself. It starts in the
    // script's folder and gets its bare name, so no path reaches cmd's command line unquoted.
    #[cfg(windows)]
    let script = {
        let mut f = tempfile::Builder::new().suffix(".cmd").tempfile()?;
        let folder = cwd.display().to_string().replace('%', "%%");
        let lines = def.command.lines().map(|l| called(l, &cwd, &env.path));
        let command = lines.collect::<Vec<_>>().join("\r\n");
        let text = format!(
            "@chcp 65001 >nul\r\n@cd /d \"{folder}\" || exit /b 1\r\n@echo off\r\n{command}\r\n"
        );
        std::io::Write::write_all(&mut f, text.as_bytes())?;
        f.into_temp_path()
    };
    #[cfg(windows)]
    let (argv, cwd) = (
        vec![
            "cmd".into(),
            "/C".into(),
            script.file_name().unwrap_or_default().to_owned(),
        ],
        script.parent().unwrap_or(&cwd).to_path_buf(),
    );
    #[cfg(unix)]
    let argv = vec!["sh".into(), "-c".into(), def.command.clone().into()];
    let mut cmd = CommandBuilder::from_argv(argv);
    cmd.cwd(cwd);
    for (k, v) in env.login.iter() {
        cmd.env(k, v);
    }
    cmd.env("PATH", &env.path);
    if let Some(display) = &env.display {
        for (k, v) in display.vars() {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            }
        }
    }
    for (k, v) in env.vars.iter().chain(values.iter()) {
        cmd.env(k, v);
    }
    if local_git {
        cmd.env(crate::git::ALLOW_PROTOCOL, "");
    }
    let size = PtySize {
        rows: 50,
        cols: 200,
        ..Default::default()
    };
    if local_git || def.name == gate::NAME {
        crate::council::marks::require(state, repo.path)?;
    }
    if let Some(cancel) = cancel {
        crate::git::worktree::cancelled(cancel)?;
    }
    let spawned = pty::spawn(cmd, size)?;
    let out: Arc<dyn Fn(Output) + Send + Sync> = Arc::new(out);
    let has_ready = ready.is_some();
    let lines = Lines {
        pending: vec![],
        skipping: false,
        redact: redactions(values.iter().map(|(_, v)| v.as_str())),
        ready,
    };
    let mut run = run::drive(
        spawned,
        lines,
        out,
        #[cfg(windows)]
        script,
    )?;
    run.ready_pattern = has_ready;
    run.given = def.profile.clone().map(|profile| Given {
        profile,
        values: Arc::new(values),
        workspace: repo.workspace.map(Into::into),
        repo: repo.path.into(),
    });
    Ok(run)
}

impl Run {
    pub fn stopper(&self) -> Stopper {
        self.stopper.clone()
    }

    pub fn given(&self) -> Option<Given> {
        self.given.clone()
    }

    pub fn has_ready(&self) -> bool {
        self.ready_pattern
    }
}

impl std::ops::Deref for Run {
    type Target = Stopper;

    fn deref(&self) -> &Stopper {
        &self.stopper
    }
}

impl Stopper {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Asks its session to end, kills it after `proc::GRACE`; returns once all of it ended.
    /// On Windows its job is ended at once.
    pub fn stop(&self) {
        for term in [true, false] {
            if self.ended(Duration::ZERO) {
                return;
            }
            #[cfg(unix)]
            self.session.signal(term);
            #[cfg(windows)]
            let _ = (term, self.job.kill());
            if self.ended(crate::proc::GRACE) {
                return;
            }
        }
    }

    fn ended(&self, timeout: Duration) -> bool {
        let (lock, cvar) = &*self.ended;
        let guard = lock.lock().unwrap();
        *cvar.wait_timeout_while(guard, timeout, |e| !*e).unwrap().0
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if let Some(pty) = self.pty.lock().unwrap_or_else(|e| e.into_inner()).take() {
            pty.hangup();
        }
    }
}

/// `line` with `call` before each batch file it starts: without it, no later line of ours runs.
#[cfg(windows)]
fn called(line: &str, cwd: &Path, path: &str) -> String {
    let is_batch = |word: &str| {
        let dirs = std::iter::once(cwd.to_path_buf()).chain(std::env::split_paths(path));
        let found = dirs
            .flat_map(|d| {
                ["", ".com", ".exe", ".bat", ".cmd"].map(|e| d.join(format!("{word}{e}")))
            })
            .find(|p| p.extension().is_some() && p.is_file());
        let kind = found.and_then(|p| Some(p.extension()?.to_ascii_lowercase()));
        kind.is_some_and(|k| k == "bat" || k == "cmd")
    };
    let mut in_quotes = false;
    let parts = line.split("&&").map(|part| {
        let command = !in_quotes;
        in_quotes ^= part.matches('"').count() % 2 == 1;
        let start = part.trim_start();
        let word = match start.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next(),
            None => start.split_whitespace().next(),
        };
        match command && word.is_some_and(is_batch) {
            true => format!(" call {part}"),
            false => part.to_string(),
        }
    });
    parts.collect::<Vec<_>>().join("&&")
}

#[cfg(test)]
mod tests;
