use std::collections::{BTreeMap, HashSet};

use detached_core::backend::{self, Mode, Model, Setting, Tool};
use detached_core::error::{Error, Result};
use detached_core::host::Act;
use gpui::Context;

use super::access::Worker;
use super::{AUTO, Answer, Item, Session, State};
use crate::waiting;

impl Session {
    /// Answers the permission request `id`; `Always` also allows its key from now on,
    /// without the agent hearing more than an allow.
    pub fn answer(&mut self, id: &str, answer: Answer, cx: &mut Context<Self>) -> Result<()> {
        self.answer_because(id, answer, None, cx)
    }

    /// As `answer`; a refusal tells the agent `why`.
    pub(super) fn answer_because(
        &mut self,
        id: &str,
        answer: Answer,
        why: Option<String>,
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
        let Some((reply, key)) = self.replies.remove(id) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        *a = answer;
        if answer == Answer::Always {
            self.rules.extend(key);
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

    /// The host rule key that `Answer::Always` allows for the waiting ask `id`.
    pub fn ask_rule(&self, id: &str) -> Option<&str> {
        self.replies.get(id)?.1.as_deref()
    }

    /// Whether the chat's mode lets its agent start workers, loops and Councils without asking.
    pub(crate) fn free(&self) -> bool {
        matches!(
            self.option("mode")
                .and_then(|m| self.spec.provider.parse_mode(m)),
            Some(Mode::Auto | Mode::Full)
        )
    }

    /// Asks the user to allow an action, or in a free mode allows it at once and keeps its card.
    pub(crate) fn ask_action(
        &mut self,
        tool: Tool,
        always: Option<String>,
        reply: backend::Reply,
        cx: &mut Context<Self>,
    ) {
        if !self.free() || self.cancelled {
            return self.ask_user(tool, always, reply, cx);
        }
        self.push_item(Item::Ask {
            id: backend::random(),
            tool,
            answer: Answer::Auto,
            always: None,
            questions: vec![],
        });
        reply.send(backend::Answer::Allow);
        cx.notify();
    }

    pub(crate) fn ask_user(
        &mut self,
        tool: Tool,
        always: Option<String>,
        reply: backend::Reply,
        cx: &mut Context<Self>,
    ) {
        if self.cancelled {
            return;
        }
        let id = backend::random();
        self.replies.insert(id.clone(), (reply, None));
        self.index_ask(&id, &tool, false, cx);
        self.push_item(Item::Ask {
            id,
            tool,
            answer: Answer::Waiting,
            always,
            questions: vec![],
        });
        cx.notify();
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
            answer, questions, ..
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
        let Some((reply, _)) = self.replies.remove(id) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        *answer = Answer::Once;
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
            return Err(Error::Other("Plan steps run in orchestrator mode.".into()));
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

    pub(super) fn drop_replies(&mut self, cx: &mut Context<Self>) {
        if let Some(op) = self.assembly.as_ref().and_then(|a| a.op.as_ref()) {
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
        self.push_item(Item::Error(text));
    }
}

fn ask_mut<'a>(items: &'a mut [Item], id: &str) -> Option<&'a mut Item> {
    items
        .iter_mut()
        .rev()
        .find(|i| matches!(i, Item::Ask { id: ask_id, .. } if ask_id == id))
}
