//! What other verticals and tests call on `events`.

use gpui_kit::{App, IntoElement, ParentElement, Styled, Window};
use kernel::activity::{Activity, Level};
use kit::basis::{code, column, row as line, tiny};
use kit::controls::dot;
use kit::tokens::space;
use ui::Screen;

use super::{level_tone, parse_row_id, screen_rows};
use crate::dock;

pub const SCREEN_ID: &str = "events.screen";

pub fn open_screen(window: &mut Window, cx: &mut App) {
    let activity = Activity::global(cx);
    let screen = Screen::new(SCREEN_ID, "Events")
        .action("panel.events")
        .empty("Nothing has gone wrong.")
        .open_label("Copy")
        .section("All", |cx| screen_rows(None, cx))
        .section("Errors", |cx| screen_rows(Some(Level::Error), cx))
        .section("Warnings", |cx| screen_rows(Some(Level::Warn), cx))
        .detail(|row, _, cx| {
            let now = crate::util::now();
            let (filter, id) = parse_row_id(&row.id);
            let activity = Activity::global(cx);
            let (entry, unread_last) = {
                let s = activity.read(cx);
                let entry = id.and_then(|id| s.log.iter().find(|e| e.id == id).cloned());
                let unread_last = (s.unread > 0).then(|| {
                    s.log
                        .iter()
                        .rfind(|e| e.unread && e.matches(filter))
                        .map(|e| e.id)
                });
                (entry, unread_last.flatten())
            };
            if let Some(last) = unread_last {
                cx.defer(move |cx| {
                    activity.update(cx, |a, cx| a.read_log_through(filter, last, cx));
                });
            }
            let Some(e) = entry else {
                return tiny(row.label.clone()).dim().into_any_element();
            };
            let (tone, level_name) = level_tone(e.level);
            let head = line()
                .gap(space::SM)
                .children(tone.map(|t| dot(t, level_name)))
                .child(tiny(level_name).dim())
                .child(tiny("·").dim())
                .child(tiny(crate::util::age(now - e.at)).dim());
            column()
                .gap(space::MD)
                .child(head)
                .child(code(e.text).wraps())
                .into_any_element()
        })
        .key("x", "Clear", |row, _, cx| {
            let (filter, _) = parse_row_id(&row.id);
            Activity::global(cx).update(cx, |a, cx| {
                if let Some(last) = a.log.last().map(|e| e.id) {
                    a.clear_log_through(filter, last, cx);
                }
            });
        })
        .open_tab("Open as tab", |window, cx| {
            ui::overlay::close(window, cx);
            dock::open("events", window, cx);
        })
        .watch(&activity);
    ui::screen::toggle(screen, window, cx);
    if ui::overlay::of(window, cx).is_some_and(|o| o.read(cx).active() == Some(SCREEN_ID)) {
        let last = activity.read(cx).log.last().map(|e| e.id);
        if let Some(last) = last {
            activity.update(cx, |a, cx| a.read_log_through(None, last, cx));
        }
    }
}
