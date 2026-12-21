//! What other verticals and tests call on `events`.

use gpui_kit::{App, IntoElement, ParentElement, Styled, Window, div};
use kernel::activity::{Activity, Level};
use ui::{self, Screen, space, text, theme};

use super::{level_signal, parse_row_id, screen_rows};
use crate::dock;

pub const SCREEN_ID: &str = "events.screen";

pub fn open_screen(window: &mut Window, cx: &mut App) {
    let activity = Activity::global(cx);
    let screen = Screen::new(SCREEN_ID, "Events")
        .action("panel.events")
        .empty("The event log is empty. It shows events from the current run.")
        .open_label("Copy")
        .section("All", |cx| screen_rows(None, cx))
        .section("Errors", |cx| screen_rows(Some(Level::Error), cx))
        .section("Warnings", |cx| screen_rows(Some(Level::Warn), cx))
        .detail(|row, _, cx| {
            let t = theme(cx);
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
                return div()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(row.label.clone())
                    .into_any_element();
            };
            let (signal, level_name) = level_signal(e.level);
            div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(ui::signal_dot(signal, cx))
                        .child(level_name)
                        .child("·")
                        .child(crate::util::age(now - e.at)),
                )
                .child(
                    div()
                        .whitespace_normal()
                        .font_family(ui::theme::mono(cx))
                        .text_size(text::small())
                        .text_color(t.fg)
                        .child(e.text),
                )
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
