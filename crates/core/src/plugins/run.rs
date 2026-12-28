use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use regex::{Captures, Regex};
use serde_json::Value;

use super::dev::load_dev;
use super::schema::{
    Action, ActionContext, GlobalAction, Manifest, Secret, SettingDef, SettingValue, setting_values,
};
use super::validate::{bare, inside};
use super::{MAX, Plugin, active, catalog, entry, home, load, log, other, setting_env_from};
use crate::error::{Error, Result};
use crate::proc::{self, Proc};
use crate::state::{AppState, Cancel};

const TICK: Duration = Duration::from_millis(50);
pub(super) const CMD_TIMEOUT: Duration = Duration::from_secs(60);
pub(super) const WORKTREE_CMD_TIMEOUT: Duration = Duration::from_secs(300);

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
    Files(usize),
}

#[derive(Debug)]
pub struct Output {
    pub stdout: Vec<u8>,
    /// Its tail.
    pub stderr: String,
    /// None when a signal ended it.
    pub code: Option<i32>,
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
    with_spec_redacted(state, p, cmd, cwd, |spec, _| start(spec))
}

pub(super) enum StartSpec {
    Ready(proc::Spec, Vec<String>),
    Binary(catalog::PendingBinary),
}

impl StartSpec {
    pub(super) fn redact(&self) -> &[String] {
        match self {
            Self::Ready(_, redact) => redact,
            Self::Binary(b) => b.redact(),
        }
    }

    pub(super) fn resolve(self, stop: &Cancel) -> Result<(proc::Spec, Vec<String>)> {
        match self {
            Self::Ready(spec, redact) => Ok((spec, redact)),
            Self::Binary(b) => b.resolve(&Cancel::default(), Some(stop)),
        }
    }
}

enum SpecReady<T> {
    Done(T),
    Binary(catalog::PendingBinary),
}

pub(super) fn with_spec_redacted<T>(
    state: &AppState,
    p: &Plugin,
    cmd: Cmd<'_>,
    cwd: &Path,
    start: impl FnOnce(proc::Spec, Vec<String>) -> Result<T>,
) -> Result<T> {
    with_spec_resolved(state, p, cmd, cwd, &Cancel::default(), start)
}

pub(super) fn with_spec_resolved<T>(
    state: &AppState,
    p: &Plugin,
    cmd: Cmd<'_>,
    cwd: &Path,
    cancel: &Cancel,
    start: impl FnOnce(proc::Spec, Vec<String>) -> Result<T>,
) -> Result<T> {
    let mut start = Some(start);
    match with_spec_inner(state, p, cmd, cwd, &mut start)? {
        SpecReady::Done(out) => Ok(out),
        SpecReady::Binary(binary) => {
            let (spec, redact) = binary.resolve(cancel, None)?;
            let run = start
                .take()
                .ok_or_else(|| other("Plugin spec starter was already consumed"))?;
            run(spec, redact)
        }
    }
}

pub(super) fn mcp_spec(state: &AppState, p: &Plugin) -> Result<StartSpec> {
    service_spec(state, p, Cmd::Mcp)
}

pub(super) fn docs_spec(state: &AppState, p: &Plugin) -> Result<StartSpec> {
    service_spec(state, p, Cmd::Docs)
}

fn service_spec(state: &AppState, p: &Plugin, cmd: Cmd<'_>) -> Result<StartSpec> {
    let mut start = Some(|spec, redact| Ok((spec, redact)));
    match with_spec_inner(state, p, cmd, &p.dir, &mut start)? {
        SpecReady::Done((spec, redact)) => Ok(StartSpec::Ready(spec, redact)),
        SpecReady::Binary(binary) => Ok(StartSpec::Binary(binary)),
    }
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
        let loaded = load_dev(&dev.dir, &p.manifest.id)?;
        if !dev.on {
            return Err(other(format!("{} is off", loaded.manifest.name)));
        }
        return f(dev.dir, loaded.manifest, dev.settings);
    }
    if p.dev {
        return Err(other(format!("{} is no longer linked", p.manifest.id)));
    }
    let dir = home(state, p)?;
    let lock = state.locks.get(&dir);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let loaded = load(&dir)?;
    let entry = entry(state, &p.scope, &loaded.manifest.id);
    if !entry.on {
        return Err(other(format!("{} is off", loaded.manifest.name)));
    }
    if entry.hash.as_ref() != Some(&loaded.hash) || p.hash != loaded.hash {
        return Err(other(format!(
            "{} changed: review it first",
            loaded.manifest.name
        )));
    }
    f(dir, loaded.manifest, setting_values(&entry.settings))
}

fn with_spec_inner<T, F>(
    state: &AppState,
    p: &Plugin,
    cmd: Cmd<'_>,
    cwd: &Path,
    start: &mut Option<F>,
) -> Result<SpecReady<T>>
where
    F: FnOnce(proc::Spec, Vec<String>) -> Result<T>,
{
    with_verified(state, p, |dir, m, saved| {
        let none = || other(format!("{} has no such command", m.name));
        let tab = |id| m.tabs.iter().find(|tab| tab.id == id).ok_or_else(none);
        let plugin_dir = dir.to_string_lossy();
        let selected_binary = catalog::select_binary(m.binaries()).cloned();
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
            Cmd::Files(idx) => m.files.get(idx).and_then(|f| f.run.clone()),
            Cmd::Hook(h) => m.hooks.iter().find(|x| x.id == h).map(|h| h.run.clone()),
        };
        let argv = argv.ok_or_else(none)?;
        let daemon = matches!(cmd, Cmd::Mcp | Cmd::Docs | Cmd::Files(_));
        let mut env = env(state, matches!(cmd, Cmd::Tui(_)), &m.settings, &saved);
        let redact = inject_secrets(state, p, &m.id, &m.name, &m.secrets, &mut env)?;
        let path = env
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.as_os_str());
        let args = match cmd {
            Cmd::Action(..) | Cmd::GlobalAction(..) => {
                argv[1..].iter().map(OsString::from).collect()
            }
            Cmd::Mcp | Cmd::Docs | Cmd::Hook(_) | Cmd::Files(_) => argv[1..]
                .iter()
                .map(|a| expand_plugin_dir(a, &dir))
                .collect(),
            _ => argv[1..]
                .iter()
                .map(|a| OsString::from(a.replace("{plugin_dir}", &plugin_dir)))
                .collect(),
        };
        let cwd = if daemon { dir.clone() } else { cwd.into() };
        if argv[0] == "{binary}" {
            let binary = selected_binary.ok_or_else(|| {
                other(format!(
                    "{} has no binary for {}",
                    m.name,
                    crate::update::platform()
                ))
            })?;
            return Ok(SpecReady::Binary(catalog::PendingBinary::new(
                state, binary, args, cwd, env, redact,
            )?));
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
    })
}

fn inject_secrets(
    state: &AppState,
    p: &Plugin,
    id: &str,
    name: &str,
    secrets: &[Secret],
    env: &mut Vec<(String, OsString)>,
) -> Result<Vec<String>> {
    if secrets.is_empty() {
        return Ok(Vec::new());
    }
    let stored = crate::secrets::plugin_values(state, &p.scope, id)?;
    let redact = crate::processes::redactions(stored.values().map(String::as_str));
    let norm = |k: &str| {
        if cfg!(windows) {
            k.to_ascii_uppercase()
        } else {
            k.to_owned()
        }
    };
    for secret in secrets {
        let value = stored
            .get(&secret.name)
            .filter(|v| !v.is_empty())
            .or(secret.default.as_ref());
        let Some(value) = value else {
            if secret.required {
                return Err(other(format!("{name} requires secret {}", secret.name)));
            }
            continue;
        };
        let k = norm(&secret.name);
        env.retain(|(existing, _)| existing != &k);
        env.push((k, value.into()));
    }
    Ok(redact)
}

pub(super) fn cmd_timeout(cmd: Cmd<'_>) -> Duration {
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

pub(super) fn execute_timed(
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
    let spawned = with_spec_resolved(state, p, cmd, cwd, cancel, |spec, r| {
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
                log::failed(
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
            let tell = if out.code == Some(0) {
                log::line
            } else {
                log::failed
            };
            tell(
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
            log::failed(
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
    let process = with_spec_resolved(state, p, Cmd::Hook(hook), cwd, cancel, |spec, _| {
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

pub(super) fn run_with_stdin(
    spec: &proc::Spec,
    stdin: Vec<u8>,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<Output> {
    collect(Proc::spawn(spec)?, Some(stdin), timeout, cancel)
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

pub(super) fn expand_plugin_dir(arg: &str, dir: &Path) -> OsString {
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

/// A bare name on `path`, else the file in the plugin's folder.
pub(super) fn program(dir: &Path, name: &str, path: &OsStr) -> Result<PathBuf> {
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
