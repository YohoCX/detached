//! What finished or failed while nobody looked.

use gpui_kit::{App, Entity, IntoElement, SharedString};
use kernel::session::Item;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::controls::{State, button, mark};
use kit::patterns::{ListRow, list_row, section};

use super::work::chat_session;
use crate::{chat, util};

/// When the window was last left, in seconds; none while it is in use.
const LEFT: &str = "today.left";
/// Since when the news is told.
const SINCE: &str = "today.since";
const LONG: i64 = 30 * 60;

/// Notes when the person leaves and comes back.
pub(super) fn activated(active: bool, cx: &mut App) {
    let left = ui_state::get::<i64>(LEFT, cx);
    match (active, left) {
        (false, None) => ui_state::set(LEFT, util::now(), cx),
        (true, Some(at)) => {
            ui_state::set(LEFT, None::<i64>, cx);
            if util::now() - at >= LONG {
                ui_state::set(SINCE, at, cx);
            }
        }
        _ => {}
    }
}

struct News {
    chat: Entity<chat::Chat>,
    at: i64,
    seen: String,
}

fn news(cx: &App) -> Vec<News> {
    let Some(since) = ui_state::get::<i64>(SINCE, cx) else {
        return vec![];
    };
    let scope = Workspace::get(cx).scope().id();
    let chats = kernel::chat::all(scope, cx).filter_map(|entity| {
        let chat = entity.read(cx);
        let (_, mission) = chat.owner()?;
        let done = matches!(chat.state(cx), chat::State::Done | chat::State::Stopped);
        let at = chat.current()?.read(cx).last_run()?.finished_at_ms;
        let seen = scope.ui_key("sidebar.reviewed", &[mission]);
        let read = ui_state::get::<i64>(&seen, cx).is_some_and(|read| read >= at);
        (done && !read && at / 1000 >= since).then(|| News {
            chat: entity.clone(),
            at,
            seen,
        })
    });
    let mut all: Vec<_> = chats.collect();
    all.sort_by_key(|n| std::cmp::Reverse(n.at));
    all
}

fn said(chat: &chat::Chat, cx: &App) -> String {
    let last = chat.feed(cx).rev().find_map(|(_, item)| match item {
        Item::Text(text) if !text.trim().is_empty() => Some(util::first_line(text.trim())),
        _ => None,
    });
    let topic = || chat.topic(cx).map(util::first_line);
    util::clip(
        &last.or_else(topic).unwrap_or_else(|| "Finished".into()),
        160,
    )
}

fn line(news: &News, cx: &App) -> ListRow {
    let chat = news.chat.read(cx);
    let (seen, at, open) = (news.seen.clone(), news.at, news.chat.clone());
    list_row(
        SharedString::from(format!("today.away.{}", chat.id())),
        chat_session(chat, cx),
    )
    .under(said(chat, cx))
    .leading(mark(State::Quiet))
    .aside(util::ago(news.at / 1000, util::now()))
    .on_click(move |_, _, cx| {
        ui_state::set(&seen, at, cx);
        chat::show_chat(&open, cx);
    })
}

pub(super) fn section_of(cx: &App) -> Option<impl IntoElement + use<>> {
    let news = news(cx);
    let rows: Vec<_> = news.iter().map(|n| line(n, cx)).collect();
    (!rows.is_empty()).then(|| {
        section("today.away", "While you were away")
            .rows(rows)
            .action(
                button("today.away.read", "Mark as read")
                    .quiet()
                    .on_click(|_, window, cx| {
                        ui_state::set(SINCE, None::<i64>, cx);
                        window.refresh();
                    }),
            )
    })
}
