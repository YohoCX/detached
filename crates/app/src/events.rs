//! The Events page: every error, warning and note the app has shown, grouped by day.

mod api;

pub use api::*;

use std::collections::BTreeMap;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, ElementId, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder,
};
use kernel::activity::{Activity, Level, Logged};
use kernel::workspace::Workspace;
use kit::basis::{code, column, row, tiny};
use kit::controls::{button, copy, dot};
use kit::patterns::{ListRow, empty, list_row, page, section};
use kit::tokens::{radius, space, width};
use kit::{Tone, colors};

use crate::actions::{self, Group, Registration};
use crate::pages;

pub fn register(cx: &mut App) -> Vec<Registration> {
    vec![actions::register(
        cx,
        "panel.events",
        "Events",
        Group::View,
        |w, cx| crate::pages::open(crate::pages::EVENTS, w, cx),
    )]
}

fn level_tone(level: Level) -> (Option<Tone>, &'static str) {
    match level {
        Level::Error => (Some(Tone::Bad), "Error"),
        Level::Warn => (Some(Tone::Waits), "Warning"),
        Level::Info => (None, "Info"),
    }
}

fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_else(|| text.trim())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Day {
    year: i32,
    month: i32,
    day: i32,
}

fn local_day(t: i64) -> Day {
    let tm = detached_core::os::local(t);
    Day {
        year: tm.tm_year + 1900,
        month: tm.tm_mon,
        day: tm.tm_mday,
    }
}

fn prev_day(d: Day) -> Day {
    if d.day > 1 {
        return Day {
            day: d.day - 1,
            ..d
        };
    }
    let (year, month) = if d.month == 0 {
        (d.year - 1, 11)
    } else {
        (d.year, d.month - 1)
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let day = match month {
        1 if leap => 29,
        1 => 28,
        3 | 5 | 8 | 10 => 30,
        _ => 31,
    };
    Day { year, month, day }
}

fn day_label(day: Day, today: Day) -> String {
    if day == today {
        return "Today".into();
    }
    if day == prev_day(today) {
        return "Yesterday".into();
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS[day.month.clamp(0, 11) as usize];
    if day.year == today.year {
        format!("{month} {}", day.day)
    } else {
        format!("{month} {}, {}", day.day, day.year)
    }
}

fn clock_time(at: i64) -> String {
    if at <= 0 {
        return String::new();
    }
    crate::util::when(at)
        .rsplit_once(", ")
        .map_or_else(String::new, |(_, time)| time.to_owned())
}

fn subject_names(cx: &App) -> Vec<String> {
    let w = Workspace::get(cx);
    let mut names: Vec<String> = w
        .repos()
        .iter()
        .map(|r| r.name.clone())
        .chain(
            w.sessions()
                .iter()
                .filter(|s| s.visible())
                .map(|s| s.name.clone()),
        )
        .filter(|n| !n.is_empty())
        .collect();
    names.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    names.dedup();
    names
}

fn split_subject<'a>(first: &'a str, names: &'a [String]) -> (&'a str, Option<&'a str>) {
    for name in names {
        if let Some(rest) = first.strip_prefix(name.as_str())
            && let Some(rest) = rest.strip_prefix(": ").or_else(|| rest.strip_prefix(" · "))
            && !rest.trim().is_empty()
        {
            return (rest.trim(), Some(name.as_str()));
        }
    }
    (first, None)
}

/// The whole of a row's text under it; `foot` is what can be done with it.
pub(crate) fn opened(
    name: &'static str,
    row_ix: usize,
    text: String,
    foot: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let c = colors(cx);
    let id = |part: &str| (SharedString::from(format!("{name}.{part}")), row_ix);
    let body = row()
        .w_full()
        .items_start()
        .gap(space::SM)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(code(text.clone()).wraps()),
        )
        .child(copy(id("copy"), "Copy", text.clone()));
    column()
        .id(id("detail"))
        .test_support()
        .role(Role::Group)
        .aria_label(text)
        .w_full()
        .gap(space::MD)
        .my(space::XS)
        .pl(space::CARD)
        .pr(space::SM)
        .py(space::MD)
        .rounded(radius::CARD)
        .bg(c.code)
        .text_color(c.t1)
        .child(body)
        .children(foot)
        .into_any_element()
}

/// The rows under a name, with `opened` after the row it belongs to.
pub(crate) fn rows_with(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    mut rows: Vec<ListRow>,
    opened: Option<(usize, AnyElement)>,
) -> AnyElement {
    let Some((at, opened)) = opened else {
        return section(id, name).rows(rows).into_any_element();
    };
    let after = rows.split_off(at + 1);
    column()
        .w_full()
        .gap_0()
        .child(section(id, name).rows(rows))
        .child(opened)
        .children(after)
        .into_any_element()
}

fn view(above: Above, cx: &mut App) -> AnyView {
    cx.new(|cx| Events {
        above,
        open: None,
        _activity: cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
        _workspace: Workspace::observe(cx, |_, cx| cx.notify()),
    })
    .into()
}

struct Events {
    above: Above,
    /// The `Logged::first` id of the open row, if any.
    open: Option<u64>,
    _activity: Subscription,
    _workspace: Subscription,
}

impl Events {
    fn event_row(
        &self,
        row_ix: usize,
        entry: &Logged,
        subjects: &[String],
        cx: &mut Context<Self>,
    ) -> ListRow {
        let (tone, level_name) = level_tone(entry.level);
        let (summary, place) = split_subject(first_line(&entry.text), subjects);
        let time = clock_time(entry.at);
        let mut end = row().flex_none().gap(space::SM);
        if let Some(place) = place {
            end = end.child(
                div()
                    .min_w_0()
                    .max_w(width::letters(12))
                    .child(tiny(place.to_owned()).dim()),
            );
        }
        if entry.count > 1 {
            end = end.child(
                div()
                    .id(("events.count", row_ix))
                    .test_support()
                    .aria_label(format!("{} times", entry.count))
                    .flex_none()
                    .child(tiny(format!("×{}", entry.count)).dim()),
            );
        }
        if !time.is_empty() {
            end = end.child(div().flex_none().child(tiny(time).dim()));
        }
        let key = entry.first;
        let opened = self.open == Some(key);
        let this = cx.weak_entity();
        list_row(("events.row", row_ix), summary.to_owned())
            .when_some(tone, |r, t| {
                r.leading(
                    div()
                        .id(("events.dot", row_ix))
                        .test_support()
                        .aria_label(level_name)
                        .child(dot(t, level_name)),
                )
            })
            .trailing(end)
            .picked(opened)
            .on_click(move |_, _, cx| {
                this.update(cx, |e, cx| {
                    e.open = if e.open == Some(key) { None } else { Some(key) };
                    cx.notify();
                })
                .ok();
            })
    }

    fn day_section(
        &self,
        day_ix: usize,
        heading: String,
        entries: &[Logged],
        row_ix: &mut usize,
        subjects: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let start = *row_ix;
        *row_ix += entries.len();
        let open_at = self
            .open
            .and_then(|key| entries.iter().position(|e| e.first == key));
        let rows = entries
            .iter()
            .enumerate()
            .map(|(offset, entry)| self.event_row(start + offset, entry, subjects, cx))
            .collect();
        let opened = open_at.map(|at| {
            let text = entries[at].text.clone();
            (at, opened("events", start + at, text, None, cx))
        });
        rows_with(("events.day", day_ix), heading, rows, opened)
    }
}

impl Render for Events {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let activity = Activity::global(cx);
        let (entries, last, unread_last) = {
            let s = activity.read(cx);
            let last = s.log.last().map(|e| e.id);
            let unread_last = (s.unread > 0 && pages::is_open(pages::EVENTS, window, cx))
                .then(|| s.log.iter().rfind(|e| e.unread).map(|e| e.id))
                .flatten();
            (s.log.clone(), last, unread_last)
        };
        if let Some(last) = unread_last {
            let activity = activity.clone();
            // Notify the status bar after the rows have been drawn.
            cx.defer(move |cx| activity.update(cx, |a, cx| a.read_log_through(None, last, cx)));
        }
        let this = cx.weak_entity();
        let above = column()
            .relative()
            .child(ui::anchor("events"))
            .child(self.above.view.clone());
        let mut view = page("events", "Events");
        if let Some(last) = last {
            view = view.action(button("events.clear", "Clear").quiet().on_click(
                move |_, _, cx| {
                    Activity::global(cx).update(cx, |a, cx| a.clear_log_through(None, last, cx));
                    this.update(cx, |e, cx| {
                        e.open = None;
                        cx.notify();
                    })
                    .ok();
                },
            ));
        }
        let quiet = !(self.above.any)(cx);
        if entries.is_empty() {
            let nothing = "Nothing has gone wrong.";
            let line = div().id("events.empty").test_support().aria_label(nothing);
            let line = quiet.then(|| line.w_full().child(empty(nothing)));
            return view.child(above.children(line));
        }
        let today = local_day(crate::util::now());
        let mut by_day: BTreeMap<std::cmp::Reverse<Day>, Vec<Logged>> = BTreeMap::new();
        for entry in entries.into_iter().rev() {
            by_day
                .entry(std::cmp::Reverse(local_day(entry.at)))
                .or_default()
                .push(entry);
        }
        for list in by_day.values_mut() {
            list.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.id.cmp(&a.id)));
        }
        let subjects = subject_names(cx);
        let mut row_ix = 0usize;
        let sections: Vec<AnyElement> = by_day
            .into_iter()
            .enumerate()
            .map(|(day_ix, (std::cmp::Reverse(day), list))| {
                let heading = day_label(day, today);
                self.day_section(day_ix, heading, &list, &mut row_ix, &subjects, cx)
            })
            .collect();
        view.child(above).children(sections)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_day_labels_across_boundaries() {
        let d = |year, month, day| Day { year, month, day };
        assert_eq!(day_label(d(2026, 2, 1), d(2026, 2, 1)), "Today");
        assert_eq!(day_label(d(2026, 1, 28), d(2026, 2, 1)), "Yesterday");
        assert_eq!(day_label(d(2024, 1, 29), d(2024, 2, 1)), "Yesterday");
        assert_eq!(day_label(d(2025, 11, 31), d(2026, 0, 1)), "Yesterday");
        assert_eq!(day_label(d(2026, 1, 14), d(2026, 2, 1)), "Feb 14");
        assert_eq!(day_label(d(2025, 11, 30), d(2026, 0, 1)), "Dec 30, 2025");
    }

    #[test]
    fn splits_known_subject_prefix_and_keeps_unknown_prefixes() {
        let names = vec!["group/api".into(), "api".into(), "Renewal".into()];
        assert_eq!(
            split_subject("api: push rejected", &names),
            ("push rejected", Some("api"))
        );
        assert_eq!(
            split_subject("group/api: diverged", &names),
            ("diverged", Some("group/api"))
        );
        assert_eq!(
            split_subject("Renewal · check failed", &names),
            ("check failed", Some("Renewal"))
        );
        assert_eq!(
            split_subject("fatal: not a git repo", &names),
            ("fatal: not a git repo", None)
        );
        assert_eq!(first_line("\n  First line  \nSecond"), "First line");
    }
}
