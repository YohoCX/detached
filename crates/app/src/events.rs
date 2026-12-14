//! The Events app: every error and warning the app has shown, newest first.

use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClipboardItem, Context, InteractiveElement, IntoElement,
    ParentElement, PromptLevel, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
};

use crate::actions::Registration;
use crate::dock::{self, AppSpec};
use crate::ui::key_hints::HintClick;
use crate::ui::{self, DrawnMenu, Icon, space, text, theme};
use kernel::activity::{Activity, Level};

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
    vec![]
}

fn view(cx: &mut App) -> AnyView {
    cx.new(|cx| Events {
        filter: None,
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
    window
        .spawn(cx, async move |cx| {
            if matches!(answer.await, Ok(0)) {
                let _ = cx.update(|_, cx| {
                    activity.update(cx, |a, cx| a.clear_log_through(None, last, cx))
                });
            }
        })
        .detach();
}

struct Events {
    /// The level shown; None shows all.
    filter: Option<Level>,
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
                    .child(Icon::Down.size(px(10.))),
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
                                e.filter = f;
                                cx.notify();
                            })
                            .ok();
                        },
                        cx,
                    )),
            )
            .child(clear)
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
        let shown = s.log.iter().rev().filter(|e| e.matches(filter));
        let rows = shown.enumerate().map(|(i, e)| {
            let (icon, color) = match e.level {
                Level::Error => (Icon::Error, t.error),
                Level::Warn => (Icon::Warning, t.warning),
                Level::Info => (Icon::Bell, t.muted),
            };
            let copied = e.text.clone();
            div()
                .id(("events.row", i))
                .test_support()
                .aria_label(SharedString::from(e.text.clone()))
                .group(ui::HOVER)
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
                        .child(icon.size(px(12.))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .font_family(ui::theme::mono(cx))
                        .text_size(text::small())
                        .child(e.text.clone()),
                )
                .child(
                    ui::hover_button(("events.copy", i), Icon::Copy.size(px(12.)), "Copy", cx)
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
                        .child(crate::util::age(now - e.at)),
                )
        });
        let rows: Vec<_> = rows.collect();
        let empty = rows.is_empty().then_some(match (s.log.is_empty(), filter) {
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
        let bar = last.map(|(total, id)| self.toolbar(rows.len(), total, id, window, cx));
        if let Some(Some(last)) = unread_last {
            // Notify the status bar after the matching rows have been drawn.
            cx.defer(move |cx| activity.update(cx, |a, cx| a.read_log_through(filter, last, cx)));
        }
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
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .children(
                        empty.map(|e| div().p(space::XL).text_color(t.muted).child(e.test_text(e))),
                    ),
            )
    }
}
