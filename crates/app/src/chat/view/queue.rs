use std::time::Duration;

use detached_core::backend::{Chip, Prompt};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Axis, Context, Div, Entity, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{ChatAction, WriteOutcome};
use kernel::chat::Chat;
use kernel::session::{self, QueueEdit};
use kit::basis::{Icon, On, column, on_escape, panel, row, small, tiny};
use kit::controls::{AreaState, button, field, go_on, icon_button};
use kit::input::{Enter, InputEvent};
use kit::patterns::{list_row, movable};
use kit::tokens::{space, width};

use super::ChatView;
use super::composer::read_files;
use super::outgoing::Outgoing;
use crate::chat::connected;
use crate::chat::state::Attached;

pub(super) struct Editing {
    key: u64,
    was: session::Queued,
    /// Out of the queue until it is saved. A message of another machine stays in its queue.
    here: bool,
    input: Entity<AreaState>,
    _typed: Subscription,
}

/// A message that was removed and can come back.
pub(super) struct Removed {
    key: u64,
    message: session::Queued,
    /// What is kept here of one that was sent from here to another machine.
    sent: Option<Entity<Outgoing>>,
    /// Takes the offer to bring it back away after a while.
    goes: Task<()>,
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

/// Gives a message that its machine did not take to the box of `chat`, with the files kept here or
/// there.
fn to_box(
    chat: Entity<Chat>,
    text: String,
    chips: Vec<Chip>,
    sent: Option<Entity<Outgoing>>,
    cx: &mut App,
) {
    let files = match sent {
        // The message there may still wait, and needs its own.
        Some(sent) => {
            let files = sent.read(cx).draft.attached.iter();
            let copy = |file: &Attached| Attached {
                note: file.note.clone(),
                ..Attached::restored(file.part.clone())
            };
            Task::ready(files.map(copy).collect())
        }
        None => read_files(&chat, chips, cx),
    };
    kernel::spawn(cx, async move |cx| {
        let files = files.await;
        cx.update(|cx| {
            let (there, gone): (Vec<_>, Vec<_>) =
                files.into_iter().partition(|file| file.note.is_none());
            if !gone.is_empty() {
                let names: Vec<_> = gone.iter().map(|file| file.part.chip().name).collect();
                let names = names.join(", ");
                kernel::activity::say(format!("Attach it again: {names}"), true, cx);
            }
            let parts = there.into_iter().map(|file| file.part).collect();
            let prompt = Prompt {
                text,
                parts,
                ..Prompt::default()
            };
            chat.update(cx, |chat, cx| chat.give_to_box(prompt, cx));
        });
    })
    .detach();
}

impl ChatView {
    fn change_queue(&self, key: u64, edit: QueueEdit, cx: &mut App) -> Task<WriteOutcome<()>> {
        let Some(run) = self.session.read(cx).current() else {
            return Task::ready(WriteOutcome::Refused(kernel::chat::gone()));
        };
        let entry = run.read(cx).entry_id().to_owned();
        crate::chat::ask_command(&self.session, ChatAction::Queue { entry, key, edit }, cx)
    }

    fn edit_queued(
        &mut self,
        queued: &session::Queued,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = queued.key else {
            return;
        };
        if self.queue_edit.is_some() {
            self.finish_queued_then(true, Some(key), window, cx);
            return;
        }
        let here = !self.session.read(cx).is_mirror();
        if here && !self.session.update(cx, |c, cx| c.take_queued(key, cx)) {
            return;
        }
        let text = queued.text.clone();
        let input = cx.new(|cx| {
            AreaState::new(window, cx)
                .auto_grow(1, 6)
                .default_value(text)
        });
        go_on(&input, window, cx);
        let typed = cx.subscribe(&input, |this, input, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                this.session.update(cx, |c, cx| c.edit_text(text, cx));
            }
        });
        self.queue_edit = Some(Editing {
            key,
            was: queued.clone(),
            here,
            input,
            _typed: typed,
        });
        cx.notify();
    }

    fn open_queued_by_key(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.queue_edit.is_some() {
            return;
        }
        let queued = self.session.read(cx).current().and_then(|run| {
            run.read(cx)
                .queue_shown()
                .into_iter()
                .find(|q| q.key == Some(key))
        });
        if let Some(queued) = queued {
            self.edit_queued(&queued, window, cx);
        }
    }

    /// Closes the editor of a message that went to the box meanwhile.
    pub(super) fn follow_edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let edited = self.session.read(cx).editing(cx).map(|s| s.queue_key);
        let gone = |edit: &mut Editing| edit.here && edited != Some(edit.key);
        if self.queue_edit.take_if(gone).is_some() {
            self.focus(window, cx);
        }
    }

    fn put_back_edited(&self, text: String, cx: &mut App) {
        self.session.update(cx, |chat, cx| {
            chat.edit_text(text, cx);
            chat.put_back_edited(cx);
        });
    }

    /// Saves a change when its page goes.
    pub(super) fn leave_edited(&mut self, cx: &mut App) {
        let Some(edit) = self.queue_edit.take() else {
            return;
        };
        let text = edit.input.read(cx).value().trim().to_owned();
        let changed = text != edit.was.text && !(text.is_empty() && edit.was.chips.is_empty());
        if edit.here {
            self.put_back_edited(if changed { text } else { edit.was.text }, cx);
        } else if changed {
            self.rewrite(edit.key, &edit.was, text, true, cx).detach();
        }
    }

    fn finish_queued(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_queued_then(save, None, window, cx);
    }

    fn finish_queued_then(
        &mut self,
        save: bool,
        next: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = &self.queue_edit else {
            return;
        };
        let chat = self.session.read(cx);
        let there = match edit.here {
            true => chat.can_requeue(cx),
            false => !save || connected(chat, cx),
        };
        if !there {
            return kernel::activity::say(
                "The chat is unavailable. Your queued message is still here.",
                true,
                cx,
            );
        }
        let text = edit.input.read(cx).value().trim().to_owned();
        if save && text.is_empty() && edit.was.chips.is_empty() {
            return kernel::activity::say("Write a prompt or attach a file.", true, cx);
        }
        if !edit.here && save && text != edit.was.text {
            let key = edit.key;
            let done = self.rewrite(key, &edit.was, text, false, cx);
            // Without an answer it stays open, as nobody knows what the message says.
            return crate::spawn_entity_in(window, cx, async move |this, cx| {
                if done.await {
                    _ = this.update_in(cx, |this, window, cx| {
                        this.close_editor(key, window, cx);
                        if let Some(next) = next {
                            this.open_queued_by_key(next, window, cx);
                        }
                    });
                }
            })
            .detach();
        }
        let key = edit.key;
        if edit.here {
            self.put_back_edited(if save { text } else { edit.was.text.clone() }, cx);
        }
        self.close_editor(key, window, cx);
        if let Some(next) = next {
            self.open_queued_by_key(next, window, cx);
        }
    }

    fn close_editor(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.queue_edit.take_if(|edit| edit.key == key).is_some() {
            self.focus(window, cx);
            cx.notify();
        }
    }

    /// Gives a message on another machine its new text. One that the agent has already comes to the
    /// box, and without an answer the words of an editor that `leaves` do too. False when they stay in
    /// the editor.
    fn rewrite(
        &self,
        key: u64,
        was: &session::Queued,
        text: String,
        leaves: bool,
        cx: &mut App,
    ) -> Task<bool> {
        let sent = self.waiting_there(was, cx);
        let sent = sent.map(|at| self.outgoing[at].clone());
        let (chat, chips) = (self.session.clone(), was.chips.clone());
        let done = self.change_queue(key, QueueEdit::Text(text.clone()), cx);
        kernel::spawn_or(
            cx,
            || false,
            async move |cx| {
                let done = done.await;
                cx.update(|cx| match done {
                    WriteOutcome::Confirmed(()) => {
                        if let Some(sent) = sent {
                            sent.update(cx, |sent, cx| sent.rewrite(text, cx));
                        }
                        true
                    }
                    WriteOutcome::Unknown if !leaves => false,
                    _ => {
                        to_box(chat, text, chips, sent, cx);
                        true
                    }
                })
            },
        )
    }

    fn remove_queued(&mut self, key: u64, queued: &session::Queued, cx: &mut Context<Self>) {
        let sent = self.waiting_there(queued, cx);
        let sent = sent.map(|at| self.outgoing.remove(at));
        if let Some(sent) = &sent {
            // Its copies go with its row, so a row that comes back writes them again.
            sent.update(cx, |sent, _| sent.forget_copies());
        }
        let removed = Removed {
            key,
            message: queued.clone(),
            sent,
            goes: Task::ready(()),
        };
        let done = self.change_queue(key, QueueEdit::Remove, cx);
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            _ = this.update(cx, |this, cx| match done {
                WriteOutcome::Confirmed(()) => this.show_removed(removed, cx),
                _ => this.outgoing.extend(removed.sent),
            });
        })
        .detach();
    }

    /// Offers for a while to bring the message back.
    fn show_removed(&mut self, mut removed: Removed, cx: &mut Context<Self>) {
        let key = removed.key;
        removed.goes = kernel::spawn_entity(cx, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            _ = this.update(cx, |this, cx| {
                this.queue_removed.retain(|row| row.key != key);
                cx.notify();
            });
        });
        self.queue_removed.push(removed);
        cx.notify();
    }

    /// Brings a removed message back to the queue, or to the box when that is no longer there.
    fn undo_queued(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(at) = self.queue_removed.iter().position(|row| row.key == key) else {
            return;
        };
        let removed = self.queue_removed.remove(at);
        let done = self.change_queue(key, QueueEdit::Restore, cx);
        let chat = self.session.clone();
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            if let WriteOutcome::Refused(_) = done {
                let Removed { message, sent, .. } = removed;
                return cx.update(|cx| match chat.read(cx).is_mirror() {
                    true => to_box(chat, message.text, message.chips, sent, cx),
                    false => chat.update(cx, |chat, cx| chat.removed_to_box(key, cx)),
                });
            }
            _ = this.update(cx, |this, cx| match done {
                WriteOutcome::Confirmed(()) => this.outgoing.extend(removed.sent),
                _ => this.show_removed(removed, cx),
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
            let at = match &run.editing {
                Some(edited) => {
                    let after = run.queue.iter().position(|s| s.place > edited.place);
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
            Some(Editing { here: false, .. }) => number - 1,
            _ => i,
        };
        let to_here = cx.listener(move |this, Queued(key): &Queued, _, cx| {
            this.change_queue(*key, QueueEdit::Move(to), cx).detach();
        });
        let what = (Queued(key), title.into());
        movable(id(".place"), Axis::Vertical, i, what, line, to_here).into_any_element()
    }

    fn queue_editor(&self, at: usize, edit: &Editing, cx: &Context<Self>) -> AnyElement {
        let files: Vec<_> = edit.was.chips.iter().map(|c| c.name.as_str()).collect();
        let save = button("chat.queue.save", "Save")
            .on_click(cx.listener(|this, _, window, cx| this.finish_queued(true, window, cx)));
        let cancel = button("chat.queue.cancel", "Cancel")
            .quiet()
            .on_click(cx.listener(|this, _, window, cx| this.finish_queued(false, window, cx)));
        let editor = column()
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
            });
        let me = self.me.clone();
        on_escape(editor, move |window, cx| {
            me.update(cx, |this, cx| this.finish_queued(false, window, cx))
                .is_ok()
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
