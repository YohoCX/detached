use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::adapters::{self, CODEX, Cli};
use crate::backend::{
    self, Account, Backend, Caps, Events, History, Kind, Mode, Opened, Past, Prompt, Setting, Spec,
    Update,
};
use crate::chat_index;
use crate::error::{Error, Result};
use crate::host::http::Route;
use crate::os;
use crate::proc::{self, Proc};
use crate::state::AppState;

pub(crate) mod history;
pub(crate) mod isolation;
mod session;
pub(crate) mod tool;
mod transport;
mod wire;

use session::{Live, Settings};
use transport::{Input, Transport, disconnected};
use wire::{array, policy, text};

#[cfg(test)]
mod tests;

struct Codex;

pub(crate) fn backend() -> &'static dyn Backend {
    &Codex
}

impl Backend for Codex {
    fn caps(&self) -> Caps {
        Caps {
            limits: true,
            stop_task: true,
            steer: true,
            hears_why: false,
            blocks: &[],
        }
    }

    fn open(
        &self,
        core: &AppState,
        spec: &Spec,
        events: Events,
    ) -> Result<Box<dyn backend::Session>> {
        start(core, spec, None, events, true)
    }

    fn resume(
        &self,
        core: &AppState,
        spec: &Spec,
        id: &str,
        events: Events,
    ) -> Result<Box<dyn backend::Session>> {
        start(core, spec, Some(id), events, true)
    }

    fn past(&self, core: &AppState, spec: &Spec) -> Result<Vec<Past>> {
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
        _provider: &'static adapters::Provider,
        folders: &[String],
    ) -> History {
        history::past(core, folders, None)
    }

    fn transcript(&self, core: &AppState, _spec: &Spec, id: &str) -> Result<Vec<Update>> {
        history::transcript(core, id)
    }

    fn delete(&self, core: &AppState, spec: &Spec, id: &str) -> Result<()> {
        if !chat_index::owned(core, id, CODEX.id) {
            return Err(Error::Other(
                "Only chats created by Detached can be deleted.".into(),
            ));
        }
        if history::archived(core, id) {
            return Ok(());
        }
        let deadline = deadline(spec);
        let (mut client, _, _) = connect(core, spec, None, deadline)?;
        client.call("thread/archive", json!({"threadId": id}), deadline)?;
        Ok(())
    }
}

fn deadline(spec: &Spec) -> Instant {
    spec.open_deadline
        .unwrap_or_else(|| Instant::now() + Duration::from_secs(45))
}

fn connect(
    core: &AppState,
    spec: &Spec,
    project: Option<(&Path, bool)>,
    deadline: Instant,
) -> Result<(Transport, String, Option<String>)> {
    let (cli, env) = adapters::installed_cli(core, &CODEX)?;
    let version = core.cli_version(&CODEX, &cli, &env, Some(deadline), false)?;
    if let Cli::Old(need) = adapters::check_own_cli(&CODEX, None, &version) {
        return Err(Error::Other(format!(
            "Codex needs codex {need} or newer; this one is {version}"
        )));
    }
    let mut vars = proc::env(CODEX.env, proc::parent(&env));
    spec.mark(&mut vars);
    if spec.local_git {
        vars.push((crate::git::ALLOW_PROTOCOL.into(), "".into()));
    }
    if spec.kind == Kind::Untrusted {
        let tmp = spec.sandbox.as_ref().and_then(|s| s.tmp.as_deref());
        let tmp = tmp.ok_or_else(|| {
            Error::Other("An untrusted Codex runs in a folder of its own.".into())
        })?;
        let home = isolation::codex_home(tmp, history::home(core).as_deref())?;
        vars.retain(|(k, _)| k != "CODEX_HOME");
        vars.push(("CODEX_HOME".into(), home.into()));
    }
    let mut args = vec![];
    if let Some((cwd, trusted)) = project {
        let level = if trusted { "trusted" } else { "untrusted" };
        let path = json!(cwd.display().to_string());
        args.extend([
            "-c".into(),
            format!("projects={{ {path} = {{ trust_level = \"{level}\" }} }}").into(),
        ]);
    }
    args.push("app-server".into());
    let temp = spec.agent_temp(core, &mut vars, false)?;
    let gradle = temp
        .as_ref()
        .and_then(proc::AgentTemp::writable_gradle_home)
        .map(|path| path.to_string_lossy().into_owned());
    let (cwd, temporary_dir) = match &temp {
        Some(dir) => (dir.path().into(), None),
        None => {
            let dir = match &spec.temporary_dir {
                Some(dir) => dir.clone(),
                None => Arc::new(backend::probe_dir()?),
            };
            (dir.path().into(), Some(dir))
        }
    };
    let mut client = Transport::spawn(
        &proc::Spec {
            program: cli,
            args,
            cwd,
            env: vars,
            temporary_dir,
        },
        spec.exit_guard.clone(),
        temp,
    )?;
    client.call(
        "initialize",
        json!({
            "clientInfo": {"name": "detached", "title": "Detached", "version": env!("CARGO_PKG_VERSION")},
            "capabilities": {"experimentalApi": true}
        }),
        deadline,
    )?;
    client.write(json!({"method": "initialized"}))?;
    Ok((client, version.to_string(), gradle))
}

fn parse_mode(raw: &str, kind: Kind) -> Option<Mode> {
    CODEX
        .parse_mode(raw)
        .filter(|m| *m != Mode::Plan && (kind == Kind::Chat || *m == Mode::Ask))
}

fn start_mode(spec: &Spec) -> Result<Mode> {
    match spec.kind {
        Kind::Chat => parse_mode(&spec.mode, spec.kind)
            .ok_or_else(|| Error::Other(format!("Codex offers no mode {}.", spec.mode))),
        Kind::Verifier | Kind::Untrusted | Kind::Draft => Ok(Mode::Ask),
    }
}

/// What Detached adds to a chat, with the skills Codex does not find itself.
fn instructions(spec: &Spec) -> Option<String> {
    let skills = (spec.tools.as_ref()).map(|_| crate::skills::selected(spec));
    let skills = skills.filter(|all| !all.is_empty()).map(|all| {
        let how = "read one with detached_read { skills(name: \"<name>\") { body files } } before \
                   applying it";
        crate::skills::index(how, all.into_iter().map(|s| (s.name.clone(), s)))
    });
    match (spec.instructions(), skills) {
        (Some(ours), Some(skills)) => Some(format!("{ours}\n{skills}")),
        (ours, skills) => ours.or(skills),
    }
}

/// Where Codex may run the chat of `spec`.
fn folder(spec: &Spec) -> Result<PathBuf> {
    if spec.kind == Kind::Chat && !spec.trusted {
        return Err(Error::Other(
            "Codex loads this repo's own agent settings itself, so it runs here only once you trust them".into(),
        ));
    }
    if spec.wsl.is_some() {
        return Err(Error::Other(
            "Direct Codex runs on this machine, outside WSL.".into(),
        ));
    }
    let cwd = os::canonical(Path::new(&spec.repo))?;
    if cwd.to_str().is_none() {
        return Err(Error::Other("Codex needs a UTF-8 workspace path.".into()));
    }
    Ok(cwd)
}

/// `replays`: whether Codex tells a resumed thread's past itself.
fn start(
    core: &AppState,
    spec: &Spec,
    resume: Option<&str>,
    events: Events,
    replays: bool,
) -> Result<Box<dyn backend::Session>> {
    let cwd = folder(spec)?;
    let deadline = deadline(spec);
    let mode = start_mode(spec)?;
    if spec.kind == Kind::Untrusted {
        let sandbox = spec
            .sandbox
            .as_ref()
            .ok_or_else(|| Error::Other("An untrusted Codex needs a sandbox.".into()))?;
        isolation::isolate(&cwd, &sandbox.deny_read)?;
    }
    let (mut client, version, gradle) = connect(
        core,
        spec,
        Some((&cwd, matches!(spec.kind, Kind::Chat | Kind::Untrusted))),
        deadline,
    )?;
    let route = spec
        .tools
        .as_ref()
        .map(|tools| {
            let to = client.send.clone();
            Route::new(tools.clone(), move || _ = to.send(Input::Close))
        })
        .transpose()?;
    let config = session_config(&mut client, &cwd, route.as_ref(), deadline)?;
    let models = client_models(&mut client, deadline)?;
    let requested = spec.model.as_deref();
    let selected = requested.and_then(|id| wire::model(&models, id));
    if let (Some(id), None, false) = (requested, selected, spec.validate_choices) {
        return Err(Error::Other(format!("Codex offers no model {id}.")));
    }
    let fallback = config["model"]
        .as_str()
        .and_then(|id| wire::model(&models, id))
        .or_else(|| models.iter().find(|m| m["isDefault"] == true));
    let effort = spec.effort.as_deref().filter(|effort| {
        selected
            .or(fallback)
            .is_none_or(|m| wire::efforts(m).iter().any(|e| e == effort))
    });
    if let (Some(effort), None, false) = (&spec.effort, effort, spec.validate_choices) {
        return Err(Error::Other(format!(
            "Codex offers no reasoning effort {effort} for this model."
        )));
    }
    let (sandbox, policy, approval, reviewer) = policy(mode, spec.kind, spec.guard.is_some());
    let mut params = json!({
        "cwd": cwd,
        "approvalPolicy": approval,
        "approvalsReviewer": reviewer,
        "config": {"mcp_servers": config["mcp_servers"], "features": {"apps": false, "plugins": false}}
    });
    if spec.local_git {
        params["config"]["shell_environment_policy"] =
            json!({"set": {(crate::git::ALLOW_PROTOCOL): ""}});
    }
    if let Some(instructions) = instructions(spec) {
        params["developerInstructions"] = json!(instructions);
    }
    let mut dirs = spec.extra_dirs.clone();
    dirs.retain(|d| !spec.knowledge.iter().any(|k| k.path == *d));
    dirs.extend(gradle);
    if spec.session_chat || !dirs.is_empty() {
        params["config"]["sandbox_workspace_write"] = json!({"writable_roots": dirs});
    }
    if spec.kind == Kind::Untrusted {
        params["permissions"] = json!(isolation::PROFILE);
    } else {
        params["sandbox"] = json!(sandbox);
    }
    if let Some(m) = selected {
        params["model"] = m["model"].clone();
    }
    if let Some(effort) = effort {
        params["config"]["model_reasoning_effort"] = json!(effort);
    }
    let method = if let Some(id) = resume {
        params["threadId"] = json!(id);
        params["excludeTurns"] = json!(true);
        "thread/resume"
    } else {
        params["ephemeral"] = json!(spec.kind != Kind::Chat || spec.open_deadline.is_some());
        "thread/start"
    };
    let opened = client.call(method, params, deadline)?;
    let sandbox_matches = if spec.kind == Kind::Untrusted {
        opened["activePermissionProfile"]["id"] == isolation::PROFILE
    } else {
        opened["sandbox"]["type"] == policy["type"]
    };
    if !sandbox_matches
        || opened["approvalPolicy"] != approval
        || opened["approvalsReviewer"] != reviewer
    {
        return Err(Error::Other(
            "Codex did not activate the requested permission mode.".into(),
        ));
    }
    let id = opened["thread"]["id"]
        .as_str()
        .filter(|id| !id.is_empty() && resume.is_none_or(|past| past == *id))
        .ok_or_else(|| Error::Other("Codex returned no matching thread id.".into()))?
        .to_string();
    let settings = Settings {
        guarded: spec.guard.is_some(),
        mode,
        model: text(&opened["model"]).into(),
        effort: opened["reasoningEffort"].as_str().map(String::from),
    };
    let past = (resume.filter(|_| replays)).map(|id| replay(&mut client, id, deadline));
    if past.is_some() && client.closed() {
        // A history too long for one line ended Codex: its file shows it instead.
        return start(core, spec, resume, events, false);
    }
    let replay = resume.map(|id| match past {
        Some(Ok(past)) => Ok(past),
        _ => history::transcript(core, id),
    });
    let account = client
        .call(
            "account/read",
            json!({"refreshToken": false}),
            deadline.min(Instant::now() + transport::WAIT),
        )
        .ok()
        .and_then(|v| account(&v["account"]));
    if route.as_ref().is_some_and(Route::breached) {
        return Err(Error::Other("Codex's host tools connection closed.".into()));
    }
    let available = models.iter().filter_map(wire::to_model).collect();
    let report = Opened {
        id: id.clone(),
        version,
        config: settings.config(spec.kind, &models),
        models: available,
        commands: Some(vec![]),
        account,
        unread: replay.as_ref().is_some_and(Result::is_err),
        images: settings.images(&models),
        ..Opened::default()
    };
    let open = Open {
        send: client.send.clone(),
        proc: client.proc.clone(),
    };
    let kind = spec.kind;
    let probe = spec.open_deadline.is_some();
    thread::spawn(move || {
        let mut live = Live::new(client, id, kind, settings, models, dirs, events);
        live.started(
            report,
            replay.and_then(Result::ok).unwrap_or_default(),
            route,
            probe,
        );
    });
    Ok(Box::new(open))
}

fn session_config(
    client: &mut Transport,
    cwd: &Path,
    route: Option<&Route>,
    deadline: Instant,
) -> Result<Value> {
    let reply = client.call(
        "config/read",
        json!({"cwd": cwd, "includeLayers": false}),
        deadline,
    )?;
    let config = reply["config"]
        .as_object()
        .ok_or_else(|| Error::Other("Codex did not report its configuration.".into()))?;
    let mut servers: serde_json::Map<_, _> = config
        .get("mcp_servers")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|m| m.keys())
        .map(|name| (name.clone(), json!({"enabled": false})))
        .collect();
    if let Some(route) = route {
        let name = format!("detached-host-{}", &backend::random()[..8]);
        servers.insert(
            name,
            json!({"url": route.url, "required": true, "tool_timeout_sec": 3600}),
        );
    }
    Ok(json!({"model": config.get("model"), "mcp_servers": servers}))
}

fn client_models(client: &mut Transport, deadline: Instant) -> Result<Vec<Value>> {
    pages(
        client,
        "model/list",
        json!({"includeHidden": false}),
        deadline,
    )
}

fn pages(
    client: &mut Transport,
    method: &str,
    mut params: Value,
    deadline: Instant,
) -> Result<Vec<Value>> {
    let mut all = vec![];
    let mut cursors = std::collections::HashSet::new();
    while Instant::now() < deadline {
        let page = client.call(method, params.clone(), deadline)?;
        all.extend(array(&page["data"]).iter().cloned());
        let Some(cursor) = page["nextCursor"].as_str() else {
            return Ok(all);
        };
        if !cursors.insert(cursor.to_string()) {
            break;
        }
        params["cursor"] = json!(cursor);
    }
    Err(Error::Other(format!("Codex did not finish {method}.")))
}

fn replay(client: &mut Transport, id: &str, deadline: Instant) -> Result<Vec<Update>> {
    let turns = pages(
        client,
        "thread/turns/list",
        json!({"threadId": id, "sortDirection": "asc", "itemsView": "full"}),
        deadline,
    )?;
    Ok(turns.iter().flat_map(wire::past_turn).collect())
}

fn account(v: &Value) -> Option<Account> {
    let plan = match v["type"].as_str()? {
        "apiKey" => "OpenAI API".into(),
        "chatgpt" => backend::effort_label(text(&v["planType"])),
        _ => return None,
    };
    Some(Account {
        plan,
        email: v["email"].as_str().map(String::from),
    })
}

struct Open {
    send: mpsc::Sender<Input>,
    proc: Arc<Proc>,
}

impl Open {
    fn send(&self, command: Input) -> Result<()> {
        self.send.send(command).map_err(|_| disconnected())
    }
}

impl backend::Session for Open {
    fn process_tree(&self) -> Option<os::ProcessTree> {
        self.proc.process_tree()
    }

    fn prompt(&self, prompt: &Prompt) -> Result<()> {
        self.send(Input::Prompt(wire::prompt(prompt), None))
    }

    fn prompt_in_mode(&self, prompt: &Prompt, mode: Mode) -> Result<()> {
        self.send(Input::Prompt(wire::prompt(prompt), Some(mode)))
    }

    fn steer(&self, prompt: &Prompt, ack: backend::SteerAck) -> Result<bool> {
        let reply = transport::SteerReply::new(ack);
        if let Err(mpsc::SendError(Input::Steer(_, mut reply))) =
            self.send.send(Input::Steer(wire::prompt(prompt), reply))
        {
            reply.disarm();
            return Err(disconnected());
        }
        Ok(true)
    }

    fn cancel(&self) {
        let _ = self.send(Input::Cancel);
    }

    fn kill(&self) {
        let _ = self.send(Input::Close);
        self.proc.kill();
    }

    fn set_with_ack(&self, setting: Setting, ack: Option<backend::SettingAck>) -> Result<()> {
        self.send(Input::Set(setting, ack))
    }

    fn stop_task(&self, id: &str) {
        let _ = self.send(Input::StopTask(id.into()));
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = self.send(Input::Close);
    }
}
