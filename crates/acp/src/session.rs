use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use detached_core::adapters::{CliCommand, HostToolMatch, Provider};
use detached_core::backend::{
    self, Answer, Ask, Config, Events, Exit, Failure, Mode, Opened, OutputBeat, Prompt, Setting,
    StopReason, Tool, Turn, TurnConfig, Update,
};
use detached_core::error::{Error, Result};
use detached_core::host::http as mcp;
use detached_core::proc;

use crate::adapter::{Adapter, Event};
use crate::wire::always_rule;
use crate::{ACP_PLAN_ID, Adapters, Key, SHORT};

/// An adapter and its sessions' streams; the last session to go closes it.
pub(super) struct Live {
    pub(super) adapter: Adapter,
    pub(super) demux: Arc<Mutex<Demux>>,
    entry: Option<(Weak<Adapters>, Key)>,
    /// How long, in milliseconds, a setting may wait for its answer.
    pub(super) set_ms: AtomicU64,
}

impl Drop for Live {
    fn drop(&mut self) {
        let Some((map, key)) = &self.entry else {
            return;
        };
        let Some(map) = map.upgrade() else {
            return;
        };
        let mut map = map.lock().unwrap();
        // A start that holds the slot puts its own adapter there.
        let dead =
            (map.get(key)).is_some_and(|s| s.try_lock().is_ok_and(|w| w.upgrade().is_none()));
        if dead {
            map.remove(key);
        }
    }
}

impl Live {
    pub(super) fn start(
        provider: &'static Provider,
        spec: &proc::Spec,
        deadline: Option<Instant>,
        entry: Option<(Weak<Adapters>, Key)>,
        exit_guard: Option<proc::ExitGuard>,
        temp: Option<proc::AgentTemp>,
        usage_cli: Option<CliCommand>,
    ) -> Result<Self> {
        let demux = Arc::new(Mutex::new(Demux::new(provider)));
        demux.lock().unwrap().flusher = Some(Arc::downgrade(&demux));
        let to = demux.clone();
        let adapter = Adapter::start(
            provider,
            spec,
            deadline,
            exit_guard,
            temp,
            usage_cli,
            move |e| {
                to.lock().unwrap().got(e);
            },
        )?;
        Ok(Self {
            adapter,
            demux,
            entry,
            set_ms: AtomicU64::new(SHORT.as_millis() as u64),
        })
    }

    pub(super) fn deliver(&self, id: &str, event: Event) {
        let mut demux = self.demux.lock().unwrap();
        if demux.sinks.contains_key(id) {
            demux.got(event);
        }
    }

    /// Ends the session `id`, telling its sink why.
    pub(super) fn end(&self, id: &str, text: &str) {
        let mut demux = self.demux.lock().unwrap();
        demux.configs.remove(id);
        demux.calls.remove(id);
        demux.names.remove(id);
        demux.output_beat.finish_where(|(s, _)| s == id);
        self.adapter.cancel(id);
        if let Some(mut sink) = demux.sinks.remove(id) {
            let text = text.into();
            sink(backend::Event::Ended(
                Err(Failure { text, cause: None }),
                TurnConfig::default(),
            ));
            sink(backend::Event::Closed);
        }
        self.adapter.close_session(id);
    }

    /// Runs `f` on the live adapter once `ms` have passed, unless it is gone by then.
    fn later(self: &Arc<Self>, ms: &AtomicU64, f: impl FnOnce(&Arc<Live>) + Send + 'static) {
        let (live, wait) = (
            Arc::downgrade(self),
            Duration::from_millis(ms.load(Ordering::SeqCst)),
        );
        thread::spawn(move || {
            thread::sleep(wait);
            if let Some(live) = live.upgrade() {
                f(&live);
            }
        });
    }

    /// Sends what waited for a setting; the turn that cannot go ends.
    fn go_on(self: &Arc<Self>, id: &str, demux: &mut Demux) {
        if let Err(e) = self.dispatch(id, demux) {
            let failure = Failure {
                text: e.to_string(),
                cause: None,
            };
            let config = TurnConfig::default();
            demux.got(Event::Ended(id.into(), Err(failure), config));
        }
    }

    // Changes ahead of a prompt must settle before its config is captured and it goes out.
    fn dispatch(self: &Arc<Self>, id: &str, demux: &mut Demux) -> Result<()> {
        while let Some(state) = demux.configs.get_mut(id).filter(|s| s.setting.is_none()) {
            match state.queue.pop_front() {
                Some(Request::Set {
                    key,
                    value,
                    category,
                    canonical,
                    ack,
                }) => {
                    let live = Arc::downgrade(self);
                    let session = id.to_string();
                    let setting = Arc::new(ack.is_some());
                    let pending = Arc::downgrade(&setting);
                    let ack = Arc::new(Mutex::new(ack));
                    let asked = ack.clone();
                    let settle: Arc<dyn Fn(Event) + Send + Sync> = Arc::new(move |event: Event| {
                        let Some(live) = live.upgrade() else { return };
                        let mut demux = live.demux.lock().unwrap();
                        let Some(state) = demux
                            .configs
                            .get_mut(&session)
                            .filter(|_| pending.strong_count() != 0)
                        else {
                            return;
                        };
                        state.setting = None;
                        if let Some(ack) = ack.lock().unwrap().take() {
                            let result = match &event {
                                Event::Config(_, options, _)
                                    if options
                                        .iter()
                                        .any(|c| c.id == category && c.value == canonical) =>
                                {
                                    Ok(())
                                }
                                Event::Update(_, Update::Refused(why)) => Err(why.clone()),
                                _ => {
                                    Err(format!("The agent did not set {category} to {canonical}."))
                                }
                            };
                            if matches!(event, Event::Config(..)) {
                                demux.got(event);
                            }
                            ack(result);
                        } else {
                            demux.got(event);
                        }
                        live.go_on(&session, &mut demux);
                    });
                    let then = settle.clone();
                    let sent = self.adapter.set(id, key, value, move |event| then(event));
                    if let Err(e) = sent {
                        match asked.lock().unwrap().take() {
                            Some(ack) => ack(Err(e.to_string())),
                            None => {
                                demux.got(Event::Update(id.into(), Update::Refused(e.to_string())));
                            }
                        }
                    } else {
                        state.setting = Some(setting);
                        let session = id.to_string();
                        self.later(&self.set_ms, move |_| {
                            let why = "The agent did not answer the setting in time.".into();
                            settle(Event::Update(session, Update::Refused(why)));
                        });
                        break;
                    }
                }
                Some(Request::Prompt(p)) => {
                    let config = state.snapshot();
                    state.turns += 1;
                    let model = config.model.clone();
                    self.adapter.prompt(id, &p, config)?;
                    if let Some(model) = model {
                        demux.got(Event::Update(id.into(), Update::ActualModel(model)));
                    }
                }
                None => break,
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct SessionConfig {
    options: Vec<Config>,
    wire_ids: HashMap<String, String>,
    full_by_flag: bool,
    setting: Option<Arc<bool>>,
    queue: VecDeque<Request>,
    /// Prompts sent.
    turns: u64,
}

impl SessionConfig {
    fn snapshot(&self) -> TurnConfig {
        let value = |key| {
            self.options
                .iter()
                .find(|c| c.id == key && !c.value.is_empty())
                .map(|c| c.value.clone())
        };
        TurnConfig {
            model: value("model"),
            effort: value("effort"),
        }
    }
}

enum Request {
    Set {
        key: String,
        value: String,
        category: &'static str,
        canonical: String,
        ack: Option<backend::SettingAck>,
    },
    Prompt(Prompt),
}

/// The adapter's events, each to its session's stream.
pub(super) struct Demux {
    provider: &'static Provider,
    /// By session id, once its open was answered.
    pub(super) sinks: HashMap<String, Events>,
    /// What came for an id before its open was answered: a load's replay.
    pub(super) early: HashMap<String, Vec<backend::Event>>,
    /// Opens the adapter died under, which its exit ends.
    orphans: Vec<Events>,
    /// Each session's host tools server, whose calls are allowed here.
    hosts: HashMap<String, String>,
    /// Each session's tool calls of its turn, by id: Codex asks with the call's id alone, and sends
    /// a command's output in pieces.
    calls: HashMap<String, HashMap<String, Tool>>,
    output_beat: OutputBeat<(String, String)>,
    flusher: Option<Weak<Mutex<Demux>>>,
    flush_scheduled: bool,
    /// Programmatic tool names by session and call id for providers that omit `name` in asks.
    names: HashMap<String, HashMap<String, String>>,
    /// Each session's config options as last reported, which a switch is checked against.
    pub(super) configs: HashMap<String, SessionConfig>,
    /// The adapter's exit, and whether the host asked for it.
    exit: Option<(Exit, bool)>,
}

impl Demux {
    pub(super) fn new(provider: &'static Provider) -> Self {
        Self {
            provider,
            sinks: HashMap::new(),
            early: HashMap::new(),
            orphans: vec![],
            hosts: HashMap::new(),
            calls: HashMap::new(),
            output_beat: OutputBeat::default(),
            flusher: None,
            flush_scheduled: false,
            names: HashMap::new(),
            configs: HashMap::new(),
            exit: None,
        }
    }

    pub(super) fn got(&mut self, e: Event) {
        let (id, e) = match e {
            Event::CallName(id, call, name) => {
                self.names.entry(id).or_default().insert(call, name);
                return;
            }
            Event::Update(id, Update::Tool(t)) => {
                let t = self.got_tool(&id, t);
                (id, backend::Event::Update(Update::Tool(t)))
            }
            Event::Output(id, call, data) => {
                let calls = self.calls.entry(id.clone()).or_default();
                let was = calls.entry(call.clone()).or_default();
                was.append_output(&data);
                if self
                    .output_beat
                    .push((id.clone(), call.clone()), Instant::now())
                {
                    let t = Tool {
                        id: call,
                        output: was.output.clone(),
                        ..Tool::default()
                    };
                    (id, backend::Event::Update(Update::Tool(Box::new(t))))
                } else {
                    self.schedule_flush();
                    return;
                }
            }
            Event::Config(id, mut c, wire_ids) => {
                if let Some(state) = self.configs.get_mut(&id) {
                    if state.full_by_flag {
                        pin_full(&mut c);
                    }
                    state.options = c.clone();
                    state.wire_ids = wire_ids;
                }
                (id, backend::Event::Update(Update::Config(c)))
            }
            Event::Update(id, Update::Config(mut c)) => {
                if let Some(state) = self.configs.get_mut(&id) {
                    if state.full_by_flag {
                        pin_full(&mut c);
                    }
                    state.options = c.clone();
                }
                (id, backend::Event::Update(Update::Config(c)))
            }
            Event::Update(id, Update::Mode(mut mode)) => {
                if let Some(state) = self.configs.get_mut(&id) {
                    if state.full_by_flag {
                        mode = Mode::Full.as_str().into();
                    }
                    if let Some(c) = state.options.iter_mut().find(|c| c.id == "mode") {
                        c.value = mode.clone();
                    }
                }
                (id, backend::Event::Update(Update::Mode(mode)))
            }
            Event::Update(id, u) => (id, backend::Event::Update(u)),
            Event::Ask(id, ask, name, reply) => {
                let Some(e) = self.handle_ask(&id, ask, name, reply) else {
                    return;
                };
                (id, e)
            }
            Event::TurnDone {
                id,
                limits,
                turn,
                config,
            } => {
                self.handle_turn_done(id, limits, turn, config);
                return;
            }
            Event::Ended(id, r, config) => {
                self.flush_session(&id);
                self.calls.remove(&id);
                self.names.remove(&id);
                (id, backend::Event::Ended(r, config))
            }
            Event::Closed(id) => {
                self.early.remove(&id);
                self.hosts.remove(&id);
                self.output_beat.finish_where(|(s, _)| s == &id);
                self.calls.remove(&id);
                self.names.remove(&id);
                self.configs.remove(&id);
                if let Some(mut sink) = self.sinks.remove(&id) {
                    sink(backend::Event::Closed);
                }
                return;
            }
            Event::Exited(x, asked) => {
                self.output_beat.clear();
                self.calls.clear();
                self.names.clear();
                self.configs.clear();
                let sinks = self.sinks.drain().map(|(_, s)| s);
                for mut sink in sinks.chain(self.orphans.drain(..)) {
                    sink(gone(&x, asked));
                }
                self.early.clear();
                self.exit = Some((x, asked));
                return;
            }
        };
        self.emit(id, e);
    }

    fn got_tool(&mut self, id: &str, mut t: Box<Tool>) -> Box<Tool> {
        if t.id == ACP_PLAN_ID {
            let turn = self.configs.get(id).map_or(0, |s| s.turns);
            t.id = format!("{ACP_PLAN_ID}-{turn}");
        }
        let calls = self.calls.entry(id.to_owned()).or_default();
        let call = calls.entry(t.id.clone()).or_default();
        call.title = t.title.clone().or(call.title.take());
        call.kind = t.kind.clone().or(call.kind.take());
        call.input = t.input.clone().or(call.input.take());
        let key = (id.to_owned(), t.id.clone());
        let dirty = match t.status.as_deref() {
            Some("completed" | "failed" | "denied") => self.output_beat.finish(&key),
            _ => self.output_beat.flush(&key, Instant::now()),
        };
        if dirty && t.output.is_none() {
            t.output = call.output.clone();
        }
        t
    }

    fn emit(&mut self, id: String, e: backend::Event) {
        match self.sinks.get_mut(&id) {
            Some(sink) => sink(e),
            None => self.early.entry(id).or_default().push(e),
        }
    }

    fn emit_output(&mut self, id: String, call: String) {
        let Some(output) = self
            .calls
            .get(&id)
            .and_then(|calls| calls.get(&call))
            .and_then(|tool| tool.output.clone())
        else {
            return;
        };
        let t = Tool {
            id: call,
            output: Some(output),
            ..Tool::default()
        };
        self.emit(id, backend::Event::Update(Update::Tool(Box::new(t))));
    }

    pub(super) fn flush_due(&mut self, now: Instant) {
        for (id, call) in self.output_beat.take_due(now) {
            self.emit_output(id, call);
        }
    }

    fn flush_session(&mut self, id: &str) {
        for (sid, call) in self.output_beat.finish_where(|(s, _)| s == id) {
            self.emit_output(sid, call);
        }
    }

    fn schedule_flush(&mut self) {
        if self.flush_scheduled || self.output_beat.next_due().is_none() {
            return;
        }
        let Some(weak) = self.flusher.clone() else {
            return;
        };
        self.flush_scheduled = true;
        thread::spawn(move || {
            loop {
                let wait = {
                    let Some(demux) = weak.upgrade() else { return };
                    let mut demux = demux.lock().unwrap();
                    demux.flush_due(Instant::now());
                    let Some(at) = demux.output_beat.next_due() else {
                        demux.flush_scheduled = false;
                        return;
                    };
                    at.saturating_duration_since(Instant::now())
                };
                if !wait.is_zero() {
                    thread::sleep(wait);
                }
            }
        });
    }

    fn handle_ask(
        &self,
        id: &str,
        mut ask: Box<Ask>,
        name: Option<String>,
        reply: backend::Reply,
    ) -> Option<backend::Event> {
        if !ask.questions.is_empty() {
            return Some(backend::Event::Ask(ask, reply));
        }
        let t = &mut ask.tool;
        if let Some(call) = self.calls.get(id).and_then(|c| c.get(&t.id)) {
            t.title = t.title.take().or(call.title.clone());
            t.kind = t.kind.take().or(call.kind.clone());
            t.input = t.input.take().or(call.input.clone());
        }
        let call_name = name.or_else(|| {
            self.names
                .get(id)
                .and_then(|m| m.get(&ask.tool.id))
                .cloned()
        });
        if self
            .hosts
            .get(id)
            .is_some_and(|h| host(self.provider, &ask, call_name.as_deref(), h))
        {
            reply.send(Answer::Allow);
            return None;
        }
        (ask.key, ask.always) = always_rule(&ask.tool);
        Some(backend::Event::Ask(ask, reply))
    }

    fn handle_turn_done(
        &mut self,
        id: String,
        limits: Option<Vec<backend::Limit>>,
        turn: std::result::Result<Turn, Failure>,
        config: TurnConfig,
    ) {
        if !self.sinks.contains_key(&id) {
            return;
        }
        self.flush_session(&id);
        let (tokens, cache_read, cache_write) = match &turn {
            Ok(t) => (t.tokens, t.cache_read, t.cache_write),
            Err(_) => (None, None, None),
        };
        self.got(Event::Update(
            id.clone(),
            Update::TurnUsage {
                tokens,
                cache_read,
                cache_write,
                cost: None,
            },
        ));
        if let Some(windows) = limits {
            self.got(Event::Update(
                id.clone(),
                Update::Limits {
                    windows,
                    before_turn: false,
                },
            ));
        }
        self.got(Event::Ended(id, turn, config));
    }

    /// Takes in a session whose open was answered, or None for one its adapter died under.
    pub(super) fn open(
        &mut self,
        opened: Option<(Opened, HashMap<String, String>)>,
        host: Option<String>,
        full_by_flag: bool,
        mut sink: Events,
    ) {
        if let Some((x, asked)) = &self.exit {
            return sink(gone(x, *asked));
        }
        let Some((o, wire_ids)) = opened else {
            return self.orphans.push(sink);
        };
        let id = o.id.clone();
        if let Some(h) = host {
            self.hosts.insert(id.clone(), h);
        }
        self.configs.insert(
            id.clone(),
            SessionConfig {
                options: o.config.clone(),
                wire_ids,
                full_by_flag,
                ..Default::default()
            },
        );
        // What was set as it opened is newer than the settings told before.
        let set = !o.config.is_empty();
        sink(backend::Event::Opened(o));
        let told = |e: &backend::Event| {
            use backend::Event::Update as Told;
            !set || !matches!(e, Told(Update::Config(_) | Update::Mode(_)))
        };
        let early = self.early.remove(&id).into_iter().flatten();
        early.filter(told).for_each(&mut sink);
        self.sinks.insert(id, sink);
    }
}

pub(super) fn pin_full(options: &mut [Config]) {
    if let Some(mode) = options.iter_mut().find(|c| c.id == "mode") {
        mode.value = Mode::Full.as_str().into();
    }
}

fn host(provider: &Provider, ask: &Ask, tool_name: Option<&str>, server: &str) -> bool {
    match provider.host_tool {
        HostToolMatch::None => false,
        HostToolMatch::InputServer => ask
            .tool
            .input
            .as_ref()
            .is_some_and(|i| i["server"] == server),
        HostToolMatch::NamePrefix => {
            let prefix = format!("mcp_{server}_");
            tool_name.is_some_and(|n| n.starts_with(&prefix))
                || (tool_name == Some("call_mcp_tool")
                    && ask
                        .tool
                        .input
                        .as_ref()
                        .is_some_and(|i| i["ServerName"] == server))
        }
    }
}

fn gone(x: &Exit, asked: bool) -> backend::Event {
    match asked {
        true => backend::Event::Closed,
        false => backend::Event::Exited(x.clone()),
    }
}

/// A session open on an adapter; dropped, it closes there.
pub(super) struct Open {
    pub(super) live: Arc<Live>,
    pub(super) id: String,
    pub(super) provider: &'static Provider,
    pub(super) full_by_flag: bool,
    /// Its host tools' path, refused once the session goes.
    pub(super) _route: Option<mcp::Route>,
    /// Staged non-native skills for Antigravity, removed once the session closes.
    pub(super) _skills_dir: Option<tempfile::TempDir>,
}

impl backend::Session for Open {
    fn process_tree(&self) -> Option<detached_core::os::ProcessTree> {
        self.live.adapter.proc.process_tree()
    }

    fn prompt(&self, prompt: &Prompt) -> Result<()> {
        self.live.adapter.blocks(prompt)?;
        let mut demux = self.live.demux.lock().unwrap();
        let state = demux
            .configs
            .get_mut(&self.id)
            .ok_or_else(|| Error::Other("The session is closing".into()))?;
        state.queue.push_back(Request::Prompt(prompt.clone()));
        self.live.dispatch(&self.id, &mut demux)
    }

    fn cancel(&self) {
        let mut demux = self.live.demux.lock().unwrap();
        if let Some(state) = demux.configs.get_mut(&self.id)
            && let Some(at) = state
                .queue
                .iter()
                .position(|r| matches!(r, Request::Prompt(_)))
        {
            state.queue.remove(at);
            let turn = Turn {
                stop: StopReason::Cancelled,
                tokens: None,
                cache_read: None,
                cache_write: None,
            };
            demux.got(Event::Ended(
                self.id.clone(),
                Ok(turn),
                TurnConfig::default(),
            ));
            return;
        }
        self.live.adapter.cancel(&self.id);
    }

    /// An adapter that other sessions run on only closes this one.
    fn kill(&self) {
        let mut demux = self.live.demux.lock().unwrap();
        if demux.sinks.keys().all(|id| *id == self.id) {
            self.live.adapter.kill();
        } else {
            self.live.adapter.close_session(&self.id);
            demux.got(Event::Closed(self.id.clone()));
        }
    }

    /// Checked against the options the session last reported; the agent's answer comes as a
    /// config update, or as `Refused` when it keeps what it had.
    fn set_with_ack(&self, setting: Setting, ack: Option<backend::SettingAck>) -> Result<()> {
        let (k, canonical, wire_value) = match setting {
            Setting::Model(v) => ("model", v.clone(), v),
            Setting::Effort(v) => ("effort", v.clone(), v),
            Setting::Mode(v) => {
                let canonical = self.provider.canonical_mode(&v);
                if self.provider.full_flag().is_some() {
                    if self.full_by_flag {
                        if canonical == Mode::Full.as_str() {
                            if let Some(ack) = ack {
                                ack(Ok(()));
                            }
                            return Ok(());
                        }
                        return Err(Error::Other(format!(
                            "{} cannot leave {} after the session started",
                            self.provider.name,
                            Mode::Full.label(),
                        )));
                    }
                    if canonical == Mode::Full.as_str() {
                        return Err(Error::Other(format!(
                            "{} only supports {} when a session starts",
                            self.provider.name,
                            Mode::Full.label(),
                        )));
                    }
                }
                let wire = self
                    .provider
                    .wire_mode(&canonical)
                    .ok_or_else(|| Error::Other(format!("This agent offers no mode {canonical}")))?
                    .to_string();
                ("mode", canonical, wire)
            }
        };
        let mut demux = self.live.demux.lock().unwrap();
        let state = demux
            .configs
            .get_mut(&self.id)
            .ok_or_else(|| Error::Other("The session is closing".into()))?;
        if !state
            .options
            .iter()
            .any(|c| c.id == k && c.values.contains(&canonical))
        {
            return Err(Error::Other(format!(
                "This agent offers no {k} {canonical}"
            )));
        }
        let wire_key = state
            .wire_ids
            .get(k)
            .cloned()
            .unwrap_or_else(|| k.to_string());
        state.queue.push_back(Request::Set {
            key: wire_key,
            value: wire_value,
            category: k,
            canonical,
            ack,
        });
        self.live.dispatch(&self.id, &mut demux)
    }

    fn abandon_setting_ack(&self) {
        let mut demux = self.live.demux.lock().unwrap();
        if let Some(state) = demux.configs.get_mut(&self.id) {
            state
                .queue
                .retain(|request| !matches!(request, Request::Set { ack: Some(_), .. }));
            if state.setting.as_deref() == Some(&true) {
                state.setting = None;
            }
        }
        self.live.go_on(&self.id, &mut demux);
    }

    fn stop_task(&self, _: &str) {}
}

impl Drop for Open {
    fn drop(&mut self) {
        self.live.demux.lock().unwrap().configs.remove(&self.id);
        self.live.adapter.close_session(&self.id);
    }
}
