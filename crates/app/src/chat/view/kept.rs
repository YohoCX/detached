//! What of a chat outlives the app: the draft, the queue, and that a turn was cut off.

use std::path::PathBuf;

use detached_core::sessions::MAIN;
use gpui_kit::{App, Context, Entity};
use kernel::chat::Chat;
use kernel::session::State;
use kernel::ui_state;
use serde::{Deserialize, Serialize};

use super::ChatView;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    pub(super) text: String,
    pub(super) pasted: Vec<String>,
    pub(super) files: Vec<PathBuf>,
    queue: Vec<String>,
    /// The agent worked when the app closed.
    pub(super) cut: bool,
}

fn key(chat: &Chat) -> String {
    let mission = chat.owner().map_or(MAIN, |(_, session)| session);
    let number = chat.number.to_string();
    chat.scope()
        .ui_key("chat.kept", &[mission, &chat.repo, &number])
}

/// What was kept of `chat`, unless its agent lives and has the queue itself.
pub(super) fn kept(chat: &Entity<Chat>, cx: &App) -> Kept {
    let chat = chat.read(cx);
    let mut kept: Kept = ui_state::get(&key(chat), cx).unwrap_or_default();
    let queue = std::mem::take(&mut kept.queue);
    if chat.live(cx).is_none() {
        let text = std::mem::take(&mut kept.text);
        let all = queue.into_iter().chain([text]);
        let all: Vec<_> = all.filter(|t| !t.trim().is_empty()).collect();
        kept.text = all.join("\n\n");
    }
    kept
}

pub(super) fn forget(chat: &Entity<Chat>, cx: &mut App) {
    let key = key(chat.read(cx));
    if ui_state::value(&key, cx).is_some() {
        ui_state::set(&key, Kept::default(), cx);
    }
}

impl ChatView {
    pub(super) fn keep(&mut self, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        let run = chat.current().map(|s| s.read(cx));
        match run.map(|s| &s.state) {
            Some(State::Running) => self.cut = true,
            Some(State::Idle) => self.cut = false,
            _ => {}
        }
        let queue = run.into_iter().flat_map(|s| &s.queue);
        let files = self.attached.iter().filter_map(|a| a.source.clone());
        let kept = Kept {
            text: self.input.read(cx).value().to_string(),
            pasted: self.pasted.clone(),
            files: files.collect(),
            queue: queue.map(|s| s.prompt.text.clone()).collect(),
            cut: self.cut,
        };
        let key = key(chat);
        if kept != Kept::default() || ui_state::value(&key, cx).is_some() {
            ui_state::set(&key, kept, cx);
        }
    }

    /// The last turn was cut off as the app closed, and nothing was said since.
    pub(super) fn was_cut(&self, cx: &App) -> bool {
        let chat = self.session.read(cx);
        self.cut
            && chat.live(cx).is_none()
            && chat.sessions.iter().any(|s| !s.read(cx).items.is_empty())
    }
}
