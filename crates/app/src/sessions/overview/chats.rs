use std::collections::HashSet;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, EntityId, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, relative,
};
use kernel::session::Item;

use super::Overview;
use super::room::{self, SessionTurn};
use crate::{chat, util};
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::segment;
use ui::{self, radius, space, text, theme, tree};

pub(super) fn block(
    chats: Vec<chat::SessionChat>,
    turns: &[SessionTurn],
    open_turns: &HashSet<(EntityId, (usize, usize))>,
    open_chats: &HashSet<EntityId>,
    cx: &Context<Overview>,
) -> impl IntoElement + use<> {
    let common_place = chats.first().and_then(|first| {
        chats
            .iter()
            .all(|c| c.tab.place == first.tab.place)
            .then(|| first.tab.place.clone())
    });
    let show_place = common_place.is_none();
    let rows = chats
        .into_iter()
        .enumerate()
        .map(|(i, tab)| row(i, tab, show_place, turns, open_turns, open_chats, cx))
        .collect::<Vec<_>>();
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(space::SM)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::MD)
                .child(super::section_label("overview.chats", "Chats", cx))
                .children(common_place.map(|place| {
                    ui::page::labeled("overview.chats.place", place)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_ellipsis_middle()
                        .text_size(text::label())
                        .text_color(theme(cx).muted)
                }))
                .child(
                    ui::quiet_button("overview.allChats", "All chats…", cx)
                        .test_support()
                        .h(segment::height())
                        .on_hint_click(|_, _, cx| {
                            let id = kernel::workspace::Workspace::get(cx)
                                .session_id()
                                .to_owned();
                            crate::search::session_chats(&id, cx);
                        }),
                ),
        )
        .when(rows.is_empty(), |d| {
            let note = "No chats in this session.";
            d.child(
                div()
                    .id("overview.chats.empty")
                    .test_support()
                    .aria_label(note)
                    .text_size(text::small())
                    .text_color(theme(cx).muted)
                    .child(note),
            )
        })
        .children(rows)
}

fn row(
    i: usize,
    item: chat::SessionChat,
    show_place: bool,
    turns: &[SessionTurn],
    open_turns: &HashSet<(EntityId, (usize, usize))>,
    open_chats: &HashSet<EntityId>,
    cx: &Context<Overview>,
) -> AnyElement {
    let t = theme(cx);
    let title = item.topic(cx).lines().next().unwrap_or_default();
    let state = item.state(cx);
    let chat::Tab { place, chat, .. } = &item.tab;
    let key = chat.as_ref().map(|chat| chat.entity_id());
    let expanded = key.is_some_and(|k| open_chats.contains(&k));
    let mine: Vec<_> = turns
        .iter()
        .enumerate()
        .filter(|(_, turn)| Some(turn.chat.entity_id()) == key)
        .collect();
    let chat = chat.as_ref().map(|chat| chat.read(cx));
    let preview = chat.and_then(|chat| {
        let snippet = |message: &str| {
            let line = message.trim_start().lines().next()?;
            Some(SharedString::from(util::clip(line.trim_end(), 256)))
        };
        chat.queued(cx)
            .first()
            .copied()
            .and_then(snippet)
            .or_else(|| {
                chat.feed(cx).rev().find_map(|(_, item)| match item {
                    Item::User(message) | Item::Text(message) => snippet(message),
                    _ => None,
                })
            })
    });
    let context = item.clone();
    let card = ui::pressable(("overview.chats.row", i))
        .role(Role::Button)
        .rounded(radius::ITEM)
        .hover(|s| s.bg(t.hover));
    let card = ui::titled(card, title.to_owned())
        .test_support()
        .aria_description(format!("{state:?} · {place}"))
        .flex_1()
        .min_w_0()
        .gap(space::SM)
        .px(space::SM)
        .py(space::XS)
        .child(div().flex_none().child(chat::state_icon(state, cx)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(text::small())
                .child(ui::chat_title(title, &[], cx).text_color(t.fg))
                .children(preview.map(|preview| {
                    div()
                        .id(("overview.chats.preview", i))
                        .test_support()
                        .aria_label(preview.clone())
                        .truncate()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(preview)
                })),
        )
        .when(show_place, |d| {
            d.child(
                ui::page::labeled(("overview.chats.place", i), place.clone())
                    .max_w(relative(0.4))
                    .truncate()
                    .text_ellipsis_middle()
                    .text_size(text::label())
                    .text_color(t.muted),
            )
        })
        .tab_index(0)
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .on_context_menu(move |cx| context.menu(cx))
        .on_hint_click(move |_, _, cx| item.open(cx));
    let toggle = key.filter(|_| !mine.is_empty()).map(|key| {
        let count = match mine.len() {
            1 => "1 turn".to_string(),
            c => format!("{c} turns"),
        };
        ui::pressable(("room.chat.turns", i))
            .test_support()
            .role(Role::Button)
            .aria_label(count.clone())
            .aria_expanded(expanded)
            .flex_none()
            .gap(space::XS)
            .px(space::SM)
            .text_size(text::label())
            .text_color(t.muted)
            .hover(|s| s.text_color(t.fg))
            .on_hint_click(cx.listener(move |this, _, _, cx| {
                if let Some(named) = this.named.as_mut()
                    && !named.expanded_chats.remove(&key)
                {
                    named.expanded_chats.insert(key);
                }
                cx.notify();
            }))
            .child(tree::chevron(expanded))
            .child(count)
    });
    div()
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::XS)
                .child(card)
                .children(toggle),
        )
        .when(expanded, |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .pl(space::MD)
                    .children(
                        mine.into_iter()
                            .map(|(ix, turn)| room::turn_card(ix, turn, open_turns, cx)),
                    ),
            )
        })
        .into_any_element()
}
