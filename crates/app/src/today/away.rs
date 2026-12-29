//! What finished or failed while nobody looked.

use gpui_kit::{App, Entity, IntoElement, SharedString};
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

fn of_chat(entity: &Entity<chat::Chat>, since: i64, cx: &App) -> Option<News> {
    let chat = entity.read(cx);
    let (_, mission) = chat.owner()?;
    let done = matches!(chat.state(cx), chat::State::Done | chat::State::Stopped);
    let at = chat.current()?.read(cx).last_run()?.finished_at_ms;
    let seen = chat.scope().ui_key("sidebar.reviewed", &[mission]);
    let read = ui_state::get::<i64>(&seen, cx).is_some_and(|read| read >= at);
    (done && !read && at / 1000 >= since).then(|| News {
        chat: entity.clone(),
        at,
        seen,
    })
}

fn news(cx: &App) -> Vec<News> {
    let Some(since) = ui_state::get::<i64>(SINCE, cx) else {
        return vec![];
    };
    let chats = kernel::chat::all(Workspace::get(cx).scope().id(), cx);
    let mut all: Vec<_> = chats.filter_map(|chat| of_chat(chat, since, cx)).collect();
    all.sort_by_key(|n| std::cmp::Reverse(n.at));
    all
}

/// Marks these as read; once nothing is left in any workspace, what ends from now on is no news.
fn read(news: &[(String, i64)], cx: &mut App) {
    // The latest comes first, and a mission with several chats keeps that one.
    for (seen, at) in news.iter().rev() {
        ui_state::set(seen, *at, cx);
    }
    let since = ui_state::get::<i64>(SINCE, cx).unwrap_or_default();
    let mut all = kernel::chat::locals(cx).chain(kernel::chat::mirrors(cx));
    let left = all.any(|chat| of_chat(chat, since, cx).is_some());
    drop(all);
    if !left {
        ui_state::set(SINCE, None::<i64>, cx);
    }
}

fn said(chat: &chat::Chat, cx: &App) -> String {
    chat::last_words(chat, cx).unwrap_or_else(|| "Finished".into())
}

fn line(news: &News, cx: &App) -> ListRow {
    let chat = news.chat.read(cx);
    let (own, open) = ([(news.seen.clone(), news.at)], news.chat.clone());
    list_row(
        SharedString::from(format!("today.away.{}", chat.id())),
        chat_session(chat, cx),
    )
    .under(said(chat, cx))
    .leading(mark(State::Quiet))
    .aside(util::ago(news.at / 1000, util::now()))
    .on_click(move |_, _, cx| {
        read(&own, cx);
        chat::show_chat(&open, cx);
    })
}

pub(super) fn section_of(cx: &App) -> Option<impl IntoElement + use<>> {
    let news = news(cx);
    let rows: Vec<_> = news.iter().map(|n| line(n, cx)).collect();
    let all: Vec<_> = news.into_iter().map(|n| (n.seen, n.at)).collect();
    (!rows.is_empty()).then(|| {
        section("today.away", "While you were away")
            .rows(rows)
            .action(button("today.away.read", "Mark as read").quiet().on_click(
                move |_, window, cx| {
                    read(&all, cx);
                    window.refresh();
                },
            ))
    })
}
