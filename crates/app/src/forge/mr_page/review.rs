//! The review of a pull request that waits to be sent with its line comments.

use detached_core::types::{self, MergeRequest, MrAction, MrState, ReviewVerdict};
use gpui_kit::{Context, Window};
use kernel::ui_state;
use serde::{Deserialize, Serialize};

use super::super::mr::is_gitlab;
use super::MrPage;
use kit::controls::clear_if;

/// The summary among the drafts of the request.
pub(super) const SUMMARY: &str = "review";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct PendingReview {
    pub project: types::Project,
    pub base: String,
    pub head: String,
    pub comments: Vec<types::ReviewComment>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub verdict: ReviewVerdict,
    pub attempted: bool,
}

impl PendingReview {
    pub fn matches(&self, mr: &MergeRequest) -> bool {
        self.can_send(mr) && self.head == mr.head_sha
    }

    pub fn can_send(&self, mr: &MergeRequest) -> bool {
        self.project == mr.target_project && self.base == mr.base_sha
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
            verdict: ReviewVerdict::Comment,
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

    pub(super) fn send_review(
        &mut self,
        verdict: ReviewVerdict,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mr) = self
            .mr
            .as_ref()
            .filter(|m| !is_gitlab(m) && m.state == MrState::Open)
        else {
            return;
        };
        if self.busy {
            return;
        }
        self.pending_review = ui_state::get(&self.review_key, cx);
        let body = self.review.read(cx).value().trim().to_string();
        if verdict != ReviewVerdict::Approve && body.is_empty() {
            return;
        }
        let (base_sha, head_sha, comments, saved) = match &mut self.pending_review {
            Some(pending) => {
                if !pending.can_send(mr) {
                    return;
                }
                pending.attempted = true;
                pending.summary = body.clone();
                pending.verdict = verdict;
                let saved = pending.clone();
                ui_state::set(&self.review_key, &saved, cx);
                (
                    pending.base.clone(),
                    pending.head.clone(),
                    pending.comments.clone(),
                    Some(saved),
                )
            }
            None => {
                if verdict == ReviewVerdict::Comment {
                    return;
                }
                (mr.base_sha.clone(), mr.head_sha.clone(), Vec::new(), None)
            }
        };
        let action = MrAction::ReviewComments {
            base_sha,
            head_sha,
            body: body.clone(),
            comments,
            verdict,
        };
        let (key, drafts) = (self.review_key.clone(), self.drafts.clone());
        let done = self.act(action, cx);
        let handle = window.window_handle();
        // It outlives the window: a review that went is not to be sent again.
        kernel::spawn_entity(cx, async move |this, cx| {
            if !done.await {
                return;
            }
            cx.update(|cx| {
                if let Some(saved) = saved
                    && ui_state::get::<PendingReview>(&key, cx).as_ref() == Some(&saved)
                {
                    ui_state::set(&key, None::<PendingReview>, cx);
                }
                if !body.is_empty() {
                    drafts.sent(SUMMARY, &body, cx);
                }
            });
            _ = handle.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.pending_review = ui_state::get(&this.review_key, cx);
                    if !body.is_empty() {
                        clear_if(&this.review, &body, window, cx);
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_pending_review_on_disk_defaults_to_comment() {
        let old = json!({
            "project": {"host": "github.com", "path": "owner/app"},
            "base": "b1",
            "head": "h1",
            "comments": [],
            "attempted": false,
        });
        assert_eq!(
            serde_json::from_value::<PendingReview>(old)
                .ok()
                .map(|r| (r.verdict, r.summary)),
            Some((ReviewVerdict::Comment, String::new()))
        );
    }
}
