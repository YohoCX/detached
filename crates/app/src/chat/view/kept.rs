//! What of the box outlives the app: the draft, and how the last turn was cut off.

use std::path::PathBuf;

use detached_core::backend::{Part, StopReason};
use gpui_kit::{App, AppContext, Context, Entity, Window};
use kernel::calls::ScopeId;
use kernel::chat::{Chat, DRAFT, KeptPart, by_id, delete_copies, draft_file, save_part};
use kernel::session::{End, Item, State};
use kernel::{blocking, ui_state};
use kit::controls::fill;
use kit::input::InputContent;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ChatView, Outgoing};
use crate::chat::state::{Attached, Draft};

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    pub(super) text: String,
    pub(super) pasted: Vec<String>,
    pub(super) files: Vec<KeptFile>,
    /// The agent worked when the app closed.
    cut: bool,
    /// Why the last answer is not whole.
    pub(super) stop: Option<StopReason>,
    pub(super) sent: Vec<Sent>,
}

/// A message to another machine that is not known to be there.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Sent {
    /// None for a draft that made room for a returned message.
    pub(super) receipt: Option<String>,
    #[serde(default)]
    pub(super) now: bool,
    pub(super) text: String,
    pub(super) pasted: Vec<String>,
    pub(super) files: Vec<KeptPart>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum KeptFile {
    /// Read again from where it is.
    At(PathBuf),
    Copied(KeptPart),
}

/// The folder and the number of each chat of a mission here that has something in its box.
pub(in crate::chat) fn written(scope: &ScopeId, mission: &str, cx: &App) -> Vec<(String, u32)> {
    let under = scope.ui_key(DRAFT, &[mission, ""]);
    let place = |(key, value): (&String, &Value)| {
        let (repo, n) = key.strip_prefix(&under)?.rsplit_once('.')?;
        let kept = Kept::deserialize(value).ok()?;
        let n = n.parse().ok()?;
        kept.has_words().then(|| (repo.to_owned(), n))
    };
    ui_state::values(cx).filter_map(place).collect()
}

/// Whether the box of `chat` has something in it, or had when its tab was closed.
pub(in crate::chat) fn is_written(chat: &Chat, cx: &App) -> bool {
    ui_state::get(&chat.ui_key(DRAFT), cx).is_some_and(|kept: Kept| kept.has_words())
}

/// What the box of `chat` begins with, and the files to read for it; `draft` is what the view before
/// left in memory.
pub(super) fn written_before(
    mut draft: Draft,
    chat: &Entity<Chat>,
    cx: &mut App,
) -> (Draft, Kept, Vec<KeptFile>) {
    let kept = Kept::of(chat, cx);
    let mut files = vec![];
    if draft.is_empty() {
        draft.pasted = kept.pasted.clone();
        files = kept.files.clone();
    }
    // The disk has each change, the memory only what it was left with.
    if draft.text.text().as_ref() != kept.text {
        draft.text = InputContent::from(kept.text.clone());
    }
    let has_draft = !draft.is_empty() || !files.is_empty();
    crate::chat::session::set_has_draft(chat, has_draft, cx);
    (draft, kept, files)
}

impl Kept {
    /// What `chat` was left with, by the last run or when it went to History.
    pub(super) fn of(chat: &Entity<Chat>, cx: &mut App) -> Self {
        chat.update(cx, |chat, _| {
            chat.take_kept_draft();
        });
        let own = |cx: &App| ui_state::get(&chat.read(cx).ui_key(DRAFT), cx);
        Self::put_by(chat, cx)
            .or_else(|| own(cx))
            .unwrap_or_default()
    }

    /// Takes what went to History with the conversation of `chat`, unless words are here already.
    fn put_by(chat: &Entity<Chat>, cx: &mut App) -> Option<Self> {
        let key = chat.read(cx).ui_key(DRAFT);
        let own = ui_state::get::<Self>(&key, cx).filter(|own| !own.has_words());
        if own.is_some() {
            // How a turn ended does not stand in its way.
            ui_state::remove(&key, cx);
        }
        if !chat.update(cx, |chat, cx| chat.take_down(DRAFT, cx)) {
            if let Some(own) = own {
                ui_state::set(&key, &own, cx);
            }
            return None;
        }
        let mut kept: Self = ui_state::get(&key, cx)?;
        kept.cut = false;
        ui_state::set(&key, &kept, cx);
        Some(kept)
    }

    fn has_words(&self) -> bool {
        let empty = self.text.is_empty() && self.pasted.is_empty() && self.files.is_empty();
        !empty || !self.sent.is_empty()
    }

    fn copies(&self) -> impl Iterator<Item = &PathBuf> {
        let own = self.files.iter().filter_map(|file| match file {
            KeptFile::At(_) => None,
            KeptFile::Copied(part) => Some(part),
        });
        let sent = self.sent.iter().flat_map(|sent| &sent.files);
        own.chain(sent).filter_map(|part| part.saved.as_ref())
    }
}

/// Keeps `a`, as a copy when no file here has it.
fn keep_file(a: &mut Attached, local: bool, cx: &mut App) -> Option<KeptFile> {
    let image = matches!(a.part, Part::Image { .. });
    let here = a.source.as_ref().filter(|p| local && p.is_absolute());
    match here.filter(|_| !image) {
        Some(path) => Some(KeptFile::At(path.clone())),
        None => keep_copy(a, cx).map(KeptFile::Copied),
    }
}

pub(super) fn keep_copy(a: &mut Attached, cx: &mut App) -> Option<KeptPart> {
    let whole = match &a.part {
        Part::Image { .. } => true,
        Part::File { text, .. } => text.is_some(),
    };
    if a.saved.is_none() {
        if a.reading || a.note.is_some() {
            return None;
        }
        if whole {
            let (part, to) = (a.part.clone(), draft_file(cx));
            a.saved = Some(to.clone());
            let saved = blocking::save(cx, move || save_part(part, &to));
            kernel::spawn(cx, async move |cx| {
                if let Err(e) = saved.await {
                    let e = format!("Could not keep a file of your draft: {e}");
                    cx.update(|cx| kernel::activity::say(e, true, cx));
                }
            })
            .detach();
        }
    }
    let mut part = KeptPart::new(&a.part, a.saved.clone());
    part.path = part.path.or(a.source.clone());
    Some(part)
}

impl ChatView {
    /// Loads a shelved draft taken down into an existing blank view without overwriting typing.
    pub(super) fn take_kept_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.session.update(cx, |chat, _| chat.take_kept_draft())
            || !self.composer_empty(cx)
            || !self.outgoing.is_empty()
        {
            return;
        }
        let key = self.session.read(cx).ui_key(DRAFT);
        let kept: Kept = ui_state::get(&key, cx).unwrap_or_default();
        let (text, files, sent) = (kept.text.clone(), kept.files.clone(), kept.sent.clone());
        self.pasted = kept.pasted.clone();
        self.kept = kept;
        self.hold_again(files, cx);
        self.send_again(sent, cx);
        for entry in &self.outgoing {
            Self::observe_outgoing(entry, cx);
        }
        self.input.update(cx, |s, cx| fill(s, text, window, cx));
        let has = !self.composer_empty(cx) || !self.kept.files.is_empty();
        crate::chat::session::set_has_draft(&self.session, has, cx);
    }

    pub(super) fn keep(&mut self, cx: &mut Context<Self>) {
        if self.handed_on {
            return;
        }
        let local = !self.session.read(cx).is_mirror();
        let files = self.attached.iter_mut();
        let files = files.filter_map(|a| keep_file(a, local, cx)).collect();
        let sent = self.outgoing.iter();
        let sent = sent.filter_map(|entry| entry.update(cx, |p, cx| p.keep(&self.session, cx)));
        let sent = sent.collect();
        let chat = self.session.read(cx);
        if !chat.is_mirror() && by_id(chat.scope(), chat.id(), cx).is_none() {
            // It was closed, and its words are put by.
            return;
        }
        let run = chat.current().map(|s| s.read(cx));
        let (cut, stop) = match run {
            // What was cut off goes on there.
            _ if chat.terminal => (false, None),
            None => (self.kept.cut, self.kept.stop),
            Some(s) if s.state == State::Running => (!s.stopping(), None),
            Some(s) => {
                let ends = s.items.iter().rev().find_map(|item| match item {
                    Item::End { stop, .. } => Some(*stop),
                    Item::PastTurn(_) => Some(self.kept.stop),
                    _ => None,
                });
                let whole = matches!(s.state, State::Idle | State::Ended(End::Trust));
                (self.kept.cut && !whole, ends.unwrap_or(self.kept.stop))
            }
        };
        let whole = [StopReason::EndTurn, StopReason::Cancelled];
        let kept = Kept {
            text: self.input.read(cx).value().to_string(),
            pasted: self.pasted.clone(),
            files,
            cut,
            stop: stop.filter(|stop| !whole.contains(stop)),
            sent,
        };
        if kept == self.kept {
            return;
        }
        let key = chat.ui_key(DRAFT);
        let gone = |file: &&PathBuf| !kept.copies().any(|f| f == *file);
        delete_copies(self.kept.copies().filter(gone).cloned(), cx);
        match kept == Kept::default() {
            true => ui_state::remove(&key, cx),
            false => ui_state::set(&key, &kept, cx),
        }
        self.kept = kept;
    }

    /// Which conversation a chat of another machine has is known late, and so are the words put by
    /// with it.
    pub(super) fn take_down(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chat = self.session.read(cx);
        let said = chat.conversation(cx);
        if self.left.is_some() && self.left.as_deref() != said {
            self.left = None;
        }
        let written = !self.input.read(cx).value().is_empty() || !self.attached.is_empty();
        if !chat.is_mirror() || said.is_none() || self.left.is_some() || written {
            return;
        }
        self.left = said.map(str::to_owned);
        if let Some(kept) = Kept::put_by(&self.session, cx) {
            self.pasted = kept.pasted.clone();
            (self.input).update(cx, |s, cx| fill(s, &kept.text, window, cx));
            self.hold_again(kept.files.clone(), cx);
            if self.outgoing.is_empty() {
                self.send_again(kept.sent, cx);
            }
            self.composer_changed(window, cx);
        }
    }

    /// Holds again what the draft held, in its order.
    pub(super) fn hold_again(&mut self, files: Vec<KeptFile>, cx: &mut Context<Self>) {
        for file in files {
            let part = match file {
                KeptFile::At(path) => {
                    self.attach(vec![path], false, cx);
                    continue;
                }
                KeptFile::Copied(part) => part,
            };
            let slot = Attached::kept(&part);
            let id = slot.id;
            self.attached.push(slot);
            self.read_again(vec![id], vec![part], cx);
        }
    }

    /// Shows again what may not have reached its machine.
    pub(super) fn send_again(&mut self, sent: Vec<Sent>, cx: &mut Context<Self>) {
        for mut sent in sent {
            let files = std::mem::take(&mut sent.files);
            let attached: Vec<_> = files.iter().map(Attached::kept).collect();
            let ids = attached.iter().map(|a| a.id).collect();
            self.outgoing
                .push(cx.new(|_| Outgoing::again(sent, attached)));
            self.read_again(ids, files, cx);
        }
    }

    pub(super) fn read_again(
        &mut self,
        ids: Vec<usize>,
        files: Vec<KeptPart>,
        cx: &mut Context<Self>,
    ) {
        let read = blocking::run(cx, move || {
            let gone = |_| "Its copy is gone. Attach it again.".to_string();
            let files = files.into_iter();
            Ok(files.map(|part| part.read().map_err(gone)).collect())
        });
        self.fill(ids, read, Attached::restored, cx);
    }

    /// The last turn was cut off as the app closed, and nothing was said since.
    pub(super) fn was_cut(&self, cx: &App) -> bool {
        let chat = self.session.read(cx);
        self.kept.cut
            && chat.live(cx).is_none()
            && !chat.busy(cx)
            && chat.sessions.iter().any(|s| !s.read(cx).items.is_empty())
    }
}
