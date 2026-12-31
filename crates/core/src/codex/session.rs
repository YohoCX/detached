mod frames;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::adapters::CODEX;
use crate::backend::{
    Answer, Config, Event, Events, Failure, Kind, Mode, Opened, OutputBeat, Setting, SettingAck,
    StopReason, Tool, Turn, TurnConfig, Update,
};
use crate::error::{Error, Result};
use crate::host::http::Route;

use super::transport::{Input, LIMITS, SteerReply, TURN_START, Transport, WAIT};
use super::wire::{self, array, policy, prompt, text};

#[cfg(test)]
pub(super) use frames::apply_usage;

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
    pub guarded: bool,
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
        wire::model(models, &self.model).is_none_or(wire::images)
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
                self.mode = super::parse_mode(&m, kind)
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
            let (_, mut sandbox, approval, reviewer) = policy(self.mode, kind, self.guarded);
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
    Limits {
        opening: bool,
        ended: Option<(Outcome, TurnConfig)>,
    },
    Tasks,
    Terminate,
}

struct Run {
    id: Option<String>,
    cancelled: bool,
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
    asks: HashMap<String, (Value, String, Value, String)>,
    tools: HashMap<String, Tool>,
    output_beat: OutputBeat<String>,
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
            output_beat: OutputBeat::default(),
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
            self.request(
                "account/rateLimits/read",
                json!({}),
                Request::Limits {
                    opening: true,
                    ended: None,
                },
            )?;
        }
        loop {
            self.tick(Instant::now())?;
            self.dispatch()?;
            let next = self
                .pending
                .values()
                .map(|(at, _)| *at)
                .chain(self.tasks_at)
                .chain(self.output_beat.next_due())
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
                Ok(Input::Error(why)) => return Err(Error::Other(why)),
                Ok(Input::Frame(frame)) => self.frame(&frame)?,
                Ok(Input::Cancel) => self.cancel()?,
                Ok(Input::Steer(p, ack)) if self.turn.is_some() => self.steer(prompt(&p), ack)?,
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
        for id in self.output_beat.take_due(now) {
            if let Some(tool) = self.tools.get(&id).cloned() {
                self.update(Update::Tool(Box::new(tool)));
            }
        }
        let expired: Vec<_> = self
            .pending
            .iter()
            .filter_map(|(id, (at, _))| (*at <= now).then_some(*id))
            .collect();
        for id in expired {
            if let Some((
                _,
                Request::Limits {
                    opening: false,
                    ended: Some((outcome, config)),
                },
            )) = self.pending.get(&id)
            {
                (self.events)(Event::Ended(outcome.clone(), config.clone()));
                self.pending.insert(
                    id,
                    (
                        now + WAIT,
                        Request::Limits {
                            opening: false,
                            ended: None,
                        },
                    ),
                );
                continue;
            }
            if let Some((_, request)) = self.pending.remove(&id)
                && !matches!(request, Request::Set(_, Some(_)) | Request::Steer(..))
            {
                self.answered(request, Err("Codex did not answer in time.".into()))?;
            }
        }
        if self.tasks_at.is_some_and(|at| at <= now) {
            self.list_tasks()?;
        }
        Ok(())
    }

    fn dispatch(&mut self) -> Result<()> {
        // Opening limits precede inference; post-turn limits block only until the turn ends.
        while !self.pending.values().any(|(_, r)| {
            matches!(
                r,
                Request::Set(..)
                    | Request::Clean(_)
                    | Request::Limits { opening: true, .. }
                    | Request::Limits { ended: Some(_), .. }
            )
        }) && let Some(input) = self.waiting.front()
        {
            if self.turn.is_some() && matches!(input, Input::Prompt(..)) {
                break;
            }
            match self.waiting.pop_front() {
                Some(Input::Prompt(input, need)) => self.prompt(prompt(&input), need)?,
                Some(Input::Steer(input, ack)) => self.steer(prompt(&input), ack)?,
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
            cancelled: false,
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
        if turn.cancelled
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
        turn.cancelled = true;
        turn.steers.clear();
        let asks: Vec<_> = self.asks.keys().cloned().collect();
        for id in asks {
            self.answer(&id, Answer::Cancel)?;
        }
        self.interrupt()
    }

    fn interrupt(&mut self) -> Result<()> {
        if let Some(turn) = &mut self.turn
            && turn.cancelled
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

    fn finish(&mut self, outcome: Outcome) {
        if let Some(mut turn) = self.turn.take() {
            turn.steers.clear();
            self.asks.clear();
            for id in self.output_beat.finish_where(|_| true) {
                if let Some(tool) = self.tools.get(&id).cloned() {
                    self.update(Update::Tool(Box::new(tool)));
                }
            }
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
                let ended = Request::Limits {
                    opening: false,
                    ended: Some((outcome, turn.config)),
                };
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
