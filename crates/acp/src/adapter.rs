use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc as std_mpsc};
use std::thread;
use std::time::{Duration, Instant};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::*;
use agent_client_protocol::v1::{ConnectionTo, Responder};
use agent_client_protocol::{
    Agent, Client, Lines, UntypedMessage, on_receive_notification, on_receive_request,
};
use detached_core::adapters::{self, ANTIGRAVITY, Provider};
use detached_core::backend::{
    self, Answer, Ask, Cause, Config, Exit, Failure, Limit, Opened, Part, Piece, Prompt, Reply,
    StopReason, Turn, TurnConfig, Update,
};
use detached_core::error::{Error, Result};
use detached_core::proc::{self, GRACE, Proc};
use futures::channel::oneshot;
use futures::executor::block_on;
use futures::{FutureExt, SinkExt};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::elicitation;
use crate::session::pin_full;
use crate::wire::{account, configs, models, outcome, output, stop, tool, tool_name, update, uri};
use crate::{LIMITS_WAIT, SHORT, START};

type EventSink = Arc<dyn Fn(Event) + Send + Sync>;
type LineError = Arc<Mutex<Option<String>>>;

/// The tokens of a turn, which agents send with its end; the protocol's own types leave them out.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
    thought_tokens: Option<u64>,
    cached_read_tokens: Option<u64>,
    cached_write_tokens: Option<u64>,
}

/// What `session/new` and `session/load` send besides the session's id.
#[derive(Clone, Debug, Default)]
pub(super) struct Options {
    pub(super) cwd: PathBuf,
    pub(super) extra_dirs: Vec<PathBuf>,
    pub(super) instructions: Option<String>,
    pub(super) config: Vec<(String, String)>,
    /// The host's tools: a name and its URL.
    pub(super) server: Option<(String, String)>,
    pub(super) validate_choices: bool,
    pub(super) full_by_flag: bool,
}

/// What the adapter sends, by session id, in the order it sent it.
pub(super) enum Event {
    Update(String, Update),
    Config(String, Vec<Config>, HashMap<String, String>),
    CallName(String, String, String),
    /// A piece of a command's output, by its call's id.
    Output(String, String, String),
    Ask(String, Box<Ask>, Option<String>, Reply),
    /// A prompt's answer with optional post-turn limits, delivered only if the session is open.
    TurnDone {
        id: String,
        limits: Option<Vec<Limit>>,
        turn: std::result::Result<Turn, Failure>,
        config: TurnConfig,
    },
    /// A prompt's answer: the turn ended.
    Ended(String, std::result::Result<Turn, Failure>, TurnConfig),
    /// The session's close was answered: nothing more comes for it.
    Closed(String),
    /// The adapter exited, every session on it with it; `true` when the host closed it, so its code
    /// means nothing.
    Exited(Exit, bool),
}

pub(super) struct UsageProbe {
    cli: adapters::CliCommand,
    env: Vec<(String, OsString)>,
    pub(super) lacks: AtomicBool,
}

impl UsageProbe {
    pub(super) fn open(&self, id: &str, wait: Duration) -> Event {
        if self.lacks.load(Ordering::Relaxed) {
            return Event::Update(id.into(), Update::Lacks(Piece::Limits));
        }
        match adapters::antigravity_usage(&self.cli, &self.env, wait) {
            Ok(windows) => Event::Update(
                id.into(),
                Update::Limits {
                    windows,
                    before_turn: true,
                },
            ),
            Err(err) => {
                if !err.to_string().to_ascii_lowercase().contains("timed out") {
                    self.lacks.store(true, Ordering::Relaxed);
                }
                Event::Update(id.into(), Update::Lacks(Piece::Limits))
            }
        }
    }

    fn after_turn(&self, wait: Duration) -> Option<Vec<Limit>> {
        if self.lacks.load(Ordering::Relaxed) {
            return None;
        }
        adapters::antigravity_usage(&self.cli, &self.env, wait).ok()
    }
}

/// One adapter process and its connection. Dropping it closes stdin; the process then gets
/// `GRACE` to exit before a kill.
pub(super) struct Adapter {
    cx: ConnectionTo<Agent>,
    provider: &'static Provider,
    /// What `initialize` said.
    version: String,
    pub(super) prompts: PromptCapabilities,
    system_prompt: bool,
    antigravity_system_prompt: bool,
    pub(super) usage: Option<Arc<UsageProbe>>,
    pub(super) proc: Arc<Proc>,
    on_event: EventSink,
    /// Its stdout ended: it answers nothing more.
    eof: Arc<AtomicBool>,
    asked: Arc<AtomicBool>,
    quit: Option<oneshot::Sender<()>>,
    deadline: Option<Instant>,
}

impl Adapter {
    /// Spawns the adapter and initializes it; `on_event` runs on the connection's thread.
    pub(super) fn start(
        provider: &'static Provider,
        spec: &proc::Spec,
        deadline: Option<Instant>,
        exit_guard: Option<proc::ExitGuard>,
        temp: Option<proc::AgentTemp>,
        usage_cli: Option<adapters::CliCommand>,
        on_event: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Adapter> {
        let mut proc = Proc::spawn_agent(spec, exit_guard.clone(), temp)?;
        let pipes = spawn_pipes(&mut proc)?;
        let proc = Arc::new(proc);
        let ending = proc.clone();
        let eof = pipes.eof;
        let line_error = pipes.line_error;
        let outgoing = futures::sink::unfold(pipes.outgoing, async |out, line: String| {
            out.send(line).map_err(std::io::Error::other)?;
            Ok::<_, std::io::Error>(out)
        });
        let transport = Lines::new(Box::pin(outgoing), pipes.incoming);

        let on_event: EventSink = Arc::new(on_event);
        let (on_update, on_ask, on_elicit, on_exit) = (
            on_event.clone(),
            on_event.clone(),
            on_event.clone(),
            on_event.clone(),
        );
        let (ready, connected) = std_mpsc::channel();
        let (quit, quitting) = oneshot::channel::<()>();
        let asked = Arc::new(AtomicBool::new(false));
        let closing = asked.clone();
        thread::Builder::new()
            .name(format!("acp-{}", proc.pid()))
            .spawn(move || {
                let mut said = HashMap::new();
                let connection = Client
                    .v1()
                    .name("detached")
                    .on_receive_notification(
                        async move |n: SessionNotification, _cx| {
                            handle_notification(provider, n, &mut said, &on_update);
                            Ok(())
                        },
                        on_receive_notification!(),
                    )
                    .on_receive_request(
                        async move |r: RequestPermissionRequest, responder, cx| {
                            handle_permission(r, responder, &cx, &on_ask)
                        },
                        on_receive_request!(),
                    )
                    .on_receive_request(
                        async move |r: CreateElicitationRequest, responder, cx| {
                            handle_elicitation(provider, r, responder, &cx, &on_elicit)
                        },
                        on_receive_request!(),
                    )
                    .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
                        let _ = ready.send(cx.clone());
                        futures::select! {
                            _ = quitting.fuse() => {}
                            _ = cx.incoming_closed().fuse() => {}
                        }
                        Ok(())
                    });
                let _ = block_on(connection);
                let exit = finish_proc(&ending, &line_error);
                on_exit(Event::Exited(exit, closing.load(Ordering::SeqCst)));
                drop(exit_guard);
            })?;
        let fail = |e: String| Error::Other(format!("The adapter did not start: {e}"));
        let until = deadline.unwrap_or_else(|| Instant::now() + START);
        let left = || until.saturating_duration_since(Instant::now());
        let cx = connected
            .recv_timeout(left())
            .map_err(|e| fail(e.to_string()))?;
        let usage = (provider.id == ANTIGRAVITY.id).then(|| {
            let cli = usage_cli.unwrap_or_else(|| adapters::CliCommand::direct(&spec.program));
            Arc::new(UsageProbe {
                cli,
                env: spec.env.clone(),
                lacks: AtomicBool::new(false),
            })
        });
        let mut adapter = Adapter {
            cx,
            provider,
            version: String::new(),
            prompts: PromptCapabilities::default(),
            system_prompt: false,
            antigravity_system_prompt: false,
            usage,
            proc,
            on_event,
            eof,
            asked,
            quit: Some(quit),
            deadline,
        };
        adapter
            .initialize(left())
            .map_err(|e| fail(e.to_string()))?;
        Ok(adapter)
    }

    fn initialize(&mut self, wait: Duration) -> Result<()> {
        let caps = ClientCapabilities::new()
            .elicitation(ElicitationCapabilities::new().form(ElicitationFormCapabilities::new()));
        let init = self.call(
            InitializeRequest::new(ProtocolVersion::V1).client_capabilities(caps),
            wait,
        )?;
        self.version = init.agent_info.map(|a| a.version).unwrap_or_default();
        self.prompts = init.agent_capabilities.prompt_capabilities;
        self.system_prompt = init
            .agent_capabilities
            .session_capabilities
            .system_prompt
            .is_some();
        self.antigravity_system_prompt = init.agent_capabilities.meta.as_ref().and_then(|m| {
            m.get("antigravity")?
                .get("systemPrompt")?
                .get("append")?
                .as_bool()
        }) == Some(true);
        Ok(())
    }

    pub(super) fn supports_system_prompt(&self) -> bool {
        self.system_prompt || self.antigravity_system_prompt
    }

    pub(super) fn gone(&self) -> bool {
        self.eof.load(Ordering::SeqCst)
    }

    /// Sends a request and waits `wait` for its answer, or until the open deadline.
    pub(super) fn call<R: agent_client_protocol::JsonRpcRequest>(
        &self,
        req: R,
        wait: Duration,
    ) -> Result<R::Response> {
        let request = self.cx.send_request(req);
        let error = |e: agent_client_protocol::Error| Error::Other(e.to_string());
        let wait = self.deadline.map_or(wait, |d| {
            wait.min(d.saturating_duration_since(Instant::now()))
        });
        let (tx, rx) = std_mpsc::channel();
        request
            .on_receiving_result(async move |result| {
                let _ = tx.send(result);
                Ok(())
            })
            .map_err(error)?;
        let name = std::any::type_name::<R>()
            .rsplit("::")
            .next()
            .unwrap_or_default();
        match rx.recv_timeout(wait) {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(e)) if !self.gone() => Err(error(e)),
            Err(std_mpsc::RecvTimeoutError::Timeout) if !self.gone() => Err(Error::Other(format!(
                "The agent did not answer {name} in {wait:?}"
            ))),
            _ => Err(self.ended()),
        }
    }

    fn ended(&self) -> Error {
        let code = self.proc.wait(GRACE).and_then(|status| status.code());
        let code = code.map_or(String::new(), |code| format!(" with code {code}"));
        let words = match self.proc.stderr_after_exit().trim() {
            "" => ".".into(),
            words => format!(": {words}"),
        };
        Error::Other(format!("The agent ended{code}{words}"))
    }

    pub(super) fn new_session(&self, o: &Options) -> Result<(Opened, HashMap<String, String>)> {
        let r = self.call(
            NewSessionRequest::new(&o.cwd)
                .mcp_servers(servers(o))
                .additional_directories(o.extra_dirs.clone())
                .system_prompt(self.session_prompt(o))
                .meta(self.session_meta(o)),
            START,
        )?;
        Ok(self.opened(r.session_id.to_string(), r.config_options, r.meta.as_ref()))
    }

    /// Loads a past session; a closed one is made anew from `o`, so it is sent whole.
    pub(super) fn load_session(
        &self,
        id: &str,
        o: &Options,
    ) -> Result<(Opened, HashMap<String, String>)> {
        let r = self.call(
            LoadSessionRequest::new(id.to_string(), &o.cwd)
                .mcp_servers(servers(o))
                .additional_directories(o.extra_dirs.clone())
                .system_prompt(self.session_prompt(o))
                .meta(self.session_meta(o)),
            START,
        )?;
        Ok(self.opened(id.into(), r.config_options, r.meta.as_ref()))
    }

    fn session_prompt(&self, o: &Options) -> Option<SystemPrompt> {
        let text = o.instructions.as_deref().filter(|_| self.system_prompt)?;
        Some(SystemPrompt::new(vec![ContentBlock::Text(
            TextContent::new(text),
        )]))
    }

    fn session_meta(&self, o: &Options) -> Option<Meta> {
        if self.provider.id != ANTIGRAVITY.id {
            return None;
        }
        let mut ag = serde_json::Map::new();
        if let Some((name, _)) = &o.server {
            ag.insert("eagerMcpServers".into(), json!([name]));
        }
        if !self.system_prompt
            && self.antigravity_system_prompt
            && let Some(text) = &o.instructions
        {
            ag.insert("systemPrompt".into(), json!({"append": text}));
        }
        (!ag.is_empty()).then(|| {
            let mut meta = Meta::new();
            meta.insert("antigravity".into(), Value::Object(ag));
            meta
        })
    }

    /// Sets the session's mode, model and effort, leaving unavailable preset models and efforts at default.
    pub(super) fn configure(
        &self,
        mut o: Opened,
        mut wire_ids: HashMap<String, String>,
        want: &Options,
    ) -> Result<(Opened, HashMap<String, String>)> {
        for (k, v) in &want.config {
            let fallback = k == "effort" || want.validate_choices && k != "mode";
            if !o
                .config
                .iter()
                .any(|c| c.id == *k && c.value != *v && (!fallback || c.values.contains(v)))
            {
                continue;
            }
            let wire_val = if k == "mode" {
                self.provider.wire_mode(v).unwrap_or(v).to_string()
            } else {
                v.clone()
            };
            let value = SessionConfigOptionValue::value_id(wire_val);
            let id = wire_ids.get(k).cloned().unwrap_or_else(|| k.clone());
            let set = SetSessionConfigOptionRequest::new(o.id.clone(), id, value);
            match self.call(set, SHORT) {
                Ok(r) => {
                    let (opts, ids) = configs(self.provider, r.config_options);
                    o.config = opts;
                    wire_ids = ids;
                }
                Err(_) if fallback => {}
                Err(e) => {
                    self.close_session(&o.id);
                    return Err(e);
                }
            }
        }
        if want.full_by_flag {
            pin_full(&mut o.config);
        }
        Ok((o, wire_ids))
    }

    fn opened(
        &self,
        id: String,
        config: Option<Vec<SessionConfigOption>>,
        meta: Option<&Meta>,
    ) -> (Opened, HashMap<String, String>) {
        let config = config.unwrap_or_default();
        let models = models(&config);
        let (config, wire_ids) = configs(self.provider, config);
        let opened = Opened {
            id,
            version: self.version.clone(),
            models,
            config,
            account: account(meta),
            images: self.prompts.image,
            ..Opened::default()
        };
        (opened, wire_ids)
    }

    /// Sets a config option; the answer's options come as a config update.
    pub(super) fn set(
        &self,
        session: &str,
        key: String,
        value: String,
        then: impl FnOnce(Event) + Send + 'static,
    ) -> Result<()> {
        let sid = session.to_string();
        let provider = self.provider;
        let value = SessionConfigOptionValue::value_id(value);
        let req = SetSessionConfigOptionRequest::new(sid.clone(), key, value);
        self.cx
            .send_request(req)
            .on_receiving_result(async move |r| {
                then(match r {
                    Ok(r) => {
                        let (opts, wire_ids) = configs(provider, r.config_options);
                        Event::Config(sid, opts, wire_ids)
                    }
                    Err(e) => Event::Update(sid, Update::Refused(e.to_string())),
                });
                Ok(())
            })
            .map_err(|e| Error::Other(e.to_string()))
    }

    /// The prompt's blocks: what the agent has no block for goes as text, and an image it takes
    /// none of is refused.
    pub(super) fn blocks(&self, prompt: &Prompt) -> Result<Vec<ContentBlock>> {
        let caps = &self.prompts;
        let text = |t: &str| ContentBlock::Text(TextContent::new(t));
        let mut blocks = vec![text(&prompt.text)];
        blocks.retain(|_| !prompt.text.is_empty() || prompt.parts.is_empty());
        for (i, part) in prompt.parts.iter().enumerate() {
            blocks.extend(prompt.label(i).map(|l| text(&l)));
            blocks.push(match part {
                Part::Image { .. } if !caps.image => {
                    return Err(Error::Other("This agent takes no images.".into()));
                }
                Part::Image { mime, data } => {
                    ContentBlock::Image(ImageContent::new(backend::base64(data), mime))
                }
                Part::File {
                    path,
                    text: Some(t),
                } if caps.embedded_context => {
                    let text = TextResourceContents::new(t, uri(path));
                    let text = EmbeddedResourceResource::TextResourceContents(text);
                    ContentBlock::Resource(EmbeddedResource::new(text))
                }
                Part::File { path, text: None } => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    ContentBlock::ResourceLink(ResourceLink::new(name, uri(path)))
                }
                file => text(&file.as_text().unwrap_or_default()),
            });
        }
        Ok(blocks)
    }

    /// Sends a prompt; its end comes as `Event::Ended`, after the turn's updates.
    pub(super) fn prompt(&self, session: &str, prompt: &Prompt, config: TurnConfig) -> Result<()> {
        let id = session.to_string();
        let blocks = self.blocks(prompt)?;
        let ended = self.on_event.clone();
        let usage = self.usage.clone();
        let request = PromptRequest::new(session.to_string(), blocks);
        let request = UntypedMessage::new(AGENT_METHOD_NAMES.session_prompt, request)
            .map_err(|e| Error::Other(e.to_string()))?;
        self.cx
            .send_request(request)
            .on_receiving_result(async move |r| {
                let turn = r.and_then(|r| {
                    let used = Usage::deserialize(&r["usage"]).ok();
                    let r = PromptResponse::deserialize(r)?;
                    Ok(Turn {
                        stop: stop(r.stop_reason),
                        tokens: used.as_ref().map(|u| {
                            let thought = u.thought_tokens.unwrap_or(0);
                            (u.input_tokens, u.output_tokens.saturating_add(thought))
                        }),
                        cache_read: used.as_ref().and_then(|u| u.cached_read_tokens),
                        cache_write: used.as_ref().and_then(|u| u.cached_write_tokens),
                    })
                });
                let turn = turn.map_err(|e| {
                    let text = e.to_string();
                    let cause = if backend::quota_limited(&text) {
                        Some(Cause::UsageLimitExceeded)
                    } else if backend::transient(None, None, &text) {
                        Some(Cause::Transient)
                    } else {
                        None
                    };
                    Failure { text, cause }
                });
                let cancelled = matches!(
                    turn,
                    Ok(Turn {
                        stop: StopReason::Cancelled,
                        ..
                    })
                );
                if let Some(usage) = usage
                    && !cancelled
                    && !usage.lacks.load(Ordering::Relaxed)
                {
                    thread::spawn(move || {
                        let mut turn = turn;
                        let limits = usage.after_turn(LIMITS_WAIT);
                        if let Some(windows) = &limits
                            && let Err(failure) = &mut turn
                        {
                            let model = config.model.as_deref();
                            detached_core::limits::date(failure, windows, model);
                        }
                        ended(Event::TurnDone {
                            id,
                            limits,
                            turn,
                            config,
                        });
                    });
                } else {
                    ended(Event::Ended(id, turn, config));
                }
                Ok(())
            })
            .map_err(|e| Error::Other(e.to_string()))
    }

    /// Ends the session's turn and its foreground command.
    pub(super) fn cancel(&self, session: &str) {
        let _ = self
            .cx
            .send_notification(CancelNotification::new(session.to_string()));
    }

    pub(super) fn kill(&self) {
        self.asked.store(true, Ordering::SeqCst);
        self.eof.store(true, Ordering::SeqCst);
        self.proc.kill();
    }

    /// Ends the session's CLI, which frees its memory; `Event::Closed` follows.
    pub(super) fn close_session(&self, session: &str) {
        let (id, closed) = (session.to_string(), self.on_event.clone());
        let _ = self
            .cx
            .send_request(CloseSessionRequest::new(session.to_string()))
            .on_receiving_result(async move |_| {
                closed(Event::Closed(id));
                Ok(())
            });
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        self.asked.store(true, Ordering::SeqCst);
        if let Some(quit) = self.quit.take() {
            let _ = quit.send(());
        }
    }
}

fn servers(o: &Options) -> Vec<McpServer> {
    let http = |(name, url): &(String, String)| McpServer::Http(McpServerHttp::new(name, url));
    o.server.iter().map(http).collect()
}

struct Pipes {
    outgoing: std_mpsc::Sender<String>,
    incoming: futures::channel::mpsc::Receiver<io::Result<String>>,
    eof: Arc<AtomicBool>,
    line_error: LineError,
}

fn spawn_pipes(proc: &mut Proc) -> Result<Pipes> {
    let (stdin, stdout) = (proc.stdin.take(), proc.stdout.take());
    let (Some(mut stdin), Some(stdout)) = (stdin, stdout) else {
        return Err(Error::Other("The adapter has no pipes".into()));
    };
    let (outgoing, lines) = std_mpsc::channel::<String>();
    thread::spawn(move || {
        for line in lines {
            if stdin.write_all(line.as_bytes()).is_err() || stdin.write_all(b"\n").is_err() {
                return;
            }
        }
    });
    let (mut tx, incoming) = futures::channel::mpsc::channel(512);
    let eof = Arc::new(AtomicBool::new(false));
    let ended = eof.clone();
    let line_error: LineError = Arc::new(Mutex::new(None));
    let failed = line_error.clone();
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            match proc::read_line(&mut reader, &mut buf) {
                Ok(Some(line)) => {
                    if block_on(tx.send(Ok(line))).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    if err.kind() == io::ErrorKind::InvalidData {
                        *failed.lock().unwrap() = Some(err.to_string());
                    }
                    let _ = block_on(tx.send(Err(err)));
                    break;
                }
            }
        }
        // Before `tx` drops: a request the end fails sees it.
        ended.store(true, Ordering::SeqCst);
    });
    Ok(Pipes {
        outgoing,
        incoming,
        eof,
        line_error,
    })
}

fn finish_proc(proc: &Proc, line_error: &LineError) -> Exit {
    let line_error = line_error.lock().unwrap().take();
    if line_error.is_some() {
        proc.kill();
    }
    let status = proc.wait(GRACE).or_else(|| {
        proc.kill();
        proc.wait(GRACE)
    });
    let mut stderr = proc.stderr_after_exit();
    if let Some(error) = line_error {
        if !stderr.is_empty() {
            stderr.push('\n');
        }
        stderr.push_str(&error);
    }
    Exit {
        code: status.and_then(|s| s.code()),
        stderr,
    }
}

/// `said` has the last message of the person in each session.
fn handle_notification(
    provider: &'static Provider,
    n: SessionNotification,
    said: &mut HashMap<String, MessageId>,
    on_update: &EventSink,
) {
    let id = n.session_id.to_string();
    if let SessionUpdate::UserMessageChunk(c) = &n.update
        && let Some(message) = &c.message_id
        && (said.insert(id.clone(), message.clone())).is_some_and(|last| last != *message)
    {
        on_update(Event::Update(id.clone(), Update::Break));
    }
    if let Some((call, call_name)) = tool_name(&n.update) {
        on_update(Event::CallName(id.clone(), call, call_name));
    }
    if let Some((call, data)) = output(&n.update) {
        on_update(Event::Output(id.clone(), call, data));
    }
    if let SessionUpdate::ConfigOptionUpdate(c) = n.update {
        let (opts, wire_ids) = configs(provider, c.config_options);
        on_update(Event::Config(id, opts, wire_ids));
    } else if let Some(u) = update(provider, n.update) {
        on_update(Event::Update(id, u));
    }
}

fn handle_permission(
    r: RequestPermissionRequest,
    responder: Responder<RequestPermissionResponse>,
    cx: &ConnectionTo<Agent>,
    on_ask: &EventSink,
) -> agent_client_protocol::Result<()> {
    let (tx, rx) = oneshot::channel();
    let call_name = r.tool_call.fields.name.clone();
    let tool = tool(r.tool_call.tool_call_id.to_string(), r.tool_call.fields);
    let ask = Ask {
        key: None,
        always: None,
        tool,
        options: r.options.iter().map(|o| o.name.clone()).collect(),
        questions: vec![],
        danger: None,
    };
    let reply = Reply::new(move |a| _ = tx.send(a));
    on_ask(Event::Ask(
        r.session_id.to_string(),
        Box::new(ask),
        call_name,
        reply,
    ));
    let options = r.options;
    cx.spawn(async move {
        let answer = rx.await.unwrap_or(Answer::Cancel);
        let outcome = outcome(&options, answer);
        responder.respond(RequestPermissionResponse::new(outcome))
    })
}

fn handle_elicitation(
    provider: &'static Provider,
    r: CreateElicitationRequest,
    responder: Responder<CreateElicitationResponse>,
    cx: &ConnectionTo<Agent>,
    on_ask: &EventSink,
) -> agent_client_protocol::Result<()> {
    let Some((session_id, ask, spec)) = elicitation::parse(provider, r) else {
        return responder.respond(CreateElicitationResponse::new(ElicitationAction::Decline));
    };
    let (tx, rx) = oneshot::channel();
    let reply = Reply::new(move |a| _ = tx.send(a));
    on_ask(Event::Ask(session_id, Box::new(ask), None, reply));
    cx.spawn(async move {
        let answer = rx.await.unwrap_or(Answer::Cancel);
        responder.respond(elicitation::respond(&spec, answer))
    })
}
