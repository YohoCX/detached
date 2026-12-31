//! Trusted chats, tracked sessions and deadline-bound probes have private adapters. Other
//! ACP sessions share adapters by executable and environment. Each connection has its own thread.
//! Only the blocking backend interface leaves this crate.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::DeleteSessionRequest;
use detached_core::adapters::{self, ANTIGRAVITY, BLOCK, CODEX, Launch, Provider, RepoTrust};
use detached_core::backend::codex_isolation::{codex_home, home, isolate};
use detached_core::backend::{
    self, Backend, Caps, Events, Kind, Mode, Opened, Past, Piece, Spec, Update,
};
use detached_core::chat_index;
use detached_core::error::{Error, Result};
use detached_core::host::http as mcp;
use detached_core::proc;
use detached_core::state::AppState;
use serde_json::json;

mod adapter;
mod elicitation;
mod history;
mod session;
mod skills;
mod wire;

#[cfg(any(test, feature = "testutil"))]
pub mod testutil;

use adapter::{Event, Options};
use session::{Live, Open};

/// The backend of every ACP provider; its adapters serve the sessions of the whole process.
pub fn backend() -> &'static dyn Backend {
    static ACP: LazyLock<Acp> = LazyLock::new(Acp::default);
    &*ACP
}

/// An adapter's executable, arguments and env.
type Key = (PathBuf, Vec<OsString>, Vec<(String, OsString)>);

/// How long an adapter may take to start and a session to open, and a request or an unanswered
/// setting or Stop may take once it runs; a prompt is not bounded.
const START: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_secs(30);
const LIMITS_WAIT: Duration = Duration::from_secs(2);
const ACP_PLAN_ID: &str = "acp-plan";

#[derive(Default)]
struct Acp {
    /// Replaces `START` when set.
    start_wait: Option<Duration>,
    /// By executable, args and env: a start holds its slot alone, so a hung adapter blocks only its
    /// own version, and a participant with a home of its own gets an adapter of its own.
    adapters: Arc<Adapters>,
}

type Adapters = Mutex<HashMap<Key, Arc<Mutex<Weak<Live>>>>>;

impl Backend for Acp {
    fn caps_for(&self, provider: &Provider) -> Caps {
        Caps {
            limits: provider.id == ANTIGRAVITY.id,
            ..Caps::default()
        }
    }

    fn past(&self, core: &AppState, spec: &Spec) -> Result<Vec<Past>> {
        if spec.provider.id == CODEX.id {
            return backend::codex().past(core, spec);
        }
        let known = chat_index::index(core);
        if known.is_empty() {
            return Ok(vec![]);
        }
        let history = history::past(core, std::slice::from_ref(&spec.repo), Some(&known));
        if history.chats.is_empty()
            && let Some(error) = history.errors.into_iter().next()
        {
            return Err(Error::Other(error));
        }
        Ok(history.chats)
    }

    fn archive_past(
        &self,
        core: &AppState,
        provider: &'static Provider,
        folders: &[String],
    ) -> backend::History {
        if provider.id == CODEX.id {
            return backend::codex().archive_past(core, provider, folders);
        }
        history::past(core, folders, None)
    }

    fn transcript(&self, core: &AppState, spec: &Spec, id: &str) -> Result<Vec<Update>> {
        if spec.provider.id == CODEX.id {
            return backend::codex().transcript(core, spec, id);
        }
        history::transcript(core, id)
    }

    fn delete(&self, core: &AppState, spec: &Spec, id: &str) -> Result<()> {
        // Antigravity ACP has no `session/delete`; ownership is dropped in `chat_index`.
        if spec.provider.id == ANTIGRAVITY.id {
            return Ok(());
        }
        let (live, _, _) = self.adapter(core, spec)?;
        live.adapter
            .call(DeleteSessionRequest::new(id.to_string()), SHORT)
            .map(drop)
    }

    fn open(
        &self,
        core: &AppState,
        spec: &Spec,
        events: Events,
    ) -> Result<Box<dyn backend::Session>> {
        Ok(Box::new(self.start(core, spec, None, events)?))
    }

    fn resume(
        &self,
        core: &AppState,
        spec: &Spec,
        id: &str,
        events: Events,
    ) -> Result<Box<dyn backend::Session>> {
        Ok(Box::new(self.start(core, spec, Some(id), events)?))
    }
}

impl Acp {
    /// Starts or loads the session on the adapter of its version.
    fn start(
        &self,
        core: &AppState,
        spec: &Spec,
        resume: Option<&str>,
        events: Events,
    ) -> Result<Open> {
        let p = spec.provider;
        let codex = p.id == CODEX.id;
        // Providers that self-load repo settings run only once the user trusts them.
        if p.repo_trust == RepoTrust::RequireTrust && spec.kind == Kind::Chat && !spec.trusted {
            return Err(Error::Other(format!(
                "{} loads this repo's own agent settings itself, so it runs here only once you \
                 trust them",
                p.name
            )));
        }
        let (live, note, gradle) = self.adapter(core, spec)?;
        if let Some(s) = &spec.sandbox
            && codex
            && spec.kind == Kind::Untrusted
        {
            isolate(Path::new(&spec.repo), &s.deny_read)?;
        }
        // Filled once the session is open: the route's breach ends it.
        let ends: Arc<OnceLock<(Weak<Live>, String)>> = Default::default();
        let route = match &spec.tools {
            Some(tools) => {
                let ends = ends.clone();
                let breach = move || {
                    if let Some((live, id)) = ends.get()
                        && let Some(live) = live.upgrade()
                    {
                        live.end(id, SECOND);
                    }
                };
                Some(mcp::Route::new(tools.clone(), breach)?)
            }
            None => None,
        };
        let server = route.as_ref().map(|r| {
            let name = format!("detached-host-{}", &backend::random()[..8]);
            (name, r.url.clone())
        });
        let (options, skills_dir) = build_options(core, spec, &live, gradle, server)?;
        let full_by_flag = options.full_by_flag;
        let opened = match resume {
            Some(id) => live.adapter.load_session(id, &options),
            None => live.adapter.new_session(&options),
        };
        let opened = opened.and_then(|(o, wire_ids)| live.adapter.configure(o, wire_ids, &options));
        let opened = match opened {
            Ok((o, wire_ids)) => Some((Opened { note, ..o }, wire_ids)),
            // Its exit ends the stream.
            Err(_) if live.adapter.gone() => None,
            Err(e) => {
                if let Some(id) = resume {
                    live.demux.lock().unwrap().early.remove(id);
                }
                return Err(e);
            }
        };
        let id = opened.as_ref().map(|(o, _)| o.id.as_str()).or(resume);
        let id = id.unwrap_or_default().to_string();
        let host = options.server.map(|s| s.0);
        live.demux
            .lock()
            .unwrap()
            .open(opened, host, full_by_flag, events);
        _ = ends.set((Arc::downgrade(&live), id.clone()));
        if spec.open_deadline.is_none()
            && !id.is_empty()
            && let Some(usage) = live.adapter.usage.clone()
        {
            if usage.lacks.load(Ordering::Relaxed) {
                live.deliver(&id, Event::Update(id.clone(), Update::Lacks(Piece::Limits)));
            } else {
                let weak = Arc::downgrade(&live);
                let sid = id.clone();
                thread::spawn(move || {
                    let event = usage.open(&sid, LIMITS_WAIT);
                    if let Some(live) = weak.upgrade() {
                        live.deliver(&sid, event);
                    }
                });
            }
        }
        if route.as_ref().is_some_and(|r| r.breached()) {
            live.end(&id, SECOND);
        }
        Ok(Open {
            live,
            id,
            provider: p,
            full_by_flag,
            _route: route,
            _skills_dir: skills_dir,
        })
    }

    /// Selects an adapter or built-in ACP CLI and checks its CLI.
    fn adapter(
        &self,
        core: &AppState,
        spec: &Spec,
    ) -> Result<(Arc<Live>, Option<String>, Option<PathBuf>)> {
        let p = spec.provider;
        let config: adapters::Config = core.get_settings().block(BLOCK).unwrap_or_default();
        let env = core.env();
        let missing = |what: &str| {
            Error::Other(format!(
                "{} has no {what}: see Installed agents in Settings",
                p.name
            ))
        };
        let setting = config.cli.get(p.id).map(String::as_str);
        let (cli_path, cli_cmd) = match adapters::resolve_cli(p, setting, &env) {
            Some(adapters::ResolvedCli::Ready { path, command }) => (path, command),
            Some(adapters::ResolvedCli::UnreadableShim(path)) => {
                return Err(Error::Other(format!(
                    "{} was found at {}, enter its program path in Settings › Installed agents",
                    p.name,
                    path.display()
                )));
            }
            None => return Err(missing("CLI")),
        };
        let catalog = adapters::stored(&core.data_dir);
        let has = core.cli_version(p, &cli_path, &env, spec.open_deadline, false)?;
        let mut vars = proc::env(p.env, proc::parent(&env));
        if spec.local_git {
            vars.push((detached_core::git::ALLOW_PROTOCOL.into(), OsString::new()));
        }
        let (program, mut args, verdict, usage_cli) = match p.launch {
            Launch::AcpAdapter { name, cli_var } => {
                let version = adapters::installed(&core.data_dir, name)
                    .current
                    .ok_or_else(|| missing("adapter installed"))?;
                let entry = catalog.as_ref().and_then(|c| c.entry(name, &version));
                let cli_for_adapter = if cli_cmd.args.is_empty() {
                    cli_cmd.program
                } else {
                    cli_path
                };
                vars.push((cli_var.into(), cli_for_adapter.into()));
                let program = adapters::exe(&core.data_dir, name, &version);
                (
                    program,
                    vec![],
                    adapters::check_cli_for(p, entry, catalog.as_ref(), &has),
                    None,
                )
            }
            Launch::AcpCli { args } => {
                let usage_cli = (p.id == ANTIGRAVITY.id).then(|| cli_cmd.clone());
                let (program, cmd_args) = cli_cmd.into_parts(args.iter().map(OsString::from));
                (
                    program,
                    cmd_args,
                    adapters::check_own_cli(p, catalog.as_ref(), &has),
                    usage_cli,
                )
            }
            Launch::Direct => {
                return Err(Error::Other(format!("{} is not an ACP provider", p.name)));
            }
        };
        if let Some(flag) = wants_full_flag(spec) {
            args.push(flag.into());
        }
        let note = adapters::check_launch(p, verdict, &has, spec.kind)?;
        if p.id == CODEX.id {
            let owner = home(core);
            if spec.kind == Kind::Untrusted {
                let tmp = spec.sandbox.as_ref().and_then(|s| s.tmp.as_deref());
                let own = || Error::Other("An untrusted Codex runs in a folder of its own".into());
                let private = codex_home(tmp.ok_or_else(own)?, owner.as_deref())?;
                vars.retain(|(k, _)| k != "CODEX_HOME");
                vars.push(("CODEX_HOME".into(), private.into()));
            } else if let Some(off) = mcp_off(owner.as_deref(), Path::new(&spec.repo)) {
                vars.push(("CODEX_CONFIG".into(), off.into()));
            }
        }
        let temp = spec.agent_temp(core, &mut vars, false)?;
        let gradle = temp
            .as_ref()
            .and_then(proc::AgentTemp::writable_gradle_home)
            .map(Path::to_path_buf);
        let cwd = temp
            .as_ref()
            .map(proc::AgentTemp::path)
            .or_else(|| spec.temporary_dir.as_ref().map(|dir| dir.path()))
            .map_or_else(std::env::temp_dir, Path::to_path_buf);
        let spec_proc = proc::Spec {
            program,
            args,
            cwd,
            env: vars,
            temporary_dir: spec.temporary_dir.clone(),
        };
        let live = if temp.is_some() || spec.open_deadline.is_some() || spec.exit_guard.is_some() {
            Arc::new(Live::start(
                p,
                &spec_proc,
                spec.open_deadline,
                None,
                spec.exit_guard.clone(),
                temp,
                usage_cli,
            )?)
        } else {
            self.live(p, spec_proc, self.start_wait.unwrap_or(START), usage_cli)?
        };
        Ok((live, note, gradle))
    }

    /// The adapter running `spec`'s program, or a new one.
    fn live(
        &self,
        provider: &'static Provider,
        spec: proc::Spec,
        wait: Duration,
        usage_cli: Option<adapters::CliCommand>,
    ) -> Result<Arc<Live>> {
        let key = (spec.program.clone(), spec.args.clone(), spec.env.clone());
        let slot = (self.adapters.lock().unwrap().entry(key.clone()))
            .or_default()
            .clone();
        let mut slot = slot.lock().unwrap();
        if let Some(live) = slot.upgrade().filter(|l| !l.adapter.gone()) {
            return Ok(live);
        }
        let entry = (Arc::downgrade(&self.adapters), key);
        let until = Some(Instant::now() + wait);
        let live = Live::start(provider, &spec, until, Some(entry), None, None, usage_cli)?;
        let live = Arc::new(live);
        *slot = Arc::downgrade(&live);
        Ok(live)
    }
}

fn build_options(
    core: &AppState,
    spec: &Spec,
    live: &Live,
    gradle: Option<PathBuf>,
    server: Option<(String, String)>,
) -> Result<(Options, Option<tempfile::TempDir>)> {
    let full_by_flag = wants_full_flag(spec).is_some();
    let staged = live
        .adapter
        .supports_system_prompt()
        .then(|| skills::stage(core, spec))
        .transpose()?
        .flatten();
    let (skills_dir, skill_text) = match staged {
        Some(s) => (Some(s.dir), Some(s.instructions)),
        None => (None, None),
    };
    let options = Options {
        cwd: spec.repo.clone().into(),
        extra_dirs: spec
            .extra_dirs
            .iter()
            .map(PathBuf::from)
            .chain(gradle)
            .chain(skills_dir.as_ref().map(|d| d.path().to_path_buf()))
            .collect(),
        instructions: join_instructions(spec.instructions(), skill_text),
        config: config_of(spec),
        server,
        validate_choices: spec.validate_choices,
        full_by_flag,
    };
    Ok((options, skills_dir))
}

fn join_instructions(base: Option<String>, extra: Option<String>) -> Option<String> {
    match (base, extra) {
        (Some(mut a), Some(b)) => {
            a.push('\n');
            a.push_str(&b);
            Some(a)
        }
        (a, b) => a.or(b),
    }
}

fn wants_full_flag(spec: &Spec) -> Option<&'static str> {
    let flag = spec.provider.full_flag()?;
    let full = spec.provider.parse_mode(&spec.mode) == Some(Mode::Full);
    (full && (spec.kind == Kind::Verifier || (spec.kind == Kind::Chat && spec.trusted)))
        .then_some(flag)
}

/// Mode, model and effort, set once the session starts. A Codex verifier or
/// untrusted participant reads in Codex's own sandbox; a trusted finder takes its mode as asked.
fn config_of(spec: &Spec) -> Vec<(String, String)> {
    let mode = if wants_full_flag(spec).is_some() {
        None
    } else if spec.kind == Kind::Draft
        || (spec.provider.id == CODEX.id && spec.kind != Kind::Chat)
        || (spec.kind == Kind::Untrusted
            && spec.provider.parse_mode(&spec.mode) == Some(Mode::Full))
    {
        Some(Mode::Ask.as_str().to_string())
    } else {
        Some(spec.provider.canonical_mode(&spec.mode))
    };
    let set = [
        ("mode", mode),
        ("model", spec.model.clone()),
        ("effort", spec.effort.clone()),
    ];
    let set = set
        .into_iter()
        .filter_map(|(k, v)| Some((k.to_string(), v?)));
    set.collect()
}

/// The adapter's session config turning off, by name, each MCP server of the user's Codex config
/// and of `cwd`'s project layer: Codex's layers merge, so no override empties `mcp_servers`. Only
/// the table names are read. None when there is none.
fn mcp_off(home: Option<&Path>, cwd: &Path) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Layer {
        #[serde(default)]
        mcp_servers: HashMap<String, serde::de::IgnoredAny>,
    }
    let files = home.map(|h| h.join("config.toml"));
    let files = files.into_iter().chain([cwd.join(".codex/config.toml")]);
    let off: serde_json::Map<_, _> = files
        .filter_map(|f| toml::from_str::<Layer>(&std::fs::read_to_string(f).ok()?).ok())
        .flat_map(|l| l.mcp_servers.into_keys())
        .map(|name| (name, json!({"enabled": false})))
        .collect();
    (!off.is_empty()).then(|| json!({"mcp_servers": off}).to_string())
}

const SECOND: &str = "A second client connected to this session's host tools, so it was ended";

#[cfg(test)]
mod tests;
