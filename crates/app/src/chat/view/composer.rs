//! The box a message to the agent is written in.

mod agent;
mod held;
mod suggest;

use std::path::PathBuf;

use detached_core::backend::{Chip, Part};
use detached_core::error::Result as CoreResult;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, ClipboardEntry, ClipboardItem, Context, Div, Entity, ExternalPaths, ImageFormat,
    InteractiveElement, IntoElement, ParentElement, Styled, Task, Window, deferred, div,
};
use kernel::blocking;
use kernel::calls::Attachment;
use kernel::chat::{Chat, KeptPart};
use kit::basis::small;
use kit::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, Paste};
use kit::patterns::{Composer, Sent, composer};
use kit::tokens::{radius, space};

use super::ChatView;
use super::transcript::chat_scoped_repos;
use crate::chat::state::Attached;
use crate::files::DragFile;

pub(super) use suggest::Suggest;

/// What a pasted image may be: the formats an agent takes.
const IMAGES: [ImageFormat; 4] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::Webp,
];

/// The files of a message that was sent, from the copies its machine kept.
pub(super) fn read_files(
    chat: &Entity<Chat>,
    chips: Vec<Chip>,
    cx: &mut App,
) -> Task<Vec<Attached>> {
    let chat = chat.read(cx);
    let paths: Vec<_> = chips.iter().filter_map(|c| c.saved.clone()).collect();
    let read = match crate::chat::route(chat.scope(), cx) {
        Some(scope) if !paths.is_empty() => {
            scope.chat_attachments(cx, paths, chat_scoped_repos(chat, cx))
        }
        _ => Task::ready(Ok(vec![])),
    };
    cx.spawn(async move |_| {
        let mut read = read.await.unwrap_or_default().into_iter();
        let files = chips.into_iter().map(|chip| {
            let file = chip.saved.as_ref().and_then(|_| read.next());
            Attached::sent(&chip, file.and_then(Result::ok))
        });
        files.collect()
    })
}

impl ChatView {
    pub(super) fn clear_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pasted.clear();
        self.attached.clear();
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.composer_changed(window, cx);
        self.follow_end();
    }

    pub(super) fn composer_empty(&self, cx: &App) -> bool {
        self.input.read(cx).value().trim().is_empty()
            && self.pasted.is_empty()
            && self.attached.is_empty()
    }

    fn can_stop_now(&self, cx: &App) -> bool {
        let chat = self.session.read(cx);
        chat.can_stop(cx) && crate::chat::connected(chat, cx)
    }

    pub(super) fn stopping(&self, cx: &App) -> bool {
        let session = self.session.read(cx).current();
        session.is_some_and(|s| s.read(cx).stopping())
    }

    /// Whether the agent taking the next message is known to take no images.
    pub(super) fn takes_no_images(&self, cx: &App) -> bool {
        self.session.read(cx).takes_no_images(cx)
    }

    /// Reads the files off the UI thread and holds them beside the composer.
    pub(super) fn attach(&mut self, paths: Vec<PathBuf>, host_paths: bool, cx: &mut Context<Self>) {
        let reading = |p: &PathBuf| Attached::reading(p, host_paths);
        let chips: Vec<_> = paths.iter().map(reading).collect();
        let ids = chips.iter().map(|a| a.id).collect();
        self.attached.extend(chips);
        self.read(ids, paths, host_paths, cx);
    }

    /// Reads again the files whose reading ended with the view that began it.
    pub(super) fn read_on(&mut self, cx: &mut Context<Self>) {
        let unread = self.attached.iter().filter(|a| a.reading);
        let (ids, copies): (Vec<_>, Vec<_>) = unread
            .filter_map(|a| Some((a.id, KeptPart::new(&a.part, Some(a.saved.clone()?)))))
            .unzip();
        if !ids.is_empty() {
            self.read_again(ids, copies, cx);
        }
        for there in [true, false] {
            let unread = self.attached.iter().filter(|a| a.reading);
            let unread = unread.filter(|a| a.saved.is_none() && a.there == there);
            let (ids, paths): (Vec<_>, Vec<_>) = unread
                .filter_map(|a| Some((a.id, a.source.clone()?)))
                .unzip();
            if !ids.is_empty() {
                self.read(ids, paths, there, cx);
            }
        }
    }

    fn read(
        &mut self,
        ids: Vec<usize>,
        paths: Vec<PathBuf>,
        host_paths: bool,
        cx: &mut Context<Self>,
    ) {
        let chat = self.session.read(cx);
        let local_upload = chat.is_mirror() && !host_paths;
        let scope = if chat.is_mirror() && host_paths {
            let Some(scope) = crate::chat::route(chat.scope(), cx) else {
                self.attached.retain(|a| !ids.contains(&a.id));
                kernel::activity::say("Host workspace is unavailable", true, cx);
                return;
            };
            Some(scope)
        } else {
            None
        };
        let repos = chat_scoped_repos(chat, cx);
        let job = if let Some(scope) = scope {
            scope.chat_attachments(cx, paths, repos)
        } else {
            blocking::run(cx, move || {
                Ok(paths
                    .iter()
                    .map(|p| Attachment::load(p, &repos).map_err(|e| e.to_string()))
                    .collect())
            })
        };
        let held = move |file| {
            let mut a = Attached::loaded(file);
            if local_upload && let Part::File { path, text } = &mut a.part {
                if text.is_none() {
                    let note = match a.size > kernel::calls::TEXT_MAX {
                        true => "Over 100 KB: too big to send to another machine",
                        false => "Attach a text file or image from this computer",
                    };
                    a.note = Some(note.into());
                }
                *path = path.file_name().map(PathBuf::from).unwrap_or_default();
            }
            a
        };
        self.fill(ids, job, held, cx);
    }

    /// Fills the chips `ids` with what `job` read for them, wherever they are by then.
    pub(super) fn fill<T: 'static>(
        &mut self,
        ids: Vec<usize>,
        job: Task<CoreResult<Vec<Result<T, String>>>>,
        held: impl Fn(T) -> Attached + 'static,
        cx: &mut Context<Self>,
    ) {
        kernel::spawn_entity(cx, async move |this, cx| {
            let found = match job.await {
                Ok(found) => found,
                Err(e) => (0..ids.len()).map(|_| Err(e.to_string())).collect(),
            };
            this.update(cx, |this, cx| {
                for (id, found) in ids.into_iter().zip(found) {
                    let loaded = |slot: &mut Attached| match found {
                        Ok(file) => {
                            *slot = Attached {
                                id,
                                source: slot.source.clone(),
                                saved: slot.saved.clone(),
                                ..held(file)
                            };
                        }
                        Err(e) => (slot.reading, slot.note) = (false, Some(e)),
                    };
                    if let Some(slot) = this.attached.iter_mut().find(|a| a.id == id) {
                        loaded(slot);
                    } else if let Some((entry, index)) = this.outgoing.iter().find_map(|entry| {
                        let attached = &entry.read(cx).draft.attached;
                        Some((entry, attached.iter().position(|a| a.id == id)?))
                    }) {
                        entry.update(cx, |p, cx| {
                            loaded(&mut p.draft.attached[index]);
                            cx.notify();
                        });
                    }
                }
                this.draft_changed(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn unattach(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.attached.retain(|a| a.id != id);
        self.focus(window, cx);
        self.composer_changed(window, cx);
    }

    pub(crate) fn attach_part(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        let mut chip = Attached::restored(part);
        chip.source = None;
        self.attached.push(chip);
        self.focus(window, cx);
        self.composer_changed(window, cx);
    }

    /// Puts pasted text `i` back into the input at the cursor.
    fn expand(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.pasted.remove(i);
        self.input.update(cx, |s, cx| s.replace(text, window, cx));
        self.focus(window, cx);
        self.composer_changed(window, cx);
    }

    /// Takes files, images and long texts; the rest is pasted as usual.
    fn paste(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (mut paths, mut images, mut skipped) = (vec![], vec![], false);
        for entry in &item.entries {
            match entry {
                ClipboardEntry::ExternalPaths(p) => paths.extend(p.paths().to_vec()),
                ClipboardEntry::Image(i) if IMAGES.contains(&i.format) => {
                    images.push(Part::Image {
                        mime: i.format.mime_type().into(),
                        data: i.bytes.clone(),
                    })
                }
                ClipboardEntry::Image(_) => skipped = true,
                _ => {}
            }
        }
        if !paths.is_empty() || !images.is_empty() {
            self.attached
                .extend(images.into_iter().map(Attached::restored));
            if !paths.is_empty() {
                self.attach(paths, false, cx);
            }
        } else if skipped {
            let note = "This image format is not supported; paste a PNG";
            kernel::activity::say(note, false, cx);
        } else if let Some(text) = item.text().filter(|t| is_long(t)) {
            self.input.update(cx, |s, cx| {
                if !s.selected_range().is_empty() {
                    s.replace("", window, cx);
                }
            });
            self.pasted.push(text);
        } else {
            return false;
        }
        self.composer_changed(window, cx);
        true
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_stale_suggest(cx);
        if let Some(s) = self.suggest.take() {
            self.dismissed_suggest = Some(s.word);
            self._files = None;
            cx.stop_propagation();
            cx.notify();
        } else if self.unlisted {
            self.unlisted = false;
            self.dismissed_suggest = self.slash_word(cx);
            cx.stop_propagation();
            cx.notify();
        } else if !self.finding
            && self.queue_edit.is_none()
            && !window.has_active_prompt()
            && self.composer_empty(cx)
            && self.can_stop_now(cx)
        {
            cx.stop_propagation();
            crate::chat::stop(&self.session, window, cx);
        }
    }

    /// The box with its keys, what is dropped on it and what stands over it.
    pub(super) fn message_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.drop_stale_suggest(cx);
        let field = self.field(window, cx);
        let c = kit::colors(cx);
        let taken = move |d: gpui_kit::StyleRefinement| d.bg(c.run.opacity(0.16));
        // The field of a queued message stands in the box too.
        let own = |this: &Self, window: &Window, cx: &App| this.input_focus(cx).is_focused(window);
        let keys = div()
            .id("chat.input")
            .test_support()
            .w_full()
            .rounded(radius::INPUT)
            .drag_over::<ExternalPaths>(move |d, _, _, _| taken(d))
            .drag_over::<DragFile>(move |d, _, _, _| taken(d))
            .capture_action(cx.listener(move |this, e: &Enter, window, cx| {
                if !own(this, window, cx) || e.shift || window.modifiers().shift {
                    return;
                }
                cx.stop_propagation();
                match this.active_suggest(cx) {
                    Some(hi) => this.accept(hi, window, cx),
                    None => this.send(e.secondary, window, cx),
                }
            }))
            .capture_action(cx.listener(move |this, _: &IndentInline, window, cx| {
                if own(this, window, cx)
                    && let Some(hi) = this.active_suggest(cx)
                {
                    cx.stop_propagation();
                    this.accept(hi, window, cx);
                }
            }))
            .capture_action(cx.listener(move |this, _: &Escape, window, cx| {
                if own(this, window, cx) {
                    this.escape(window, cx);
                }
            }))
            .capture_action(cx.listener(move |this, _: &MoveUp, window, cx| {
                if own(this, window, cx) {
                    this.step(false, cx);
                }
            }))
            .capture_action(cx.listener(move |this, _: &MoveDown, window, cx| {
                if own(this, window, cx) {
                    this.step(true, cx);
                }
            }))
            .capture_action(cx.listener(move |this, _: &Paste, window, cx| {
                if own(this, window, cx)
                    && let Some(item) = cx.read_from_clipboard()
                    && this.paste(&item, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .child(field);
        let offers = self.suggestions(cx).map(|offers| {
            div()
                .absolute()
                .bottom_full()
                .left_0()
                .right_0()
                .pb(space::SM)
                .child(offers)
        });
        div()
            .relative()
            .w_full()
            .children(offers.map(deferred))
            .child(keys)
    }

    fn field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Composer {
        let held = self.held(window, cx);
        let chat = self.session.read(cx);
        let online = crate::chat::connected(chat, cx);
        let works = self.can_stop_now(cx);
        let why = self.send_blocked(cx).or_else(|| {
            self.attached
                .iter()
                .any(|a| a.reading)
                .then_some("Reading attached files")
        });
        let me = self.me.clone();
        let mut field = composer("chat.composer", &self.input, suggest::sign)
            .buttons("chat.send", "chat.stop")
            .works(works)
            .stopping(self.stopping(cx))
            .holds(held.is_some())
            .disabled(why.is_some())
            .lead(self.attach_button(cx))
            .on_sent(move |what, window, cx| {
                me.update(cx, |this, cx| {
                    match what {
                        Sent::Stop => crate::chat::stop(&this.session, window, cx),
                        Sent::Next => this.send(false, window, cx),
                        Sent::Now => this.send(true, window, cx),
                    }
                    this.focus(window, cx);
                })
                .ok();
            });
        if let Some(why) = why {
            field = field.tip(why);
        }
        if online {
            let who = self.who(cx);
            field = field.lead(who.model_button(cx));
            if let Some(effort) = who.effort_button() {
                field = field.lead(effort);
            }
            field = field.lead(self.how_button(cx));
        } else {
            field = field.lead(small("Waits for its machine").dim());
        }
        if chat.terminal {
            field = field.trail(small("In a terminal").dim());
        }
        field = field.trail(self.context_button(cx));
        for over in [self.queue_rows(cx).map(IntoElement::into_any_element), held]
            .into_iter()
            .flatten()
        {
            field = field.over(over);
        }
        field
    }
}

/// A paste of more than 20 lines or 2000 characters.
pub(super) fn is_long(text: &str) -> bool {
    !text.trim().is_empty() && (text.lines().count() > 20 || text.chars().count() > 2000)
}

pub(super) fn placeholder(name: &str) -> String {
    format!("Message {name}…")
}
