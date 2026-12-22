//! The chats of one mission, with what can be done with each.

mod state;

use gpui_kit::{App, Context, ScrollStrategy, SharedString, UniformListScrollHandle, Window};

use super::items::{chat_items, history_session};
use super::{Item, Mode, Palette, Row, Search, Workspace, hits};
use crate::chat::SessionChat;

pub(super) use state::{Command, Selection};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ChatKey {
    repo: String,
    provider: Option<&'static str>,
    id: String,
}

impl ChatKey {
    pub(super) fn new(chat: &SessionChat, cx: &App) -> Self {
        let provider = chat
            .past
            .as_ref()
            .map(|(p, ..)| p.id)
            .or_else(|| chat.tab.chat.as_ref().map(|c| c.read(cx).provider.id));
        Self {
            repo: chat.tab.repo.clone(),
            provider,
            id: chat.key(cx),
        }
    }
}

impl Command {
    fn label(self, confirming: bool) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Archive => "Archive",
            Self::Delete => "Delete…",
            Self::End => "End",
            Self::Back if confirming => "Cancel",
            Self::Back => "Back",
            Self::ConfirmDelete => "Delete",
            Self::Rename => "Rename…",
        }
    }
}

pub(super) struct Page {
    chat: ChatKey,
    confirming: bool,
    /// What was typed in the list it came from.
    typed: SharedString,
}

impl Palette {
    pub(super) fn in_chat_history(&self, cx: &App) -> bool {
        let search = cx.global::<Search>();
        search.mode == Some(Mode::Session)
            && &self.scope == Workspace::get(cx).scope().id()
            && search
                .chat_session
                .as_ref()
                .is_some_and(|(scope, _)| scope == &self.scope)
    }

    /// The chat whose acts are shown, while it is still there.
    pub(super) fn history_chat(&self, cx: &App) -> Option<Item> {
        let page = self.history_page.as_ref()?;
        let items = chat_items(history_session(cx)?, cx).into_iter();
        let mut same = items.filter(|item| item.chat_key(cx).as_ref() == Some(&page.chat));
        same.next()
    }

    pub(super) fn history_note(&self, cx: &App) -> Option<String> {
        let Some(Item::Chat(_, _, chat)) = self.history_chat(cx) else {
            return None;
        };
        let page = self.history_page.as_ref()?;
        (page.confirming.then(|| chat.history(cx)?.delete_note())).flatten()
    }

    pub(super) fn commands(&self, page: &Page, query: &str, cx: &App) -> Vec<Row> {
        let Some(Item::Chat(title, _, chat)) = self.history_chat(cx) else {
            return vec![];
        };
        let history = chat.history(cx);
        let commands: Vec<_> = Command::choices(
            page.confirming,
            history.as_ref().is_some_and(|h| h.enabled),
            history.is_some_and(|h| h.renamable),
            chat.can_end(),
        )
        .into_iter()
        .map(|c| Item::Command(c, c.label(page.confirming)))
        .collect();
        let title = title.lines().next().unwrap_or_default();
        let name = match page.confirming {
            true => format!("Delete “{title}”?"),
            false => title.to_owned(),
        };
        let found = hits(&commands, query);
        match found.is_empty() {
            true => found,
            false => std::iter::once(Row::group(name)).chain(found).collect(),
        }
    }

    pub(super) fn open_history_actions(
        &mut self,
        chat: ChatKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.rows(window, cx);
        let keys: Vec<_> = rows.iter().filter_map(|r| r.item.chat_key(cx)).collect();
        let Some(i) = keys.iter().position(|k| *k == chat) else {
            return;
        };
        self.history_selection = Selection::at(&keys, i);
        self.history_page = Some(Page {
            chat,
            confirming: false,
            typed: self.input.read(cx).value(),
        });
        self.ask_command(window, cx);
    }

    /// The acts from the first one, with an empty field.
    fn ask_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sel = 0;
        self.scroll = UniformListScrollHandle::new();
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.sync(window, cx);
    }

    pub(super) fn back_to_history(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(page) = self.history_page.take() else {
            return false;
        };
        self.mouse = Some(window.mouse_position());
        self.scroll = UniformListScrollHandle::new();
        (self.input).update(cx, |s, cx| s.set_value(page.typed, window, cx));
        self.sync(window, cx);
        true
    }

    /// The lit chat stays lit when others come and go.
    pub(super) fn restore_history_selection(&mut self, rows: &[Row], cx: &App) {
        let keys: Vec<_> = rows.iter().filter_map(|r| r.item.chat_key(cx)).collect();
        let at = self.history_selection.as_ref().map_or_else(
            || self.sel.min(keys.len().saturating_sub(1)),
            |selection| selection.restore(&keys, self.sel),
        );
        if self.sel != at {
            self.sel = at;
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
        self.history_selection = Selection::at(&keys, at);
    }

    pub(super) fn history_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.history_chat(cx) else {
            self.back_to_history(window, cx);
            return;
        };
        let Item::Chat(_, _, chat) = &item else {
            return;
        };
        match command {
            Command::Open => self.choose_item(item, window, cx),
            Command::Back => {
                self.back_to_history(window, cx);
            }
            Command::Delete => {
                if let Some(page) = &mut self.history_page {
                    page.confirming = true;
                }
                self.ask_command(window, cx);
            }
            Command::End => {
                self.back_to_history(window, cx);
                chat.end(window, cx);
            }
            Command::Rename => {
                super::close(cx);
                chat.rename(window, cx);
            }
            Command::Archive | Command::ConfirmDelete => {
                if let Some(history) = chat.history(cx) {
                    self.back_to_history(window, cx);
                    history.apply((command == Command::Archive).then_some(true), window, cx);
                }
            }
        }
    }
}
