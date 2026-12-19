//! Claude's direct backend: the user's own `claude` over its stream-json interface, one process per
//! session in its own group under a leash, its control requests answered here. Frames are loose
//! JSON: what is not known is skipped, and a request the CLI lacks drops that piece alone.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ffi::OsString;
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::adapters::{self, BLOCK, Cli, Provider, Version};
use crate::backend::{
    self, Account, Answer, Ask, Backend, Caps, Cause, Choice, Config, ContextPart, Event, Events,
    Exit, Failure, Kind, Limit, Model, Opened, Part, Past, Piece, Prompt, Question, Reply, Setting,
    SlashCommand, Spec, SteerAck, SteerOutcome, StopReason, Task, Tool, Turn, TurnConfig, Update,
};
use crate::error::{Error, Result};
use crate::os;
use crate::proc::{self, GRACE, Proc};
use crate::skills::{self, Skill, Source};
use crate::state::AppState;

mod history;
mod probe;
pub(crate) mod responder;
use history::Place;
#[cfg(test)]
mod tests;

const BASE: &[&str] = &[
    "--output-format",
    "stream-json",
    "--verbose",
    "--input-format",
    "stream-json",
    "--permission-prompt-tool=stdio",
    "--include-partial-messages",
];
/// The `.env` deny: it stops literal paths only, so it is a mitigation.
const DENIED: &[&str] = &[
    "Read(//**/.env*)",
    "Bash(cat *.env*)",
    "Bash(less *.env*)",
    "Bash(head *.env*)",
    "Bash(tail *.env*)",
];
/// The `ConfigChange` sources answered `block`: the CLI keeps what it loaded, and the turn's end
/// re-hash ends the session. Commands and agents reload through `skills`.
const BLOCKED: &[&str] = &["project_settings", "local_settings", "skills"];
const SERVER: &str = "detached-host";
const CONNECTORS: &str = "ENABLE_CLAUDEAI_MCP_SERVERS";
/// The per-session plugin's name; its skills are `detached:<name>`.
const PLUGIN: &str = "detached";
// setsid keeps WSL's hang-up from killing the CLI before the leash can see its children.
const WSL_LEASH: &str = r#"trap gone=1 HUP
exec 3<&0; setsid "$@" <&3 3<&- & exec 3<&-
pid=$!
walk() {
    rows=$(ps -A -o pid=,ppid=,pgid= 2>/dev/null) || return
    printf '%s\n' "$rows" | SNAPSHOT="$1" awk -v root="$pid" '
        NF == 3 {
            children[$2] = children[$2] " " $1
            if ($3 == root) group[$1] = 1
        }
        function tree(pid, list, n, i) {
            if (seen[pid]++) return
            if (pid != root && !(pid in group)) print pid
            n = split(children[pid], list)
            for (i = 1; i <= n; i++) tree(list[i])
        }
        END {
            tree(root)
            for (pid in group) tree(pid)
            n = split(ENVIRON["SNAPSHOT"], seeds)
            for (i = 1; i <= n; i++) tree(seeds[i])
        }'
}
snapshot=
while [ -z "$gone" ] && kill -0 "$PPID" 2>/dev/null; do
    kill -0 "$pid" 2>/dev/null || break
    if current=$(walk); then
        kill -0 "$pid" 2>/dev/null || { snapshot="$snapshot $current"; break; }
        snapshot=$current
    fi
    sleep 1
done
pids=$(printf '%s\n' $snapshot $(walk "$snapshot") | awk 'NF && !seen[$0]++')
kill -TERM "-$pid" 2>/dev/null || pids="$pid $pids"
[ -z "$pids" ] || kill -TERM $pids 2>/dev/null
pids="-$pid $pids"
for remaining in 5 4 3 2 1 0; do
    survivors=
    for child in $pids; do
        kill -0 "$child" 2>/dev/null && survivors="$survivors $child"
    done
    pids=$survivors
    [ -n "$pids" ] || break
    if [ "$remaining" -eq 0 ]; then
        kill -KILL $pids 2>/dev/null
        break
    fi
    sleep 1
done
wait "$pid""#;
const WAIT: Duration = Duration::from_secs(60);
/// The vetted floor, which replays a stdin message's `uuid` once the model has it.
const REPLAY: Version = Version::new(2, 1, 322);
const LIMITS_WAIT: Duration = Duration::from_secs(2);
/// How long a turn's end waits for the context usage before it ends; a late reply only updates the usage.
const CONTEXT_WAIT: Duration = Duration::from_secs(2);
/// The manifest's names that hold a Windows path, which `WSLENV` translates for the distro.
const PATHS: &[&str] = &[
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_TMPDIR",
    "NODE_EXTRA_CA_CERTS",
];

pub(crate) fn backend() -> &'static dyn Backend {
    &Direct
}

struct Direct;

impl Backend for Direct {
    fn caps(&self) -> Caps {
        Caps {
            limits: true,
            stop_task: true,
            steer: true,
            blocks: &[
                ".claude/settings.json",
                ".claude/settings.local.json",
                ".claude/skills/*/SKILL.md",
                ".claude/commands/**",
                ".claude/agents/**",
                // Never reloaded mid-session: the next spawn's start check covers it.
                ".mcp.json",
            ],
        }
    }

    fn open(
        &self,
        core: &AppState,
        spec: &Spec,
        events: Events,
    ) -> Result<Box<dyn backend::Session>> {
        Ok(Box::new(start(core, spec, None, events)?))
    }

    fn resume(
        &self,
        core: &AppState,
        spec: &Spec,
        id: &str,
        events: Events,
    ) -> Result<Box<dyn backend::Session>> {
        Ok(Box::new(start(core, spec, Some(id), events)?))
    }

    fn past(&self, core: &AppState, spec: &Spec) -> Result<Vec<Past>> {
        place(spec, env(core, spec)).past(&spec.repo)
    }

    fn transcript(&self, core: &AppState, spec: &Spec, id: &str) -> Result<Vec<Update>> {
        place(spec, env(core, spec))
            .read(id, true)
            .ok_or_else(|| Error::Other("The transcript is unavailable.".into()))
    }

    fn delete(&self, core: &AppState, spec: &Spec, id: &str) -> Result<()> {
        place(spec, env(core, spec)).delete(id)
    }

    fn probe(&self, core: &AppState, wsl: Option<&str>) -> Result<backend::Probe> {
        probe::run(core, wsl, false)
    }

    fn reprobe(&self, core: &AppState, wsl: Option<&str>) -> Result<backend::Probe> {
        probe::run(core, wsl, true)
    }
}

/// The CLI's env: the allowlist and the manifest's names; a distro gets the manifest's alone, through
/// `WSLENV`, and wsl.exe speaks UTF-8 instead of UTF-16.
fn env(core: &AppState, spec: &Spec) -> Vec<(String, OsString)> {
    let p = spec.provider;
    let mut vars = proc::env(p.env, proc::parent(&core.env()));
    if spec.local_git {
        vars.push((crate::git::ALLOW_PROTOCOL.into(), OsString::new()));
    }
    if let Some(tmp) = spec.sandbox.as_ref().and_then(|s| s.tmp.clone()) {
        vars.retain(|(k, _)| k != "CLAUDE_CODE_TMPDIR");
        vars.push(("CLAUDE_CODE_TMPDIR".into(), tmp.into()));
    }
    // The account's claude.ai connectors are MCP servers too.
    vars.push((CONNECTORS.into(), "false".into()));
    const ADDITIONAL_INSTRUCTIONS: &str = "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD";
    if !spec.extra_dirs.is_empty() {
        vars.retain(|(k, _)| k != ADDITIONAL_INSTRUCTIONS);
        vars.push((ADDITIONAL_INSTRUCTIONS.into(), "1".into()));
    }
    if spec.wsl.is_some() {
        let names = vars.iter().filter(|(k, _)| {
            p.env.contains(&k.as_str()) || k == CONNECTORS || k == ADDITIONAL_INSTRUCTIONS
        });
        let flag = |k: &str| if PATHS.contains(&k) { "up" } else { "u" };
        let names: Vec<String> = names.map(|(k, _)| format!("{k}/{}", flag(k))).collect();
        vars.push(("WSLENV".into(), names.join(":").into()));
        vars.push(("WSL_UTF8".into(), "1".into()));
    }
    vars
}

/// Where the session's transcripts are: the CLI's config dir in `env`, or the distro's.
fn place(spec: &Spec, env: Vec<(String, OsString)>) -> Place {
    match spec.wsl.clone() {
        Some(distro) => Place::Wsl(distro, env),
        None => Place::Here(config_dir(&lookup(&env), false).unwrap_or_default()),
    }
}

fn lookup(env: &[(String, OsString)]) -> impl Fn(&str) -> Option<OsString> + '_ {
    |k| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
}

/// The home dir in the env `get`: USERPROFILE on Windows, whatever HOME says.
pub(crate) fn home(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let get = |k: &str| get(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let [a, b] = match cfg!(windows) {
        true => ["USERPROFILE", "HOME"],
        false => ["HOME", "USERPROFILE"],
    };
    get(a).or_else(|| get(b)).or_else(dirs::home_dir)
}

/// The CLI's config dir in its env `get` as this machine reaches it; None for a distro's own.
pub(crate) fn config_dir(get: &dyn Fn(&str) -> Option<OsString>, wsl: bool) -> Option<PathBuf> {
    let dir = get("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty());
    match (dir, wsl) {
        (Some(dir), _) => Some(dir.into()),
        (None, true) => None,
        (None, false) => Some(home(get)?.join(".claude")),
    }
}

/// `script` run by `sh` in `distro` with `args`, in `cwd` when given: its stdout.
fn wsl(
    distro: &str,
    env: &[(String, OsString)],
    cwd: Option<&str>,
    script: &str,
    args: &[&str],
) -> Result<Vec<u8>> {
    let mut c = Command::new("wsl.exe");
    c.args(["-d", distro]);
    if let Some(cwd) = cwd {
        c.args(["--cd", cwd]);
    }
    crate::os::group(&mut c)
        .args(["-e", "sh", "-c", script, "sh"])
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null());
    let out = proc::probe_output(&mut c, Duration::from_secs(30))?;
    match out.status.success() {
        true => Ok(out.stdout),
        false => Err(Error::Other(format!(
            "wsl.exe -d {distro}: {}",
            last(&String::from_utf8_lossy(&out.stderr))
        ))),
    }
}

/// The distro's `claude`, on its PATH or where its installer puts it, and its version.
fn distro_cli(distro: &str, env: &[(String, OsString)]) -> Result<(OsString, adapters::Version)> {
    let script =
        r#"c=$(command -v claude || echo "$HOME/.local/bin/claude"); echo "$c"; "$c" --version"#;
    let out = String::from_utf8_lossy(&wsl(distro, env, None, script, &[])?).into_owned();
    let (cli, version) = out.split_once('\n').unwrap_or((&out, ""));
    let v = version.split_whitespace().find_map(|w| w.parse().ok());
    let v = v.ok_or_else(|| Error::Other(format!("{cli} in {distro} printed no version")))?;
    Ok((cli.into(), v))
}

fn command(spec: &Spec, cli: OsString, flags: Vec<String>) -> (PathBuf, Vec<OsString>) {
    let flags = flags.into_iter().map(OsString::from);
    if let Some(distro) = &spec.wsl {
        let args = [
            "-d", distro, "--cd", &spec.repo, "-e", "sh", "-c", WSL_LEASH, "leash",
        ];
        return (
            "wsl.exe".into(),
            args.map(OsString::from)
                .into_iter()
                .chain([cli])
                .chain(flags)
                .collect(),
        );
    }
    (cli.into(), flags.collect())
}

/// Checks the CLI, spawns it on `spec`'s flags and initializes it.
fn start(core: &AppState, spec: &Spec, resume: Option<&str>, events: Events) -> Result<Live> {
    start_mode(spec)?;
    let env = env(core, spec);
    let cli = match &spec.wsl {
        Some(d) => distro_cli(d, &env)?,
        None => configured_cli(core, spec.provider, spec.open_deadline)?,
    };
    start_in(core, spec, resume, events, env, cli)
}

fn configured_cli(
    core: &AppState,
    p: &'static Provider,
    deadline: Option<Instant>,
) -> Result<(OsString, Version)> {
    let config: adapters::Config = core.get_settings().block(BLOCK).unwrap_or_default();
    let setting = config.cli.get(p.id).map(String::as_str);
    let env = core.env();
    let cli = adapters::find_cli(p, setting, &env)
        .ok_or_else(|| Error::Other(format!("{} has no CLI: see the Agents page", p.name)))?;
    let has = core.cli_version(p, &cli, &env, deadline, false)?;
    Ok((cli.into_os_string(), has))
}

fn start_in(
    core: &AppState,
    spec: &Spec,
    resume: Option<&str>,
    events: Events,
    mut env: Vec<(String, OsString)>,
    (cli, has): (OsString, Version),
) -> Result<Live> {
    let p = spec.provider;
    let catalog = adapters::stored(&core.data_dir);
    let note = match adapters::check_own_cli(p, catalog.as_ref(), &has) {
        Cli::Ok => None,
        Cli::Old(need) if spec.kind != Kind::Chat => {
            let e = format!(
                "{} needs {} {need} or newer; this one is {has}",
                p.name, p.cli
            );
            return Err(Error::Other(e));
        }
        Cli::Old(need) => Some(format!(
            "{} needs {} {need} or newer; this one is {has}. Update it: see the Agents page.",
            p.name, p.cli
        )),
        Cli::Blocked if spec.kind != Kind::Chat => {
            let e = format!("{} {has} is blocked for {}: update it", p.cli, p.name);
            return Err(Error::Other(e));
        }
        Cli::Blocked => Some(format!(
            "{} {has} has known problems with {}: update it",
            p.cli, p.name
        )),
    };
    let id = resume.map_or_else(uuid, String::from);
    // Read before the CLI holds the file.
    let history = resume.map(|id| place(spec, env.clone()).read(id, false));
    let (pass, off) = skills(spec, &env);
    let plugin = plugin(core, &id, &pass)?;
    let mut flags = flags(spec, &id, resume.is_some(), off)?;
    let replay = has >= REPLAY;
    if replay {
        flags.insert(BASE.len(), "--replay-user-messages".into());
    }
    if let Some(dir) = &plugin {
        flags.extend(["--plugin-dir".into(), mounted(spec, dir.path())]);
    }
    let temp = spec.agent_temp(core, &mut env, true)?;
    if let Some(gradle) = temp
        .as_ref()
        .and_then(proc::AgentTemp::writable_gradle_home)
    {
        flags.extend(["--add-dir".into(), mounted(spec, gradle)]);
    }
    let (program, args) = command(spec, cli, flags);
    let cwd = match spec.wsl {
        Some(_) => std::env::temp_dir(),
        None => spec.repo.clone().into(),
    };
    let proc = Proc::spawn_agent(
        &proc::Spec {
            program,
            args,
            cwd,
            env,
            temporary_dir: spec.temporary_dir.clone(),
        },
        spec.exit_guard.clone(),
        temp,
    )?;
    let live = Live::run(proc, spec, plugin, replay)?;
    let mut init = json!({"subtype": "initialize"});
    if spec.kind == Kind::Chat && spec.trusted {
        init["hooks"] = json!({"ConfigChange": [{"hookCallbackIds": ["config"]}]});
    }
    if spec.tools.is_some() {
        init["sdkMcpServers"] = json!([SERVER]);
    }
    let wait = || {
        spec.open_deadline
            .map_or(WAIT, |d| d.saturating_duration_since(Instant::now()))
    };
    let init = match live.0.call(init, wait()) {
        Ok(Ok(init)) => init,
        // Refused, or answered in something other than frames: it speaks another protocol.
        Ok(Err(e)) => return Err(unsupported(p, catalog.as_ref(), &has, e)),
        Err(e) if live.0.stray.load(Ordering::SeqCst) => {
            return Err(unsupported(p, catalog.as_ref(), &has, e.to_string()));
        }
        Err(e) => return Err(e),
    };
    let models: Vec<Model> = list(&init["models"], model);
    let model = match &spec.model {
        Some(m) if models.iter().any(|x| x.matches(m)) => {
            if !spec.validate_choices
                || live
                    .0
                    .call(json!({"subtype": "set_model", "model": m}), wait())?
                    .is_ok()
            {
                m.as_str()
            } else {
                "default"
            }
        }
        Some(m) if !spec.validate_choices => {
            return Err(Error::Other(format!("This claude offers no model {m}")));
        }
        _ => "default",
    };
    let efforts = Model::find(&models, model)
        .map(|m| m.efforts.clone())
        .unwrap_or_default();
    let mut effort = spec.effort.as_deref().unwrap_or_default();
    if spec.validate_choices
        && !effort.is_empty()
        && (!efforts.iter().any(|e| e == effort)
            || live.0.call(effort_request(effort), wait())?.is_err())
    {
        effort = "";
    }
    let mode = init["current_permission_mode"]
        .as_str()
        .map(|m| p.canonical_mode(m))
        .unwrap_or_else(|| p.canonical_mode(&spec.mode));
    let mut config = vec![
        select(
            "mode",
            &mode,
            p.modes
                .iter()
                .map(|m| m.mode.as_str().to_string())
                .collect(),
        ),
        select(
            "model",
            model,
            models.iter().map(|m| m.value.clone()).collect(),
        ),
    ];
    if !efforts.is_empty() || !effort.is_empty() {
        config.push(select("effort", effort, efforts));
    }
    let opened = Opened {
        id,
        version: init["claude_code_version"]
            .as_str()
            .unwrap_or_default()
            .into(),
        config,
        note,
        models,
        commands: init["commands"]
            .is_array()
            .then(|| commands(&init["commands"])),
        account: init.get("account").map(account),
        unread: history.as_ref().is_some_and(Option::is_none),
        images: true,
    };
    live.0
        .open(opened, history.flatten().unwrap_or_default(), events)?;
    live.0.limits(wait().min(LIMITS_WAIT));
    Ok(live)
}

/// What the chat says of a `claude` it cannot talk to: the terminal, and the vetted floor with what
/// keeps it from updating itself.
fn unsupported(
    p: &Provider,
    catalog: Option<&adapters::Catalog>,
    has: &Version,
    e: String,
) -> Error {
    let floor = match adapters::check_own_cli(p, catalog, &Version::new(0, 0, 0)) {
        Cli::Old(v) => v,
        _ => p.min_cli.clone(),
    };
    let install = adapters::installer(p).map(|i| match cfg!(windows) {
        // The piped form takes no version.
        true => format!(
            "& ([scriptblock]::Create(({}))) {floor}",
            i.trim_end_matches(" | iex")
        ),
        false => format!("{i} -s {floor}"),
    });
    let install = install.map_or_else(String::new, |i| {
        format!(" Or install {floor}, the version Detached is vetted on, with `{i}`, and keep it there with DISABLE_AUTOUPDATER=1.")
    });
    Error::Other(format!(
        "{} {has} is not supported yet ({e}). Run `{}` in a terminal tab until Detached supports it.{install}",
        p.cli, p.cli
    ))
}

/// The skills of `spec` that load and its CLI does not read itself, and the names the CLI would read
/// itself that must not load: overridden or not loading, the one that loads in their place passed.
fn skills<'a>(spec: &'a Spec, env: &[(String, OsString)]) -> (Vec<&'a Skill>, BTreeSet<String>) {
    let sources = sources(spec);
    let has = |source| sources.split(',').any(|s| s == source);
    let user = config_dir(&lookup(env), spec.wsl.is_some()).map(|d| d.join("skills"));
    let reads = |s: &Skill| match s.source {
        Source::Project => has("project"),
        Source::User => has("user") && s.path.parent() == user.as_deref(),
        _ => false,
    };
    let plugins = spec.kind == Kind::Chat;
    let mut seen = BTreeSet::new();
    let resolved: Vec<(&Skill, bool)> = (spec.skills.iter())
        .filter(|s| plugins || s.source != Source::Plugin)
        .map(|s| {
            let loads = if plugins {
                s.loads()
            } else {
                s.trusted
                    && !s.disabled
                    && s.error.is_none()
                    && s.overridden.is_none_or(|o| o == Source::Plugin)
                    && seen.insert(s.name.as_str())
            };
            (s, loads)
        })
        .collect();
    let off: BTreeSet<String> = resolved
        .iter()
        .filter(|(s, loads)| reads(s) && !loads)
        .map(|(s, _)| s.name.clone())
        .collect();
    let pass = resolved
        .into_iter()
        .filter(|(s, loads)| *loads && (!reads(s) || off.contains(&s.name)))
        .map(|(s, _)| s)
        .collect();
    (pass, off)
}

/// `skills` copied as a plugin into a folder of the session's own; a skill that fails to copy, as a
/// store item changed since accepted, is left out.
fn plugin(core: &AppState, id: &str, skills: &[&Skill]) -> Result<Option<TempDir>> {
    if skills.is_empty() {
        return Ok(None);
    }
    let root = core.cache_dir.join("plugins");
    std::fs::create_dir_all(&root)?;
    let dir = tempfile::Builder::new()
        .prefix(&format!("{id}."))
        .tempdir_in(root)?;
    let manifest = dir.path().join(".claude-plugin/plugin.json");
    std::fs::create_dir_all(manifest.parent().unwrap())?;
    std::fs::write(manifest, json!({"name": PLUGIN}).to_string())?;
    for s in skills {
        _ = skills::copy(s, &dir.path().join("skills").join(&s.name));
    }
    Ok(Some(dir))
}

/// `path` as the CLI sees it: in a distro, the Windows path under WSL's default `/mnt`.
fn mounted(spec: &Spec, path: &Path) -> String {
    let p = path.to_string_lossy();
    match (&spec.wsl, p.split_once(":\\")) {
        (Some(_), Some((drive, rest))) => {
            format!("/mnt/{}/{}", drive.to_lowercase(), rest.replace('\\', "/"))
        }
        _ => p.into_owned(),
    }
}

/// The CLI's setting sources under the kind and the repo's trust.
fn sources(spec: &Spec) -> &'static str {
    match spec.kind {
        Kind::Chat if spec.trusted && spec.session_chat => "user,project",
        Kind::Chat if spec.trusted => "user,project,local",
        Kind::Chat | Kind::Verifier => "user",
        Kind::Untrusted | Kind::Draft => "",
    }
}

fn may_run_full(spec: &Spec) -> bool {
    spec.kind == Kind::Verifier || (spec.kind == Kind::Chat && spec.trusted)
}

fn start_mode(spec: &Spec) -> Result<&'static str> {
    if let Some(m) = spec.provider.mode(&spec.mode) {
        return Ok(m.wire);
    }
    if may_run_full(spec)
        && let Some(wire) = spec.provider.wire_mode(&spec.mode)
    {
        return Ok(wire);
    }
    Err(Error::Other(format!(
        "This claude offers no mode {}",
        spec.mode
    )))
}

/// `spec` as flags, all of them again on a resume: the CLI keeps none of them. `off` are the skills
/// it would read itself that must not load.
fn flags(spec: &Spec, id: &str, resume: bool, off: BTreeSet<String>) -> Result<Vec<String>> {
    let mut a: Vec<String> = BASE.iter().map(|s| s.to_string()).collect();
    let mode = start_mode(spec)?;
    a.extend(
        [
            "--permission-mode",
            mode,
            "--setting-sources",
            sources(spec),
            "--strict-mcp-config",
        ]
        .map(String::from),
    );
    if let Some(instructions) = spec.instructions() {
        a.extend(["--append-system-prompt".into(), instructions]);
    }
    if spec.trusted {
        for dir in &spec.extra_dirs {
            a.extend(["--add-dir".into(), mounted(spec, Path::new(dir))]);
        }
    }
    let mut denied: Vec<String> = DENIED.iter().map(|d| d.to_string()).collect();
    if spec.kind == Kind::Chat {
        for k in &spec.knowledge {
            let dir = mounted(spec, Path::new(&k.path));
            if k.path != spec.repo && !spec.extra_dirs.iter().any(|d| d == &k.path) {
                a.extend(["--add-dir".into(), dir.clone()]);
            }
            let p = rule_path(Path::new(&k.path));
            for tool in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
                denied.extend([format!("{tool}({p})"), format!("{tool}({p}/**)")]);
            }
            for pat in [
                "rm *", "mv *", "cp *", "mkdir *", "touch *", "chmod *", "chown *", "tee *",
                "sed -i*", "git -C *", "*>", "*> *",
            ] {
                denied.push(format!("Bash({pat}{dir}*)"));
            }
        }
    }
    let mut settings = serde_json::Map::new();
    if !off.is_empty() {
        let off: serde_json::Map<_, _> = off.into_iter().map(|n| (n, json!("off"))).collect();
        settings.insert("skillOverrides".into(), off.into());
    }
    match spec.kind {
        Kind::Draft => a.extend(["--tools", ""].map(String::from)),
        Kind::Untrusted | Kind::Verifier => {
            a.extend(["--tools", "Read,Grep,Glob,Bash"].map(String::from));
        }
        Kind::Chat => {}
    }
    let sandbox = match spec.kind {
        Kind::Untrusted => Some(spec.sandbox.clone().unwrap_or_default()),
        _ => spec.sandbox.clone(),
    };
    if let Some(sb) = sandbox {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
        let write: Vec<PathBuf> = std::iter::once(real(Path::new(&spec.repo)))
            .chain(sb.deny_write.iter().map(|p| real(p)))
            .chain(spec.knowledge.iter().map(|k| real(Path::new(&k.path))))
            .collect();
        let mut s = json!({"enabled": true, "failIfUnavailable": true,
            "autoAllowBashIfSandboxed": true, "allowUnsandboxedCommands": false,
            "filesystem": {"denyWrite": write, "denyRead": sb.deny_read}});
        if spec.kind == Kind::Untrusted {
            s["network"] = json!({"strictAllowlist": true});
        }
        settings.insert("sandbox".into(), s);
        for p in sb.deny_read.iter().map(|p| rule_path(p)) {
            denied.extend([format!("Read({p})"), format!("Read({p}/**)")]);
        }
    }
    a.push(format!("--disallowedTools={}", denied.join(",")));
    if !settings.is_empty() {
        a.extend(["--settings".into(), Value::Object(settings).to_string()]);
    }
    if spec.tools.is_some() {
        a.extend(["--allowedTools".into(), format!("mcp__{SERVER}__*")]);
    }
    if !spec.validate_choices {
        for (flag, v) in [("--model", &spec.model), ("--effort", &spec.effort)] {
            a.extend(v.iter().flat_map(|v| [flag.to_string(), v.clone()]));
        }
    }
    let flag = if resume { "--resume" } else { "--session-id" };
    a.extend([flag.into(), id.into()]);
    Ok(a)
}

/// `p` as a rule's absolute path: `//` and the real path, missing parts kept, since the CLI
/// matches what it resolves; Windows' `C:\x` as `//c/x`, as the CLI spells it.
fn rule_path(p: &Path) -> String {
    let real = p.ancestors().find_map(|a| {
        let rest = p.strip_prefix(a).ok()?;
        Some(
            rest.iter()
                .fold(crate::os::canonical(a).ok()?, |r, c| r.join(c)),
        )
    });
    let s = real
        .unwrap_or_else(|| p.into())
        .to_string_lossy()
        .replace('\\', "/");
    match s.as_bytes() {
        [d, b':', b'/', ..] => format!("//{}{}", d.to_ascii_lowercase() as char, &s[2..]),
        _ => format!("/{s}"),
    }
}

/// A session's CLI; dropped, it closes as `close` says, on a thread of its own.
struct Live(Arc<Client>, Option<proc::ExitGuard>);

type Then = Box<dyn FnOnce(&Arc<Client>, std::result::Result<Value, String>) + Send>;

struct Client {
    proc: Proc,
    /// To the writer thread; taken at close, which closes stdin once what was sent is written.
    out: Mutex<Option<mpsc::Sender<String>>>,
    /// The host's control requests waiting for their answer.
    pending: Mutex<HashMap<String, Then>>,
    next: AtomicU64,
    state: Mutex<State>,
    closing: AtomicBool,
    /// Stdout ended: the host's tool calls still waiting give up.
    ended: Arc<AtomicBool>,
    /// Stdout carried a line that is not JSON.
    stray: AtomicBool,
    tools: Option<backend::Tools>,
    full: bool,
    replay: bool,
    /// Removed once the CLI is gone and the session dropped.
    _plugin: Option<TempDir>,
}

type TurnEnd = (std::result::Result<Turn, Failure>, TurnConfig);

struct Ending {
    id: u64,
    done: Option<TurnEnd>,
    began: bool,
}

#[derive(Default)]
struct State {
    /// Set once `Opened` went out; taken by the exit.
    sink: Option<Events>,
    /// Stdout ended before the open was handed over.
    gone: bool,
    exit_error: Option<String>,
    busy: bool,
    /// Results whose `Ended` has not gone out, in wire order, with any self-started turn after.
    ending: VecDeque<Ending>,
    ends: u64,
    cancelled: bool,
    /// Tasks running, and the ones the running turn started.
    tasks: Vec<String>,
    turn: Vec<String>,
    bash: Vec<String>,
    /// Tool calls the permissions denied, whose failed result keeps them shown as denied.
    denied: Vec<String>,
    models: Vec<Model>,
    config: Vec<Config>,
    opening_mode: Option<String>,
    setting_seq: u64,
    prompt_seq: u64,
    turn_config: TurnConfig,
    before_limits: Option<String>,
    limit_reset: Option<u64>,
    last_cost: Option<f64>,
    lacks: Vec<Piece>,
    /// Steered messages the CLI has not replayed yet, by uuid.
    steers: Vec<(String, SteerAck)>,
    /// A result held for an unreplayed steer, and its hold's number.
    held: Option<(u64, Value)>,
    holds: u64,
}

impl Live {
    fn run(mut proc: Proc, spec: &Spec, plugin: Option<TempDir>, replay: bool) -> Result<Live> {
        let (Some(mut stdin), Some(stdout)) = (proc.stdin.take(), proc.stdout.take()) else {
            return Err(Error::Other("claude has no pipes".into()));
        };
        let (out, lines) = mpsc::channel::<String>();
        thread::spawn(move || {
            for line in lines {
                wire('>', &line);
                if stdin.write_all(format!("{line}\n").as_bytes()).is_err() {
                    return;
                }
            }
        });
        let c = Arc::new(Client {
            proc,
            out: Mutex::new(Some(out)),
            pending: Default::default(),
            next: AtomicU64::new(1),
            state: Default::default(),
            closing: AtomicBool::new(false),
            ended: Arc::default(),
            stray: AtomicBool::new(false),
            tools: spec.tools.clone(),
            full: may_run_full(spec),
            replay,
            _plugin: plugin,
        });
        let reader = c.clone();
        thread::spawn(move || reader.read(stdout));
        Ok(Live(c, spec.exit_guard.clone()))
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let c = self.0.clone();
        c.closing.store(true, Ordering::SeqCst);
        let guard = self.1.take();
        thread::spawn(move || {
            c.close();
            drop(guard);
        });
    }
}

/// A prompt's content: its text alone as a string, else blocks.
fn content(prompt: &Prompt) -> Value {
    if prompt.parts.is_empty() {
        return json!(prompt.text);
    }
    let text = |t: &str| json!({"type": "text", "text": t});
    let mut blocks = vec![text(&prompt.text)];
    blocks.retain(|_| !prompt.text.is_empty());
    for (i, part) in prompt.parts.iter().enumerate() {
        blocks.extend(prompt.label(i).map(|l| text(&l)));
        blocks.push(match part {
            Part::Image { mime, data } => json!({"type": "image", "source": {
                "type": "base64", "media_type": mime, "data": backend::base64(data)}}),
            file => text(&file.as_text().unwrap_or_default()),
        });
    }
    json!(blocks)
}

impl backend::Session for Live {
    fn process_tree(&self) -> Option<os::ProcessTree> {
        self.0.proc.process_tree()
    }

    fn prompt(&self, prompt: &Prompt) -> Result<()> {
        let mut st = self.0.state.lock().unwrap();
        (st.busy, st.cancelled) = (true, false);
        st.turn.clear();
        st.limit_reset = None;
        st.prompt_seq = st.setting_seq;
        st.turn_config = TurnConfig {
            effort: st.effort(),
            ..TurnConfig::default()
        };
        if !st.lacks.contains(&Piece::Limits) {
            st.before_limits = Some(self.0.request(json!({"subtype": "get_usage"}), |c, r| {
                // A sample returned after inference starts can include this turn.
                let before_model = {
                    let st = c.state.lock().unwrap();
                    st.busy && st.turn_config.model.is_none()
                };
                if let Ok(u) = r
                    && before_model
                {
                    c.update(Update::Limits {
                        windows: limits(&u["rate_limits"]),
                        before_turn: true,
                    });
                }
            }));
        }
        let message = json!({"role": "user", "content": content(prompt)});
        let sent = self
            .0
            .send(json!({"type": "user", "message": message, "parent_tool_use_id": null}));
        sent.then_some(())
            .ok_or(Error::Other("The session is closing".into()))
    }

    fn steer(&self, prompt: &Prompt, ack: SteerAck) -> Result<bool> {
        let mut st = self.0.state.lock().unwrap();
        // A slash command runs on its own and is not replayed.
        if !self.0.replay || !st.busy || st.cancelled || prompt.text.starts_with('/') {
            return Ok(false);
        }
        let id = uuid();
        let message = json!({"role": "user", "content": content(prompt)});
        let frame =
            json!({"type": "user", "uuid": id, "message": message, "parent_tool_use_id": null});
        if !self.0.send(frame) {
            return Err(Error::Other("The session is closing".into()));
        }
        st.steers.push((id, ack));
        Ok(true)
    }

    fn cancel(&self) {
        let mut st = self.0.state.lock().unwrap();
        if !st.busy {
            return;
        }
        st.cancelled = true;
        let tasks = st.turn.clone();
        drop(st);
        self.0.request(json!({"subtype": "interrupt"}), |_, _| {});
        tasks.iter().for_each(|t| self.0.stop(t));
    }

    fn set_with_ack(&self, setting: Setting, ack: Option<backend::SettingAck>) -> Result<()> {
        let mut st = self.0.state.lock().unwrap();
        let (id, value, body) = match setting {
            Setting::Model(m) => {
                if Model::find(&st.models, &m).is_none() {
                    return Err(Error::Other(format!("This claude offers no model {m}")));
                }
                let body = json!({"subtype": "set_model", "model": m});
                ("model", m, body)
            }
            Setting::Effort(e) => {
                let body = effort_request(&e);
                ("effort", e, body)
            }
            Setting::Mode(m) => {
                let full = backend::Mode::parse(&m) == Some(backend::Mode::Full);
                let Some(wire) = adapters::CLAUDE
                    .wire_mode(&m)
                    .filter(|_| !full || self.0.full)
                else {
                    return Err(Error::Other(format!("This claude offers no mode {m}")));
                };
                let body = json!({"subtype": "set_permission_mode", "mode": wire});
                ("mode", adapters::CLAUDE.canonical_mode(wire), body)
            }
        };
        st.setting_seq += 1;
        let seq = st.setting_seq;
        self.0.request(body, move |c, r| {
            let result = r.and_then(|response| {
                if ack.is_some()
                    && id == "mode"
                    && let Some(mode) = response["mode"].as_str()
                    && adapters::CLAUDE.canonical_mode(mode) != value
                {
                    return Err(format!("The agent reported mode {mode}."));
                }
                c.configure(id, value, seq);
                Ok(())
            });
            if let Err(e) = &result
                && id == "effort"
            {
                c.lost(e, Piece::Effort);
            }
            if let Some(ack) = ack {
                ack(result);
            }
        });
        Ok(())
    }

    fn stop_task(&self, id: &str) {
        self.0.stop(id);
    }
}

impl State {
    fn effort(&self) -> Option<String> {
        self.config
            .iter()
            .find(|c| c.id == "effort" && !c.value.is_empty())
            .map(|c| c.value.clone())
    }

    fn emit(&mut self, e: Event) {
        if let Some(sink) = self.sink.as_mut() {
            sink(e);
        }
    }

    fn end(&mut self, id: u64, turn: std::result::Result<Turn, Failure>, config: TurnConfig) {
        if let Some(e) = self.ending.iter_mut().find(|e| e.id == id) {
            e.done = Some((turn, config));
        }
        while let Some(e) = self.ending.pop_front() {
            let Some((turn, config)) = e.done else {
                self.ending.push_front(e);
                break;
            };
            self.emit(Event::Ended(turn, config));
            if e.began {
                self.emit(Event::Update(Update::TurnBegan));
            }
        }
    }
}

fn effort_request(e: &str) -> Value {
    json!({"subtype": "apply_flag_settings", "settings": {"effortLevel": e}})
}

fn assistant_model(v: &Value) -> Option<&str> {
    v["message"]["model"]
        .as_str()
        .filter(|m| !m.is_empty() && *m != "<synthetic>")
}

impl Client {
    /// Writes a frame; false once closing.
    fn send(&self, v: Value) -> bool {
        let out = self.out.lock().unwrap();
        out.as_ref().is_some_and(|o| o.send(v.to_string()).is_ok())
    }

    fn request(
        &self,
        body: Value,
        then: impl FnOnce(&Arc<Client>, std::result::Result<Value, String>) + Send + 'static,
    ) -> String {
        let id = format!("host-{}", self.next.fetch_add(1, Ordering::SeqCst));
        self.pending
            .lock()
            .unwrap()
            .insert(id.clone(), Box::new(then));
        let frame = json!({"type": "control_request", "request_id": id, "request": body});
        if !self.send(frame) {
            self.pending.lock().unwrap().remove(&id);
        }
        id
    }

    // Call off the reader thread, which must dispatch the response.
    fn call(&self, body: Value, timeout: Duration) -> Result<std::result::Result<Value, String>> {
        let (tx, rx) = mpsc::channel();
        let id = self.request(body, move |_, r| _ = tx.send(r));
        rx.recv_timeout(timeout).map_err(|_| {
            self.pending.lock().unwrap().remove(&id);
            let error = self.state.lock().unwrap().exit_error.clone();
            let why = error.unwrap_or_else(|| last(&self.proc.stderr()));
            Error::Other(format!("claude did not start: {why}"))
        })
    }

    fn respond(&self, request: &Value, response: Value) {
        let response = json!({"subtype": "success", "request_id": request, "response": response});
        self.send(json!({"type": "control_response", "response": response}));
    }

    fn emit(&self, e: Event) {
        self.state.lock().unwrap().emit(e);
    }

    fn update(&self, u: Update) {
        self.emit(Event::Update(u));
    }

    /// Hands the stream over with `Opened` and the history first, unless the CLI is gone already.
    fn open(&self, mut opened: Opened, history: Vec<Update>, mut events: Events) -> Result<()> {
        let mut st = self.state.lock().unwrap();
        if st.gone {
            let error = st.exit_error.clone();
            drop(st);
            let stderr = self.proc.stderr_after_exit();
            let why = error.unwrap_or_else(|| last(&stderr));
            return Err(Error::Other(format!("claude exited: {why}")));
        }
        if let Some(mode) = st.opening_mode.take()
            && let Some(c) = opened.config.iter_mut().find(|c| c.id == "mode")
        {
            c.value = mode;
        }
        (st.models, st.config) = (opened.models.clone(), opened.config.clone());
        events(Event::Opened(opened));
        history.into_iter().for_each(|u| events(Event::Update(u)));
        st.sink = Some(events);
        Ok(())
    }

    fn stop(&self, task: &str) {
        let body = json!({"subtype": "stop_task", "task_id": task});
        self.request(body, |c, r| {
            if let Err(e) = r {
                c.lost(&e, Piece::StopTask);
            }
        });
    }

    /// An error that says the CLI lacks the request drops `piece` for the session.
    fn lost(&self, error: &str, piece: Piece) {
        let mut st = self.state.lock().unwrap();
        if !error.contains("nsupported") || st.lacks.contains(&piece) {
            return;
        }
        st.lacks.push(piece);
        drop(st);
        self.update(Update::Lacks(piece));
    }

    fn lacks(&self, piece: Piece) -> bool {
        self.state.lock().unwrap().lacks.contains(&piece)
    }

    fn configure(&self, id: &str, value: String, seq: u64) {
        let mut st = self.state.lock().unwrap();
        if id == "model" {
            let efforts = Model::find(&st.models, &value)
                .map(|m| m.efforts.clone())
                .unwrap_or_default();
            if let Some(c) = st.config.iter_mut().find(|c| c.id == "effort") {
                if !efforts.contains(&c.value) {
                    c.value.clear();
                }
                c.values = efforts;
            } else if !efforts.is_empty() {
                st.config.push(select("effort", "", efforts));
            }
        }
        if let Some(c) = st
            .config
            .iter_mut()
            .find(|c| c.id == id && (id != "effort" || c.values.contains(&value)))
        {
            c.value = value;
        }
        // The CLI can acknowledge a setting sent before the prompt after we dispatch it.
        if st.busy && seq <= st.prompt_seq && matches!(id, "model" | "effort") {
            st.turn_config.effort = st.effort();
        }
        let config = st.config.clone();
        drop(st);
        self.update(Update::Config(config));
    }

    fn close(&self) {
        let st = self.state.lock().unwrap();
        let (busy, tasks) = (st.busy, st.tasks.clone());
        drop(st);
        if busy {
            self.request(json!({"subtype": "interrupt"}), |_, _| {});
        }
        tasks.iter().for_each(|t| self.stop(t));
        self.out.lock().unwrap().take();
        if self.proc.wait(Duration::from_secs(2)).is_none() {
            self.proc.term();
            if self.proc.wait(GRACE).is_none() {
                self.proc.kill();
            }
        }
    }

    fn read(self: Arc<Self>, stdout: std::process::ChildStdout) {
        let mut stdout = BufReader::new(stdout);
        let mut bytes = Vec::new();
        let mut line_error = None;
        loop {
            match proc::read_line(&mut stdout, &mut bytes) {
                Ok(Some(line)) => {
                    wire('<', &line);
                    match serde_json::from_str::<Value>(&line) {
                        Ok(v) => self.on(&v),
                        Err(_) if !line.trim().is_empty() => {
                            self.stray.store(true, Ordering::SeqCst)
                        }
                        Err(_) => {}
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    if err.kind() == io::ErrorKind::InvalidData {
                        line_error = Some(err.to_string());
                    }
                    break;
                }
            }
        }
        drop(stdout);
        self.ended.store(true, Ordering::SeqCst);
        if let Some(error) = &line_error {
            self.state.lock().unwrap().exit_error = Some(error.clone());
            self.out.lock().unwrap().take();
            self.proc.kill();
        }
        self.pending.lock().unwrap().clear();
        let steers = std::mem::take(&mut self.state.lock().unwrap().steers);
        steers
            .into_iter()
            .for_each(|(_, ack)| ack(SteerOutcome::Unknown));
        let status = loop {
            if let Some(s) = self.proc.wait(Duration::from_secs(60)) {
                break s;
            }
        };
        let mut st = self.state.lock().unwrap();
        st.gone = true;
        let sink = st.sink.take();
        drop(st);
        if let Some(mut sink) = sink {
            sink(if self.closing.load(Ordering::SeqCst) {
                Event::Closed
            } else {
                let mut stderr = self.proc.stderr_after_exit();
                if let Some(error) = line_error {
                    if !stderr.is_empty() {
                        stderr.push('\n');
                    }
                    stderr.push_str(&error);
                }
                Event::Exited(Exit {
                    code: status.code(),
                    stderr,
                })
            });
        }
    }

    fn on(self: &Arc<Self>, v: &Value) {
        let blocks = v["message"]["content"].as_array().into_iter().flatten();
        match v["type"].as_str().unwrap_or_default() {
            "control_response" => {
                let r = &v["response"];
                let id = r["request_id"].as_str().unwrap_or_default();
                let Some(then) = self.pending.lock().unwrap().remove(id) else {
                    return;
                };
                let error = r["error"].as_str().unwrap_or("error").to_string();
                then(
                    self,
                    (r["subtype"] == "success")
                        .then(|| r["response"].clone())
                        .ok_or(error),
                );
            }
            "control_request" => self.asked(v),
            // Subagents show as their parent's tool call.
            _ if v["parent_tool_use_id"].is_string() => {}
            "stream_event" => {
                self.begun();
                let d = &v["event"]["delta"];
                match d["type"].as_str() {
                    Some("text_delta") => self.update(Update::Text(text(&d["text"]))),
                    Some("thinking_delta") => self.update(Update::Thought(text(&d["thinking"]))),
                    _ => {}
                }
            }
            "assistant" => {
                self.begun();
                if let Some(model) = assistant_model(v) {
                    self.actual_model(model);
                }
                for b in blocks.filter(|b| b["type"] == "tool_use") {
                    let (id, name) = (text(&b["id"]), text(&b["name"]));
                    if name == "Bash" {
                        self.state.lock().unwrap().bash.push(id.clone());
                    }
                    self.update(Update::Tool(Box::new(tool(&id, &name, &b["input"]))));
                }
                self.update(Update::Break);
            }
            "user" if v["isReplay"] == true => self.replayed(v),
            "user" => {
                for b in blocks.filter(|b| b["type"] == "tool_result") {
                    let id = text(&b["tool_use_id"]);
                    let st = self.state.lock().unwrap();
                    let (bash, denied) = (st.bash.contains(&id), st.denied.contains(&id));
                    drop(st);
                    let mut t = result(b, bash);
                    if denied {
                        (t.status, t.output) = (None, None);
                    }
                    self.update(Update::Tool(Box::new(t)));
                }
            }
            "result" => self.ended(v),
            "rate_limit_event" => {
                let mut st = self.state.lock().unwrap();
                if st.busy
                    && let Some(reset) = rejected_reset(&v["rate_limit_info"])
                {
                    st.limit_reset = Some(st.limit_reset.map_or(reset, |old| old.max(reset)));
                }
            }
            "system" => self.system(v),
            _ => {}
        }
    }

    /// Output while no turn runs is a turn the CLI began itself.
    fn begun(&self) {
        let mut st = self.state.lock().unwrap();
        if st.busy {
            return;
        }
        (st.busy, st.cancelled) = (true, false);
        st.turn.clear();
        st.limit_reset = None;
        st.prompt_seq = st.setting_seq;
        st.turn_config = TurnConfig {
            effort: st.effort(),
            ..TurnConfig::default()
        };
        if let Some(last) = st.ending.back_mut() {
            last.began = true;
        } else {
            st.emit(Event::Update(Update::TurnBegan));
        }
    }

    /// `Ended` in wire order, each followed by any turn the CLI began before it went out.
    fn end(&self, id: u64, turn: std::result::Result<Turn, Failure>, config: TurnConfig) {
        self.state.lock().unwrap().end(id, turn, config);
    }

    fn system(self: &Arc<Self>, v: &Value) {
        let task = text(&v["task_id"]);
        match v["subtype"].as_str().unwrap_or_default() {
            "init" | "status" => {
                if v["subtype"] == "init"
                    && let Some(model) = v["model"].as_str().filter(|m| !m.is_empty())
                {
                    self.actual_model(model);
                }
                if let Some(m) = v["permissionMode"].as_str() {
                    let m = adapters::CLAUDE.canonical_mode(m);
                    let mut st = self.state.lock().unwrap();
                    if let Some(c) = st.config.iter_mut().find(|c| c.id == "mode") {
                        c.value = m.clone();
                    } else {
                        st.opening_mode = Some(m.clone());
                    }
                    drop(st);
                    self.update(Update::Mode(m));
                }
            }
            "commands_changed" => self.update(Update::Commands(commands(&v["commands"]))),
            "permission_denied" => {
                let id = text(&v["tool_use_id"]);
                self.state.lock().unwrap().denied.push(id.clone());
                let why = v["decision_reason"].as_str().or(v["message"].as_str());
                self.update(Update::Tool(Box::new(Tool {
                    id,
                    status: Some("denied".into()),
                    output: why.map(|w| Value::String(w.into())),
                    ..Tool::default()
                })));
            }
            "task_started" => {
                let mut st = self.state.lock().unwrap();
                st.tasks.push(task.clone());
                st.turn.push(task.clone());
                let stop = st.cancelled;
                drop(st);
                // A command stopped mid-turn goes on in the background.
                if stop {
                    self.stop(&task);
                }
            }
            "task_notification" => {
                let mut st = self.state.lock().unwrap();
                st.tasks.retain(|t| *t != task);
                st.turn.retain(|t| *t != task);
            }
            "background_tasks_changed" => {
                let running = v["tasks"].as_array().into_iter().flatten();
                let tasks = running.filter(|t| t["ambient"] != true).map(|t| Task {
                    id: text(&t["task_id"]),
                    description: text(&t["description"]),
                });
                self.update(Update::Tasks(tasks.collect()));
            }
            _ => {}
        }
    }

    fn actual_model(&self, model: &str) {
        let mut st = self.state.lock().unwrap();
        if st.busy && st.turn_config.model.as_deref() != Some(model) {
            st.turn_config.model = Some(model.into());
            drop(st);
            self.update(Update::ActualModel(model.into()));
        }
    }

    fn replayed(&self, v: &Value) {
        let mut st = self.state.lock().unwrap();
        let Some(i) = st
            .steers
            .iter()
            .position(|(id, _)| v["uuid"] == id.as_str())
        else {
            return;
        };
        let (_, ack) = st.steers.remove(i);
        st.held = None;
        let cancelled = st.cancelled;
        drop(st);
        ack(SteerOutcome::Accepted);
        // A message carried past a stopped turn starts a turn of its own.
        if cancelled {
            self.request(json!({"subtype": "interrupt"}), |_, _| {});
        }
    }

    /// Ends the held result once `WAIT` passed without the replay that would continue it.
    fn release(self: &Arc<Self>, hold: u64) {
        let mut st = self.state.lock().unwrap();
        let Some((_, v)) = st.held.take_if(|(h, _)| *h == hold) else {
            return;
        };
        let steers = std::mem::take(&mut st.steers);
        drop(st);
        steers
            .into_iter()
            .for_each(|(_, ack)| ack(SteerOutcome::Unknown));
        self.ended(&v);
    }

    fn ended(self: &Arc<Self>, v: &Value) {
        let mut st = self.state.lock().unwrap();
        // The CLI runs a message it has not replayed as a turn of its own after this result.
        if !st.steers.is_empty() {
            st.holds += 1;
            st.held = Some((st.holds, v.clone()));
            let (hold, me) = (st.holds, Arc::downgrade(self));
            thread::spawn(move || {
                thread::sleep(WAIT);
                if let Some(c) = me.upgrade() {
                    c.release(hold);
                }
            });
            return;
        }
        st.busy = false;
        st.ends += 1;
        let end_id = st.ends;
        st.ending.push_back(Ending {
            id: end_id,
            done: None,
            began: false,
        });
        let cancelled = std::mem::take(&mut st.cancelled);
        let mut config = std::mem::take(&mut st.turn_config);
        let model = config
            .model
            .as_deref()
            .and_then(|id| Model::find(&st.models, id));
        if model.is_some_and(|m| m.efforts.is_empty()) {
            config.effort = None;
        }
        let before_limits = st.before_limits.take();
        let limit_reset = st.limit_reset.take();
        drop(st);
        if let Some(id) = before_limits {
            self.pending.lock().unwrap().remove(&id);
        }
        let (tokens, cache_read, cache_write) = result_usage(&v["usage"]);
        let turn = if cancelled {
            Ok(Turn {
                stop: StopReason::Cancelled,
                tokens,
                cache_read,
                cache_write,
            })
        } else if v["is_error"] == true && v["subtype"] != "error_max_turns" {
            let errors = v["errors"].as_array().into_iter().flatten();
            let text = v["result"].as_str().map(String::from);
            let text = text.unwrap_or_else(|| errors.filter_map(Value::as_str).collect());
            let (status, kind) = (v["api_error_status"].as_u64(), v["api_error_type"].as_str());
            Err(Failure {
                cause: limit_reset
                    .map(|resets| Cause::RateLimited { resets })
                    .or_else(|| {
                        text.contains("out of extra usage")
                            .then_some(Cause::OutOfExtraUsage)
                    })
                    .or_else(|| {
                        backend::transient(status, kind, &text).then_some(Cause::Transient)
                    }),
                text,
            })
        } else {
            let stop = match (v["subtype"].as_str(), v["stop_reason"].as_str()) {
                (Some("error_max_turns"), _) => StopReason::MaxTurnRequests,
                (_, Some("max_tokens")) => StopReason::MaxTokens,
                (_, Some("refusal")) => StopReason::Refusal,
                _ => StopReason::EndTurn,
            };
            Ok(Turn {
                stop,
                tokens,
                cache_read,
                cache_write,
            })
        };
        let total_cost = v["total_cost_usd"].as_f64();
        let turn_cost = total_cost
            .filter(|c| c.is_finite() && *c >= 0.)
            .map(|total| {
                let mut st = self.state.lock().unwrap();
                let delta = match st.last_cost {
                    Some(prev) if total >= prev => total - prev,
                    _ => total,
                };
                st.last_cost = Some(total);
                delta
            });
        self.update(Update::TurnUsage {
            tokens,
            cache_read,
            cache_write,
            cost: turn_cost,
        });
        let done = Arc::new(Mutex::new(Some((turn, config))));
        let ended = Arc::new(move |c: &Arc<Client>, limits: bool| {
            let Some((turn, config)) = done.lock().unwrap().take() else {
                return;
            };
            if !limits || c.lacks(Piece::Limits) {
                return c.end(end_id, turn, config);
            }
            let c = c.clone();
            thread::spawn(move || {
                c.limits(LIMITS_WAIT);
                c.end(end_id, turn, config);
            });
        });
        if self.lacks(Piece::Context) {
            return ended(self, true);
        }
        let (late, me) = (ended.clone(), Arc::downgrade(self));
        thread::spawn(move || {
            thread::sleep(CONTEXT_WAIT);
            if let Some(c) = me.upgrade() {
                late(&c, false);
            }
        });
        self.request(json!({"subtype": "get_context_usage"}), move |c, r| {
            match r {
                Ok(u) => {
                    let parts = u["categories"].as_array().into_iter().flatten();
                    let parts = parts
                        .filter(|p| p["name"] != "Free space")
                        .map(|p| ContextPart {
                            name: text(&p["name"]),
                            tokens: p["tokens"].as_u64().unwrap_or_default(),
                        });
                    c.update(Update::Usage {
                        used: u["totalTokens"].as_u64().unwrap_or_default(),
                        size: u["maxTokens"].as_u64().unwrap_or_default(),
                        cost: total_cost,
                        parts: parts.collect(),
                    });
                }
                Err(e) => c.lost(&e, Piece::Context),
            }
            ended(c, true);
        });
    }

    fn limits(&self, wait: Duration) {
        match self.call(json!({"subtype": "get_usage"}), wait) {
            Ok(Ok(u)) => self.update(Update::Limits {
                windows: limits(&u["rate_limits"]),
                before_turn: false,
            }),
            Ok(Err(e)) => self.lost(&e, Piece::Limits),
            Err(_) => {}
        }
    }

    /// The CLI's own control requests: an ask, a hook, the host's tools; others it gets an error.
    fn asked(self: &Arc<Self>, v: &Value) {
        let (rid, r) = (&v["request_id"], &v["request"]);
        let tools = self.tools.as_ref().filter(|_| r["server_name"] == SERVER);
        match (r["subtype"].as_str().unwrap_or_default(), tools) {
            ("can_use_tool", _) => self.ask(rid.clone(), r),
            ("hook_callback", _) => {
                let i = &r["input"];
                let change = i["hook_event_name"] == "ConfigChange";
                let block = change && BLOCKED.contains(&i["source"].as_str().unwrap_or_default());
                let reason = "Detached loads changed project settings once you trust them";
                let answer = match block {
                    true => json!({"decision": "block", "reason": reason}),
                    false => json!({}),
                };
                self.respond(rid, answer);
                if change {
                    self.update(Update::Trust);
                }
            }
            ("mcp_message", Some(tools)) => {
                let (me, rid, tools, message) = (
                    self.clone(),
                    rid.clone(),
                    tools.clone(),
                    r["message"].clone(),
                );
                thread::spawn(move || {
                    let response = backend::with_end(&me.ended, || tools(message));
                    me.respond(&rid, json!({"mcp_response": response}));
                });
            }
            _ => {
                let error = json!({"subtype": "error", "request_id": rid,
                    "error": "Unsupported by Detached"});
                self.send(json!({"type": "control_response", "response": error}));
            }
        }
    }

    fn ask(self: &Arc<Self>, rid: Value, r: &Value) {
        let (name, input) = (text(&r["tool_name"]), r["input"].clone());
        let id = r["tool_use_id"].as_str().map(String::from);
        let id = id.unwrap_or_else(|| text(&rid));
        let questions = match name.as_str() {
            "AskUserQuestion" => list(&input["questions"], question),
            _ => vec![],
        };
        let (key, always) = always_rule(&name, &input);
        let ask = Ask {
            tool: tool(&id, &name, &input),
            key,
            always,
            options: vec![],
            questions,
        };
        let me: Weak<Client> = Arc::downgrade(self);
        let reply = Reply::new(move |a| {
            let deny = |m: &str| json!({"behavior": "deny", "message": m});
            let answer = match a {
                Answer::Allow => json!({"behavior": "allow", "updatedInput": input}),
                Answer::Answers(picked) => {
                    let mut input = input;
                    input["answers"] = json!(picked);
                    json!({"behavior": "allow", "updatedInput": input})
                }
                Answer::Reject => deny("The user declined this."),
                Answer::Cancel => {
                    let mut d = deny("The turn was stopped.");
                    d["interrupt"] = json!(true);
                    d
                }
            };
            if let Some(c) = me.upgrade() {
                c.respond(&rid, answer);
            }
        });
        self.emit(Event::Ask(Box::new(ask), reply));
    }
}

/// Debug builds with `DETACHED_WIRE=<file>`: each line to (`>`) and from (`<`) the CLI, appended.
fn wire(dir: char, line: &str) {
    let Some(path) = std::env::var_os("DETACHED_WIRE").filter(|_| cfg!(debug_assertions)) else {
        return;
    };
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path);
    _ = f.and_then(|mut f| writeln!(f, "{dir} {line}"));
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().into()
}

/// `v` with its keys sorted: the app's serde_json keeps them in the CLI's order.
fn canonical(mut v: Value) -> String {
    v.sort_all_objects();
    v.to_string()
}

fn always_rule(name: &str, input: &Value) -> (Option<String>, Option<String>) {
    match name {
        "AskUserQuestion" => (None, None),
        "Bash" if input["command"].is_string() => (
            Some(json!([name, input["command"]]).to_string()),
            Some("this exact command in this session".into()),
        ),
        _ => (
            Some(canonical(json!([name, input]))),
            Some(format!(
                "this exact {} call with the same input in this session",
                backend::tool_label(name)
            )),
        ),
    }
}

fn list<T>(v: &Value, f: fn(&Value) -> T) -> Vec<T> {
    v.as_array().into_iter().flatten().map(f).collect()
}

fn select(id: &str, value: &str, values: Vec<String>) -> Config {
    Config {
        id: id.into(),
        value: value.into(),
        values,
    }
}

fn model(m: &Value) -> Model {
    let efforts = m["supportedEffortLevels"].as_array().into_iter().flatten();
    Model {
        value: text(&m["value"]),
        resolved: m["resolvedModel"].as_str().map(String::from),
        label: m["displayName"]
            .as_str()
            .unwrap_or(&text(&m["value"]))
            .into(),
        auto: m["supportsAutoMode"] == true,
        efforts: efforts.map(text).collect(),
    }
}

fn commands(v: &Value) -> Vec<SlashCommand> {
    list(v, |c| SlashCommand {
        name: text(&c["name"]),
        description: text(&c["description"]),
        hint: text(&c["argumentHint"]),
    })
}

fn question(q: &Value) -> Question {
    Question {
        question: text(&q["question"]),
        header: text(&q["header"]),
        multi: q["multiSelect"] == true,
        options: list(&q["options"], |o| Choice {
            label: text(&o["label"]),
            description: text(&o["description"]),
        }),
    }
}

/// What the account draws from: a cloud, a plan or the API.
fn account(a: &Value) -> Account {
    let cloud = match a["apiProvider"].as_str().unwrap_or("firstParty") {
        "firstParty" => None,
        "bedrock" => Some("Amazon Bedrock".into()),
        "vertex" => Some("Google Vertex AI".into()),
        "foundry" => Some("Microsoft Foundry".into()),
        other => Some(other.to_string()),
    };
    let plan = text(&a["subscriptionType"]);
    let plan = match plan.chars().next() {
        None => "Anthropic API".into(),
        Some(_) if plan.starts_with("Claude") => plan,
        Some(c) => format!("Claude {}{}", c.to_uppercase(), &plan[c.len_utf8()..]),
    };
    Account {
        plan: cloud.unwrap_or(plan),
        email: a["email"].as_str().map(String::from),
    }
}

fn rejected_reset(info: &Value) -> Option<u64> {
    if info["status"] != "rejected" {
        return None;
    }
    let regular = info["resetsAt"].as_u64();
    let overage = info["overageResetsAt"].as_u64();
    regular
        .into_iter()
        .chain(overage)
        .filter(|&at| at != 0)
        .min()?
        .checked_mul(1000)
}

fn result_usage(usage: &Value) -> (Option<(u64, u64)>, Option<u64>, Option<u64>) {
    let tokens = usage["input_tokens"]
        .as_u64()
        .zip(usage["output_tokens"].as_u64());
    let cache_read = usage["cache_read_input_tokens"].as_u64();
    let cache_write = usage["cache_creation_input_tokens"].as_u64();
    (tokens, cache_read, cache_write)
}

/// The plan's windows, as `/usage` shows them; one without a figure is left out.
fn limits(r: &Value) -> Vec<Limit> {
    let read_at = crate::os::now_ms();
    let window = |name: String, w: &Value| {
        if name.is_empty() {
            return None;
        }
        let resets = w["resets_at"].as_str().and_then(|t| t.parse().ok());
        Some(Limit {
            name,
            used: w["utilization"].as_f64()?,
            resets: resets.map(|t: chrono::DateTime<chrono::Utc>| t.timestamp_millis() as u64),
            read_at,
        })
    };
    let named = [
        ("5h", "five_hour"),
        ("Week", "seven_day"),
        ("Opus", "seven_day_opus"),
        ("Sonnet", "seven_day_sonnet"),
    ];
    let named = named.map(|(n, k)| window(n.into(), &r[k]));
    let models = r["model_scoped"].as_array().into_iter().flatten();
    let models = models.map(|m| window(text(&m["display_name"]), m));
    named.into_iter().chain(models).flatten().collect()
}

/// A tool call as the feed shows it: its name, the first line of what it acts on, its input.
fn tool(id: &str, name: &str, input: &Value) -> Tool {
    let on = ["file_path", "command", "pattern", "description", "url"];
    let on = on
        .iter()
        .find_map(|k| input[k].as_str())
        .unwrap_or_default();
    let count = |v: &Value| v.as_str().map_or(0, |s| s.lines().count());
    let lines = match name {
        "Edit" => Some((count(&input["new_string"]), count(&input["old_string"]))),
        "MultiEdit" => Some(
            input["edits"]
                .as_array()
                .into_iter()
                .flatten()
                .fold((0, 0), |(a, r), e| {
                    (a + count(&e["new_string"]), r + count(&e["old_string"]))
                }),
        ),
        "Write" => Some((count(&input["content"]), 0)),
        _ => None,
    };
    Tool {
        id: id.into(),
        title: Some(
            on.lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
        ),
        kind: Some(name.into()),
        status: Some("in_progress".into()),
        input: Some(input.clone()),
        output: None,
        lines,
    }
}

/// A tool call's result: its status, and the end of what it printed for a command.
fn result(b: &Value, bash: bool) -> Tool {
    let failed = b["is_error"] == true;
    Tool {
        id: text(&b["tool_use_id"]),
        status: Some(if failed { "failed" } else { "completed" }.into()),
        output: bash.then(|| Value::String(output(&b["content"]))),
        ..Tool::default()
    }
}

/// The end of what a command printed.
fn output(content: &Value) -> String {
    let text = match content {
        Value::String(s) => s.clone(),
        v => list(v, |b| text(&b["text"])).join("\n"),
    };
    let lines: Vec<&str> = text.lines().collect();
    let tail = lines[lines.len().saturating_sub(40)..].join("\n");
    let cut = tail.char_indices().rev().nth(3999).map_or(0, |(i, _)| i);
    tail[cut..].into()
}

fn last(stderr: &str) -> String {
    stderr.trim().lines().last().unwrap_or_default().into()
}

/// A random v4 UUID.
fn uuid() -> String {
    let x = backend::random();
    format!(
        "{}-{}-4{}-a{}-{}",
        &x[..8],
        &x[8..12],
        &x[13..16],
        &x[17..20],
        &x[20..32]
    )
}
