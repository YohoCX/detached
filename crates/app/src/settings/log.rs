//! The app log sheet: the last 200 errors and warnings, newest first, folded out on click.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::activity::{Activity, Level, Logged};
use kit::Tone;
use kit::basis::{code, column, row};
use kit::colors;
use kit::controls::{button, copy, dot};
use kit::patterns::{empty, list_row, sheet};
use kit::tokens::{radius, space};

const LIMIT: usize = detached_core::app_log::MAX_ENTRIES;

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

pub(super) struct LogSheet {
    open: Option<u64>,
    close: Close,
    _activity: Subscription,
}

pub(super) fn sheet_view(
    close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &mut App,
) -> Entity<LogSheet> {
    let close = Rc::new(close);
    cx.new(|cx| LogSheet {
        open: None,
        close,
        _activity: cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
    })
}

fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_else(|| text.trim())
}

fn level_tone(level: Level) -> (Option<Tone>, &'static str) {
    match level {
        Level::Error => (Some(Tone::Bad), "Error"),
        Level::Warn => (Some(Tone::Waits), "Warning"),
        Level::Info => (None, "Info"),
    }
}

impl LogSheet {
    fn entry_rows(
        &self,
        ix: usize,
        entry: &Logged,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (tone, level_name) = level_tone(entry.level);
        let summary = first_line(&entry.text);
        let time = if entry.at > 0 {
            crate::util::at(entry.at, now)
        } else {
            String::new()
        };
        let aside = if entry.count > 1 {
            format!("×{}  {time}", entry.count).trim().to_owned()
        } else {
            time
        };
        let key = entry.first;
        let opened = self.open == Some(key);
        let item = list_row(("settings.log.row", ix), summary.to_owned())
            .tip(summary.to_owned())
            .when_some(tone, |r, t| r.leading(dot(t, level_name)))
            .when(!aside.is_empty(), |r| r.aside(aside))
            .picked(opened)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open = (this.open != Some(key)).then_some(key);
                cx.notify();
            }));
        if !opened {
            return item.into_any_element();
        }
        let c = colors(cx);
        let detail = row()
            .w_full()
            .items_start()
            .gap(space::SM)
            .my(space::XS)
            .pl(space::CARD)
            .pr(space::SM)
            .py(space::MD)
            .rounded(radius::CARD)
            .bg(c.code)
            .text_color(c.t1)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(code(entry.text.clone()).wraps()),
            )
            .child(copy(("settings.log.copy", ix), "Copy", entry.text.clone()));
        column()
            .w_full()
            .gap_0()
            .child(item)
            .child(detail)
            .into_any_element()
    }
}

impl Render for LogSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let activity = Activity::global(cx).read(cx);
        let loaded = activity.log_loaded();
        let entries: Vec<Logged> = activity.log.iter().rev().take(LIMIT).cloned().collect();
        let close = self.close.clone();
        let modal = sheet("settings.log.sheet", "Log", move |w, cx| close(w, cx)).wide();
        let modal = if entries.is_empty() {
            modal.child(empty(if loaded {
                "Nothing has gone wrong."
            } else {
                "Loading…"
            }))
        } else {
            let now = crate::util::now();
            let rows: Vec<_> = entries
                .iter()
                .enumerate()
                .map(|(ix, entry)| self.entry_rows(ix, entry, now, cx))
                .collect();
            let clear = button("settings.log.clear", "Clear")
                .on_click(|_, _, cx| Activity::global(cx).update(cx, |a, cx| a.clear_log(cx)));
            modal
                .child(column().w_full().gap_0().children(rows))
                .act(clear)
        };
        div()
            .on_key_down(|e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                }
            })
            .child(modal)
    }
}
