use std::time::Duration;

use detached_core::backend::Prompt;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Enter, Escape};
use gpui_kit::{
    AnyElement, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::session::Submission;
use kit::basis::{Icon, On, column, panel, row, small, tiny};
use kit::controls::{AreaState, button, field, icon_button};
use kit::patterns::list_row;
use kit::tokens::{space, width};

use super::ChatView;

pub(super) struct QueueEdit {
    pub(super) original: Submission,
    input: Entity<AreaState>,
}

/// A queued message on its way to another place.
#[derive(Clone)]
struct Dragged {
    key: u64,
    title: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panel(cx)
            .px(space::MD)
            .py(space::XS)
            .max_w(width::menu_most())
            .child(small(self.title.clone()))
    }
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
            AreaState::new(window, cx)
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

    fn send_queued(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(run) = self.session.read(cx).current().cloned() {
            run.update(cx, |run, cx| run.send_queued(key, cx));
        }
    }

    fn move_queued(&mut self, key: u64, to: usize, cx: &mut Context<Self>) {
        if let Some(run) = self.session.read(cx).current().cloned() {
            run.update(cx, |run, cx| run.move_queued(key, to, cx));
        }
    }

    /// The messages that wait, over the text.
    pub(super) fn queue_rows(&self, cx: &Context<Self>) -> Option<Div> {
        let chat = self.session.read(cx);
        if chat.is_mirror() {
            return None;
        }
        let run = chat.current().map(|run| run.read(cx));
        let steering = run.is_some_and(|run| run.is_steering());
        let queue: Vec<_> = run
            .into_iter()
            .flat_map(|run| &run.queue)
            .map(|s| (s.queue_key, title(&s.prompt)))
            .collect();
        if !steering && queue.is_empty() && self.queue_edit.is_none() {
            return None;
        }
        // The one that is edited is out of the queue and keeps its place here.
        let at = self.queue_edit.as_ref().map(|edit| {
            let after = |(key, _): &(u64, String)| *key > edit.original.queue_key;
            queue.iter().position(after).unwrap_or(queue.len())
        });
        let mut rows: Vec<_> = queue
            .into_iter()
            .enumerate()
            .map(|(i, (key, title))| self.queue_row(i, key, title, cx))
            .collect();
        if let (Some(at), Some(edit)) = (at, &self.queue_edit) {
            rows.insert(at, self.queue_editor(edit, cx));
        }
        Some(
            column()
                .gap_0()
                .children(steering.then(|| {
                    div()
                        .id("chat.queue.steering")
                        .test_support()
                        .px(space::SM)
                        .child(small("Going to the agent now").dim())
                }))
                .children(rows),
        )
    }

    fn queue_row(&self, i: usize, key: u64, title: String, cx: &Context<Self>) -> AnyElement {
        let id = |part: &str| SharedString::from(format!("chat.queue.{i}{part}"));
        let now = button(id(".now"), "Send now").quiet().on_click(cx.listener(
            move |this, _, window, cx| {
                this.send_queued(key, cx);
                this.focus(window, cx);
            },
        ));
        let remove = icon_button(id(".remove"), Icon::Close, "Remove")
            .on_click(cx.listener(move |this, _, _, cx| this.remove_queued(key, cx)));
        let drag = Dragged {
            key,
            title: title.clone().into(),
        };
        div()
            .id(id(".place"))
            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
            .drag_over::<Dragged>({
                let c = kit::colors(cx);
                move |s, _, _, _| s.border_t_1().border_color(c.run)
            })
            .on_drop(cx.listener(move |this, d: &Dragged, _, cx| this.move_queued(d.key, i, cx)))
            .child(
                list_row(id(""), title)
                    .on(On::Raised)
                    .leading(small((i + 1).to_string()).faint())
                    .trailing(row().gap_0().child(now).child(remove))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit_queued(key, window, cx)),
                    ),
            )
            .into_any_element()
    }

    fn queue_editor(&self, edit: &QueueEdit, cx: &Context<Self>) -> AnyElement {
        let files: Vec<_> = (edit.original.prompt.chips().into_iter())
            .map(|chip| chip.name)
            .collect();
        let save = button("chat.queue.save", "Save")
            .on_click(cx.listener(|this, _, window, cx| this.finish_queued(true, window, cx)));
        let cancel = button("chat.queue.cancel", "Cancel")
            .quiet()
            .on_click(cx.listener(|this, _, window, cx| this.finish_queued(false, window, cx)));
        column()
            .id("chat.queue.editor")
            .test_support()
            .aria_label("Edit queued message")
            .gap(space::XS)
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
                row()
                    .items_end()
                    .child(div().flex_1().min_w_0().child(field(
                        "chat.queue.text",
                        &edit.input,
                        "Edit queued message",
                    )))
                    .child(cancel)
                    .child(save),
            )
            .when(!files.is_empty(), |d| {
                d.child(
                    div()
                        .id("chat.queue.editor.files")
                        .test_support()
                        .child(tiny(files.join(", ")).dim()),
                )
            })
            .into_any_element()
    }

    pub(super) fn queue_removed_toasts(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.queue_removed.is_empty() || self.session.read(cx).is_mirror() {
            return None;
        }
        let rows = self.queue_removed.iter().map(|removed| {
            let key = removed.queue_key;
            panel(cx)
                .flex_row()
                .items_center()
                .gap(space::SM)
                .px(space::MD)
                .py(space::XS)
                .occlude()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(small(format!("Removed: {}", title(&removed.prompt)))),
                )
                .child(
                    button(("chat.queue.undo", key as usize), "Undo")
                        .on_click(cx.listener(move |this, _, _, cx| this.undo_queued(key, cx))),
                )
        });
        Some(
            column()
                .id("chat.queue.removed")
                .test_support()
                .gap(space::XS)
                .w_full()
                .max_w(width::chat())
                .children(rows)
                .into_any_element(),
        )
    }
}
