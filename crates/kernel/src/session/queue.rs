//! The messages that wait, and what the owner does with them.

use std::collections::VecDeque;

use detached_core::backend::Prompt;
use gpui::Context;

use super::Session;

pub struct Submission {
    pub prompt: Prompt,
    pub(crate) receipt: Option<String>,
    pub queue_key: u64,
    /// It waits for the next turn, also when the agent could take it in the running one.
    pub(crate) waits: bool,
}

impl Submission {
    pub(crate) fn new(prompt: Prompt, receipt: Option<String>) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            prompt,
            receipt,
            queue_key: NEXT.fetch_add(1, Ordering::Relaxed),
            waits: false,
        }
    }

    pub fn waits(mut self, waits: bool) -> Self {
        self.waits = waits;
        self
    }
}

impl From<Prompt> for Submission {
    fn from(prompt: Prompt) -> Self {
        Self::new(prompt, None)
    }
}

pub(super) struct Steering {
    pub(super) submission: Submission,
    pub(super) at: usize,
    pub(super) return_on_rejection: bool,
    pub(super) returned: VecDeque<Submission>,
}

impl Session {
    /// Gives the message to the agent now, or first after its turn when it takes none in one.
    pub fn send_queued(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(submission) = self.queue.iter_mut().find(|s| s.queue_key == key) else {
            return;
        };
        submission.waits = false;
        self.move_queued(key, 0, cx);
        self.steer_next(cx);
    }

    /// Puts the message at `to` among those that wait. The keys keep telling the order, so each is
    /// dealt anew.
    pub fn move_queued(&mut self, key: u64, to: usize, cx: &mut Context<Self>) {
        let Some(at) = self.queue.iter().position(|s| s.queue_key == key) else {
            return;
        };
        let Some(moved) = self.queue.remove(at) else {
            return;
        };
        self.queue.insert(to.min(self.queue.len()), moved);
        let mut keys: Vec<_> = self.queue.iter().map(|s| s.queue_key).collect();
        keys.sort_unstable();
        for (submission, key) in self.queue.iter_mut().zip(keys) {
            submission.queue_key = key;
        }
        cx.notify();
    }
}
