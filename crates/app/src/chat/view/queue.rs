use std::time::Duration;

use detached_core::backend::{Chip, Prompt};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Axis, Context, Div, Entity, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, Window, div, prelude::FluentBuilder,
};
use kernel::calls::ChatAction;
use kernel::session::{self, QueueEdit, Submission};
use kit::basis::{Icon, On, column, panel, row, small, tiny};
use kit::controls::{AreaState, button, field, go_on, icon_button};
use kit::input::{Enter, Escape, InputEvent};
use kit::patterns::{list_row, movable};
use kit::tokens::{space, width};

use super::ChatView;
use super::outgoing::Outgoing;
use crate::chat::connected;

pub(super) struct Editing {
    key: u64,
    receipt: Option<String>,
    was: String,
    files: Vec<String>,
    /// Out of the queue until it is saved. A message of another machine stays in its queue.
    pub(super) held: Option<Submission>,
    input: Entity<AreaState>,
    _typed: Subscription,
}

/// A message that was removed and can come back.
pub(super) struct Removed {
    key: u64,
    message: session::Queued,
    /// What is kept here of one that was sent from here to another machine.
    sent: Option<Entity<Outgoing>>,
}

/// A message that waits, by its key.
#[derive(Clone)]
struct Queued(u64);

fn title(text: &str, chips: &[Chip]) -> String {
    let line = text.lines().next().filter(|line| !line.trim().is_empty());
    line.map_or_else(|| files(chips), Into::into)
}

fn files(chips: &[Chip]) -> String {
    match chips {
        [] => String::new(),
        [first] => first.name.clone(),
        [first, rest @ ..] => format!("{} +{}", first.name, rest.len()),
    }
}

impl ChatView {
    fn change_queue(&self, key: u64, edit: QueueEdit, cx: &mut App) -> Task<bool> {
        let Some(run) = self.session.read(cx).current() else {
            return Task::ready(false);
        };
        let entry = run.read(cx).entry_id().to_owned();
        crate::chat::try_command(&self.session, ChatAction::Queue { entry, key, edit }, cx)
    }

    fn edit_queued(
        &mut self,
        queued: &session::Queued,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(key), None) = (queued.key, &self.queue_edit) else {
            return;
        };
        let here = !self.session.read(cx).is_mirror();
        let held = self.session.update(cx, |c, cx| c.take_queued(key, cx));
        if here && held.is_none() {
            return;
        }
        let was = queued.text.clone();
        let input = cx.new(|cx| {
            AreaState::new(window, cx)
                .auto_grow(1, 6)
                .default_value(was.clone())
        });
        go_on(&input, window, cx);
        let typed = cx.subscribe(&input, |this, input, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                this.session.update(cx, |c, cx| c.keep_edit(text, cx));
            }
        });
        self.queue_edit = Some(Editing {
            key,
            receipt: queued.receipt.clone(),
            was,
            files: queued.chips.iter().map(|chip| chip.name.clone()).collect(),
            held,
            input,
            _typed: typed,
        });
        cx.notify();
    }

    fn finish_queued(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.queue_edit else {
            return;
        };
        let chat = self.session.read(cx);
        let there = match edit.held {
            Some(_) => chat.can_requeue(cx),
            None => !save || connected(chat, cx),
        };
        if !there {
            return kernel::activity::say(
                "The chat is unavailable. Your queued message is still here.",
                true,
                cx,
            );
        }
        let text = edit.input.read(cx).value().trim().to_owned();
        if save && text.is_empty() && edit.files.is_empty() {
            return kernel::activity::say("Write a prompt or attach a file.", true, cx);
        }
        let Some(edit) = self.queue_edit.take() else {
            return;
        };
        match edit.held {
            Some(mut held) => {
                if save {
                    held.prompt.text = text;
                }
                self.session.update(cx, |chat, cx| chat.requeue(held, cx));
            }
            None if save && text != edit.was => self.rewrite(edit, text, window, cx),
            None => {}
        }
        self.focus(window, cx);
        cx.notify();
    }

    /// Gives a message on another machine its new text. One that the agent has already comes to the
    /// box.
    fn rewrite(
        &mut self,
        edit: Editing,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Editing {
            key, receipt, was, ..
        } = edit;
        let done = self.change_queue(key, QueueEdit::Text(text.clone()), cx);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = done.await;
            _ = this.update_in(cx, |this, window, cx| match done {
                true => this.rewrite_outgoing(receipt.as_deref(), &was, text, cx),
                false => this.put_back(Prompt::from(text), window, cx),
            });
        })
        .detach();
    }

    fn remove_queued(&mut self, key: u64, queued: &session::Queued, cx: &mut Context<Self>) {
        let sent = self.waiting_there(queued.receipt.as_deref(), &queued.text, cx);
        let removed = Removed {
            key,
            message: queued.clone(),
            sent: sent.map(|at| self.outgoing.remove(at)),
        };
        let done = self.change_queue(key, QueueEdit::Remove, cx);
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            _ = this.update(cx, |this, cx| {
                match done {
                    true => this.queue_removed.push(removed),
                    false => this.outgoing.extend(removed.sent),
                }
                cx.notify();
            });
            if !done {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            _ = this.update(cx, |this, cx| {
                this.queue_removed.retain(|row| row.key != key);
                cx.notify();
            });
        })
        .detach();
    }

    /// Brings a removed message back to the queue, or to the box when that is no longer there.
    fn undo_queued(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.queue_removed.iter().position(|row| row.key == key) else {
            return;
        };
        let removed = self.queue_removed.remove(at);
        let done = self.change_queue(key, QueueEdit::Restore, cx);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = done.await;
            _ = this.update_in(cx, |this, window, cx| match done {
                true => this.outgoing.extend(removed.sent),
                false => {
                    let mut prompt = Prompt::from(removed.message.text);
                    if let Some(sent) = removed.sent {
                        let files = &sent.read(cx).draft.attached;
                        prompt.parts = files.iter().map(|file| file.part.clone()).collect();
                    }
                    this.put_back(prompt, window, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The messages that wait, over the text.
    pub(super) fn queue_rows(&self, cx: &Context<Self>) -> Option<Div> {
        let run = self.session.read(cx).current()?.read(cx);
        let steering = run.is_steering();
        let mut queue = run.queue_shown();
        if !steering && queue.is_empty() && self.queue_edit.is_none() {
            return None;
        }
        let editing = self.queue_edit.as_ref().map(|edit| {
            let at = match &edit.held {
                Some(held) => {
                    let after = run.queue.iter().position(|s| s.place > held.place);
                    after.unwrap_or(queue.len())
                }
                None => {
                    let at = queue.iter().position(|q| q.key == Some(edit.key));
                    at.inspect(|at| _ = queue.remove(*at)).unwrap_or(0)
                }
            };
            (at, edit)
        });
        let mut rows: Vec<_> = queue
            .into_iter()
            .enumerate()
            .map(|(i, queued)| {
                let before = editing.as_ref().is_some_and(|(at, _)| *at <= i);
                self.queue_row((i, i + 1 + usize::from(before)), queued, cx)
            })
            .collect();
        if let Some((at, edit)) = editing {
            rows.insert(at, self.queue_editor(at, edit, cx));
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

    fn queue_row(
        &self,
        (i, number): (usize, usize),
        queued: session::Queued,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = |part: &str| SharedString::from(format!("chat.queue.{i}{part}"));
        let title = title(&queued.text, &queued.chips);
        let files = Some(files(&queued.chips)).filter(|files| *files != title);
        let now = button(id(".now"), "Send now").quiet();
        let remove = icon_button(id(".remove"), Icon::Close, "Remove");
        let line = |now, remove| {
            let acts = row().gap_0().child(now).child(remove);
            let line = list_row(id(""), title.clone())
                .on(On::Raised)
                .beside_text()
                .leading(small(number.to_string()).faint())
                // A press on them is not one on the row.
                .trailing(acts.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()));
            match &files {
                Some(files) => line.aside(files.clone()),
                None => line,
            }
        };
        let key = match queued.key {
            Some(key) if connected(self.session.read(cx), cx) => key,
            key => {
                let why = match key {
                    Some(_) => self.out_of_reach(cx),
                    None => Some("Its machine needs a newer Detached for this"),
                };
                let [now, remove] = [now, remove].map(|b| b.grey(why));
                return line(now, remove).into_any_element();
            }
        };
        let now = now.on_click(cx.listener(move |this, _, window, cx| {
            this.change_queue(key, QueueEdit::Send, cx).detach();
            this.focus(window, cx);
        }));
        let gone = queued.clone();
        let remove =
            remove.on_click(cx.listener(move |this, _, _, cx| this.remove_queued(key, &gone, cx)));
        let line = line(now, remove).on_click(cx.listener(move |this, _, window, cx| {
            this.edit_queued(&queued, window, cx);
        }));
        // The one that is edited is out of the queue here, but not on another machine.
        let to = match &self.queue_edit {
            Some(Editing { held: None, .. }) => number - 1,
            _ => i,
        };
        let to_here = cx.listener(move |this, Queued(key): &Queued, _, cx| {
            this.change_queue(*key, QueueEdit::Move(to), cx).detach();
        });
        let what = (Queued(key), title.into());
        movable(id(".place"), Axis::Vertical, i, what, line, to_here).into_any_element()
    }

    fn queue_editor(&self, at: usize, edit: &Editing, cx: &Context<Self>) -> AnyElement {
        let files = &edit.files;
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
            .px(space::SM)
            .py(space::XS)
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
                    .child(
                        div()
                            .self_start()
                            .pt(space::SM)
                            .child(small((at + 1).to_string()).faint()),
                    )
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
        if self.queue_removed.is_empty() {
            return None;
        }
        let rows = self.queue_removed.iter().map(|removed| {
            let key = removed.key;
            let title = title(&removed.message.text, &removed.message.chips);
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
                        .child(small(format!("Removed: {title}"))),
                )
                .child(button(("chat.queue.undo", key as usize), "Undo").on_click(
                    cx.listener(move |this, _, window, cx| this.undo_queued(key, window, cx)),
                ))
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
