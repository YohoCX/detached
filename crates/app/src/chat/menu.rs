//! What is done to a chat as a whole, for the `…` menu of the head over it.

use detached_core::plugins::{Plugin, State as PluginState};
use gpui_kit::{App, Entity, SharedString};
use kernel::calls::ChatAction;
use kernel::chat::Chat;
use kernel::inbox::{MessageAction, Messages};
use kernel::session::Session;
use kit::controls::{Item, item, menu};

/// Starts the agent again after it stopped on an error.
pub(crate) fn restart(chat: &Entity<Chat>, cx: &mut App) {
    let run = chat.read(cx).current();
    let entry = run.map(|s| s.read(cx).entry_id().to_owned());
    if let Some(entry) = entry {
        super::command(chat, ChatAction::Restart { entry }, cx);
    }
}

/// How much of the context is used, in percent.
pub(crate) fn context_percent(s: &Session) -> Option<u64> {
    let (used, max) = s.usage.filter(|(_, max)| *max > 0)?;
    Some(used * 100 / max)
}

pub(crate) fn chat_items(chat: &Entity<Chat>, cx: &App) -> Vec<Item> {
    let c = chat.read(cx);
    let s = c.current().map(|s| s.read(cx));
    let mut items = Vec::new();
    if let Some(plugins) = plugins_item(chat, s, cx) {
        items.push(plugins);
    }
    items.push(wake_item(chat, s, cx));
    if let Some(context) = s.and_then(context_item) {
        items.push(context);
    }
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
    let on = id.is_some() && super::connected(c, cx) && c.live(cx).is_some();
    let entry = run.map(|s| s.entry_id().to_owned()).unwrap_or_default();
    let target = chat.clone();
    item("chat.wake", "Wake on messages")
        .checked(wake)
        .place(if wake { "On" } else { "Off" })
        .disabled(!on)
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

fn context_item(s: &Session) -> Option<Item> {
    let (used, max) = s.usage?;
    let count = kit::fmt::tokens;
    let row = item("chat.context", "Context").place(format!(
        "{}% of {}",
        context_percent(s)?,
        count(max)
    ));
    let all = item("chat.context.all", "All").place(count(used));
    let inside = s
        .parts
        .iter()
        .enumerate()
        .fold(menu().item(all), |all, (i, p)| {
            let id = SharedString::from(format!("chat.context.{i}"));
            all.item(item(id, p.name.clone()).place(count(p.tokens)))
        });
    Some(row.inside(inside))
}
