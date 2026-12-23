//! Chats that move to another process: a newer version of their agent, or another agent.

use detached_core::adapters::Provider;
use detached_core::chat_settings::Preset;
use gpui::{App, Context, Entity};

use super::registry::Chats;
use super::settings::choices;
use super::{Chat, locals, provider_config};
use crate::agents::Agents;
use crate::calls::Machine;
use crate::session::Session;
use crate::settings::Settings;

pub(super) fn init(cx: &mut App) {
    cx.observe(&Agents::global(cx), |_, cx| {
        let live: Vec<_> = locals(cx).filter_map(|c| c.read(cx).live(cx)).collect();
        for session in live {
            session.update(cx, Session::find_newer);
        }
    })
    .detach();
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
    /// Goes on in a new conversation with `p`, as its own agent's limit is out.
    pub(crate) fn go_on_with(&mut self, p: &'static Provider, cx: &mut Context<Self>) -> bool {
        let limited = self.live(cx).filter(|s| s.read(cx).can_hand_over(cx));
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
