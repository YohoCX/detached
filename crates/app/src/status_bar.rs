//! The status in the title bar: a message and the running ops, only while there are any. And the
//! path of the file in front, a line under it.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PromptLevel, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder, px,
};

use crate::shell::{self, ShellView};
use kernel::activity::Activity;
use kernel::calls::WriteOutcome;
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, Icon, space, text, theme, theme::control::CHEVRON};

/// The path of the file or diff in front.
pub struct PathBar {
    _workspace: Subscription,
}

impl PathBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        PathBar {
            _workspace: Workspace::observe(cx, |_, cx| cx.notify()),
        }
    }
}

impl Render for PathBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = Workspace::get(cx);
        let path = match w.shown().filter(|_| {
            shell::active_view(cx) == Some(ShellView::Session)
                && crate::sessions::provision::page(cx).is_none()
        }) {
            Some(Doc::File(loc)) => format!("{}/{}", w.name_of(&loc.repo), loc.path),
            Some(Doc::Diff(diff)) => format!("{}/{}", w.name_of(&diff.repo), diff.path),
            _ => return div().into_any_element(),
        };
        div()
            .flex()
            .flex_none()
            .min_w_0()
            .h(theme::segment::height())
            .items_center()
            .px(space::MD)
            .child(
                div()
                    .id("status.path")
                    .test_support()
                    .min_w_0()
                    .truncate()
                    .font_family(theme::mono(cx))
                    .text_size(text::label())
                    .text_color(theme(cx).muted)
                    .child(path),
            )
            .into_any_element()
    }
}

pub struct StatusBar {
    _workspace: Subscription,
    _activity: Subscription,
}

impl StatusBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        StatusBar {
            _workspace: Workspace::observe(cx, |_, cx| cx.notify()),
            _activity: cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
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
                .tooltip(ui::tooltip::for_text(full.clone()))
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
                            crate::spawn_window(window, cx, async move |cx| {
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
                .child(content)
                .child(
                    ui::titled(
                        ui::icon_button("status.dismiss_message", Icon::Close.size(CHEVRON), cx)
                            .flex_none()
                            .h(theme::council::status_button())
                            .min_w(theme::council::status_button())
                            .px(space::XXS),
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
                .flex_none()
                .max_w(theme::status::op_max())
                .overflow_hidden()
                .text_color(t.fg)
                .tooltip(ui::tooltip::for_text(tip))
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
                .child(
                    ui::icon_button(("op.cancel", id as usize), Icon::Close.size(CHEVRON), cx)
                        .test_support()
                        .h(px(16.))
                        .min_w(px(16.))
                        .px(space::XXS)
                        .tooltip(ui::tooltip::for_text("Cancel"))
                        .on_hint_click(move |_, _, cx| {
                            if let Some((scope, boot)) = &target {
                                let done = Activity::cancel_host_op(scope, boot, id, cx);
                                kernel::spawn(cx, async move |cx| {
                                    let error = match done.await {
                                        WriteOutcome::Confirmed(()) => return,
                                        WriteOutcome::Refused(error) => error.to_string(),
                                        WriteOutcome::Unknown => {
                                            "The host did not confirm cancellation".into()
                                        }
                                    };
                                    cx.update(|cx| kernel::activity::say(error, true, cx));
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
                .tooltip(ui::tooltip::for_text(tip))
                .child(label)
        });
        if message.is_none() && primary_op.is_none() {
            let anchor = ui::anchor("status.bar");
            return div()
                .flex_none()
                .size(px(1.))
                .child(anchor)
                .into_any_element();
        }
        div()
            .id("status.bar")
            .test_support()
            .flex()
            .min_w_0()
            .max_w(theme::status::max())
            .overflow_hidden()
            .h(theme::segment::height())
            .items_center()
            .gap(space::MD)
            .text_size(text::small())
            .text_color(t.muted)
            .children(message)
            .children(primary_op)
            .children(extra_ops)
            .child(ui::anchor("status.bar"))
            .into_any_element()
    }
}
