//! The Events app: every error and warning the app has shown, newest first.

use std::rc::Rc;

use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClipboardItem, Context, Entity, InteractiveElement,
    IntoElement, ListState, ParentElement, PromptLevel, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, list, px,
};

use crate::actions::{self, Group, Registration};
use crate::dock::{self, AppSpec};
use kernel::activity::{Activity, Level};
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer};
use ui::{self, DrawnMenu, Icon, Menu, Row, Screen, Signal, space, text, theme};

pub const SCREEN_ID: &str = "events.screen";

pub fn register(cx: &mut App) -> Vec<Registration> {
    let events = AppSpec {
        name: "events",
        id: "bottom.Events",
        title: "Events",
        action: Some("panel.events"),
        view: |_, cx| view(cx),
        shown: None,
        repo: None,
    };
    dock::register_app(cx, events);
    vec![actions::register(
        cx,
        "panel.events",
        "Events",
        Group::View,
        open_screen,
    )]
}

fn level_signal(level: Level) -> (Signal, &'static str) {
    match level {
        Level::Error => (Signal::Fail, "Error"),
        Level::Warn => (Signal::Wait, "Warning"),
        Level::Info => (Signal::Neutral, "Info"),
    }
}

fn copy_event(text: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    Activity::global(cx).update(cx, |a, cx| a.say("Copied event", false, cx));
}

fn event_detail_screen(level: Level, body: String) -> Screen {
    let (signal, level_name) = level_signal(level);
    let copy_body = body.clone();
    Screen::new("events.detail", format!("{level_name} event"))
        .open_label("Copy")
        .section("Actions", move |_| {
            let text_all = copy_body.clone();
            let mut rows = vec![
                Row::new("Copy message")
                    .signal(signal)
                    .open(move |_, cx| copy_event(text_all.clone(), cx)),
                Row::new("Open Events tab").open(|window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open("events", window, cx);
                }),
            ];
            for line in copy_body.lines().filter(|l| !l.trim().is_empty()) {
                let text_line = line.to_owned();
                rows.push(
                    Row::new(text_line.clone())
                        .open(move |_, cx| copy_event(text_line.clone(), cx)),
                );
            }
            rows
        })
        .detail(move |_, _, cx| {
            let t = theme(cx);
            div()
                .whitespace_normal()
                .font_family(ui::theme::mono(cx))
                .text_size(text::small())
                .text_color(t.fg)
                .child(body.clone())
                .into_any_element()
        })
}

fn peek_event(level: Level, body: String, window: &mut Window, cx: &mut App) {
    let (signal, level_name) = level_signal(level);
    let layer = Layer::new(
        "events.peek",
        format!("{level_name} event"),
        Kind::peek(),
        move |_, cx| {
            let t = theme(cx);
            div()
                .id("events.peek")
                .test_support()
                .p(space::XL)
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .child(ui::signal_dot(signal, cx))
                        .child(
                            div()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(level_name),
                        ),
                )
                .child(
                    div()
                        .whitespace_normal()
                        .font_family(ui::theme::mono(cx))
                        .text_size(text::small())
                        .text_color(t.fg)
                        .child(body.clone()),
                )
                .into_any_element()
        },
    )
    .on_key(|e, window, cx| {
        if e.keystroke.key == "space" && !e.keystroke.modifiers.modified() {
            ui::overlay::back(window, cx);
            true
        } else {
            false
        }
    });
    if let Some(overlay) = ui::overlay::of(window, cx) {
        overlay.update(cx, |o, cx| o.open(layer, window, cx));
    }
}

fn row_id(filter: Option<Level>, id: u64) -> String {
    let prefix = match filter {
        None => "all",
        Some(Level::Error) => "error",
        Some(Level::Warn) => "warn",
        Some(Level::Info) => "info",
    };
    format!("{prefix}:{id}")
}

fn parse_row_id(raw: &str) -> (Option<Level>, Option<u64>) {
    let (prefix, id) = raw.split_once(':').unwrap_or(("all", raw));
    let filter = match prefix {
        "error" => Some(Level::Error),
        "warn" => Some(Level::Warn),
        "info" => Some(Level::Info),
        _ => None,
    };
    (filter, id.parse().ok())
}

fn screen_rows(filter: Option<Level>, cx: &App) -> Vec<Row> {
    let s = Activity::global(cx).read(cx);
    let now = crate::util::now();
    s.log
        .iter()
        .rev()
        .filter(|e| e.matches(filter))
        .map(|e| {
            let (signal, level_name) = level_signal(e.level);
            let first = e.text.lines().next().unwrap_or(&e.text).trim().to_owned();
            let full = e.text.clone();
            let open_text = full.clone();
            let peek_text = full.clone();
            let drill_text = full.clone();
            let menu_text = full.clone();
            let level = e.level;
            let last_id = s.log.last().map_or(e.id, |last| last.id);
            Row::new(first)
                .id(row_id(filter, e.id))
                .meta(crate::util::age(now - e.at))
                .search(format!("{level_name} {full}"))
                .signal(signal)
                .open(move |_, cx| copy_event(open_text.clone(), cx))
                .peek(move |window, cx| peek_event(level, peek_text.clone(), window, cx))
                .drill(move |_, _| event_detail_screen(level, drill_text.clone()))
                .menu(move |_| {
                    let copy = menu_text.clone();
                    Menu::default()
                        .item("Copy message", move |_, cx| copy_event(copy.clone(), cx))
                        .item("Open Events tab", |window, cx| {
                            ui::overlay::close(window, cx);
                            dock::open("events", window, cx);
                        })
                        .separator()
                        .item("Clear events", move |_, cx| {
                            Activity::global(cx)
                                .update(cx, |a, cx| a.clear_log_through(filter, last_id, cx));
                        })
                })
        })
        .collect()
}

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

fn view(cx: &mut App) -> AnyView {
    cx.new(|cx| Events {
        filter: None,
        list: ui::util::top_list(),
        ids: Vec::new(),
        _activity: cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
    })
    .into()
}

fn confirm_clear_all(total: usize, last: u64, window: &mut Window, cx: &mut App) {
    let activity = Activity::global(cx);
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("Clear all events ({total})?"),
        Some("This includes events hidden by the filter. New events will be kept."),
        &["Clear all", "Cancel"],
        cx,
    );
    crate::spawn_window(window, cx, async move |cx| {
        if matches!(answer.await, Ok(0)) {
            let _ =
                cx.update(|_, cx| activity.update(cx, |a, cx| a.clear_log_through(None, last, cx)));
        }
    })
    .detach();
}

struct Events {
    /// The level shown; None shows all.
    filter: Option<Level>,
    list: ListState,
    ids: Vec<u64>,
    _activity: Subscription,
}

impl Events {
    fn toolbar(
        &self,
        count: usize,
        total: usize,
        last: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let filter = self.filter;
        let title = match filter {
            Some(Level::Warn) => "Clear warnings",
            Some(Level::Error) => "Clear errors",
            Some(Level::Info) => "Clear info",
            None => "Clear all",
        };
        let label = format!("{title} ({count})");
        let clear: AnyElement = if filter.is_some() {
            let menu = DrawnMenu::default()
                .item_if(count > 0, label.clone(), move |_, cx| {
                    Activity::global(cx).update(cx, |a, cx| a.clear_log_through(filter, last, cx));
                })
                .item(format!("Clear all ({total})…"), move |w, cx| {
                    confirm_clear_all(total, last, w, cx);
                });
            let trigger = ui::titled(
                ui::icon_button("events.clear", Icon::Trash, cx)
                    .role(Role::Button)
                    .whitespace_nowrap()
                    .text_size(text::small())
                    .child("Clear")
                    .child(Icon::Down.size(theme::control::CHEVRON)),
                label,
            )
            .test_support();
            menu.button("events.clear.menu", trigger, window, cx)
                .flex_none()
                .into_any_element()
        } else {
            ui::titled(
                ui::icon_button("events.clear", Icon::Trash, cx)
                    .role(Role::Button)
                    .tab_index(0)
                    .whitespace_nowrap()
                    .text_size(text::small())
                    .child("Clear")
                    .on_hint_click(move |_, _, cx| {
                        Activity::global(cx)
                            .update(cx, |a, cx| a.clear_log_through(None, last, cx));
                    }),
                label,
            )
            .test_support()
            .into_any_element()
        };
        let this = cx.weak_entity();
        div()
            .id("events.toolbar")
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .px(space::MD)
            .py(space::XS)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .child(ui::segmented(
                        "events.filter",
                        &[
                            (None, "All"),
                            (Some(Level::Error), "Errors"),
                            (Some(Level::Warn), "Warnings"),
                        ],
                        filter,
                        move |f, _, cx| {
                            this.update(cx, |e, cx| {
                                if e.filter != f {
                                    e.filter = f;
                                    e.list.reset(0);
                                    e.ids.clear();
                                    cx.notify();
                                }
                            })
                            .ok();
                        },
                        cx,
                    )),
            )
            .child(clear)
            .into_any_element()
    }

    fn row(
        i: usize,
        activity: &Entity<Activity>,
        shown: &[(usize, u64)],
        now: i64,
        cx: &App,
    ) -> AnyElement {
        let Some(&(log_idx, id)) = shown.get(i) else {
            return div().into_any_element();
        };
        let s = activity.read(cx);
        let Some(e) = s
            .log
            .get(log_idx)
            .filter(|e| e.id == id)
            .or_else(|| s.log.iter().find(|e| e.id == id))
        else {
            return div().into_any_element();
        };
        let t = theme(cx);
        let (icon, color) = match e.level {
            Level::Error => (Icon::Error, t.error),
            Level::Warn => (Icon::Warning, t.warning),
            Level::Info => (Icon::Bell, t.muted),
        };
        let text = e.text.clone();
        let copied = text.clone();
        let age = crate::util::age(now - e.at);
        div()
            .id(("events.row", i))
            .test_support()
            .aria_label(SharedString::from(text.clone()))
            .group(ui::HOVER)
            .w_full()
            .flex()
            .items_start()
            .gap(space::MD)
            .px(space::MD)
            .py(space::XS)
            .hover(|s| s.bg(t.hover))
            .child(
                div()
                    .pt(space::XXS)
                    .text_color(color)
                    .child(icon.size(theme::control::SMALL_ICON)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .font_family(ui::theme::mono(cx))
                    .text_size(text::small())
                    .child(text),
            )
            .child(
                ui::hover_button(
                    ("events.copy", i),
                    Icon::Copy.size(theme::control::SMALL_ICON),
                    "Copy",
                    cx,
                )
                .on_hint_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                }),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(32.))
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(age),
            )
            .into_any_element()
    }
}

impl Render for Events {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let filter = self.filter;
        let activity = Activity::global(cx);
        let s = activity.read(cx);
        let now = crate::util::now();
        let shown: Vec<(usize, u64)> = s
            .log
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, e)| e.matches(filter))
            .map(|(idx, e)| (idx, e.id))
            .collect();
        let count = shown.len();
        let empty = (count == 0).then_some(match (s.log.is_empty(), filter) {
            (false, Some(Level::Error)) => "No errors. Other events are in All.",
            (false, Some(Level::Warn)) => "No warnings. Other events are in All.",
            _ => "The event log is empty. It shows events from the current run.",
        });
        let last = s.log.last().map(|e| (s.log.len(), e.id));
        let unread_last = (s.unread > 0 && dock::is_shown("events", cx)).then(|| {
            s.log
                .iter()
                .rfind(|e| e.unread && e.matches(filter))
                .map(|e| e.id)
        });
        let next_ids: Vec<u64> = shown.iter().map(|(_, id)| *id).collect();
        ui::util::sync_list(&self.list, &mut self.ids, next_ids);
        let bar = last.map(|(total, id)| self.toolbar(count, total, id, window, cx));
        if let Some(Some(last)) = unread_last {
            let activity = activity.clone();
            // Notify the status bar after the matching rows have been drawn.
            cx.defer(move |cx| activity.update(cx, |a, cx| a.read_log_through(filter, last, cx)));
        }
        let body: AnyElement = if let Some(empty) = empty {
            div()
                .p(space::XL)
                .text_color(t.muted)
                .child(empty.test_text(empty))
                .into_any_element()
        } else {
            let shown = Rc::new(shown);
            list(self.list.clone(), move |i, _, cx| {
                Self::row(i, &activity, &shown, now, cx)
            })
            .size_full()
            .into_any_element()
        };
        div()
            .id("events")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .children(bar)
            .child(
                div()
                    .id("events.list")
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(body),
            )
    }
}
