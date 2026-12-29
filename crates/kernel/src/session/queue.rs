//! The messages that wait, and what the owner does with them.

use std::cmp::Ordering;
use std::sync::atomic::{self, AtomicU64};

use detached_core::backend::{Chip, Prompt};
use gpui::Context;
use serde::{Deserialize, Serialize};

use super::{Item, PromptState, Session, State};

/// How many removed messages can be brought back.
const REMOVED: usize = 8;

#[derive(Clone)]
pub struct Submission {
    pub prompt: Prompt,
    pub(crate) receipt: Option<String>,
    pub queue_key: u64,
    /// Tells the order among those that wait.
    pub place: u64,
    /// It waits for the next turn, also when the agent could take it in the running one.
    pub(crate) waits: bool,
    /// It waited for its owner when it was taken out, so it goes back without being sent.
    pub(crate) held: bool,
    /// An agent got it and showed no sign of it; how often its words were in the chat before.
    pub(crate) given: Option<usize>,
}

/// Greater than each one before it.
pub(super) fn next_key() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, atomic::Ordering::Relaxed)
}

impl Submission {
    pub(crate) fn new(prompt: Prompt, receipt: Option<String>) -> Self {
        let key = next_key();
        Self {
            prompt,
            receipt,
            queue_key: key,
            place: key,
            waits: false,
            held: false,
            given: None,
        }
    }

    pub fn waits(mut self, waits: bool) -> Self {
        self.waits = waits;
        self
    }

    pub(super) fn receipt_shown(&self) -> String {
        self.receipt.clone().unwrap_or_default()
    }

    /// How often its words are in `rows`; the agent may have more text behind them.
    fn times_in<'a>(&self, rows: impl IntoIterator<Item = &'a Item>) -> usize {
        let text = &self.prompt.text;
        let chips = self.prompt.chips();
        // Not every agent's log has the names that the chat gives to files.
        let same_file = |chip: &Chip| {
            let nameless = Chip::label_of(&format!("[{}]", chip.name)).is_none();
            let named =
                |first: &Chip| first.name == chip.name || first.kind == chip.kind && nameless;
            chips.first().is_some_and(named)
        };
        let same = |i: &&Item| match i {
            Item::User(said) => !text.is_empty() && said.starts_with(text),
            Item::Attached(files) => text.is_empty() && files.iter().any(same_file),
            _ => false,
        };
        rows.into_iter().filter(same).count()
    }

    /// Whether the agent that got it has it in its conversation. When that was made shorter, only
    /// what came after the last turn counts.
    pub(super) fn is_heard(&self, rows: &[Item]) -> bool {
        let Some(before) = self.given else {
            return false;
        };
        let ended = rows.iter().rposition(|i| matches!(i, Item::PastTurn(_)));
        let last = ended.map_or(&[][..], |i| &rows[i + 1..]);
        match self.times_in(rows).cmp(&before) {
            Ordering::Greater => true,
            Ordering::Equal => false,
            Ordering::Less => self.times_in(last) > 0,
        }
    }
}

impl From<Prompt> for Submission {
    fn from(prompt: Prompt) -> Self {
        Self::new(prompt, None)
    }
}

/// A message that waits, as it is shown. An older machine gives no key to act on it by.
#[derive(Clone)]
pub struct Queued {
    pub key: Option<u64>,
    /// Empty for one that was not sent from a window elsewhere; an older machine gives none.
    pub receipt: Option<String>,
    pub text: String,
    pub chips: Vec<Chip>,
}

/// What a person does with a message that waits.
#[derive(Serialize, Deserialize)]
pub enum QueueEdit {
    Text(String),
    Remove,
    /// Brings a removed one back.
    Restore,
    Move(usize),
    /// To the agent now, or first after its turn when it takes none in one.
    Send,
}

pub(super) struct Steering {
    pub(super) submission: Submission,
    pub(super) at: usize,
    pub(super) return_on_rejection: bool,
}

impl Session {
    /// `submission` as it goes to the agent, with what the chat has of it by now.
    pub(super) fn to_give(&self, submission: Submission) -> Submission {
        let said = self.replayed.iter().chain(self.items.iter());
        let given = Some(submission.times_in(said));
        Submission {
            given,
            ..submission
        }
    }

    /// The messages that wait, without the one that goes to the agent now.
    pub fn queue_shown(&self) -> Vec<Queued> {
        let mut all = self.queued();
        let going = usize::from(self.is_steering());
        let keys: Vec<_> = match &self.mirrored_keys {
            _ if !self.is_mirror() => (self.queue.iter())
                .map(|s| (Some(s.queue_key), Some(s.receipt_shown())))
                .collect(),
            Some(keys) => keys
                .iter()
                .cloned()
                .map(|(key, r)| (Some(key), r))
                .collect(),
            None => vec![(None, None); all.len()],
        };
        let shown = all.drain(going..).zip(keys);
        shown
            .map(|((text, chips), (key, receipt))| Queued {
                key,
                receipt,
                text,
                chips,
            })
            .collect()
    }

    /// False when the message no longer waits.
    pub fn edit_queue(&mut self, key: u64, edit: QueueEdit, cx: &mut Context<Self>) -> bool {
        let held = self.holds_queue();
        let Some(at) = self.queue.iter().position(|s| s.queue_key == key) else {
            return false;
        };
        match edit {
            QueueEdit::Text(text) => self.queue[at].prompt.text = text,
            QueueEdit::Remove => {
                let mut removed = self.queue.remove(at).expect("found above");
                removed.held = held;
                if let Some(receipt) = removed.receipt.clone() {
                    self.prompt_states.insert(receipt, PromptState::Returned);
                }
                self.removed.truncate(REMOVED - 1);
                self.removed.push_front(removed);
            }
            QueueEdit::Restore => return false,
            QueueEdit::Move(to) => self.move_queued(key, to, cx),
            QueueEdit::Send => self.send_queued(key, cx),
        }
        cx.notify();
        true
    }

    /// Takes the message out of the queue for as long as it is changed.
    pub fn take_queued(&mut self, key: u64, cx: &mut Context<Self>) -> bool {
        self.put_in_place();
        let held = self.holds_queue();
        let at = self.queue.iter().position(|s| s.queue_key == key);
        let taken = at.and_then(|at| self.queue.remove(at));
        self.editing = taken.map(|taken| Submission { held, ..taken });
        cx.notify();
        self.editing.is_some()
    }

    fn put_in_place(&mut self) {
        if let Some(edited) = self.editing.take() {
            self.insert_queued(edited);
        }
    }

    fn insert_queued(&mut self, submission: Submission) {
        let after = self.queue.iter().position(|s| s.place > submission.place);
        let at = after.unwrap_or(self.queue.len());
        self.queue.insert(at, submission);
    }

    pub(crate) fn reinsert_queued(&mut self, submission: Submission, cx: &mut Context<Self>) {
        if let Some(receipt) = submission.receipt.clone() {
            self.prompt_states.insert(receipt, PromptState::Queued);
        }
        self.insert_queued(submission);
        self.steer_next(cx);
        cx.notify();
    }

    pub(super) fn return_queue(&mut self) {
        self.put_in_place();
        if let Some(pending) = &mut self.steering {
            pending.return_on_rejection = true;
        }
        for queued in std::mem::take(&mut self.queue) {
            self.give_back(queued);
        }
    }

    pub(crate) fn take_removed(&mut self, key: u64) -> Option<Submission> {
        let at = self.removed.iter().position(|s| s.queue_key == key)?;
        self.removed.remove(at)
    }

    /// Gives the message to the agent now, or first after its turn when it takes none in one.
    pub(super) fn send_queued(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(submission) = self.queue.iter_mut().find(|s| s.queue_key == key) else {
            return;
        };
        submission.waits = false;
        self.move_queued(key, 0, cx);
        if self.state == State::Idle {
            self.resume_at = None;
            return self.next_turn(cx);
        }
        self.steer_next(cx);
    }

    /// Puts a message of an earlier run at the end of those brought back before it.
    pub(crate) fn bring_back(&mut self, at: usize, waits: Submission, cx: &mut Context<Self>) {
        if let Some(receipt) = waits.receipt.clone() {
            self.prompt_states.insert(receipt, PromptState::Queued);
        }
        let key = waits.queue_key;
        self.queue.push_back(waits);
        self.move_queued(key, at, cx);
    }

    /// Puts the message at `to` among those that wait, and deals their places anew.
    pub(crate) fn move_queued(&mut self, key: u64, to: usize, cx: &mut Context<Self>) {
        let Some(at) = self.queue.iter().position(|s| s.queue_key == key) else {
            return;
        };
        let Some(moved) = self.queue.remove(at) else {
            return;
        };
        self.queue.insert(to.min(self.queue.len()), moved);
        let mut places: Vec<_> = self.queue.iter().map(|s| s.place).collect();
        places.sort_unstable();
        for (submission, place) in self.queue.iter_mut().zip(places) {
            submission.place = place;
        }
        cx.notify();
    }
}
