//! Chats that move to another process: a newer version of their agent, or another agent.

use std::collections::HashSet;

use detached_core::adapters::{PROVIDERS, Provider};
use detached_core::chat_settings::{Choices, Preset};
use gpui::{App, Context, Entity};

use super::registry::Chats;
use super::settings::choices;
use super::{Chat, locals, provider_config, provider_config_in};
use crate::agents::{Agents, Hindrance};
use crate::calls::Machine;
use crate::session::Session;
use crate::settings::Settings;

pub(super) fn init(cx: &mut App) {
    let mut missing = HashSet::new();
    cx.observe(&Agents::global(cx), move |agents, cx| {
        let config = provider_config(cx);
        let gone: HashSet<_> = PROVIDERS
            .into_iter()
            .filter(|p| agents.read(cx).missing(p, &config))
            .map(|p| p.id)
            .collect();
        for id in std::mem::replace(&mut missing, gone.clone()).difference(&gone) {
            came(id, cx);
        }
        let live: Vec<_> = locals(cx).filter_map(|c| c.read(cx).live(cx)).collect();
        for session in live {
            session.update(cx, Session::find_newer);
        }
    })
    .detach();
}

/// Opens the chats that failed while the agent `id` was not installed.
fn came(id: &str, cx: &mut App) {
    let failed: Vec<_> = locals(cx)
        .filter(|c| c.read(cx).provider.id == id && c.read(cx).can_restart(cx))
        .cloned()
        .collect();
    for chat in failed {
        chat.update(cx, |chat, cx| chat.restart(cx));
    }
}

fn live_of<'a>(
    machine: &'a Machine,
    provider: &'a Provider,
    cx: &'a App,
) -> impl Iterator<Item = (&'a Entity<Chat>, Entity<Session>)> + 'a {
    cx.try_global::<Chats>()
        .into_iter()
        .flat_map(|all| &all.chats)
        .filter(move |(scope, _)| scope.machine == *machine)
        .flat_map(|(_, chats)| chats.values())
        .filter_map(move |chat| {
            let session = chat.read(cx).live(cx)?;
            (session.read(cx).spec.provider.id == provider.id).then_some((chat, session))
        })
}

/// The chats of `machine` that a restart moves to a newer `provider`.
pub fn outdated(machine: &Machine, provider: &Provider, cx: &App) -> Vec<Entity<Chat>> {
    live_of(machine, provider, cx)
        .filter(|(_, s)| {
            let s = s.read(cx);
            s.newer().is_some() && !s.renewing()
        })
        .map(|(chat, _)| chat.clone())
        .collect()
}

/// How many chats of `machine` wait for their turn to end before restarting on `provider`.
pub fn renewing(machine: &Machine, provider: &Provider, cx: &App) -> usize {
    live_of(machine, provider, cx)
        .filter(|(_, s)| s.read(cx).renewing())
        .count()
}

/// The agent that takes a chat over, and what is chosen for it.
#[derive(Clone)]
pub struct Next {
    pub provider: &'static Provider,
    pub choices: Choices,
}

impl Chat {
    /// What keeps the next message's agent from starting here.
    pub fn agent_hindrance(&self, cx: &App) -> Option<Hindrance> {
        if self.next.is_none() && self.live(cx).is_some() {
            return None;
        }
        Agents::known(cx, &self.scope)
            .and_then(|a| a.hindrance(self.agent(), &provider_config_in(&self.scope, cx)))
    }

    /// Whether nothing can start here, as the agent of the next message lacks its CLI or adapter.
    pub fn agent_missing(&self, cx: &App) -> bool {
        (self.next.is_some() || self.live(cx).is_none()) && self.lacks(self.agent(), cx)
    }

    pub(super) fn lacks(&self, p: &Provider, cx: &App) -> bool {
        Agents::known(cx, &self.scope)
            .is_some_and(|a| a.missing(p, &provider_config_in(&self.scope, cx)))
    }

    /// `p` goes on in a new conversation: at once with a turn that a limit stopped, else from the
    /// next message on. Its own agent takes the chat back until then.
    pub(crate) fn go_on_with(&mut self, p: &'static Provider, cx: &mut Context<Self>) -> bool {
        let rests = self.current().cloned();
        let rests = rests.filter(|s| !self.terminal && s.read(cx).can_hand_over(cx));
        let Some(s) = rests.filter(|_| !self.is_mirror() && provider_config(cx).shows(p)) else {
            return false;
        };
        self.next = (p.id != self.provider.id).then(|| {
            let was = self.way(cx);
            let mode = p.works_in(was.as_str(), !self.untrusted);
            if mode != was {
                let (who, was, now) = (p.short_name, was.name(), mode.name());
                let note = format!("{who} does not offer “{was}” here. It goes on with “{now}”.");
                s.update(cx, |s, _| s.note(note));
            }
            let mut choices = choices(&Preset::read(Settings::get(cx)), p);
            choices.mode = Some(mode.as_str().into());
            Next {
                provider: p,
                choices,
            }
        });
        let leaves = self.next.is_some();
        s.update(cx, |s, cx| match leaves && s.limited_until().is_some() {
            true => s.hand_over(cx),
            false => s.set_leaves(leaves, cx),
        });
        cx.notify();
        true
    }

    /// The agent to take the chat over from its next message on.
    pub fn next(&self) -> Option<&Next> {
        self.next.as_ref()
    }

    /// Gives the chat to its next agent, and the conversation before it to go on from. An agent that
    /// comes back after another failed goes on with its own conversation, which this returns.
    pub(super) fn turn_over(&mut self, cx: &mut Context<Self>) -> Option<Option<String>> {
        let Next { provider, choices } = self.next.take()?;
        self.apply(provider, choices);
        let s = self.current().cloned()?;
        let left = s.read(cx).left().filter(|left| {
            let mut all = self.sessions.iter().map(|s| s.read(cx));
            all.any(|s| s.id.as_ref() == Some(left) && s.spec.provider.id == provider.id)
        });
        let left = left.cloned();
        s.update(cx, |s, cx| match left {
            Some(_) => s.stays(),
            None => s.hand_over(cx),
        });
        Some(left)
    }

    /// The conversation the chat's agent goes on with, which is never another agent's.
    pub(super) fn goes_on(&self, cx: &App) -> Option<String> {
        let s = self.current()?.read(cx);
        s.resumes()
            .filter(|_| s.spec.provider.id == self.provider.id)
    }
}

pub(crate) fn renew_all(provider: &Provider, cx: &mut App) {
    for chat in outdated(&Machine::Local, provider, cx) {
        chat.update(cx, |chat, cx| chat.restart(cx));
    }
}
