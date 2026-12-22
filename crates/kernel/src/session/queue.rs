//! What the owner does with the messages that wait.

use gpui::Context;

use super::Session;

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
