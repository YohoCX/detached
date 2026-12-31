use std::collections::hash_map::Entry;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::backend::{
    self, Answer, Cause, Event, Failure, Kind, Piece, Reply, SteerOutcome, StopReason, Task, Turn,
    Update,
};
use crate::error::{Error, Result};

use super::super::transport::{Input, response};
use super::super::wire::{self, array, text};
use super::{Live, Request, Run};

impl Live {
    pub(super) fn frame(&mut self, frame: &Value) -> Result<()> {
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

    pub(super) fn answered(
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
            Request::Interrupt => {}
            Request::Clean(outcome) => {
                if let Err(why) = result {
                    let note = format!("Codex could not stop its background commands: {why}");
                    self.update(Update::Note(note));
                }
                self.pending
                    .retain(|_, (_, r)| !matches!(r, Request::Tasks));
                (self.tasks_at, self.tasks_dirty) = (None, false);
                self.update(Update::Tasks(vec![]));
                if let Some(outcome) = outcome {
                    self.finish(outcome);
                }
            }
            Request::Set(next, ack) => {
                match &result {
                    Ok(_) => {
                        self.settings = next;
                        let config = self.settings.config(self.kind, &self.models);
                        self.update(Update::Config(config));
                    }
                    Err(e) => self.update(Update::Refused(e.clone())),
                }
                if let Some(ack) = ack {
                    ack(result.map(|_| ()));
                }
            }
            Request::Limits { opening, mut ended } => {
                match result {
                    Ok(value) => {
                        let windows = wire::limits(value);
                        if let Some((Err(failure), config)) = &mut ended {
                            crate::limits::date(failure, &windows, config.model.as_deref());
                        }
                        self.update(Update::Limits {
                            windows,
                            before_turn: opening,
                        })
                    }
                    Err(_) if opening => {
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
                if let Err(why) = result {
                    let note = format!("Could not stop the background command: {why}");
                    self.update(Update::Note(note));
                }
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
                if let Some((_, _, _, id)) = self.asks.remove(&p["requestId"].to_string()) {
                    (self.events)(Event::AskGone(id));
                }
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
                if turn.cancelled {
                    let (tokens, cache_read) = (turn.tokens, turn.cache_read);
                    self.turn.as_mut().expect("a running turn").cancelled = false;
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
                    tool.append_output(text(&p["delta"]));
                    if self.output_beat.push(id.into(), Instant::now()) {
                        let tool = tool.clone();
                        self.update(Update::Tool(Box::new(tool)));
                    }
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
                self.output_beat.finish(id);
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
            let (mut unused, mut unused_cache) = (None, None);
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
        let Some(ask) = wire::ask(id, method, params, tool) else {
            return self.rpc.unknown(id);
        };
        let own = params["threadId"] == self.id;
        let turn = self.turn.as_ref().filter(|t| !t.cancelled);
        let of = |t: &Run| !own || t.id.as_deref().is_none_or(|id| params["turnId"] == id);
        if self.kind != Kind::Chat || !turn.is_some_and(of) || !(own || self.settings.guarded) {
            let result = wire::answer(method, params, Answer::Cancel);
            return self.rpc.write(json!({"id": id, "result": result}));
        }
        if let Entry::Vacant(slot) = self.asks.entry(id.to_string()) {
            slot.insert((
                id.clone(),
                method.into(),
                params.clone(),
                ask.tool.id.clone(),
            ));
            let (send, id) = (self.rpc.send.clone(), id.clone());
            let reply = Reply::new(move |answer| _ = send.send(Input::Answer(id, answer)));
            (self.events)(Event::Ask(Box::new(ask), reply));
        }
        Ok(())
    }

    pub(super) fn answer(&mut self, key: &str, answer: Answer) -> Result<()> {
        if let Some((id, method, params, _)) = self.asks.remove(key) {
            self.rpc
                .write(json!({"id": id, "result": wire::answer(&method, &params, answer)}))?;
        }
        Ok(())
    }
}

pub(in crate::codex) fn apply_usage(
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
