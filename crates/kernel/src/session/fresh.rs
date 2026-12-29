//! A new conversation under the same chat, once the old one's context is nearly full or another
//! agent takes it. It goes on from the mission's memory and the last messages.

use detached_core::sessions::tasks::memory;
use detached_core::state::AppState;
use gpui::{App, Context};
use serde::{Deserialize, Serialize};

use super::access::Room;
use super::{End, Item, Session, State, plan};
use crate::inbox;
use crate::settings::Settings;

/// The share of the context, in percent, that a new conversation starts at.
const FULL: u64 = 80;
/// How many messages, and how much of each, go along.
const MESSAGES: usize = 6;
const LONGEST: usize = 2000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Fresh {
    /// The conversation it goes on from, until its messages are moved.
    from: Option<String>,
    /// The last messages, until the first prompt took them.
    last: String,
    /// Another agent has it.
    #[serde(default)]
    pub(super) handed: bool,
}

impl Session {
    /// Ends a nearly full conversation before its next turn, for a new one to take it.
    pub(super) fn start_fresh(&mut self, cx: &mut Context<Self>) -> bool {
        let full = (self.usage).is_some_and(|(used, size)| used * 100 >= size * FULL);
        let on = full
            && self.renewal.fresh.is_none()
            && !self.renewal.leaves
            && self.who.can.contains(&"track")
            && self.can_swap()
            && Settings::get(cx).block(memory::FRESH_START) == Some(true);
        let Some(id) =
            (self.id.clone()).filter(|id| on && !inbox::awaited(cx, &self.workspace, id))
        else {
            return false;
        };
        self.renewal.fresh = Some(Fresh {
            from: Some(id),
            last: last(&self.items),
            handed: false,
        });
        self.swap(cx);
        true
    }

    /// Whether another agent can go on with the chat now.
    pub fn can_hand_over(&self, cx: &App) -> bool {
        matches!(self.state, State::Idle | State::Ended(_))
            && !self.finishing
            && !self.is_worker()
            && match &self.id {
                Some(id) => !inbox::awaited(cx, &self.workspace, id),
                None => matches!(self.state, State::Ended(End::Failed(_) | End::Crashed(_))),
            }
    }

    /// Whether `text` goes to the agent that takes the chat over: a command goes to the one that has it.
    pub(super) fn hands_over(&self, text: &str, cx: &App) -> bool {
        let command = text
            .strip_prefix('/')
            .and_then(|t| t.split_whitespace().next());
        let own = |c: &str| self.commands.iter().flatten().any(|own| own.name == c);
        self.renewal.leaves && !command.is_some_and(own) && self.can_hand_over(cx)
    }

    /// Ends the conversation for another agent to go on in a new one, also with the turn that the
    /// limit stopped.
    pub(crate) fn hand_over(&mut self, cx: &mut Context<Self>) {
        self.renewal.leaves = false;
        // Its agent never opened, so the conversation before it still waits.
        let waits = |f: &&mut Fresh| f.handed || f.from.is_some();
        if let Some(fresh) = self.renewal.fresh.as_mut().filter(waits) {
            fresh.handed = true;
            return;
        }
        if self.limited_until().is_some() {
            self.resume = self.wake_due.is_none();
            self.forget_waits();
        }
        self.renewal.fresh = Some(Fresh {
            from: self.id.clone(),
            last: last(&self.items),
            handed: true,
        });
        self.swap(cx);
    }

    /// The conversation that waits for another agent to go on from it.
    pub(crate) fn left(&self) -> Option<&String> {
        self.renewal.fresh.as_ref()?.from.as_ref()
    }

    pub(crate) fn is_handed(&self) -> bool {
        self.renewal.fresh.as_ref().is_some_and(|f| f.handed)
    }

    /// The conversation that was left goes on itself.
    pub(crate) fn stays(&mut self) {
        (self.renewal.fresh, self.renewal.leaves) = (None, false);
    }

    pub(crate) fn set_leaves(&mut self, leaves: bool, cx: &mut Context<Self>) {
        self.renewal.leaves = leaves;
        cx.notify();
    }

    /// The conversation a new process goes on with.
    pub(crate) fn resumes(&self) -> Option<String> {
        let left = self.renewal.fresh.as_ref().and_then(|f| f.from.as_ref());
        self.id.clone().filter(|id| Some(id) != left)
    }

    /// Takes the messages and the tasks of the conversation before it, then is ready.
    pub(super) fn moves_in(&mut self, cx: &mut Context<Self>) -> bool {
        let from = self.renewal.fresh.as_mut().and_then(|f| f.from.take());
        let (Some(old), Some(new)) = (from, self.id.clone()) else {
            return false;
        };
        let messages = inbox::rename(cx, old.clone(), new.clone());
        let tasks = plan::lead_moved(cx, self, old);
        self.task(cx, async move |this, cx| {
            let moved = (messages.await).and(tasks.await);
            this.update(cx, |s, cx| {
                if let Err(e) = moved {
                    s.fail(format!(
                        "The new conversation lacks messages of the old. {e}"
                    ));
                }
                if s.state == State::Starting {
                    s.ready(cx);
                }
            })
            .ok();
        });
        true
    }

    /// The last messages of the conversation before it, which its first prompt takes along.
    pub(super) fn opening(&self) -> Option<String> {
        self.renewal.fresh.as_ref().map(|f| f.last.clone())
    }
}

pub(super) const GOES_ON: &str = "\n\nThis conversation goes on from an earlier one.";

pub(super) fn opening(core: &AppState, room: Option<&Room>, last: &str) -> String {
    let memory = room.and_then(|r| memory::read(core, &r.owner.0, &r.owner.1).ok());
    format!(
        "{GOES_ON} What the mission remembers:\n\n{}\n## The last messages\n\n{last}",
        memory.unwrap_or_default()
    )
}

fn last(items: &[Item]) -> String {
    let said = items.iter().rev().filter_map(|i| match i {
        Item::Text(t) if !t.trim().is_empty() => Some(("You", t.as_str())),
        _ => i.asked().map(|t| ("Owner", t)),
    });
    let mut said: Vec<_> = said
        .take(MESSAGES)
        .map(|(who, text)| {
            let cut: String = text.trim().chars().take(LONGEST).collect();
            format!("{who}: {cut}")
        })
        .collect();
    said.reverse();
    said.join("\n\n")
}
