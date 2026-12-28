//! What a person does with the messages that wait.

use detached_core::error::{Error, Result};
use gpui::{App, Context, Entity};

use super::{Chat, provider_config};
use crate::session::{QueueEdit, Session, Submission};
use crate::settings::Settings;

impl Chat {
    pub fn can_requeue(&self, cx: &App) -> bool {
        !self.is_mirror()
            && !self.terminal
            && self.live(cx).is_none_or(|s| !s.read(cx).is_worker())
            && (!self.is_new(cx)
                || (Settings::ready(cx) && provider_config(cx).shows(self.provider)))
    }

    pub fn requeue(&mut self, submission: Submission, cx: &mut Context<Self>) -> bool {
        if !self.can_requeue(cx) {
            return false;
        }
        let queues = |run: &Entity<Session>| {
            let run = run.read(cx);
            run.can_reinsert() || run.is_passive() || submission.held
        };
        if let Some(run) = self.current().filter(|run| queues(run)).cloned() {
            run.update(cx, |run, cx| run.reinsert_queued(submission, cx));
            cx.notify();
            true
        } else {
            self.submit(submission, cx).is_ok()
        }
    }

    /// Takes a message that waits out of the queue to change it.
    pub fn take_queued(&mut self, key: u64, cx: &mut Context<Self>) -> bool {
        let run = self.current().cloned();
        run.is_some_and(|s| s.update(cx, |s, cx| s.take_queued(key, cx)))
    }

    /// The message that is out of the queue to be changed.
    pub fn editing<'a>(&self, cx: &'a App) -> Option<&'a Submission> {
        self.current()?.read(cx).editing.as_ref()
    }

    /// Keeps `text` for the message that is changed.
    pub fn edit_text(&mut self, text: String, cx: &mut Context<Self>) {
        let edited = |s: &mut Session, _: &mut Context<Session>| {
            s.editing.as_mut().map(|edited| edited.prompt.text = text)
        };
        if self
            .current()
            .cloned()
            .and_then(|s| s.update(cx, edited))
            .is_some()
        {
            self.keep(cx);
        }
    }

    /// Puts the message that is changed back where it waited.
    pub fn put_back_edited(&mut self, cx: &mut Context<Self>) {
        if !self.can_requeue(cx) {
            return;
        }
        let run = self.current().cloned();
        if let Some(edited) = run.and_then(|s| s.update(cx, |s, _| s.editing.take())) {
            self.requeue(edited, cx);
        }
    }

    /// Changes the message `key` that waits.
    pub(crate) fn edit_queue(
        &mut self,
        key: u64,
        edit: QueueEdit,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let run = self.current().cloned();
        let changed = match (run, edit) {
            (Some(run), QueueEdit::Restore) if self.can_requeue(cx) => run
                .update(cx, |run, _| run.take_removed(key))
                .is_some_and(|back| self.requeue(back, cx)),
            (Some(run), edit) => {
                let sends = matches!(edit, QueueEdit::Send);
                let changed = run.update(cx, |run, cx| run.edit_queue(key, edit, cx));
                if changed && sends && self.live(cx).is_none() && !self.terminal {
                    self.reopen(cx);
                }
                changed
            }
            (None, _) => false,
        };
        let gone = || Error::Other("The message no longer waits".into());
        changed.then_some(()).ok_or_else(gone)
    }
}
