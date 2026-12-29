use std::cell::OnceCell;
use std::collections::BTreeMap;

use detached_core::backend::StopReason;
use detached_core::error::{Error, Result};
use gpui::{App, Context, Entity, EntityId};

use super::index::title_of;
use super::{Chat, State};
use crate::session::{Answer, End, Item, PromptState, Session, State as Run};

#[derive(PartialEq, Eq)]
pub(super) struct Summary {
    state: State,
    busy: bool,
    is_new: bool,
    has_archived_redirect: bool,
    provider: &'static str,
    owner: Option<(String, String)>,
    conversation: Option<String>,
    topic: Option<String>,
    title: Option<String>,
    model: Option<String>,
    current: Option<EntityId>,
    newer: bool,
    renewing: bool,
}

impl Chat {
    pub fn prompt_state(&self, receipt: &str, cx: &App) -> Option<PromptState> {
        let held = self.preparing.iter().flat_map(|p| &p.messages);
        if held
            .into_iter()
            .any(|s| s.receipt.as_deref() == Some(receipt))
        {
            return Some(PromptState::Queued);
        }
        self.sessions
            .iter()
            .rev()
            .find_map(|s| s.read(cx).prompt_state(receipt))
            .or_else(|| self.kept_state(receipt, cx))
    }

    pub fn busy(&self, cx: &App) -> bool {
        self.current().is_some_and(|s| s.read(cx).busy())
    }

    pub fn can_stop(&self, cx: &App) -> bool {
        if self.busy(cx) {
            return true;
        }
        let Some(id) = self.current().and_then(|s| s.read(cx).id.as_deref()) else {
            return false;
        };
        let messages = crate::inbox::Messages::in_scope(&self.scope, cx);
        messages.is_some_and(|m| m.has_worker(id, &self.scope, cx))
    }

    /// Stops the group's turns, returns queued prompts, and closes sessions without per-task stop.
    pub fn stop(&self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        if let Some(s) = self.current() {
            crate::inbox::stop(cx, s);
        }
    }

    pub fn answer(&self, id: &str, answer: Answer, cx: &mut Context<Self>) -> Result<()> {
        let Some(s) = self.ask_session(id, cx) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        s.update(cx, |s, cx| s.answer(id, answer, cx))
    }

    /// Whether only the main chat writes to its agent.
    pub fn is_worker(&self, cx: &App) -> bool {
        !self.is_mirror() && self.current().is_some_and(|s| s.read(cx).is_worker())
    }

    /// Refuses the ask `id` of a worker and tells it `why`.
    pub fn refuse(&self, id: &str, why: &str, cx: &mut Context<Self>) -> Result<()> {
        let Some(s) = self.ask_session(id, cx) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        s.update(cx, |s, cx| s.refuse(id, why, cx))
    }

    pub fn answer_questions(
        &self,
        id: &str,
        answers: BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(s) = self.ask_session(id, cx) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        s.update(cx, |s, cx| s.answer_questions(id, answers, cx))
    }

    fn ask_session(&self, id: &str, cx: &App) -> Option<Entity<Session>> {
        self.sessions
            .iter()
            .rev()
            .find(|s| {
                s.read(cx)
                    .items
                    .iter()
                    .rev()
                    .any(|i| matches!(i, Item::Ask { id: ask_id, .. } if ask_id == id))
            })
            .cloned()
    }

    pub fn feed<'a>(
        &'a self,
        cx: &'a App,
    ) -> impl DoubleEndedIterator<Item = ((usize, usize), &'a Item)> + 'a {
        self.sessions.iter().enumerate().flat_map(move |(k, s)| {
            let s = s.read(cx);
            let history = if s.history == 0 && s.state == Run::Starting {
                s.items.len()
            } else {
                s.history
            };
            let earlier = OnceCell::new();
            s.items.iter().enumerate().filter_map(move |(i, it)| {
                let shown = k <= self.earlier
                    || i >= history
                    || matches!(it, Item::Note(_) | Item::Error(_))
                    || !earlier.get_or_init(|| {
                        self.sessions[self.earlier..k]
                            .iter()
                            .any(|s| has_messages(&s.read(cx).items))
                    });
                (shown && !matches!(it, Item::Text(t) | Item::Thought(t) if t.trim().is_empty()))
                    .then_some(((k, i), it))
            })
        })
    }

    /// Whether `session`'s command list includes `/clear`, falling back to cached provider commands.
    pub fn lists_clear(&self, session: &Session, cx: &App) -> bool {
        let has = |commands: &[detached_core::backend::SlashCommand]| {
            commands.iter().any(|c| c.name == "clear")
        };
        match session.commands.as_deref() {
            Some(commands) => has(commands),
            None => self
                .commands_for(session.spec.provider.id, cx)
                .is_some_and(|commands| has(&commands)),
        }
    }

    /// Where in `feed` the agent last cleared its context: a `/clear` its session lists, whose
    /// turn ended well.
    pub fn cleared(&self, feed: &[((usize, usize), &Item)], cx: &App) -> Option<usize> {
        let lists = |k: usize| {
            self.sessions
                .get(k)
                .is_some_and(|s| self.lists_clear(s.read(cx), cx))
        };
        let ended = |i: usize| {
            let end = feed[i + 1..].iter().find_map(|(_, it)| match it {
                Item::End { stop, .. } => Some(*stop == Some(StopReason::EndTurn)),
                Item::PastTurn(_) => Some(true),
                Item::User(_) => Some(false),
                _ => None,
            });
            end.unwrap_or(false)
        };
        (0..feed.len()).rev().find(|&i| {
            let ((k, _), it) = feed[i];
            matches!(it, Item::User(t) if t.trim() == "/clear") && lists(k) && ended(i)
        })
    }

    /// Where the chat stands, for its icon in the lists.
    pub fn state(&self, cx: &App) -> State {
        if let Some(preparing) = &self.preparing {
            return match preparing.error {
                Some(_) => State::Failed,
                None => State::Working,
            };
        }
        let Some(s) = self.current() else {
            return State::Idle;
        };
        if s.read(cx).is_waiting() {
            return State::Waiting;
        }
        let s = s.read(cx);
        // A background task can wake the agent again, so the chat is not done while one runs.
        if s.busy() || !s.tasks.is_empty() {
            return State::Working;
        }
        match &s.state {
            Run::Ended(End::Crashed(_) | End::Failed(_)) => return State::Failed,
            Run::Ended(End::Trust) if !s.spec.session_chat => return State::Failed,
            _ => {}
        }
        let mut all = (self.sessions.iter().rev()).flat_map(|s| s.read(cx).items.iter().rev());
        match all.find_map(|i| match i {
            Item::End { stop, .. } => Some(*stop),
            _ => None,
        }) {
            Some(Some(StopReason::Cancelled)) => State::Stopped,
            Some(Some(_)) => State::Done,
            Some(None) => State::Failed,
            None => State::Idle,
        }
    }

    pub fn shows(&self, id: &str, cx: &App) -> bool {
        self.conversation(cx) == Some(id)
    }

    /// The conversation this chat shows or goes on with: once something was said or a past one
    /// opened.
    pub fn conversation<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        let id = self
            .sessions
            .iter()
            .rev()
            .find_map(|s| s.read(cx).id.as_deref());
        id.filter(|_| self.resumed || self.said(cx))
    }

    pub(super) fn said(&self, cx: &App) -> bool {
        self.sessions.iter().any(|s| {
            let s = s.read(cx);
            s.history > 0 || s.items.iter().any(Item::is_user_turn)
        })
    }

    /// Nothing said and nothing loaded yet.
    pub fn is_new(&self, cx: &App) -> bool {
        !self.resumed
            && self.topic(cx).is_none()
            && !self.busy(cx)
            && self.conversation(cx).is_none()
    }

    pub fn untouched(&self, cx: &App) -> bool {
        !self.configured && self.is_new(cx)
    }

    /// Its title, else the first thing the user said, to tell chats apart.
    pub fn topic<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        self.title(cx)
            .or_else(|| self.feed(cx).find_map(|(_, i)| i.asked()))
            .or(self.topic.as_deref())
    }

    /// Its agent's last words, as markdown.
    pub fn last_said<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        self.feed(cx).rev().find_map(|(_, item)| match item {
            Item::Text(text) => Some(text.trim()).filter(|text| !text.is_empty()),
            _ => None,
        })
    }

    /// The title its owner or its agent gave it.
    pub fn title<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        self.title
            .as_deref()
            .or_else(|| title_of(self.conversation(cx)?, cx))
    }

    pub(super) fn summary(&self, cx: &App) -> Summary {
        let live = self.live(cx);
        let live = live.as_ref().map(|s| s.read(cx));
        Summary {
            state: self.state(cx),
            busy: self.busy(cx),
            is_new: self.is_new(cx),
            has_archived_redirect: self.archived_redirect.is_some(),
            provider: self.provider.id,
            owner: self.owner.clone(),
            conversation: self.conversation(cx).map(str::to_owned),
            topic: self.topic(cx).map(str::to_owned),
            title: self.title(cx).map(str::to_owned),
            model: self.works_on(cx).0.map(str::to_owned),
            current: self.current().map(Entity::entity_id),
            newer: live.is_some_and(|s| s.newer().is_some()),
            renewing: live.is_some_and(Session::renewing),
        }
    }
}

pub(super) fn has_messages(items: &[Item]) -> bool {
    items.iter().any(|it| match it {
        Item::Note(_) | Item::Error(_) => false,
        Item::Text(t) | Item::Thought(t) => !t.trim().is_empty(),
        _ => true,
    })
}
