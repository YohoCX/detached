mod state;

use gpui_kit::base::{FocusTrapElement, TestSupportExt};
use gpui_kit::{
    App, Context, Div, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    Modifiers, ParentElement, Role, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};

use super::{Item, Mode, Palette, Row, Search, Workspace};
use crate::chat::SessionChat;
use ui::key_hints::HintClick;
use ui::{self, radius, space, text};

use state::Command;
pub(super) use state::Selection;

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
            Self::Open => "Open conversation",
            Self::Archive => "Archive conversation",
            Self::Delete => "Delete conversation…",
            Self::End => "End chat",
            Self::Back if confirming => "Cancel",
            Self::Back => "Back to chat history",
            Self::ConfirmDelete => "Delete",
            Self::Rename => "Rename conversation…",
        }
    }
}

pub(super) struct Page {
    confirming: bool,
    return_to_button: bool,
    focus: FocusHandle,
    buttons: [FocusHandle; 7],
}

impl Page {
    fn commands(&self, chat: &SessionChat, cx: &App) -> Vec<Command> {
        let history = chat.history(cx);
        Command::choices(
            self.confirming,
            history.as_ref().is_some_and(|h| h.enabled),
            history.is_some_and(|h| h.renamable),
            chat.can_end(),
        )
    }
}

pub(super) fn menu_key(event: &KeyDownEvent) -> bool {
    let key = &event.keystroke;
    (key.key == "f10" && key.modifiers == Modifiers::shift())
        || (key.key == "menu" && !key.modifiers.modified())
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

    pub(super) fn open_history_actions(
        &mut self,
        key: &ChatKey,
        return_to_button: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.in_chat_history(cx) {
            return;
        }
        let keys: Vec<_> = self
            .rows(window, cx)
            .iter()
            .filter_map(|r| r.item.chat_key(cx))
            .collect();
        let Some(i) = keys.iter().position(|k| k == key) else {
            return;
        };
        self.sel = i;
        self.history_selection = Selection::at(&keys, i);
        let buttons = std::array::from_fn(|_| cx.focus_handle().tab_stop(true));
        window.focus(&buttons[Command::Open as usize], cx);
        self.history_page = Some(Page {
            confirming: false,
            return_to_button,
            focus: cx.focus_handle(),
            buttons,
        });
        cx.notify();
    }

    fn back_to_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let button = self.history_page.take().map_or_else(
            || self.history_action_focus.is_focused(window),
            |page| page.return_to_button,
        );
        self.mouse = Some(window.mouse_position());
        self.scroll
            .scroll_to_item(self.sel, gpui_kit::ScrollStrategy::Nearest);
        if button && self.history_selection.is_some() {
            window.focus(&self.history_action_focus, cx);
        } else {
            self.input.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn restore_history_selection(
        &mut self,
        rows: &[Row],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keys: Vec<_> = rows.iter().filter_map(|r| r.item.chat_key(cx)).collect();
        let at = self.history_selection.as_ref().map_or_else(
            || self.sel.min(keys.len().saturating_sub(1)),
            |selection| selection.restore(&keys, self.sel),
        );
        if self.sel != at {
            self.sel = at;
            self.scroll
                .scroll_to_item(at, gpui_kit::ScrollStrategy::Nearest);
        }
        let lost = self
            .history_selection
            .as_ref()
            .is_some_and(|s| Some(&s.key) != keys.get(at));
        self.history_selection = Selection::at(&keys, at);
        if lost {
            self.back_to_history(window, cx);
        }
    }

    fn history_command(
        &mut self,
        key: &ChatKey,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.in_chat_history(cx)
            || self
                .history_selection
                .as_ref()
                .is_none_or(|s| &s.key != key)
        {
            return;
        }
        let Some(item) = self
            .rows(window, cx)
            .into_iter()
            .map(|r| r.item)
            .find(|item| item.chat_key(cx).as_ref() == Some(key))
        else {
            return self.back_to_history(window, cx);
        };
        let Item::Chat(_, _, ref chat) = item else {
            return;
        };
        let Some(page) = &mut self.history_page else {
            return;
        };
        if !page.commands(chat, cx).contains(&command) {
            return;
        }
        match command {
            Command::Open => self.choose_item(item, window, cx),
            Command::Back => self.back_to_history(window, cx),
            Command::Delete => {
                page.confirming = true;
                window.focus(&page.buttons[Command::Back as usize], cx);
                cx.notify();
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

    pub(super) fn history_dialog(
        &self,
        page: &Page,
        row: &Row,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Item::Chat(title, owner, chat) = &row.item else {
            return div();
        };
        let title = title.lines().next().unwrap_or_default().to_owned();
        let key = ChatKey::new(chat, cx);
        let commands = page.commands(chat, cx);
        if page.buttons.iter().any(|b| b.is_focused(window))
            && !commands
                .iter()
                .any(|c| page.buttons[*c as usize].is_focused(window))
        {
            window.focus(&page.buttons[commands[0] as usize], cx);
        }
        let selected = ui::theme(cx).popover_selected;
        let buttons = commands.iter().copied().enumerate().map(|(i, command)| {
            let key = key.clone();
            let id = ("palette.history.action", i);
            let label = command.label(page.confirming);
            let button = if command == Command::ConfirmDelete {
                ui::danger_button(id, label, cx)
            } else {
                ui::quiet_button(id, label, cx)
            };
            button
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .track_focus(&page.buttons[command as usize])
                .tab_index(0)
                .focus(|b| b.bg(selected).shadow(vec![ui::marker(cx)]))
                .on_hint_click(
                    cx.listener(move |this, _, w, cx| this.history_command(&key, command, w, cx)),
                )
        });
        let mut body = div()
            .flex()
            .flex_col()
            .gap(space::SM)
            .p(space::LG)
            .child(
                div()
                    .text_size(text::small())
                    .text_color(ui::theme(cx).muted)
                    .child(owner.clone()),
            )
            .when(page.confirming, |d| d.child("Delete this conversation?"))
            .child(
                div()
                    .id("palette.history.title")
                    .test_support()
                    .aria_label(title.clone())
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.clone()),
            );
        if page.confirming
            && let Some(note) = chat.history(cx).and_then(|h| h.delete_note())
        {
            body = body.child(
                div()
                    .id("palette.history.note")
                    .test_support()
                    .aria_label(note.clone())
                    .child(note),
            );
        }
        let choices = div()
            .px(space::LG)
            .py(space::MD)
            .flex()
            .gap(space::XS)
            .map(|d| {
                if page.confirming {
                    d.flex_wrap().justify_end()
                } else {
                    d.flex_col()
                }
            })
            .children(buttons)
            .into_any_element();
        let dialog = div()
            .id("palette.history")
            .test_support()
            .role(if page.confirming {
                Role::AlertDialog
            } else {
                Role::Dialog
            })
            .aria_label(title)
            .track_focus(&page.focus)
            .tab_group()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .child(ui::pinned(body, choices, cx))
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                let key = event.keystroke.key.as_str();
                if key == "escape" || menu_key(event) {
                    this.back_to_history(w, cx);
                } else if matches!(key, "up" | "down") && !event.keystroke.modifiers.modified() {
                    let Some(page) = &this.history_page else {
                        return;
                    };
                    let n = commands.len();
                    let at = commands
                        .iter()
                        .position(|c| page.buttons[*c as usize].is_focused(w))
                        .unwrap_or(0);
                    let next = if key == "up" { at + n - 1 } else { at + 1 };
                    w.focus(&page.buttons[commands[next % n] as usize], cx);
                } else {
                    return;
                }
                w.prevent_default();
                cx.stop_propagation();
            }));
        let palette = cx.weak_entity();
        ui::modal(
            ui::overlay::size::SHEET.min(window.viewport_size().width * 0.9),
            0.12,
            radius::PALETTE,
            move |w, cx| {
                _ = palette.update(cx, |this, cx| this.back_to_history(w, cx));
            },
            dialog.focus_trap("palette.history", &page.focus),
            None,
            window,
            cx,
        )
    }
}
