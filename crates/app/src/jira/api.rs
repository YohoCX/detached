//! What other verticals and tests call on `jira`.

use detached_core::tracker::{
    Issue, StatusCategory, TrackerSource, Transition, branch_name, issue_brief,
};
use gpui_kit::{App, Hsla, Window};
use kernel::activity::{Level, Notice};
use kernel::calls::{JiraEdit, Scope};
use ui::theme;

use crate::pages::Work;

pub(crate) use super::chip::{JiraKeyCache, issue_chip};
pub use super::view::JiraView;

pub const SCREEN_ID: &str = "jira.screen";

pub fn toggle_screen(window: &mut Window, cx: &mut App) {
    if crate::window::overlay_active(window, cx).as_deref() == Some(SCREEN_ID) {
        crate::window::close_overlay(window, cx);
        return;
    }
    super::open_screen(None, None, window, cx);
}

/// New work on an issue: its text and a branch named after it.
pub(crate) fn new_work(issue: &Issue) -> Work {
    Work {
        text: issue_brief(issue),
        repos: vec![],
        branch: Some(branch_name(&issue.key, &issue.summary)),
    }
}

/// Opens the Issues screen focused on `key` (and `source` when known).
pub fn open_issue(key: String, source: Option<TrackerSource>, window: &mut Window, cx: &mut App) {
    super::open_screen(Some(key), source, window, cx);
}

pub fn status_color(cat: StatusCategory, cx: &App) -> Hsla {
    let t = theme(cx);
    match cat {
        StatusCategory::Done => t.success,
        StatusCategory::InProgress => t.accent,
        StatusCategory::Todo | StatusCategory::Unknown => t.muted,
    }
}

pub fn status_bg(cat: StatusCategory, cx: &App) -> Hsla {
    let t = theme(cx);
    match cat {
        StatusCategory::Done => t.ready_bg,
        StatusCategory::InProgress => t.accent.opacity(0.14),
        StatusCategory::Todo | StatusCategory::Unknown => t.card,
    }
}

pub(crate) fn transition_target(source: Option<&TrackerSource>, tr: &Transition) -> String {
    if source.is_none_or(TrackerSource::is_jira) {
        tr.id.clone()
    } else if !tr.to_status.is_empty() {
        tr.to_status.clone()
    } else {
        tr.name.clone()
    }
}

pub(crate) fn apply_transition(
    scope: Scope,
    source: Option<TrackerSource>,
    key: String,
    to: String,
    transition_name: String,
    cx: &mut App,
) {
    let done = scope.edit_jira(
        cx,
        JiraEdit::Transition {
            source,
            key: key.clone(),
            to,
        },
    );
    kernel::spawn(cx, async move |cx| {
        let result = done.await;
        cx.update(|cx| match result {
            Ok(()) => kernel::activity::say(format!("Moved {key} to {transition_name}"), false, cx),
            Err(e) => {
                kernel::activity::notify(
                    Notice {
                        level: Level::Error,
                        title: format!("Could not move {key}"),
                        body: Some(e.to_string()),
                        ..Notice::default()
                    },
                    cx,
                );
            }
        });
    })
    .detach();
}
