use std::time::Duration;

use detached_core::backend::Prompt;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Enter, Escape, Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::session::Submission;
use ui::key_hints::HintClick;
use ui::theme::chat as size;
use ui::{self, Icon, radius, space, text, theme};

use super::ChatView;

pub(super) struct QueueEdit {
    pub(super) original: Submission,
    input: Entity<TextareaState>,
}

fn title(prompt: &Prompt) -> String {
    prompt
        .text
        .lines()
        .next()
        .filter(|line| !line.trim().is_empty())
        .map(String::from)
        .unwrap_or_else(|| {
            let chips = prompt.chips();
            match chips.as_slice() {
                [] => String::new(),
                [first] => first.name.clone(),
                [first, rest @ ..] => format!("{} +{}", first.name, rest.len()),
            }
        })
}

impl ChatView {
    fn take_queued(&self, key: u64, removed: bool, cx: &mut Context<Self>) -> Option<Submission> {
        let run = self.session.read(cx).current()?.clone();
        run.update(cx, |run, cx| run.take_queued(key, removed, cx))
    }

    fn edit_queued(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.queue_edit.is_some() {
            return;
        }
        let Some(original) = self.take_queued(key, false, cx) else {
            return;
        };
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .default_value(original.prompt.text.clone())
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.queue_edit = Some(QueueEdit { original, input });
        cx.notify();
    }

    fn finish_queued(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.session.read(cx).can_requeue(cx) {
            return kernel::activity::say(
                "The chat is unavailable. Your queued message is still here.",
                true,
                cx,
            );
        }
        let Some(mut edit) = self.queue_edit.take() else {
            return;
        };
        if save {
            let text = edit.input.read(cx).value().trim().to_owned();
            if text.is_empty() && edit.original.prompt.parts.is_empty() {
                self.queue_edit = Some(edit);
                return kernel::activity::say("Write a prompt or attach a file.", true, cx);
            }
            edit.original.prompt.text = text;
        }
        self.session
            .update(cx, |chat, cx| chat.requeue(edit.original, cx));
        self.focus(window, cx);
        cx.notify();
    }

    fn remove_queued(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(removed) = self.take_queued(key, true, cx) else {
            return;
        };
        self.queue_removed.push(removed);
        let timeout = cx.background_executor().timer(Duration::from_secs(10));
        kernel::spawn_entity(cx, async move |this, cx| {
            timeout.await;
            _ = this.update(cx, |this, cx| {
                this.queue_removed.retain(|row| row.queue_key != key);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn undo_queued(&mut self, key: u64, cx: &mut Context<Self>) {
        if !self.session.read(cx).can_requeue(cx) {
            return kernel::activity::say("The chat is unavailable.", true, cx);
        }
        if let Some(index) = self
            .queue_removed
            .iter()
            .position(|row| row.queue_key == key)
        {
            let row = self.queue_removed.remove(index);
            self.session.update(cx, |chat, cx| chat.requeue(row, cx));
            cx.notify();
        }
    }

    pub(super) fn queue_rows(&self, cx: &Context<Self>) -> Option<Div> {
        let chat = self.session.read(cx);
        if chat.is_mirror() {
            return None;
        }
        let run = chat.current().map(|run| run.read(cx));
        let steering = run.is_some_and(|run| run.is_steering());
        let queue = run.map(|run| &run.queue);
        if !steering && queue.is_none_or(|queue| queue.is_empty()) && self.queue_edit.is_none() {
            return None;
        }
        let chips: Vec<_> = queue
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, submission)| {
                let key = submission.queue_key;
                let (open, remove) = (self.me.clone(), self.me.clone());
                ui::chip(
                    SharedString::from(format!("chat.queue.{i}")),
                    title(&submission.prompt),
                    Some(Icon::Up),
                    Some("Edit queued message".into()),
                    move |window, cx| {
                        open.update(cx, |this, cx| this.edit_queued(key, window, cx))
                            .ok();
                    },
                    move |_, cx| {
                        remove
                            .update(cx, |this, cx| this.remove_queued(key, cx))
                            .ok();
                    },
                    cx,
                )
            })
            .collect();
        let t = theme(cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .when(steering, |queue| {
                    queue.child(
                        div()
                            .id("chat.queue.steering")
                            .test_support()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child("Sending to the active turn…"),
                    )
                })
                .when(!chips.is_empty(), |queue| {
                    queue.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .min_w_0()
                            .gap(space::XS)
                            .children(chips),
                    )
                })
                .children(self.queue_edit.as_ref().map(|edit| {
                    let files = edit
                        .original
                        .prompt
                        .chips()
                        .into_iter()
                        .map(|chip| chip.name)
                        .collect::<Vec<_>>();
                    div()
                        .id("chat.queue.editor")
                        .test_support()
                        .aria_label("Edit queued message")
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap(space::SM)
                        .p(space::SM)
                        .rounded(radius::ITEM)
                        .bg(t.card_inset)
                        .child(Textarea::new(&edit.input))
                        .when(!files.is_empty(), |d| {
                            let joined = files.join(", ");
                            let tip = joined.clone();
                            d.child(
                                div()
                                    .id("chat.queue.editor.files")
                                    .test_support()
                                    .w_full()
                                    .min_w_0()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .line_clamp(2)
                                    .text_ellipsis()
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(tip.clone()).build(window, cx)
                                    })
                                    .child(joined),
                            )
                        })
                        .capture_action(cx.listener(|this, e: &Enter, window, cx| {
                            if e.secondary || !(e.shift || window.modifiers().shift) {
                                cx.stop_propagation();
                                this.finish_queued(true, window, cx);
                            }
                        }))
                        .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                            cx.stop_propagation();
                            this.finish_queued(false, window, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(space::SM)
                                .child(
                                    ui::button("chat.queue.cancel", "Cancel", cx)
                                        .test_support()
                                        .tab_index(0)
                                        .on_hint_click(cx.listener(|this, _, w, cx| {
                                            this.finish_queued(false, w, cx)
                                        })),
                                )
                                .child(
                                    ui::primary_button(
                                        "chat.queue.save",
                                        "Save queued message",
                                        cx,
                                    )
                                    .test_support()
                                    .tab_index(0)
                                    .on_hint_click(
                                        cx.listener(|this, _, w, cx| {
                                            this.finish_queued(true, w, cx)
                                        }),
                                    ),
                                ),
                        )
                })),
        )
    }

    pub(super) fn queue_removed_toasts(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.queue_removed.is_empty() || self.session.read(cx).is_mirror() {
            return None;
        }
        let t = theme(cx);
        Some(
            div()
                .id("chat.queue.removed")
                .test_support()
                .flex()
                .flex_col()
                .gap(space::XS)
                .w_full()
                .max_w(size::CONVERSATION)
                .min_w_0()
                .children(self.queue_removed.iter().map(|row| {
                    let key = row.queue_key;
                    ui::glass(div(), cx)
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .px(space::MD)
                        .py(space::XS)
                        .border_1()
                        .border_color(t.panel_edge)
                        .occlude()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(text::small())
                                .child(format!("Removed: {}", title(&row.prompt))),
                        )
                        .child(
                            ui::button(("chat.queue.undo", key as usize), "Undo", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Undo")
                                .tab_index(0)
                                .on_hint_click(
                                    cx.listener(move |this, _, _, cx| this.undo_queued(key, cx)),
                                ),
                        )
                }))
                .into_any_element(),
        )
    }
}
