//! The status bar: the message, then at the right the running ops, an offered update, what Events
//! holds.

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PromptLevel, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder, px, relative,
};

use detached_core::update::Install;

use crate::dock;
use crate::settings;
use kernel::activity::{Activity, Level};
use kernel::calls::WriteOutcome;
use kernel::doc::Doc;
use kernel::update::{State, Update};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, Icon, radius, space, text, theme};

pub struct StatusBar {
    _workspace: Subscription,
    _activity: Subscription,
    _update: Subscription,
    _council: gpui_kit::Task<()>,
}

impl StatusBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        StatusBar {
            _workspace: Workspace::observe(cx, |_, cx| cx.notify()),
            _activity: cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
            _update: cx.observe(&Update::global(cx), |_, _, cx| cx.notify()),
            _council: crate::council::live::ticking(cx),
        }
    }
}

impl Render for StatusBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let w = Workspace::get(cx);
        let activity = Activity::global(cx);
        let a = activity.read(cx);
        let message = a.message.as_ref().map(|m| {
            let version = a.message_version();
            let full = m.text.clone();
            let error = m.error;
            let content = div()
                .id("status.message")
                .test_support()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_color(if error { t.error } else { t.muted })
                .tooltip({
                    let full = full.clone();
                    move |window, cx| Tooltip::new(full.clone()).build(window, cx)
                })
                .child(m.text.clone())
                .when(error, |b| {
                    b.role(Role::Button)
                        .aria_label(format!("Show error: {full}"))
                        .tab_index(0)
                        .on_hint_click(move |_, window, cx| {
                            let full = full.clone();
                            let answer = window.prompt(
                                PromptLevel::Warning,
                                "Error details",
                                Some(&full),
                                &["Copy", "Close"],
                                cx,
                            );
                            window
                                .spawn(cx, async move |cx| {
                                    if matches!(answer.await, Ok(0)) {
                                        let _ = cx.update(|_, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(full));
                                        });
                                    }
                                })
                                .detach();
                        })
                })
                .when(!error, |b| {
                    b.role(Role::Button)
                        .aria_label(format!("Dismiss status message: {}", m.text))
                        .tab_index(0)
                        .on_hint_click(move |_, _, cx| {
                            Activity::global(cx)
                                .update(cx, |a, cx| a.clear_message_if_current(version, cx));
                        })
                });
            let message = div()
                .flex()
                .items_center()
                .gap(space::XS)
                .min_w_0()
                .max_w(relative(0.5))
                .child(content)
                .child(
                    ui::titled(
                        ui::icon_button("status.dismiss_message", Icon::Close.size(px(10.)), cx),
                        "Dismiss status message",
                    )
                    .test_support()
                    .tab_index(0)
                    .on_hint_click(move |_, _, cx| {
                        Activity::global(cx)
                            .update(cx, |a, cx| a.clear_message_if_current(version, cx))
                    }),
                );
            ui::appear(m.text.clone(), message, 3., ui::motion::BASE)
        });
        let focused = match w
            .shown()
            .filter(|_| crate::sessions::provision::page(cx).is_none())
        {
            Some(Doc::File(loc)) => Some(format!("{}/{}", w.name_of(&loc.repo), loc.path)),
            Some(Doc::Diff(diff)) => Some(format!("{}/{}", w.name_of(&diff.repo), diff.path)),
            _ => None,
        };
        let scope = w.scope();
        let (boot, active) = if scope.id().is_local() {
            (None, a.ops.as_slice())
        } else {
            a.host_ops(scope.id())
                .map_or((None, &[][..]), |(boot, ops)| (Some(boot), ops))
        };
        let primary_op = active.first().map(|op| {
            let id = op.id;
            let repo_name = w.name_of(&op.repo).to_string();
            let tip = SharedString::from(if op.line.is_empty() {
                format!("{} {repo_name}", op.label)
            } else {
                format!("{} {repo_name} — {}", op.label, op.line)
            });
            let target = boot.map(|boot| (scope.clone(), boot.to_owned()));
            let row = div()
                .id(("op", id as usize))
                .flex()
                .items_center()
                .gap(space::SM)
                .min_w_0()
                .max_w(theme::status::op_max())
                .overflow_hidden()
                .text_color(t.fg)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(ui::spinner(t.accent))
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .font_weight(FontWeight::MEDIUM)
                        .child(op.label.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .max_w(theme::status::repo_max())
                        .truncate()
                        .child(repo_name),
                )
                .when(!op.line.is_empty(), |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(t.muted)
                            .child(op.line.clone()),
                    )
                })
                .child(
                    ui::icon_button(("op.cancel", id as usize), Icon::Close.size(px(10.)), cx)
                        .test_support()
                        .h(px(16.))
                        .min_w(px(16.))
                        .px(space::XXS)
                        .tooltip(|window, cx| Tooltip::new("Cancel").build(window, cx))
                        .on_hint_click(move |_, _, cx| {
                            if let Some((scope, boot)) = &target {
                                let done = Activity::cancel_host_op(scope, boot, id, cx);
                                cx.spawn(async move |cx| {
                                    let error = match done.await {
                                        WriteOutcome::Confirmed(()) => return,
                                        WriteOutcome::Refused(error) => error.to_string(),
                                        WriteOutcome::Unknown => {
                                            "The host did not confirm cancellation".into()
                                        }
                                    };
                                    cx.update(|cx| {
                                        Activity::global(cx)
                                            .update(cx, |a, cx| a.say(error, true, cx))
                                    });
                                })
                                .detach();
                            } else {
                                Activity::cancel_op(id, cx);
                            }
                        }),
                );
            ui::appear(("op.in", id as usize), row, 3., ui::motion::BASE)
        });
        let extra_ops = (active.len() > 1).then(|| {
            let extra = active.len() - 1;
            let label = format!("+{extra} {}", if extra == 1 { "op" } else { "ops" });
            let tip = SharedString::from(
                active[1..]
                    .iter()
                    .map(|op| format!("{} {}", op.label, w.name_of(&op.repo)))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            div()
                .id("status.ops.more")
                .test_support()
                .aria_label(label.clone())
                .flex_none()
                .whitespace_nowrap()
                .font_family(theme::mono(cx))
                .text_color(t.muted)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(label)
        });
        let events = (!a.log.is_empty()).then(|| {
            let unread = a.unread;
            let errors = unread > 0 && a.log.iter().any(|e| e.unread && e.level == Level::Error);
            let tip = match unread {
                0 => "Events".to_string(),
                n => format!("Events: {n} new"),
            };
            ui::pressable("status.events")
                .test_support()
                .aria_label(SharedString::from(tip.clone()))
                .gap(space::XS)
                .px(space::SM)
                .h(theme::scale(px(20.)))
                .rounded(radius::ICON_BUTTON)
                .hover(|s| s.bg(t.hover))
                .text_color(match (unread, errors) {
                    (0, _) => t.muted,
                    (_, true) => t.error,
                    _ => t.warning,
                })
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_hint_click(|_, window, cx| dock::open("events", window, cx))
                .child(Icon::Bell.size(theme::control::SMALL_ICON))
                .when(unread > 0, |d| {
                    d.child(
                        ui::metric(unread.to_string(), theme::status::unread_min(), cx)
                            .text_right(),
                    )
                })
        });
        let councils = crate::council::live::status(cx);
        let update = update(cx);
        let has_message = message.is_some();
        div()
            .id("status.bar")
            .test_support()
            .flex()
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .h(theme::scale(px(24.)))
            .items_center()
            .gap(space::LG)
            .px(space::MD)
            .text_size(text::small())
            .text_color(t.muted)
            .children(focused.map(|label| {
                div()
                    .id("status.path")
                    .test_support()
                    .truncate()
                    .min_w_0()
                    .when(has_message, |d| d.max_w(relative(0.45)))
                    .font_family(theme::mono(cx))
                    .text_size(text::label())
                    .child(label)
            }))
            .children(message)
            .child(div().flex_1())
            .children(councils)
            .children(primary_op)
            .children(extra_ops)
            .children(update)
            .children(events)
            .child(ui::anchor("status.bar"))
            .into_any_element()
    }
}

/// The marker of an offered release, with the download's percent; a click opens the Updates page.
fn update(cx: &App) -> Option<impl IntoElement + use<>> {
    let u = Update::global(cx).read(cx);
    let v = &u.release.as_ref()?.version;
    let t = theme(cx);
    let percent = match (&u.install, &u.state) {
        (Some(Install::Deb), _) | (_, State::Ready) => None,
        (_, s) => s.percent(),
    };
    let label = match (&u.install, &u.state) {
        (Some(Install::Deb), _) => format!("Detached {v} is out"),
        (_, State::Ready) => format!("Update to {v} ready"),
        _ => percent.map_or_else(|| format!("Update to {v}"), |p| format!("Updating {p}%")),
    };
    let busy = matches!(
        u.state,
        State::Downloading { .. } | State::Verifying | State::Installing
    );
    Some(
        ui::pressable("update")
            .test_support()
            .gap(space::XS)
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_description("Open updates")
            .tooltip(|window, cx| Tooltip::new("Open updates").build(window, cx))
            .tab_index(0)
            .text_color(t.accent)
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .when(busy, |d| d.child(ui::spinner(t.accent)))
            .map(|d| match percent {
                Some(p) => d.child("Updating").child(
                    ui::metric(format!("{p}%"), theme::status::percent_min(), cx).text_right(),
                ),
                None => d.child(label),
            })
            .on_hint_click(|_, _, cx| settings::open(cx, "updates")),
    )
}
