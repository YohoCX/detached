//! Chats that run on an older version of their agent than the installed one.

use detached_core::adapters::Provider;
use gpui::{App, Entity};

use super::registry::Chats;
use super::{Chat, locals};
use crate::agents::Agents;
use crate::calls::Machine;
use crate::session::Session;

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

pub(crate) fn renew_all(provider: &Provider, cx: &mut App) {
    for chat in outdated(&Machine::Local, provider, cx) {
        chat.update(cx, |chat, cx| chat.restart(cx));
    }
}
