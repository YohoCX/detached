//! What a chat has yet to do, kept over a restart of the app: the messages that wait and the moment
//! it goes on by itself.

mod state;

use std::collections::HashSet;
use std::fs::DirEntry;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use detached_core::backend::{Chip, Kind, Mode, Part, Prompt, Spec, random};
use detached_core::error::Result;
use detached_core::sessions::{self, Beginning, MAIN};
use gpui::{App, Context, Entity};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use state::Cut;
use state::{GoesOn, How, cut_state, strip_closed_cut};

use super::settings::provider;
use super::{Chat, topic_of};
use crate::calls::ScopeId;
use crate::inbox::Wake;
use crate::session::{Item, PromptState, Retry, Session, State, Submission};
use crate::workspace::Workspace;
use crate::{blocking, ui_state};

pub(super) const QUEUE: &str = "chat.queue";
/// Where the box of a chat keeps its draft.
pub const DRAFT: &str = "chat.kept";
const SAID: &str = "chat.said";
/// Receipts of the last messages that the agent of a chat has heard.
const HEARD: &str = "chat.heard";

/// A part of a message as it is kept: where to read it again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptPart {
    /// What kind of image it is; None for a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mime: Option<String>,
    /// The file it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Our copy of what goes in whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<PathBuf>,
}

impl KeptPart {
    pub fn new(part: &Part, saved: Option<PathBuf>) -> Self {
        let (mime, path, saved) = match part {
            Part::Image { mime, .. } => (Some(mime.clone()), None, saved),
            Part::File { path, text } => {
                (None, Some(path.clone()), saved.filter(|_| text.is_some()))
            }
        };
        Self { mime, path, saved }
    }

    /// The part before it is read.
    pub fn unread(&self) -> Part {
        match &self.mime {
            Some(mime) => Part::Image {
                mime: mime.clone(),
                data: vec![],
            },
            None => Part::File {
                path: self.path.clone().unwrap_or_default(),
                text: self.saved.as_ref().map(|_| String::new()),
            },
        }
    }

    pub fn read(self) -> Result<Part> {
        Ok(match (self.mime, self.saved) {
            (Some(mime), saved) => Part::Image {
                mime,
                data: std::fs::read(saved.unwrap_or_default())?,
            },
            (None, saved) => Part::File {
                path: self.path.unwrap_or_default(),
                text: saved.map(std::fs::read_to_string).transpose()?,
            },
        })
    }
}

/// Writes what of `part` goes in whole to `to`.
pub fn save_part(part: Part, to: &Path) -> Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match part {
        Part::Image { data, .. } => detached_core::store::atomic(to, &data)?,
        Part::File { text: Some(t), .. } => detached_core::store::atomic(to, t.as_bytes())?,
        Part::File { path, .. } => _ = std::fs::copy(path, to)?,
    }
    Ok(())
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Message {
    text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parts: Vec<(KeptPart, Chip)>,
    #[serde(default)]
    waits: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    given: Option<usize>,
    /// By what the window that sent it knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt: Option<String>,
}

impl From<&Submission> for Message {
    fn from(s: &Submission) -> Self {
        let parts = s.prompt.parts.iter().zip(s.prompt.chips());
        Self {
            text: s.prompt.text.clone(),
            parts: parts
                .map(|(part, chip)| (KeptPart::new(part, chip.saved.clone()), chip))
                .collect(),
            waits: s.waits,
            given: s.given,
            receipt: s.receipt.clone(),
        }
    }
}

/// Messages, and the names of their files that are gone.
type Read = (Vec<Submission>, Vec<Vec<String>>);

impl Message {
    /// The message, and the names of its files that are gone.
    fn read(self) -> (Submission, Vec<String>) {
        let (mut prompt, mut gone) = (Prompt::from(self.text), vec![]);
        for (part, chip) in self.parts {
            match part.read() {
                Ok(part) => {
                    prompt.parts.push(part);
                    prompt.chips.push(chip);
                }
                Err(_) => gone.push(chip.name),
            }
        }
        let mut message = Submission::new(prompt, self.receipt).waits(self.waits);
        message.given = self.given;
        (message, gone)
    }
}

#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    queue: Vec<Message>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    returned: Vec<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    goes_on: Option<GoesOn>,
    /// When the limit that is out resets, in ms since the epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cut: Option<Cut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    conversation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    begun: Option<Begun>,
}

/// How many receipts are kept for a window that asks again after a lost answer.
const RECEIPTS: usize = 32;

/// A mission whose agent has yet to take its first message; no conversation leads to its chat.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Begun {
    begin: Beginning,
    workspace: String,
    mission: String,
    repo: String,
    number: u32,
    provider: String,
    mode: Option<String>,
    model: Option<String>,
    effort: Option<String>,
}

/// What `Chat::keep` has to know besides the queue.
#[derive(Default)]
pub(super) struct Keeping {
    /// What came back unheard, until a box takes it.
    returned: Vec<Submission>,
    /// What the last run left was read, and is on its way into the queue.
    taken: bool,
    reading: bool,
    /// A shelved draft was moved down by `open_past` for the box to pick up.
    draft_taken: bool,
    /// Tells the copies of its files apart; a removed message gives its numbers away again.
    pub(super) copied: usize,
}

/// Opens the chats that were to go on by themselves, and deletes the copies of earlier runs that no
/// kept message names.
pub(super) fn init(started: SystemTime, cx: &mut App) {
    let (mut waiting, mut begun, mut named) = (vec![], vec![], HashSet::new());
    for (key, value) in ui_state::values(cx) {
        name_saved(value, &mut named);
        if key.starts_with(QUEUE)
            && let Ok(kept) = Kept::deserialize(value)
        {
            let id = kept.goes_on.and(kept.conversation);
            waiting.extend(id.map(|id| (key.clone(), id)));
            begun.extend(kept.begun);
        }
    }
    // The missions are not read yet.
    let core = crate::core(cx).clone();
    let live = move |b: &Begun| {
        let set = sessions::get(&core, &b.workspace, &b.mission);
        set.is_ok_and(|set| set.archived.is_none())
    };
    let begun = blocking::run(cx, move || {
        begun.retain(live);
        begun
    });
    crate::spawn(cx, async move |cx| {
        for b in begun.await {
            cx.update(|cx| {
                let chat = super::local(b.workspace, b.mission, b.repo, b.number, vec![], cx);
                chat.update(cx, |chat, cx| chat.take_back(cx));
            });
        }
    })
    .detach();
    for (key, id) in waiting {
        super::reopen::open_waiting(cx, key, id);
    }
    let dir = copies(cx);
    blocking::run(cx, move || sweep(&dir, started, &named)).detach();
}

/// Every path under a `saved` in `value`.
fn name_saved(value: &Value, named: &mut HashSet<PathBuf>) {
    match value {
        Value::Object(all) => {
            named.extend(all.get("saved").and_then(Value::as_str).map(PathBuf::from));
            all.values().for_each(|v| name_saved(v, named));
        }
        Value::Array(all) => all.iter().for_each(|v| name_saved(v, named)),
        _ => {}
    }
}

fn sweep(dir: &Path, started: SystemTime, named: &HashSet<PathBuf>) {
    let files = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
    let old = |f: &DirEntry| {
        let modified = f.metadata().and_then(|m| m.modified());
        modified.is_ok_and(|at| at < started) && !named.contains(&f.path())
    };
    for chat in files(dir) {
        for file in files(&chat.path()).filter(old) {
            _ = std::fs::remove_file(file.path());
        }
        // Stays while it has a file.
        _ = std::fs::remove_dir(chat.path());
    }
}

impl Chat {
    /// The key of what `prefix` keeps of this chat in the UI state.
    pub fn ui_key(&self, prefix: &str) -> String {
        let mission = self.owner().map_or(MAIN, |(_, session)| session);
        let tail = [mission, &self.repo, &self.number.to_string()];
        self.scope.ui_key(prefix, &tail)
    }

    /// Its mission is in History, and what was written here waits until it comes back.
    pub fn put_away(&self, cx: &App) -> bool {
        let sets = Workspace::get(cx).sessions_in(&self.scope);
        self.owner()
            .is_some_and(|(_, id)| sets.iter().any(|s| s.id == id && s.archived.is_some()))
    }

    pub(super) fn keep(&mut self, cx: &mut App) {
        let key = self.ui_key(QUEUE);
        // What the last run left is not overwritten before it is read.
        self.kept.taken |= ui_state::value(&key, cx).is_none();
        if self.is_mirror() {
            return;
        }
        self.keep_heard(cx);
        if self.kept.reading || !self.kept.taken {
            return;
        }
        let run = self.current().map(|s| s.read(cx));
        let held = self.start.iter().flat_map(|s| &s.held);
        let queued = run.into_iter().flat_map(Session::unheard);
        let mut queue: Vec<_> = held.chain(queued).map(|s| (s.place, s.into())).collect();
        queue.sort_by_key(|(place, _)| *place);
        let waits = run.is_some_and(|s| {
            let said = s.items.iter().any(Item::is_user_turn);
            !said && !matches!(s.state, State::Ended(_))
        });
        if self.preparing.is_none() && !waits {
            self.start = None;
        }
        let unattended = matches!(self.way(cx), Mode::Auto | Mode::Full);
        let goes_on = run.and_then(|s| match (s.resume_at, &s.retry_at, s.crash_restart()) {
            (Some(at), _, _) => Some(GoesOn::new(at, How::Limit, s.resume_wakes)),
            (None, Some(retry), _) => {
                Some(GoesOn::new(retry.due, How::Retry(s.retries), retry.wake))
            }
            (None, None, Some((at, resume, restarts, wake))) if unattended => {
                Some(GoesOn::new(at, How::Crash { resume, restarts }, wake))
            }
            _ => None,
        });
        let (live_cut, disk_cut) = cut_state(self.terminal, self.cut, run);
        self.cut = live_cut;
        let limit = run.and_then(|s| s.out_until);
        let kept = Kept {
            conversation: (run
                .filter(|_| goes_on.is_some() || limit.is_some() || disk_cut.is_some()))
            .and_then(|s| s.id.clone()),
            limit,
            cut: disk_cut,
            begun: self.begun(),
            queue: queue.into_iter().map(|(_, message)| message).collect(),
            returned: self.kept.returned.iter().map(Message::from).collect(),
            goes_on,
        };
        match kept == Kept::default() {
            true => ui_state::remove(&key, cx),
            false => ui_state::set(&key, kept, cx),
        }
    }

    /// What the last run knew of the message `receipt`.
    pub(super) fn kept_state(&self, receipt: &str, cx: &App) -> Option<PromptState> {
        let kept =
            ui_state::value(&self.ui_key(QUEUE), cx).and_then(|kept| kept["queue"].as_array());
        let waits = kept.is_some_and(|all| all.iter().any(|m| m["receipt"] == receipt));
        let heard = || ui_state::has(&self.ui_key(HEARD), receipt, cx);
        (waits.then_some(PromptState::Queued)).or_else(|| heard().then_some(PromptState::Sent))
    }

    fn keep_heard(&self, cx: &mut App) {
        let heard = |s: &Entity<Session>| s.update(cx, |s, _| std::mem::take(&mut s.heard));
        let new: Vec<_> = self.sessions.iter().flat_map(heard).collect();
        if new.is_empty() {
            return;
        }
        let key = self.ui_key(HEARD);
        let mut all: Vec<String> = ui_state::get(&key, cx).unwrap_or_default();
        all.extend(new);
        ui_state::set(&key, &all[all.len().saturating_sub(RECEIPTS)..], cx);
    }

    /// Takes over what came back in `s`. Without a box here it waits in the queue once the agent
    /// rests.
    pub(super) fn take_back_from(&mut self, s: &Entity<Session>, cx: &mut Context<Self>) {
        let back = s.update(cx, |s, _| std::mem::take(&mut s.returned));
        let came = !back.is_empty();
        self.kept.returned.extend(back);
        let rests = |s: &&Entity<Session>| s.read(cx).holds_queue();
        if self.has_box {
            if came && !self.said(cx) {
                self.topic = None;
            }
        } else if let Some(s) = self.current().filter(rests).cloned() {
            let back = std::mem::take(&mut self.kept.returned);
            s.update(cx, |s, _| s.queue.extend(back));
        }
        if came {
            self.keep(cx);
        }
    }

    /// Puts `prompt` into the box of the chat, also when that is not open now.
    pub fn give_to_box(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        self.kept.returned.push(prompt.into());
        self.keep(cx);
        cx.notify();
    }

    /// Whether something waits for the box.
    pub fn has_returned(&self) -> bool {
        !self.kept.returned.is_empty()
    }

    /// What waits for the box, as one message.
    pub fn take_returned(&mut self, cx: &mut Context<Self>) -> Option<Prompt> {
        let back = std::mem::take(&mut self.kept.returned);
        let mut all = back.into_iter().map(|s| s.prompt);
        let mut one = all.next()?;
        one.chips.clear();
        for Prompt { text, parts, .. } in all {
            if !one.text.is_empty() && !text.is_empty() {
                one.text.push_str("\n\n");
            }
            one.text.push_str(&text);
            one.parts.extend(parts);
        }
        self.keep(cx);
        Some(one)
    }

    pub(super) fn forget_kept(&self, cx: &mut App) {
        if !self.is_mirror() && !self.put_away(cx) {
            forget(&self.ui_key(QUEUE), cx);
            ui_state::remove(&self.ui_key(HEARD), cx);
        }
    }

    /// Where what `prefix` keeps waits while the conversation `id` is in History.
    fn shelf(&self, prefix: &str, id: &str) -> String {
        let mission = self.owner().map_or(MAIN, |(_, session)| session);
        self.scope.ui_key(prefix, &[mission, id])
    }

    /// Puts by the draft and the queue of a chat whose conversation `id` goes to History.
    pub fn put_by(&self, id: &str, cx: &mut App) {
        for prefix in [QUEUE, DRAFT] {
            let (own, shelf) = (self.ui_key(prefix), self.shelf(prefix, id));
            if let Some(mut value) = ui_state::value(&own, cx).cloned() {
                // It does not go on by itself there.
                if let Some(kept) = value.as_object_mut() {
                    kept.remove("goes_on");
                }
                strip_closed_cut(&mut value);
                forget(&shelf, cx);
                ui_state::remove(&own, cx);
                ui_state::set(&shelf, value, cx);
            }
        }
    }

    /// Whether a shelved draft was taken down for the box to load.
    pub fn take_kept_draft(&mut self) -> bool {
        std::mem::take(&mut self.kept.draft_taken)
    }

    /// Takes back what `put_by` left under `prefix`, unless something is there already.
    pub fn take_down(&self, prefix: &str, cx: &mut App) -> bool {
        let own = self.ui_key(prefix);
        let shelf = self.conversation(cx).map(|id| self.shelf(prefix, id));
        let Some(shelf) = shelf.filter(|_| ui_state::value(&own, cx).is_none()) else {
            return false;
        };
        let Some(mut value) = ui_state::value(&shelf, cx).cloned() else {
            return false;
        };
        strip_closed_cut(&mut value);
        ui_state::remove(&shelf, cx);
        ui_state::set(&own, value, cx);
        true
    }

    pub(super) fn take_draft(&mut self, cx: &mut App) -> bool {
        if self.take_down(DRAFT, cx) {
            self.kept.draft_taken = true;
            return true;
        }
        false
    }

    /// Puts by the queue under `from` for its conversation `id`, whose chat has another number now.
    pub(super) fn shelve(&self, from: &str, id: &str, cx: &mut App) {
        let kept = ui_state::value(from, cx).filter(|kept| kept["conversation"] == id);
        let Some(kept) = kept.cloned() else {
            return;
        };
        let shelf = self.shelf(QUEUE, id);
        forget(&shelf, cx);
        ui_state::remove(from, cx);
        ui_state::set(&shelf, kept, cx);
    }

    /// Brings back what waited when the app closed or the conversation went to History; a chat that
    /// was to go on by itself opens.
    pub(super) fn take_back(&mut self, cx: &mut Context<Self>) {
        if self.take_draft(cx) {
            cx.notify();
        }
        if !self.is_mirror() && !self.kept.taken {
            let own = self.ui_key(QUEUE);
            let of = ui_state::value(&own, cx).and_then(|kept| kept["conversation"].as_str());
            let other = of.filter(|id| self.conversation(cx).is_some_and(|mine| mine != *id));
            if let Some(other) = other.map(str::to_owned) {
                self.shelve(&own, &other, cx);
            }
        }
        let back = self.take_down(QUEUE, cx);
        if self.is_mirror() || (std::mem::replace(&mut self.kept.taken, true) && !back) {
            return;
        }
        let Some(kept) = ui_state::get::<Kept>(&self.ui_key(QUEUE), cx) else {
            return;
        };
        self.kept.reading = true;
        let same = (self.current().cloned())
            .filter(|s| kept.conversation.is_some() && s.read(cx).id == kept.conversation);
        let goes_on = kept.goes_on.filter(|_| same.is_some());
        self.cut = kept.cut.filter(|_| same.is_some());
        if self.cut.is_some() {
            cx.notify();
        }
        if let (Some(s), Some(at)) = (same, kept.limit) {
            s.update(cx, |s, cx| s.limit_out(at, cx));
        }
        let begun = kept.begun;
        let (was, chosen) = (self.runs(cx), self.chosen());
        let read = blocking::run(cx, move || {
            let read = |all: Vec<Message>| all.into_iter().map(Message::read).unzip();
            (read(kept.queue), read(kept.returned))
        });
        self.work(cx, async move |this, cx| {
            let ((queue, mut gone), (returned, lost)): (Read, Read) = read.await;
            gone.extend(lost);
            this.update(cx, |chat, cx| {
                chat.kept.reading = false;
                let gone = gone.concat();
                if !gone.is_empty() {
                    let gone = format!("A message that waits lost its files: {}", gone.join(", "));
                    crate::activity::say(gone, true, cx);
                }
                let empty = |s: &Submission| s.prompt.text.is_empty() && s.prompt.parts.is_empty();
                let queue: Vec<_> = queue.into_iter().filter(|s| !empty(s)).collect();
                // A chat that began something else meanwhile keeps it; the messages wait in its box.
                match begun {
                    _ if chat.runs(cx) != was => chat.kept.returned.extend(queue),
                    Some(begun) => {
                        if chat.chosen() == chosen {
                            chat.provider = provider(&begun.provider);
                            (chat.mode, chat.model, chat.effort) =
                                (begun.mode, begun.model, begun.effort);
                        }
                        // Goes on with the worktrees the app was making when it closed.
                        chat.prepare_with(begun.begin, queue, cx);
                    }
                    None => chat.bring_back(queue, goes_on, cx),
                }
                chat.kept.returned.splice(0..0, returned);
                if let Some(s) = chat.current().cloned() {
                    chat.take_back_from(&s, cx);
                }
                chat.keep(cx);
                cx.notify();
            })
            .ok();
        });
    }

    fn begun(&self) -> Option<Begun> {
        let (workspace, mission) = self.owner.clone()?;
        Some(Begun {
            begin: self.start.as_ref()?.begin.clone(),
            workspace,
            mission,
            repo: self.repo.clone(),
            number: self.number,
            provider: self.provider.id.to_owned(),
            mode: self.mode.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
        })
    }

    /// The conversation it shows, and whether its worktrees are being made.
    fn runs(&self, cx: &App) -> (Option<String>, bool) {
        let id = self.conversation(cx).map(|id| id.to_string());
        (id, self.start.is_some())
    }

    fn chosen(&self) -> (&'static str, [Option<String>; 3]) {
        let settings = [&self.mode, &self.model, &self.effort];
        (self.provider.id, settings.map(Clone::clone))
    }

    pub(super) fn bring_back(
        &mut self,
        queue: Vec<Submission>,
        goes_on: Option<GoesOn>,
        cx: &mut Context<Self>,
    ) {
        if queue.is_empty() && goes_on.is_none() {
            return;
        }
        if self.current().is_none() {
            self.topic = queue.first().map(|s| topic_of(&s.prompt));
            let spec = Spec::new(self.provider, &self.repo, Kind::Chat);
            let s = Session::ended(spec, None, self.scope.clone(), cx);
            self.track(s, cx);
        }
        let Some(s) = self.current().cloned() else {
            return;
        };
        let live = self.live(cx).is_some();
        let unattended = matches!(self.way(cx), Mode::Auto | Mode::Full);
        let reopen = s.update(cx, |s, cx| {
            for (at, waits) in queue.into_iter().enumerate() {
                s.bring_back(at, waits, cx);
            }
            s.forget_heard();
            let reopen = match goes_on.filter(|_| !live) {
                Some(goes_on) => match goes_on.how() {
                    How::Limit => {
                        s.resume_at = Some(goes_on.at);
                        s.resume_wakes = goes_on.wake;
                        if goes_on.wake {
                            s.wake_due.get_or_insert(Wake::Retry);
                        }
                        true
                    }
                    How::Retry(n) => {
                        s.retries = n;
                        s.retry_at = Some(Retry {
                            due: goes_on.at,
                            wake: goes_on.wake,
                        });
                        if goes_on.wake {
                            s.wake_due.get_or_insert(Wake::Message);
                        }
                        true
                    }
                    How::Crash { resume, restarts } if unattended => {
                        s.restore_crash_restart(goes_on.at, resume, goes_on.wake, restarts, cx)
                    }
                    How::Crash { .. } => false,
                },
                // An agent woken before its page opened may be free.
                None => {
                    if live && !s.can_reinsert() && s.retry_at.is_none() {
                        s.next_turn(cx);
                    }
                    false
                }
            };
            cx.notify();
            reopen
        });
        if reopen && !live {
            self.reopen(cx);
        }
    }

    /// Where the copies of what goes with its messages are.
    pub(super) fn files(&self, cx: &App) -> PathBuf {
        copies(cx).join(&self.id)
    }
}

/// A new file for what a draft holds and has no file of its own.
pub fn draft_file(cx: &App) -> PathBuf {
    copies(cx).join("drafts").join(random())
}

fn copies(cx: &App) -> PathBuf {
    crate::core(cx).data_dir.join("chats")
}

/// Deletes those of `files` that are our copies.
pub fn delete_copies(files: impl IntoIterator<Item = PathBuf>, cx: &App) {
    let dir = copies(cx);
    let ours = |file: &PathBuf| {
        let inside = file.strip_prefix(&dir).map(Path::components);
        inside.is_ok_and(|mut at| at.all(|c| matches!(c, Component::Normal(_))))
    };
    let files: Vec<_> = files.into_iter().filter(ours).collect();
    if !files.is_empty() {
        let delete = move || files.iter().for_each(|f| _ = std::fs::remove_file(f));
        blocking::save(cx, delete).detach();
    }
}

/// Removes what is kept under `key`, with its files.
pub fn forget(key: &str, cx: &mut App) {
    let mut files = HashSet::new();
    if let Some(value) = ui_state::value(key, cx) {
        name_saved(value, &mut files);
        ui_state::remove(key, cx);
        delete_copies(files, cx);
    }
}

fn said_key(scope: &ScopeId, mission: &str) -> String {
    scope.ui_key(SAID, &[mission, "last"])
}

/// Keeps the last words of a mission, which its row says until its chats are open again.
pub fn keep_said(scope: &ScopeId, mission: &str, words: &str, cx: &mut App) {
    ui_state::set(&said_key(scope, mission), words, cx);
}

pub fn said(scope: &ScopeId, mission: &str, cx: &App) -> Option<String> {
    ui_state::get(&said_key(scope, mission), cx)
}

/// Removes what is kept of a mission's chats.
pub fn forget_mission(scope: &ScopeId, id: &str, cx: &mut App) {
    let under = [QUEUE, DRAFT, SAID, HEARD].map(|prefix| scope.ui_prefix(prefix, id));
    forget_all(|key| under.iter().any(|u| key.starts_with(u)), cx);
}

/// Removes what `put_by` left of a conversation that is deleted.
pub fn forget_conversation(id: &str, cx: &mut App) {
    let ours = |key: &str| [QUEUE, DRAFT].iter().any(|prefix| key.contains(prefix));
    forget_all(|key| ours(key) && key.contains(id), cx);
}

fn forget_all(gone: impl Fn(&str) -> bool, cx: &mut App) {
    let keys = ui_state::values(cx).map(|(key, _)| key);
    let keys: Vec<_> = keys.filter(|key| gone(key)).cloned().collect();
    keys.iter().for_each(|key| forget(key, cx));
}
