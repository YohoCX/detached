//! A mission's worktrees are made while its chat is already open; what is written meanwhile waits.

use detached_core::backend::Chip;
use detached_core::sessions::{self, Beginning};
use gpui::Context;
use serde::{Deserialize, Serialize};

use super::{Chat, name_mission};
use crate::activity::Activity;
use crate::calls::ScopeId;
use crate::session::Submission;
use crate::workspace::Workspace;

/// What the chat shows until its worktrees are there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preparing {
    /// The names of the repositories.
    pub repos: Vec<String>,
    pub messages: Vec<Held>,
    /// Why it stopped; `Chat::prepare` tries again.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Held {
    pub text: String,
    pub chips: Vec<Chip>,
    /// By what the window that sent it knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<String>,
}

impl From<&Submission> for Held {
    fn from(submission: &Submission) -> Self {
        Self {
            text: submission.prompt.text.clone(),
            chips: submission.prompt.chips(),
            receipt: submission.receipt.clone(),
        }
    }
}

/// What this machine needs to go on until the agent has the first message.
pub(super) struct Start {
    pub(super) begin: Beginning,
    pub(super) held: Vec<Submission>,
}

impl Chat {
    pub fn preparing(&self) -> Option<&Preparing> {
        self.preparing.as_ref()
    }

    /// Makes the mission's worktrees, then sends `first`.
    pub(crate) fn begin(
        &mut self,
        begin: Beginning,
        mut first: Submission,
        cx: &mut Context<Self>,
    ) {
        let Some((ws, id)) = self.owner() else {
            return;
        };
        name_mission(ws, id, &begin.name, cx);
        if begin.repos.is_empty() {
            self.topic = Some(begin.name.clone());
            self.start = Some(Start {
                begin,
                held: vec![],
            });
            return self.submit_or_queue(vec![first], cx);
        }
        self.keep_attachments(&mut first.prompt, cx);
        self.prepare_with(begin, vec![first], cx);
        self.keep(cx);
    }

    pub(super) fn prepare_with(
        &mut self,
        begin: Beginning,
        held: Vec<Submission>,
        cx: &mut Context<Self>,
    ) {
        let w = Workspace::get(cx);
        let name = |path: &String| w.name_of_in(&self.scope, path).to_owned();
        self.topic = Some(begin.name.clone());
        self.preparing = Some(Preparing {
            repos: begin.repos.iter().map(name).collect(),
            messages: held.iter().map(Held::from).collect(),
            error: Some(String::new()),
        });
        self.start = Some(Start { begin, held });
        self.prepare(cx);
    }

    /// Begins again after an error; nothing while it is at work.
    pub(crate) fn prepare(&mut self, cx: &mut Context<Self>) {
        let (Some(preparing), Some(start), Some((ws, id))) =
            (&mut self.preparing, &self.start, self.owner.clone())
        else {
            return;
        };
        if preparing.error.take().is_none() {
            return;
        }
        let (scope, begin) = (ScopeId::local(ws.clone()), start.begin.clone());
        let repo = begin.repos.first().cloned().unwrap_or_default();
        let done = Activity::global(cx).update(cx, |a, cx| {
            a.run_op_in(
                scope.clone(),
                &repo,
                "Prepare worktrees",
                move |core, op, progress| {
                    core.op(op, |cancel| {
                        let set =
                            sessions::begin_worktrees(core, &ws, &id, &begin, cancel, progress)?;
                        let notes = sessions::fetch_warnings(core, &set, &begin.repos);
                        detached_core::error::Result::Ok((set, notes))
                    })
                },
                cx,
            )
        });
        self.work(cx, async move |this, cx| {
            let result = done.await;
            cx.update(|cx| {
                crate::workset::publish(&scope, result.as_ref().ok().map(|(set, _)| set), cx);
            });
            let (error, notes) = match result {
                Ok((_, notes)) => (None, notes),
                Err(e) => (Some(e.to_string()), vec![]),
            };
            this.update(cx, |chat, cx| chat.prepared(error, notes, cx))
                .ok();
        });
        cx.notify();
    }

    fn prepared(&mut self, error: Option<String>, notes: Vec<String>, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(preparing) = &mut self.preparing
            && error.is_some()
        {
            preparing.error = error;
            return;
        }
        self.preparing = None;
        self.check_trust(cx);
        let held = self.start.as_mut().map(|s| std::mem::take(&mut s.held));
        self.submit_or_queue(held.unwrap_or_default(), cx);
        if !notes.is_empty() {
            if let Some(s) = self.current() {
                s.update(cx, |s, cx| {
                    for note in notes {
                        s.note(note);
                    }
                    cx.notify();
                });
            } else {
                for note in notes {
                    crate::activity::say(note, false, cx);
                }
            }
        }
    }

    /// Sends `messages`; those the chat cannot take now wait in its queue.
    fn submit_or_queue(&mut self, messages: Vec<Submission>, cx: &mut Context<Self>) {
        let left = messages
            .into_iter()
            .filter_map(|m| self.submit(m, cx).err().map(|m| *m));
        let left = left.collect();
        self.bring_back(left, None, cx);
        self.keep(cx);
    }

    /// Keeps `submission` for when the worktrees are there; gives it back when nothing is prepared.
    pub(super) fn hold(&mut self, submission: Submission) -> Option<Submission> {
        let (Some(preparing), Some(start)) = (&mut self.preparing, &mut self.start) else {
            return Some(submission);
        };
        preparing.messages.push((&submission).into());
        start.held.push(submission);
        None
    }
}
