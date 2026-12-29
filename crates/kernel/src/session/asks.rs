use std::collections::{BTreeMap, HashSet};

use detached_core::asks::{Danger, Rules};
use detached_core::backend::{self, Ask, Config, Mode, Model, Reply, Setting, Tool};
use detached_core::error::{Error, Result};
use detached_core::host::Act;
use detached_core::logger::Level;
use detached_core::said::Rule;
use gpui::Context;

use super::access::Worker;
use super::{AUTO, Answer, Item, Session, State, Submission, guard, plan};
use crate::settings::Settings;
use crate::waiting;

impl Session {
    /// Answers the permission request `id`; `Always` also allows its key from now on,
    /// without the agent hearing more than an allow.
    pub fn answer(&mut self, id: &str, answer: Answer, cx: &mut Context<Self>) -> Result<()> {
        self.answer_with(id, answer, None, false, None, cx)
    }

    /// Refuses the ask `id` of a worker, whom nobody writes to, and says `why`.
    pub(crate) fn refuse(&mut self, id: &str, why: &str, cx: &mut Context<Self>) -> Result<()> {
        self.answer_with(id, Answer::Rejected, Some(why.into()), false, None, cx)?;
        if self.backend.caps_for(self.spec.provider).hears_why {
            self.note(format!("Refused by you: {why}"));
        } else {
            self.steer(Submission::from(backend::Prompt::from(why)), cx);
        }
        Ok(())
    }

    /// A lead's answer to its worker's permission ask; never grants `Always`.
    pub(super) fn answer_by_lead(
        &mut self,
        id: &str,
        allow: bool,
        reason: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let reason = (!allow)
            .then_some(reason)
            .flatten()
            .map(|why| why.trim().to_owned())
            .filter(|why| !why.is_empty());
        let (answer, why) = match (allow, reason.as_deref()) {
            (true, _) => (Answer::Once, None),
            (false, None) => (Answer::Rejected, Some("Refused by the main chat.".into())),
            (false, Some(why)) => (
                Answer::Rejected,
                Some(format!("Refused by the main chat: {why}.")),
            ),
        };
        self.answer_with(id, answer, why, true, reason, cx)
    }

    fn answer_with(
        &mut self,
        id: &str,
        answer: Answer,
        why: Option<String>,
        by_lead: bool,
        reason: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if matches!(answer, Answer::Waiting | Answer::Auto) {
            return Err(Error::Other("An ask cannot be answered that way.".into()));
        }
        if !self.replies.contains_key(id) {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        }
        let Some(Item::Ask {
            answer: a,
            questions,
            danger,
            by_lead: lead,
            reason: kept_reason,
            ..
        }) = ask_mut(&mut self.items, id)
        else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        if !questions.is_empty() && matches!(answer, Answer::Once | Answer::Always) {
            return Err(Error::Other(
                "This ask takes answers to its questions.".into(),
            ));
        }
        let allowed = danger.as_ref().map(|d| d.always.clone());
        if answer == Answer::Always && allowed == Some(None) {
            return Err(Error::Other("This always asks: allow it once.".into()));
        }
        let Some((reply, key)) = self.replies.remove(id) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        *a = answer;
        *lead = by_lead;
        *kept_reason = reason;
        if answer == Answer::Always {
            match allowed.flatten() {
                Some(allowed) => guard::allow(allowed, cx),
                None => self.rules.extend(key),
            }
        }
        reply.send(match answer {
            Answer::Once | Answer::Always => backend::Answer::Allow,
            Answer::Rejected => why.map_or(backend::Answer::Reject, backend::Answer::Refuse),
            Answer::Waiting | Answer::Gone | Answer::Auto => backend::Answer::Cancel,
        });
        waiting::asks_removed(cx, [id]);
        cx.notify();
        Ok(())
    }

    pub(crate) fn waits_on(&self, id: &str) -> bool {
        self.replies.contains_key(id)
    }

    /// The host rule key that `Answer::Always` allows for the waiting ask `id`.
    pub fn ask_rule(&self, id: &str) -> Option<&str> {
        self.replies.get(id)?.1.as_deref()
    }

    /// Why the ask `id` stands on the owner's list.
    pub fn ask_danger(&self, id: &str) -> Option<&Danger> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Ask {
                id: ask, danger, ..
            } if ask == id => danger.as_deref(),
            _ => None,
        })
    }

    /// Whether the chat's mode lets its agent start workers, loops and Councils without asking.
    pub(crate) fn free(&self) -> bool {
        matches!(self.mode(), Some(Mode::Auto | Mode::Full))
    }

    fn mode(&self) -> Option<Mode> {
        self.spec.provider.parse_mode(self.option("mode")?)
    }

    /// The agent's own ask: the owner's, by a rule, by the mode, or of a worker to its lead.
    pub(super) fn asked(&mut self, ask: Ask, reply: Reply, cx: &mut Context<Self>) {
        let ordinary = ask.danger.is_none() && ask.questions.is_empty();
        if self.cancelled {
            // A dropped reply answers `cancelled`.
            self.push_ask(backend::random(), ask, Answer::Gone);
        } else if ordinary
            && !self.woken
            && ask.key.as_ref().is_some_and(|k| self.rules.contains(k))
        {
            reply.send(backend::Answer::Allow);
            self.push_ask(backend::random(), ask, Answer::Always);
        } else if ordinary
            && self.free()
            && (self.worker.is_none() || self.mode() == Some(Mode::Full))
        {
            reply.send(backend::Answer::Allow);
        } else if ordinary {
            let id = backend::random();
            self.replies.insert(id.clone(), (reply, ask.key.clone()));
            self.raise_ask(&id, &ask.tool, cx);
            self.push_ask(id, ask, Answer::Waiting);
        } else {
            self.wait(ask, reply, cx);
        }
    }

    /// Waits for the owner's answer.
    fn wait(&mut self, ask: Ask, reply: Reply, cx: &mut Context<Self>) {
        if self.cancelled {
            return;
        }
        let id = backend::random();
        self.replies.insert(id.clone(), (reply, ask.key.clone()));
        self.index_ask(&id, &ask.tool, !ask.questions.is_empty(), cx);
        self.push_ask(id, ask, Answer::Waiting);
        cx.notify();
    }

    fn push_ask(&mut self, id: String, ask: Ask, answer: Answer) {
        self.push_item(Item::Ask {
            id,
            tool: ask.tool.hidden(),
            answer,
            always: ask.always,
            questions: ask.questions,
            danger: ask.danger.map(Box::new),
            by_lead: false,
            reason: None,
            answers: BTreeMap::new(),
        });
    }

    /// Asks the user to allow an action, or in a free mode allows it at once and keeps its card.
    pub(crate) fn ask_action(
        &mut self,
        tool: Tool,
        always: Option<Rule>,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        if !self.free() || self.cancelled {
            return self.ask_user(tool, always, reply, cx);
        }
        self.did(tool, cx);
        reply.send(backend::Answer::Allow);
    }

    /// Keeps the card of an action that waited for nobody.
    pub(crate) fn did(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.push_ask(backend::random(), Ask::action(tool, None), Answer::Auto);
        cx.notify();
    }

    pub(crate) fn ask_user(
        &mut self,
        tool: Tool,
        always: Option<Rule>,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        self.wait(Ask::action(tool, always), reply, cx);
    }

    /// Asks the owner about an act on the list; one whose row says "Do it" goes as any other.
    pub(crate) fn ask_owner(
        &mut self,
        tool: Tool,
        mut danger: Danger,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        if !Rules::read(Settings::get(cx)).asks(&danger) {
            return self.ask_action(tool, None, reply, cx);
        }
        if danger.what.is_empty() {
            danger.what = tool.title.clone().unwrap_or_default();
        }
        self.wait(Ask::of(tool, danger), reply, cx);
    }

    /// Answers the ask `id` with one string per question.
    pub fn answer_questions(
        &mut self,
        id: &str,
        answers: BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !self.replies.contains_key(id) {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        }
        let Some(Item::Ask {
            answer,
            questions,
            answers: kept,
            ..
        }) = ask_mut(&mut self.items, id)
        else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        if questions.is_empty() {
            return Err(Error::Other("This ask has no questions.".into()));
        }
        if questions
            .iter()
            .any(|q| answers.get(&q.question).is_none_or(|a| a.trim().is_empty()))
            || answers
                .keys()
                .any(|key| !questions.iter().any(|q| &q.question == key))
        {
            return Err(Error::Other("Answer each of the ask's questions.".into()));
        }
        if let Some(why) = questions
            .iter()
            .find_map(|q| answers.get(&q.question).and_then(|a| q.kind.invalid(a)))
        {
            return Err(Error::Other(why.into()));
        }
        let Some((reply, _)) = self.replies.remove(id) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        *answer = Answer::Once;
        *kept = answers.clone();
        reply.send(backend::Answer::Answers(answers));
        waiting::asks_removed(cx, [id]);
        cx.notify();
        Ok(())
    }

    /// Switches the model, effort or mode, at once or, while the session starts or woken turns
    /// run, once that is over; its new value comes as a config update. A model with `auto` takes it back when it was asked for.
    pub fn set(&mut self, setting: Setting) -> Result<()> {
        if self.is_mirror() {
            return Err(Error::Other("The session belongs to a remote host.".into()));
        }
        if matches!(self.worker, Some(Worker::Step(_)))
            && matches!(&setting, Setting::Mode(mode) if self.spec.provider.parse_mode(mode) != Some(Mode::Full))
        {
            return Err(Error::Other(
                "The worker of a task runs in orchestrator mode.".into(),
            ));
        }
        if self.state == State::Starting || self.woken {
            self.picked.push(setting);
            return Ok(());
        }
        let o = self
            .open
            .as_ref()
            .ok_or(Error::Other("The session is not open".into()))?;
        if let Err(e) = o.set(setting.clone()) {
            self.note(e.to_string());
            self.refused = true;
            return Err(e);
        }
        match setting {
            Setting::Model(m) => {
                let auto = Model::find(&self.models, &m).is_some_and(|m| m.auto);
                if self.spec.mode == AUTO
                    && auto
                    && self.option("mode") != Some(AUTO)
                    && let Err(e) = o.set(Setting::Mode(AUTO.into()))
                {
                    self.note(e.to_string());
                    self.refused = true;
                    return Err(e);
                }
            }
            Setting::Mode(m) => self.spec.mode = m,
            Setting::Effort(_) => {}
        }
        Ok(())
    }

    /// What was picked for `id` and waits to be applied.
    pub(super) fn picked(&self, id: &str) -> Option<&str> {
        self.picked.iter().rev().find_map(|s| match s {
            Setting::Mode(v) if id == "mode" => Some(v.as_str()),
            Setting::Model(v) if id == "model" => Some(v),
            Setting::Effort(v) if id == "effort" => Some(v),
            _ => None,
        })
    }

    /// The options as another machine shows them.
    pub(super) fn config_shown(&self) -> Vec<Config> {
        let mut config = self.config.clone();
        for c in &mut config {
            if let Some(value) = self.picked(&c.id) {
                c.value = value.into();
            }
        }
        config
    }

    /// `option` as it is once what was picked meanwhile is applied and a woken turn is over.
    pub fn shown(&self, id: &str) -> Option<&str> {
        self.picked(id).or_else(|| match id {
            "mode" => self.configured_mode(),
            _ => self.option(id),
        })
    }

    pub(super) fn reconfigured(&mut self, config: Vec<Config>, cx: &mut Context<Self>) {
        let works_on = |s: &Self| ["model", "effort"].map(|key| s.option(key).map(String::from));
        let (was, was_free) = (works_on(self), self.free());
        self.config = config;
        let now = works_on(self);
        if was[0].is_some() && was[0] != now[0] {
            // It was measured against the context of the other model.
            (self.usage, self.parts) = (None, vec![]);
        }
        if was != now {
            plan::lead_works_on(self, cx);
        }
        if !was_free && self.free() {
            plan::lead_mode_changed(self, cx);
        }
    }

    pub(super) fn mode_updated(&mut self, mode: String, cx: &mut Context<Self>) {
        let was_free = self.free();
        if let Some(c) = self.config.iter_mut().find(|c| c.id == "mode") {
            c.value = mode;
        }
        if !was_free && self.free() {
            plan::lead_mode_changed(self, cx);
        }
    }

    /// Whether the model in use takes images, as far as the agent says.
    pub fn takes_images(&self) -> bool {
        let model = self.option("model");
        let model = model.and_then(|m| Model::find(&self.models, m));
        model.and_then(|m| m.images).unwrap_or(self.images)
    }

    /// Says what was asked at the start and the agent does not have; the chat goes on without it.
    pub(super) fn tell_left_out(&mut self) {
        let mut said = vec![];
        for (key, asked) in [("model", &self.spec.model), ("effort", &self.spec.effort)] {
            let Some(asked) = asked
                .as_deref()
                .filter(|a| !a.is_empty() && *a != "default")
            else {
                continue;
            };
            let now = self.option(key).unwrap_or_default();
            let model = Model::find(&self.models, asked).filter(|_| key == "model");
            if asked == now || model.is_some_and(|m| m.matches(now)) {
                continue;
            }
            let now = Some(now).filter(|now| !now.is_empty() && *now != "default");
            let now = now.map_or("its usual one".into(), String::from);
            said.push(format!(
                "Asked for the {key} {asked}, the session runs on {now}."
            ));
        }
        self.refused |= !said.is_empty();
        said.into_iter().for_each(|text| self.note(text));
    }

    pub(crate) fn can_stop_tasks(&self) -> bool {
        self.caps().stop_task
    }

    pub fn stop_task(&self, id: &str) {
        if let Some(o) = &self.open {
            o.stop_task(id);
        }
    }

    pub(crate) fn acted(&mut self, act: Act, cx: &mut Context<Self>) {
        self.done |= matches!(act, Act::Done(_));
        self.push_item(Item::Act(act));
        cx.notify();
    }

    pub(super) fn index_ask(&self, id: &str, tool: &Tool, question: bool, cx: &mut Context<Self>) {
        let title = tool
            .title
            .clone()
            .or_else(|| tool.kind.clone())
            .unwrap_or_default();
        if self.workspace.is_local() && self.who.council.is_none() {
            crate::hooks::session_waiting(
                &self.workspace.workspace,
                &self.spec.repo,
                self.id.as_deref(),
                self.who.workset.as_ref().map(|(_, id)| id.as_str()),
                id,
                &title,
                question,
                cx,
            );
        }
        waiting::ask_added(cx, id.to_owned(), &self.spec.repo, title, question);
    }

    pub(super) fn ask_gone(&mut self, tool_id: &str, cx: &mut Context<Self>) {
        if tool_id.is_empty() {
            return;
        }
        let mut gone = Vec::new();
        for item in self.items.iter_mut().rev() {
            if let Item::Ask {
                id, tool, answer, ..
            } = item
                && *answer == Answer::Waiting
                && tool.id == tool_id
            {
                *answer = Answer::Gone;
                self.replies.remove(id);
                gone.push(id.clone());
            }
        }
        if !gone.is_empty() {
            waiting::asks_removed(cx, gone.iter().map(String::as_str));
            cx.notify();
        }
    }

    pub(super) fn drop_replies(&mut self, cx: &mut Context<Self>) {
        if let Some(assembly) = self.assembly.as_ref().filter(|a| a.awaited.is_none())
            && let Some(op) = &assembly.op
        {
            op.cancel();
        }
        if let Some(op) = &self.gate_op {
            op.cancel();
        }
        if self.replies.is_empty() {
            return;
        }
        let ids: HashSet<String> = self.replies.drain().map(|(id, _)| id).collect();
        waiting::asks_removed(cx, ids.iter().map(String::as_str));
        for item in self.items.iter_mut().rev() {
            if let Item::Ask { id, answer, .. } = item
                && ids.contains(id)
            {
                *answer = Answer::Gone;
            }
        }
    }

    /// Adds a note to the feed.
    pub fn note(&mut self, text: String) {
        self.push_item(Item::Note(text));
    }

    pub fn fail(&mut self, text: String) {
        self.tell(Level::Warn, &text);
        self.push_item(Item::Error(text));
    }
}

fn ask_mut<'a>(items: &'a mut [Item], id: &str) -> Option<&'a mut Item> {
    items
        .iter_mut()
        .rev()
        .find(|i| matches!(i, Item::Ask { id: ask_id, .. } if ask_id == id))
}
