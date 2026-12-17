use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::adapters::CODEX;
use crate::backend::{
    self, Answer, Cause, Config, Event, Events, Failure, Kind, Mode, Opened, Piece, Reply, Setting,
    SettingAck, SteerOutcome, StopReason, Task, Tool, Turn, TurnConfig, Update,
};
use crate::error::{Error, Result};
use crate::host::http::Route;

use super::transport::{Input, LIMITS, SteerReply, TURN_START, Transport, WAIT, response};
use super::wire::{self, array, policy, text};

pub(super) fn wait(method: &str) -> Duration {
    match method {
        "turn/start" => TURN_START,
        _ => WAIT,
    }
}

type Outcome = std::result::Result<Turn, Failure>;

#[derive(Clone)]
pub(super) struct Settings {
    pub mode: Mode,
    pub model: String,
    pub effort: Option<String>,
}

impl Settings {
    pub fn config(&self, kind: Kind, models: &[Value]) -> Vec<Config> {
        let model = wire::model(models, &self.model);
        vec![
            Config {
                id: "mode".into(),
                value: self.mode.as_str().into(),
                values: CODEX
                    .modes
                    .iter()
                    .filter(|m| kind == Kind::Chat || m.mode == Mode::Ask)
                    .map(|m| m.mode.as_str().into())
                    .collect(),
            },
            Config {
                id: "model".into(),
                value: model
                    .and_then(|m| m["id"].as_str())
                    .unwrap_or(&self.model)
                    .into(),
                values: models
                    .iter()
                    .filter_map(|m| m["id"].as_str().map(String::from))
                    .collect(),
            },
            Config {
                id: "effort".into(),
                value: self.effort.clone().unwrap_or_default(),
                values: model.map_or_else(Vec::new, wire::efforts),
            },
        ]
    }

    pub fn images(&self, models: &[Value]) -> bool {
        wire::model(models, &self.model).is_none_or(|m| {
            m["inputModalities"]
                .as_array()
                .is_none_or(|m| m.iter().any(|v| v == "image"))
        })
    }

    fn turn_config(&self) -> TurnConfig {
        TurnConfig {
            model: Some(self.model.clone()).filter(|s| !s.is_empty()),
            effort: self.effort.clone(),
        }
    }

    fn change(&mut self, setting: Setting, kind: Kind, models: &[Value]) -> Result<()> {
        match setting {
            Setting::Mode(m) => {
                self.mode = Mode::parse(&m)
                    .filter(|m| *m != Mode::Plan && (kind == Kind::Chat || *m == Mode::Ask))
                    .ok_or_else(|| Error::Other(format!("This session offers no mode {m}.")))?;
            }
            Setting::Model(m) => {
                let model = wire::model(models, &m)
                    .ok_or_else(|| Error::Other(format!("Codex offers no model {m}.")))?;
                self.model = text(&model["model"]).into();
                let offered = wire::efforts(model);
                if self.effort.as_ref().is_none_or(|e| !offered.contains(e)) {
                    self.effort = model["defaultReasoningEffort"].as_str().map(String::from);
                }
            }
            Setting::Effort(e) => {
                if wire::model(models, &self.model).is_some_and(|m| !wire::efforts(m).contains(&e))
                {
                    return Err(Error::Other(format!(
                        "Codex offers no effort {e} for this model."
                    )));
                }
                self.effort = Some(e);
            }
        }
        Ok(())
    }

    fn params(&self, kind: Kind, id: &str, extra_dirs: &[String]) -> Value {
        let mut p = json!({"threadId": id, "effort": self.effort});
        if !self.model.is_empty() {
            p["model"] = json!(self.model);
        }
        if kind != Kind::Untrusted {
            let (_, mut sandbox, approval, reviewer) = policy(self.mode, kind);
            if sandbox["type"] == "workspaceWrite" && !extra_dirs.is_empty() {
                sandbox["writableRoots"] = json!(extra_dirs);
            }
            p["sandboxPolicy"] = sandbox;
            p["approvalPolicy"] = json!(approval);
            p["approvalsReviewer"] = json!(reviewer);
        }
        p
    }
}

enum Request {
    Start,
    Steer(String, SteerReply),
    Interrupt,
    Clean(Option<Outcome>),
    Set(Settings, Option<SettingAck>),
    Limits(Option<(Outcome, TurnConfig)>),
    Tasks,
    Terminate,
}

struct Run {
    id: Option<String>,
    cancel_by: Option<Instant>,
    interrupt_sent: bool,
    steers: VecDeque<(Value, SteerReply)>,
    config: TurnConfig,
    tokens: Option<(u64, u64)>,
    cache_read: Option<u64>,
}

pub(super) struct Live {
    rpc: Transport,
    id: String,
    kind: Kind,
    extra_dirs: Vec<String>,
    settings: Settings,
    models: Vec<Value>,
    events: Events,
    pending: HashMap<u64, (Instant, Request)>,
    waiting: VecDeque<Input>,
    turn: Option<Run>,
    asks: HashMap<String, (Value, String, Value)>,
    tools: HashMap<String, Tool>,
    streamed: HashSet<String>,
    usage: Option<(u64, u64, u64)>,
    tasks_at: Option<Instant>,
    tasks_dirty: bool,
    can_list_tasks: bool,
    can_read_limits: bool,
}

impl Live {
    pub fn new(
        rpc: Transport,
        id: String,
        kind: Kind,
        settings: Settings,
        models: Vec<Value>,
        extra_dirs: Vec<String>,
        events: Events,
    ) -> Self {
        Self {
            rpc,
            id,
            kind,
            extra_dirs,
            settings,
            models,
            events,
            pending: HashMap::new(),
            waiting: VecDeque::new(),
            turn: None,
            asks: HashMap::new(),
            tools: HashMap::new(),
            streamed: HashSet::new(),
            usage: None,
            tasks_at: None,
            tasks_dirty: false,
            can_list_tasks: true,
            can_read_limits: true,
        }
    }

    pub fn started(
        &mut self,
        opened: Opened,
        replay: Vec<Update>,
        route: Option<Route>,
        probe: bool,
    ) {
        (self.events)(Event::Opened(opened));
        for update in replay {
            self.update(update);
        }
        let result = self.run(probe);
        self.waiting.clear();
        if let Some(turn) = &mut self.turn {
            turn.steers.clear();
        }
        self.pending
            .retain(|_, (_, r)| !matches!(r, Request::Steer(..)));
        drop(route);
        let mut exit = self.rpc.shutdown();
        match result {
            Ok(true) => (self.events)(Event::Closed),
            Ok(false) => (self.events)(Event::Exited(exit)),
            Err(error) => {
                if !exit.stderr.is_empty() {
                    exit.stderr.push('\n');
                }
                exit.stderr.push_str(&error.to_string());
                (self.events)(Event::Exited(exit));
            }
        }
    }

    fn run(&mut self, probe: bool) -> Result<bool> {
        self.can_read_limits = !probe;
        if self.can_read_limits {
            self.request("account/rateLimits/read", json!({}), Request::Limits(None))?;
        }
        loop {
            self.tick(Instant::now())?;
            self.dispatch()?;
            let next = self
                .pending
                .values()
                .map(|(at, _)| *at)
                .chain(self.turn.as_ref().and_then(|t| t.cancel_by))
                .chain(self.tasks_at)
                .min();
            let next = match next {
                Some(at) => self
                    .rpc
                    .recv
                    .recv_timeout(at.saturating_duration_since(Instant::now())),
                None => self
                    .rpc
                    .recv
                    .recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            match next {
                Ok(Input::Close) => return Ok(true),
                Ok(Input::Eof) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(false),
                Ok(Input::Frame(frame)) => self.frame(&frame)?,
                Ok(Input::Cancel) => self.cancel()?,
                Ok(Input::Steer(input, ack)) if self.turn.is_some() => self.steer(input, ack)?,
                Ok(Input::Steer(input, ack)) => {
                    if self
                        .waiting
                        .iter()
                        .any(|input| matches!(input, Input::Prompt(..)))
                    {
                        self.waiting.push_back(Input::Steer(input, ack));
                    }
                }
                Ok(Input::StopTask(id)) => {
                    self.request(
                        "thread/backgroundTerminals/terminate",
                        json!({"threadId": self.id, "processId": id}),
                        Request::Terminate,
                    )?;
                }
                Ok(Input::Answer(id, answer)) => self.answer(&id.to_string(), answer)?,
                Ok(input) => self.waiting.push_back(input),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn request(&mut self, method: &str, params: Value, request: Request) -> Result<()> {
        let id = self.rpc.request(method, params)?;
        self.pending
            .insert(id, (Instant::now() + wait(method), request));
        Ok(())
    }

    fn tick(&mut self, now: Instant) -> Result<()> {
        let expired: Vec<_> = self
            .pending
            .iter()
            .filter_map(|(id, (at, _))| (*at <= now).then_some(*id))
            .collect();
        for id in expired {
            if let Some((_, Request::Limits(Some((outcome, config))))) = self.pending.get(&id) {
                (self.events)(Event::Ended(outcome.clone(), config.clone()));
                self.pending.insert(id, (now + WAIT, Request::Limits(None)));
                continue;
            }
            if let Some((_, request)) = self.pending.remove(&id)
                && !matches!(request, Request::Set(_, Some(_)) | Request::Steer(..))
            {
                self.answered(request, Err("Codex did not answer in time.".into()))?;
            }
        }
        if self
            .turn
            .as_ref()
            .and_then(|t| t.cancel_by)
            .is_some_and(|at| at <= now)
        {
            return Err(Error::Other("Codex did not stop the turn in time.".into()));
        }
        if self.tasks_at.is_some_and(|at| at <= now) {
            self.list_tasks()?;
        }
        Ok(())
    }

    fn dispatch(&mut self) -> Result<()> {
        // The opening quota sample must precede inference.
        while !self
            .pending
            .values()
            .any(|(_, r)| matches!(r, Request::Set(..) | Request::Clean(_) | Request::Limits(_)))
            && let Some(input) = self.waiting.front()
        {
            if self.turn.is_some() && matches!(input, Input::Prompt(..)) {
                break;
            }
            match self.waiting.pop_front() {
                Some(Input::Prompt(input, need)) => self.prompt(input, need)?,
                Some(Input::Steer(input, ack)) => self.steer(input, ack)?,
                Some(Input::Set(setting, ack)) => {
                    let mut next = self.settings.clone();
                    match next.change(setting, self.kind, &self.models) {
                        Ok(()) => {
                            self.request(
                                "thread/settings/update",
                                next.params(self.kind, &self.id, &self.extra_dirs),
                                Request::Set(next, ack),
                            )?;
                        }
                        Err(e) => self.answered(Request::Set(next, ack), Err(e.to_string()))?,
                    }
                }
                _ => unreachable!(),
            }
        }
        Ok(())
    }

    fn prompt(&mut self, input: Value, need: Option<Mode>) -> Result<()> {
        let config = self.settings.turn_config();
        let blocked = if need.is_some_and(|m| m != self.settings.mode) {
            Some("Codex did not switch to the mode this turn requires.")
        } else if !self.settings.images(&self.models)
            && array(&input).iter().any(|v| v["type"] == "image")
        {
            Some("This Codex model does not take images.")
        } else {
            None
        };
        if let Some(text) = blocked {
            (self.events)(Event::Ended(
                Err(Failure {
                    text: text.into(),
                    cause: None,
                }),
                config,
            ));
            return Ok(());
        }
        let mut p = self.settings.params(self.kind, &self.id, &self.extra_dirs);
        p["input"] = input;
        self.request("turn/start", p, Request::Start)?;
        self.turn = Some(Run {
            id: None,
            cancel_by: None,
            interrupt_sent: false,
            steers: VecDeque::new(),
            config,
            tokens: None,
            cache_read: None,
        });
        Ok(())
    }

    fn steer(&mut self, input: Value, mut reply: SteerReply) -> Result<()> {
        let Some(turn) = &mut self.turn else {
            return Ok(());
        };
        if turn.cancel_by.is_some()
            || turn.interrupt_sent
            || self
                .pending
                .values()
                .any(|(_, r)| matches!(r, Request::Clean(_)))
            || (!self.settings.images(&self.models)
                && array(&input).iter().any(|v| v["type"] == "image"))
        {
            return Ok(());
        }
        let Some(id) = turn.id.clone() else {
            turn.steers.push_back((input, reply));
            return Ok(());
        };
        let params = json!({"threadId": self.id, "expectedTurnId": id, "input": input});
        let request = self.rpc.request("turn/steer", params)?;
        reply.sent();
        self.pending
            .insert(request, (Instant::now() + WAIT, Request::Steer(id, reply)));
        Ok(())
    }

    fn cancel(&mut self) -> Result<()> {
        let waiting = self
            .waiting
            .iter()
            .position(|i| matches!(i, Input::Prompt(..)));
        if let Some(i) = waiting {
            self.waiting.remove(i);
            (self.events)(Event::Ended(
                Ok(Turn {
                    stop: StopReason::Cancelled,
                    tokens: None,
                    cache_read: None,
                    cache_write: None,
                }),
                self.settings.turn_config(),
            ));
        }
        if self
            .pending
            .values()
            .any(|(_, r)| matches!(r, Request::Clean(_)))
        {
            return Ok(());
        }
        let Some(turn) = &mut self.turn else {
            return self.clean(None);
        };
        turn.cancel_by.get_or_insert_with(|| Instant::now() + WAIT);
        turn.steers.clear();
        let asks: Vec<_> = self.asks.keys().cloned().collect();
        for id in asks {
            self.answer(&id, Answer::Cancel)?;
        }
        self.interrupt()
    }

    fn interrupt(&mut self) -> Result<()> {
        if let Some(turn) = &mut self.turn
            && turn.cancel_by.is_some()
            && !turn.interrupt_sent
            && let Some(id) = &turn.id
        {
            turn.interrupt_sent = true;
            let params = json!({"threadId": self.id, "turnId": id});
            self.request("turn/interrupt", params, Request::Interrupt)?;
        }
        Ok(())
    }

    fn clean(&mut self, outcome: Option<Outcome>) -> Result<()> {
        if self
            .pending
            .values()
            .any(|(_, r)| matches!(r, Request::Clean(_)))
        {
            return Ok(());
        }
        self.request(
            "thread/backgroundTerminals/clean",
            json!({"threadId": self.id}),
            Request::Clean(outcome),
        )
    }

    fn list_tasks(&mut self) -> Result<()> {
        self.tasks_at = None;
        if !self.can_list_tasks {
            return Ok(());
        }
        if self
            .pending
            .values()
            .any(|(_, r)| matches!(r, Request::Tasks))
        {
            self.tasks_dirty = true;
            return Ok(());
        }
        self.request(
            "thread/backgroundTerminals/list",
            json!({"threadId": self.id}),
            Request::Tasks,
        )
    }

    fn frame(&mut self, frame: &Value) -> Result<()> {
        let p = &frame["params"];
        if let Some(method) = frame["method"].as_str() {
            if let Some(id) = frame.get("id") {
                return self.ask(id, method, p);
            }
            if p["threadId"].as_str().is_some_and(|id| id != self.id) {
                return Ok(());
            }
            if let Some(turn) = self.turn.as_ref().and_then(|t| t.id.as_deref())
                && p["turnId"].as_str().is_some_and(|id| id != turn)
            {
                return Ok(());
            }
            self.notification(method, p)?;
        } else if let Some((_, request)) =
            frame["id"].as_u64().and_then(|id| self.pending.remove(&id))
        {
            if let Request::Steer(id, reply) = request {
                let outcome = if frame["result"]["turnId"] == id {
                    SteerOutcome::Accepted
                } else if frame["error"]["code"].is_i64() {
                    SteerOutcome::Rejected
                } else {
                    SteerOutcome::Unknown
                };
                reply.resolve(outcome);
            } else {
                self.answered(request, response(frame))?;
            }
        }
        Ok(())
    }

    fn answered(
        &mut self,
        request: Request,
        result: std::result::Result<&Value, String>,
    ) -> Result<()> {
        match request {
            Request::Start => match result {
                Ok(v) if v["turn"]["id"].is_string() => self.turn_id(&v["turn"])?,
                Ok(_) => return Err(Error::Other("Codex returned no turn id.".into())),
                Err(text) if text == "Codex did not answer in time." => {
                    return Err(Error::Other(text));
                }
                Err(text) => {
                    let cause = backend::transient(None, None, &text).then_some(Cause::Transient);
                    self.finish(Err(Failure { text, cause }))
                }
            },
            Request::Steer(..) => unreachable!("Steer replies use their response frame."),
            Request::Interrupt => {
                // The turn can complete before its interrupt reaches Codex.
            }
            Request::Clean(outcome) => {
                if let Err(why) = result {
                    let note = format!("Codex could not stop its background commands: {why}");
                    self.update(Update::Note(note));
                }
                self.pending
                    .retain(|_, (_, r)| !matches!(r, Request::Tasks));
                self.tasks_at = None;
                self.tasks_dirty = false;
                self.update(Update::Tasks(vec![]));
                if let Some(outcome) = outcome {
                    self.finish(outcome);
                }
            }
            Request::Set(next, ack) => {
                match &result {
                    Ok(_) => {
                        self.settings = next;
                        self.update(Update::Config(
                            self.settings.config(self.kind, &self.models),
                        ));
                    }
                    Err(e) => self.update(Update::Refused(e.clone())),
                }
                if let Some(ack) = ack {
                    ack(result.map(|_| ()));
                }
            }
            Request::Limits(mut ended) => {
                match result {
                    Ok(value) => {
                        let windows = wire::limits(value);
                        if let Some((Err(f), _)) = &mut ended
                            && f.cause == Some(Cause::UsageLimitExceeded)
                            && let Some(resets) =
                                crate::limits::reset(&windows, crate::os::now_ms())
                        {
                            f.cause = Some(Cause::RateLimited { resets });
                        }
                        self.update(Update::Limits {
                            windows,
                            before_turn: ended.is_none(),
                        })
                    }
                    Err(_) if ended.is_none() => {
                        self.can_read_limits = false;
                        self.update(Update::Lacks(Piece::Limits));
                    }
                    Err(_) => {}
                }
                if let Some((outcome, config)) = ended {
                    (self.events)(Event::Ended(outcome, config));
                }
            }
            Request::Tasks => match result {
                Ok(value) => {
                    let tasks: Vec<_> = array(&value["data"])
                        .iter()
                        .filter_map(|v| {
                            Some(Task {
                                id: v["processId"].as_str()?.into(),
                                description: text(&v["command"]).into(),
                            })
                        })
                        .collect();
                    if !tasks.is_empty() {
                        self.tasks_at = Some(Instant::now() + Duration::from_secs(2));
                    }
                    self.update(Update::Tasks(tasks));
                    if std::mem::take(&mut self.tasks_dirty) {
                        self.list_tasks()?;
                    }
                }
                Err(_) => {
                    self.can_list_tasks = false;
                    self.update(Update::Lacks(Piece::StopTask));
                }
            },
            Request::Terminate => {
                self.list_tasks()?;
            }
        }
        Ok(())
    }

    fn turn_id(&mut self, v: &Value) -> Result<()> {
        if let Some((turn, id)) = self.turn.as_mut().zip(v["id"].as_str()) {
            turn.id.get_or_insert_with(|| id.into());
            let steers = std::mem::take(&mut turn.steers);
            self.interrupt()?;
            for (input, reply) in steers {
                self.steer(input, reply)?;
            }
        }
        Ok(())
    }

    fn notification(&mut self, method: &str, p: &Value) -> Result<()> {
        match method {
            "serverRequest/resolved" => {
                self.asks.remove(&p["requestId"].to_string());
            }
            "account/rateLimits/updated" => self.update(Update::Limits {
                windows: wire::limits(p),
                before_turn: false,
            }),
            _ if self.turn.is_none() => {}
            "turn/started" => self.turn_id(&p["turn"])?,
            "turn/completed" => {
                let turn = self.turn.as_ref().expect("a running turn");
                if turn.id.as_deref().is_some_and(|id| p["turn"]["id"] != id) {
                    return Ok(());
                }
                self.pending
                    .retain(|_, (_, r)| !matches!(r, Request::Start | Request::Interrupt));
                let outcome = wire::turn(&p["turn"], turn.tokens, turn.cache_read);
                if turn.cancel_by.is_some() {
                    let (tokens, cache_read) = (turn.tokens, turn.cache_read);
                    self.turn.as_mut().expect("a running turn").cancel_by = None;
                    self.clean(Some(Ok(Turn {
                        stop: StopReason::Cancelled,
                        tokens,
                        cache_read,
                        cache_write: None,
                    })))?;
                } else {
                    self.finish(outcome);
                    self.list_tasks()?;
                }
            }
            "item/started" | "item/completed" => {
                self.item(&p["item"], method == "item/completed")?
            }
            "item/agentMessage/delta"
            | "item/plan/delta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta" => {
                self.streamed.insert(text(&p["itemId"]).into());
                let delta = text(&p["delta"]).to_string();
                self.update(if method.starts_with("item/reasoning/") {
                    Update::Thought(delta)
                } else {
                    Update::Text(delta)
                });
            }
            "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
                let id = text(&p["itemId"]);
                if let Some(tool) = self.tools.get_mut(id) {
                    let mut output = tool.output_text();
                    output.push_str(text(&p["delta"]));
                    tool.output = Some(Value::String(output));
                    let update = Update::Tool(Box::new(tool.clone()));
                    self.update(update);
                }
            }
            "thread/tokenUsage/updated" => self.usage(&p["tokenUsage"]),
            "model/rerouted" => {
                if let Some(model) = p["toModel"].as_str()
                    && let Some(turn) = &mut self.turn
                {
                    turn.config.model = Some(model.into());
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn item(&mut self, item: &Value, done: bool) -> Result<()> {
        let id = text(&item["id"]);
        if let Some(mut tool) = wire::tool(item) {
            if done {
                if let Some(mut earlier) = self.tools.remove(id) {
                    earlier.update(tool);
                    tool = earlier;
                }
            } else {
                self.tools.insert(id.into(), tool.clone());
            }
            self.update(Update::Tool(Box::new(tool)));
            if item["type"] == "commandExecution" && (done || item["processId"].is_string()) {
                self.list_tasks()?;
            }
        } else if done {
            let was_streamed = self.streamed.remove(id);
            let update = match item["type"].as_str() {
                Some("agentMessage" | "plan") => Some(Update::Text(text(&item["text"]).into())),
                Some("reasoning") => Some(Update::Thought(wire::thought(item))),
                _ => None,
            };
            if let Some(update) = update {
                if !was_streamed {
                    self.update(update);
                }
                self.update(Update::Break);
            }
        }
        Ok(())
    }

    fn usage(&mut self, v: &Value) {
        if let Some(turn) = self.turn.as_mut() {
            apply_usage(&mut self.usage, &mut turn.tokens, &mut turn.cache_read, v);
        } else {
            let mut unused = None;
            let mut unused_cache = None;
            apply_usage(&mut self.usage, &mut unused, &mut unused_cache, v);
        }
        let last = &v["last"];
        if let Some((used, size)) = last["totalTokens"]
            .as_u64()
            .zip(v["modelContextWindow"].as_u64())
        {
            self.update(Update::Usage {
                used,
                size,
                cost: None,
                parts: vec![],
            });
        }
    }

    fn ask(&mut self, id: &Value, method: &str, params: &Value) -> Result<()> {
        let tool = self.tools.get(text(&params["itemId"]));
        let Some(ask) = wire::ask(method, params, tool) else {
            return self.rpc.unknown(id);
        };
        let active = self.turn.as_ref().is_some_and(|t| {
            t.cancel_by.is_none() && t.id.as_deref().is_none_or(|id| params["turnId"] == id)
        });
        if self.kind != Kind::Chat || params["threadId"] != self.id || !active {
            let result = wire::answer(method, params, Answer::Cancel);
            return self.rpc.write(json!({"id": id, "result": result}));
        }
        let key = id.to_string();
        if let Entry::Vacant(slot) = self.asks.entry(key) {
            slot.insert((id.clone(), method.into(), params.clone()));
            let send = self.rpc.send.clone();
            let id = id.clone();
            let reply = Reply::new(move |answer| _ = send.send(Input::Answer(id, answer)));
            (self.events)(Event::Ask(Box::new(ask), reply));
        }
        Ok(())
    }

    fn answer(&mut self, key: &str, answer: Answer) -> Result<()> {
        if let Some((id, method, params)) = self.asks.remove(key) {
            let result = wire::answer(&method, &params, answer);
            self.rpc.write(json!({"id": id, "result": result}))?;
        }
        Ok(())
    }

    fn finish(&mut self, outcome: Outcome) {
        if let Some(mut turn) = self.turn.take() {
            turn.steers.clear();
            self.asks.clear();
            self.tools.clear();
            self.streamed.clear();
            self.update(Update::TurnUsage {
                tokens: turn.tokens,
                cache_read: turn.cache_read,
                cache_write: None,
                cost: None,
            });
            if self.can_read_limits
                && let Ok(id) = self.rpc.request("account/rateLimits/read", json!({}))
            {
                let ended = Request::Limits(Some((outcome, turn.config)));
                self.pending.insert(id, (Instant::now() + LIMITS, ended));
                return;
            }
            (self.events)(Event::Ended(outcome, turn.config));
        }
    }

    fn update(&mut self, update: Update) {
        (self.events)(Event::Update(update));
    }
}

pub(super) fn apply_usage(
    prev: &mut Option<(u64, u64, u64)>,
    turn_tokens: &mut Option<(u64, u64)>,
    turn_cache_read: &mut Option<u64>,
    v: &Value,
) {
    let cached = |v: &Value| {
        v["cachedInputTokens"]
            .as_u64()
            .or_else(|| v["cached_input_tokens"].as_u64())
    };
    let tokens = |v: &Value| v["inputTokens"].as_u64().zip(v["outputTokens"].as_u64());
    let Some((ti, to)) = tokens(&v["total"]) else {
        return;
    };
    let total_cached = cached(&v["total"]);
    let tc = total_cached.unwrap_or(0);
    let delta = prev
        .replace((ti, to, tc))
        .and_then(|(pi, po, pc)| {
            Some((
                ti.checked_sub(pi)?,
                to.checked_sub(po)?,
                total_cached.and_then(|c| c.checked_sub(pc)),
            ))
        })
        .or_else(|| tokens(&v["last"]).map(|(i, o)| (i, o, cached(&v["last"]))));
    if let Some((input, output, cache_delta)) = delta {
        // Codex's inputTokens includes cachedInputTokens; split so they do not double-count.
        let uncached = input.saturating_sub(cache_delta.unwrap_or(0));
        let (i, o) = turn_tokens.unwrap_or_default();
        *turn_tokens = Some((i + uncached, o + output));
        if let Some(c) = cache_delta {
            *turn_cache_read = Some(turn_cache_read.unwrap_or(0) + c);
        }
    }
}
