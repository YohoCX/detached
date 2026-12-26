//! What is done to a chat as a whole, for the `…` menu of the head over it.

use detached_core::adapters::resume_arg;
use detached_core::plugins::{Plugin, State as PluginState};
use gpui_kit::{App, Entity, SharedString};
use kernel::calls::ChatAction;
use kernel::chat::Chat;
use kernel::inbox::{MessageAction, Messages};
use kernel::session::{Session, State};
use kit::controls::{Item, item, menu};

/// Starts the agent again after it stopped on an error.
pub(crate) fn restart(chat: &Entity<Chat>, cx: &mut App) {
    let run = chat.read(cx).current();
    let entry = run.map(|s| s.read(cx).entry_id().to_owned());
    if let Some(entry) = entry {
        super::command(chat, ChatAction::Restart { entry, now: false }, cx);
    }
}

/// The agent's process anew, and the conversation in a terminal.
pub(crate) fn agent_items(chat: &Entity<Chat>, cx: &App) -> [Item; 2] {
    let c = chat.read(cx);
    let s = c.current().map(|s| s.read(cx));
    let (restarts, continues) = (chat.clone(), chat.clone());
    let entry = s.map(|s| s.entry_id().to_owned());
    let why = no_restart(c, cx);
    let restart = item("restart", "Restart the agent")
        .off(why)
        .on_click(move |_, cx| {
            if let Some(entry) = entry.clone() {
                super::command(&restarts, ChatAction::Restart { entry, now: true }, cx);
            }
        });
    let late = super::route(c.scope(), cx).is_some_and(|scope| scope.is_older());
    let restart = match why.is_none() && s.is_some_and(Session::is_working) {
        true if late => restart.about("once it is done"),
        true => restart.about("stops what it does now"),
        false => restart,
    };
    let terminal = item("terminal", "Continue in a terminal")
        .off(no_terminal(c, cx))
        .on_click(move |window, cx| super::session::continue_in_terminal(&continues, window, cx));
    [restart, terminal]
}

fn no_restart(chat: &Chat, cx: &App) -> Option<&'static str> {
    if !super::connected(chat, cx) {
        return Some(AWAY);
    }
    if chat.restartable(cx) {
        return None;
    }
    Some(match chat.current().map(|s| s.read(cx)) {
        _ if chat.terminal => IN_TERMINAL,
        _ if chat.agent_missing(cx) => "It is not installed",
        None => UNSTARTED,
        Some(s) if s.is_worker() => LED,
        Some(s) if matches!(s.state, State::Ended(_)) => ASLEEP,
        Some(_) => "It is starting",
    })
}

fn no_terminal(chat: &Chat, cx: &App) -> Option<&'static str> {
    if chat.can_continue_in_terminal(cx) {
        return None;
    }
    Some(match chat.current().map(|s| s.read(cx)) {
        _ if chat.is_mirror() => "Only on the machine where it runs",
        _ if chat.terminal => IN_TERMINAL,
        _ if resume_arg(chat.provider).is_none() => "This agent cannot be opened in one",
        Some(s) if s.id.is_some() => "Wait until the agent is done",
        _ => UNSTARTED,
    })
}

const ASLEEP: &str = "It is not running, your next message starts it";
pub(super) const AWAY: &str = "Its machine is not connected";
pub(super) const IN_TERMINAL: &str = "The conversation is in a terminal now";
pub(super) const LED: &str = "The agent that started it looks after it";
const UNSTARTED: &str = "It starts with your first message";

pub(crate) fn chat_items(chat: &Entity<Chat>, cx: &App) -> Vec<Item> {
    let c = chat.read(cx);
    let s = c.current().map(|s| s.read(cx));
    let mut items = Vec::new();
    if let Some(plugins) = plugins_item(chat, s, cx) {
        items.push(plugins);
    }
    items.push(wake_item(chat, s, cx));
    items
}

fn plugins_item(chat: &Entity<Chat>, s: Option<&Session>, cx: &App) -> Option<Item> {
    if s.is_some_and(Session::is_worker) {
        return None;
    }
    let c = chat.read(cx);
    let plugins: Vec<&Plugin> = kernel::plugins::loaded(cx, c.scope())
        .into_iter()
        .flatten()
        .filter(|p| !p.shadowed && p.state == PluginState::On && p.manifest.mcp.is_some())
        .collect();
    if plugins.is_empty() {
        return None;
    }
    let count = plugins
        .iter()
        .filter(|p| c.plugin_enabled(&p.manifest.id))
        .count();
    let inside = plugins.iter().fold(menu(), |all, p| {
        let plugin = p.manifest.id.clone();
        let name = match p.manifest.name.is_empty() {
            true => plugin.clone(),
            false => p.manifest.name.clone(),
        };
        let target = chat.clone();
        let toggle = plugin.clone();
        let id = SharedString::from(format!("chat.plugin.{plugin}"));
        all.item(
            item(id, name)
                .checked(c.plugin_enabled(&plugin))
                .on_click(move |_, cx| {
                    super::command(&target, ChatAction::TogglePlugin(toggle.clone()), cx);
                }),
        )
    });
    Some(
        item("chat.plugins", "Plugins")
            .place(format!("{count} of {}", plugins.len()))
            .inside(inside),
    )
}

fn wake_item(chat: &Entity<Chat>, run: Option<&Session>, cx: &App) -> Item {
    let c = chat.read(cx);
    let id = run.and_then(|s| s.id.as_deref());
    let wake = id.is_some_and(|id| {
        Messages::in_scope(c.scope(), cx).is_some_and(|m| m.saved.wake.contains(id))
    });
    let why = match id {
        None => Some(UNSTARTED),
        _ if !super::connected(c, cx) => Some(AWAY),
        _ if c.live(cx).is_none() => Some(ASLEEP),
        _ => None,
    };
    let entry = run.map(|s| s.entry_id().to_owned()).unwrap_or_default();
    let target = chat.clone();
    item("chat.wake", "Wake on messages")
        .checked(wake)
        .place(if wake { "On" } else { "Off" })
        .off(why)
        .on_click(move |_, cx| {
            super::command(
                &target,
                ChatAction::Messages {
                    entry: entry.clone(),
                    action: MessageAction::Wake(!wake),
                },
                cx,
            );
        })
}
