//! Chats that move to another process: a newer version of their agent, or another agent.

use std::collections::HashSet;

use detached_core::adapters::{PROVIDERS, Provider};
use detached_core::chat_settings::Preset;
use gpui::{App, Context, Entity};

use super::registry::Chats;
use super::settings::choices;
use super::{Chat, locals, provider_config, provider_config_in};
use crate::agents::Agents;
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

/// The chats of `machine` that a restart moves to a newer `provider`.
pub fn outdated(machine: &Machine, provider: &Provider, cx: &App) -> Vec<Entity<Chat>> {
    cx.try_global::<Chats>()
        .into_iter()
        .flat_map(|all| &all.chats)
        .filter(|(scope, _)| scope.machine == *machine)
        .flat_map(|(_, chats)| chats.values())
        .filter(|chat| {
            chat.read(cx).live(cx).is_some_and(|s| {
                let s = s.read(cx);
                s.spec.provider.id == provider.id && s.newer().is_some()
            })
        })
        .cloned()
        .collect()
}

impl Chat {
    /// Whether nothing can start here, as its agent is not installed.
    pub fn agent_missing(&self, cx: &App) -> bool {
        self.live(cx).is_none()
            && Agents::known(cx, &self.scope)
                .is_some_and(|a| a.missing(self.provider, &provider_config_in(&self.scope, cx)))
    }

    /// Goes on in a new conversation with `p`, as its own agent's limit is out.
    pub(crate) fn go_on_with(&mut self, p: &'static Provider, cx: &mut Context<Self>) -> bool {
        let limited = self.current().cloned();
        let limited = limited.filter(|s| s.read(cx).can_hand_over(cx));
        let Some(s) = limited.filter(|_| {
            !self.is_mirror() && p.id != self.provider.id && provider_config(cx).shows(p)
        }) else {
            return false;
        };
        let mode = self.provider.parse_mode(self.mode());
        self.apply(p, choices(&Preset::read(Settings::get(cx)), p));
        self.mode = mode.map(|m| m.as_str().into());
        s.update(cx, |s, cx| s.hand_over(cx));
        true
    }
}

pub(crate) fn renew_all(provider: &Provider, cx: &mut App) {
    for chat in outdated(&Machine::Local, provider, cx) {
        chat.update(cx, |chat, cx| chat.restart(cx));
    }
}
