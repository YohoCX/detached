//! What other verticals and tests call on `jira`.

use detached_core::tracker::{Issue, TrackerSource, Transition, branch_name, issue_brief};
use gpui_kit::{App, AppContext, Focusable, SharedString, Window};
use kernel::activity::{Level, Notice};
use kernel::calls::{JiraEdit, Scope};
use kernel::workspace::Workspace;

use crate::pages::{self, Work};

pub(crate) use super::chip::{JiraKeyCache, issue_chip};
use super::view::IssueView;
pub use super::view::JiraView;

/// New work on an issue: its text and a branch named after it.
pub(crate) fn new_work(issue: &Issue) -> Work {
    Work {
        text: issue_brief(issue),
        repos: vec![],
        branch: Some(branch_name(&issue.key, &issue.summary)),
    }
}

/// Opens the issue `key` over what is in sight.
pub fn open_issue(key: String, source: Option<TrackerSource>, window: &mut Window, cx: &mut App) {
    let title: SharedString = key.clone().into();
    let scope = Workspace::get(cx).scope().clone();
    let view = cx.new(|cx| IssueView::new(scope, source, key, cx));
    let focus = view.focus_handle(cx);
    crate::window::sink(window, cx);
    pages::push_over(title, view.into(), Some(focus), window, cx);
}

pub(crate) fn transition_target(source: Option<&TrackerSource>, tr: &Transition) -> String {
    source.map_or_else(|| tr.id.clone(), |s| s.target_of(tr))
}

/// The target state of a transition, with the step's name beside it when it differs.
pub(crate) fn transition_label(tr: &Transition) -> String {
    let to = tr.leads_to();
    if tr.name.is_empty() || tr.name.eq_ignore_ascii_case(to) {
        to.to_owned()
    } else {
        format!("{to} ({})", tr.name)
    }
}

pub(crate) fn apply_transition(
    scope: Scope,
    source: Option<TrackerSource>,
    key: String,
    tr: &Transition,
    cx: &mut App,
) {
    let to = transition_target(source.as_ref(), tr);
    let status = tr.leads_to().to_owned();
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
            Ok(()) => kernel::activity::say(format!("Moved {key} to {status}"), false, cx),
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

#[cfg(test)]
mod tests {
    use detached_core::tracker::{StatusCategory, Transition};

    use super::transition_label;

    #[test]
    fn transition_label_names_the_state_and_adds_the_step_when_it_differs() {
        let tr = |name: &str, to_status: &str| Transition {
            id: "1".into(),
            name: name.into(),
            to_status: to_status.into(),
            to_status_id: String::new(),
            to_category: StatusCategory::InProgress,
        };
        assert_eq!(transition_label(&tr("In Review", "In Review")), "In Review");
        assert_eq!(transition_label(&tr("in review", "In Review")), "In Review");
        assert_eq!(
            transition_label(&tr("Start progress", "In Progress")),
            "In Progress (Start progress)"
        );
        assert_eq!(transition_label(&tr("Done", "")), "Done");
        assert_eq!(transition_label(&tr("", "Done")), "Done");
    }
}
