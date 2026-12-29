//! The review of a pull request that waits to be sent with its line comments.

use detached_core::types::{self, MergeRequest, MrAction, MrState};
use gpui_kit::{Context, Window};
use kernel::ui_state;
use serde::{Deserialize, Serialize};

use super::super::mr::is_gitlab;
use super::MrPage;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct PendingReview {
    pub project: types::Project,
    pub base: String,
    pub head: String,
    pub comments: Vec<types::ReviewComment>,
    #[serde(default)]
    pub summary: String,
    pub attempted: bool,
}

impl PendingReview {
    pub fn matches(&self, mr: &MergeRequest) -> bool {
        self.project == mr.target_project && self.base == mr.base_sha && self.head == mr.head_sha
    }
}

impl MrPage {
    pub(in crate::forge) fn queue_review_comment(
        &mut self,
        action: MrAction,
        cx: &mut Context<Self>,
    ) -> bool {
        let MrAction::LineComment {
            body,
            path,
            old_line,
            new_line,
            head_sha,
            ..
        } = action
        else {
            return false;
        };
        let Some(mr) = self
            .mr
            .as_ref()
            .filter(|mr| !is_gitlab(mr) && mr.state == MrState::Open && mr.head_sha == head_sha)
        else {
            return false;
        };
        let (side, line) = match (old_line, new_line) {
            (_, Some(line)) => (types::DiffSide::New, line),
            (Some(line), None) => (types::DiffSide::Old, line),
            _ => return false,
        };
        self.pending_review = ui_state::get(&self.review_key, cx);
        let pending = self.pending_review.get_or_insert_with(|| PendingReview {
            project: mr.target_project.clone(),
            base: mr.base_sha.clone(),
            head: head_sha,
            comments: Vec::new(),
            summary: String::new(),
            attempted: false,
        });
        if !pending.matches(mr) {
            return false;
        }
        pending.comments.push(types::ReviewComment {
            body,
            path,
            side,
            line,
        });
        ui_state::set(&self.review_key, pending, cx);
        cx.notify();
        true
    }

    pub(super) fn submit_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mr) = self.mr.as_ref().filter(|m| m.state == MrState::Open) else {
            return;
        };
        self.pending_review = ui_state::get(&self.review_key, cx);
        let Some(pending) = &mut self.pending_review else {
            return;
        };
        let body = self.review.read(cx).value().trim().to_string();
        if self.busy || !pending.matches(mr) || body.is_empty() {
            return;
        }
        let action = MrAction::ReviewComments {
            base_sha: pending.base.clone(),
            head_sha: pending.head.clone(),
            body: body.clone(),
            comments: pending.comments.clone(),
        };
        pending.attempted = true;
        pending.summary = body;
        let saved = pending.clone();
        let key = self.review_key.clone();
        ui_state::set(&key, &saved, cx);
        let done = self.act(action, cx);
        let handle = window.window_handle();
        // It outlives the window: a review that went is not to be sent again.
        kernel::spawn_entity(cx, async move |this, cx| {
            if !done.await {
                return;
            }
            cx.update(|cx| {
                if ui_state::get::<PendingReview>(&key, cx).as_ref() == Some(&saved) {
                    ui_state::set(&key, None::<PendingReview>, cx);
                }
            });
            _ = handle.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.pending_review = ui_state::get(&this.review_key, cx);
                    this.review.update(cx, |s, cx| s.set_value("", window, cx));
                    cx.notify();
                })
            });
        })
        .detach();
    }

    pub(super) fn request_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.review.read(cx).value().trim().to_string();
        let done = self.act(MrAction::RequestChanges { body }, cx);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            if done.await {
                this.update_in(cx, |this, window, cx| {
                    this.review.update(cx, |s, cx| s.set_value("", window, cx))
                })
                .ok();
            }
        })
        .detach();
    }
}
