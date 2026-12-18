//! Issues app, overlay screen, actions, and issue-key chips over any tracker provider.

mod board;
pub(crate) mod chip;
mod view;

use detached_core::sessions::MAIN;
use detached_core::tracker::{
    Issue, StatusCategory, TrackerSource, Transition, branch_name, issue_brief,
};
use gpui_kit::{App, AppContext, ClipboardItem, Global, Hsla, Window};
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{BranchEdit, BranchResult, JiraEdit, Scope};
use kernel::invalidate;
use kernel::workspace::Workspace;
use ui::{self, overlay, theme};

pub(crate) use chip::{JiraKeyCache, issue_chip};
pub use view::JiraView;

use crate::actions::{self, Group, Registration};
use crate::dock::{self, AppSpec};
use crate::shell::{self, TopBar};

pub const SCREEN_ID: &str = "jira.screen";

#[derive(Default)]
struct PendingIssue {
    key: Option<String>,
    source: Option<TrackerSource>,
}
impl Global for PendingIssue {}

pub fn register(cx: &mut App) -> Vec<Registration> {
    let app = AppSpec {
        name: "jira",
        id: "tool.Jira",
        title: "Issues",
        action: Some("panel.jira"),
        view: |w, cx| {
            let pending = cx.default_global::<PendingIssue>();
            let (key, source) = (pending.key.take(), pending.source.take());
            cx.new(|cx| JiraView::new(key, source, false, w, cx)).into()
        },
        shown: None,
        repo: None,
    };
    dock::register_app(cx, app);
    shell::top_bar(cx, TopBar::Branch, 1, |w, cx| {
        cx.new(|cx| chip::BranchJiraChip::new(w, cx)).into()
    });
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "jira",
            since: "0.9.3",
            welcome: false,
            order: 10,
            title: "Jira",
            steps: vec![
                crate::tour::Step {
                    target: "jira.accounts.add",
                    title: "Add a Jira account",
                    body: "Add a Jira Cloud (email and API token) or Data Center (personal access token) account in Settings › Accounts.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("accounts", w, cx)),
                },
                crate::tour::Step {
                    target: "jira.jql",
                    title: "My issues and JQL",
                    body: "Open Jira with leader L to see your unresolved issues. Edit the JQL bar and press Enter to run any query.",
                    chord: Some(crate::tour::Chord::Action("panel.jira")),
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_screen(SCREEN_ID, "panel.jira", w, cx)
                    }),
                },
                crate::tour::Step {
                    target: "jira.openTab",
                    title: "Transitions and issue briefs",
                    body: "Open an issue to change its status with Transition, create a branch, or start a session, chat, or mission prefilled with the issue brief. Open as tab docks Jira beside your work.",
                    chord: None,
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_screen(SCREEN_ID, "panel.jira", w, cx)
                    }),
                },
                crate::tour::Step {
                    target: "mrs.screen",
                    title: "Issue keys on branches and MRs",
                    body: "Issue keys on branches, merge requests, and commits appear as status chips. Click a chip to open the issue or change its status.",
                    chord: Some(crate::tour::Chord::Action("panel.mergeRequests")),
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_screen("mrs.screen", "panel.mergeRequests", w, cx)
                    }),
                },
            ],
        },
    );
    vec![actions::register(
        cx,
        "panel.jira",
        "Issues",
        Group::View,
        toggle_screen,
    )]
}

pub fn toggle_screen(window: &mut Window, cx: &mut App) {
    if shell::overlay_active(window, cx).as_deref() == Some(SCREEN_ID) {
        shell::close_overlay(window, cx);
        return;
    }
    open_screen(None, None, window, cx);
}

/// Opens the Issues screen focused on `key` (and `source` when known).
pub fn open_issue(key: String, source: Option<TrackerSource>, window: &mut Window, cx: &mut App) {
    open_screen(Some(key), source, window, cx);
}

fn open_screen(
    initial_key: Option<String>,
    initial_source: Option<TrackerSource>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| JiraView::new(initial_key, initial_source, true, window, cx));
    let body_view = view.clone();
    let focus_view = view.clone();
    let layer = ui::Layer::new(
        SCREEN_ID,
        "Issues",
        overlay::Kind::Screen {
            width: overlay::size::SCREEN_W,
            height: overlay::size::SCREEN_H,
        },
        move |_, _| gpui_kit::IntoElement::into_any_element(body_view.clone()),
    )
    .fixed()
    .watch(&view)
    .focus_with(move |cx| focus_view.read(cx).focus_handle());
    shell::open_overlay(layer, window, cx);
}

pub(crate) fn open_as_tab(
    selected_key: Option<String>,
    source: Option<TrackerSource>,
    window: &mut Window,
    cx: &mut App,
) {
    cx.set_global(PendingIssue {
        key: selected_key,
        source,
    });
    overlay::close(window, cx);
    dock::open("jira", window, cx);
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

pub(crate) fn open_in_browser(url: String, cx: &mut App) {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return;
    }
    cx.open_url(&url);
}

pub(crate) fn copy_issue_key(key: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(key.clone()));
    Activity::global(cx).update(cx, |a, cx| a.say(format!("Copied {key}"), false, cx));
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
        cx.update(|cx| {
            Activity::global(cx).update(cx, |a, cx| match result {
                Ok(()) => a.say(format!("Moved {key} to {transition_name}"), false, cx),
                Err(e) => {
                    a.notify(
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
        });
    })
    .detach();
}

pub(crate) fn create_branch_for_issue(issue: Issue, window: &mut Window, cx: &mut App) {
    let name = branch_name(&issue.key, &issue.summary);
    let scope = Workspace::get(cx).scope().clone();
    overlay::close(window, cx);
    crate::search::choose_checkout(
        "Create branch for issue",
        move |repo, _, cx| {
            let scope_id = scope.id().clone();
            let branch = name.clone();
            let done = scope.edit_branch(
                cx,
                repo.clone(),
                BranchEdit::Create {
                    name: branch.clone(),
                    start: "HEAD".into(),
                    checkout: true,
                },
            );
            kernel::spawn(cx, async move |cx| {
                let result = done.await;
                cx.update(|cx| {
                    invalidate::status_in(cx, &scope_id, &repo).detach();
                    Activity::global(cx).update(cx, |a, cx| match result {
                        Ok(BranchResult::Created(_)) | Ok(_) => {
                            a.say(format!("Created branch {branch}"), false, cx)
                        }
                        Err(e) => {
                            a.notify(
                                Notice {
                                    level: Level::Error,
                                    title: format!("Could not create branch {branch}"),
                                    body: Some(e.to_string()),
                                    ..Notice::default()
                                },
                                cx,
                            );
                        }
                    });
                });
            })
            .detach();
        },
        window,
        cx,
    );
}

pub(crate) fn new_session_for_issue(issue: Issue, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    let branch = branch_name(&issue.key, &issue.summary);
    let name = format!("{} {}", issue.key, issue.summary);
    crate::sessions::provision::new_for_issue(&name, &branch, window, cx);
}

pub(crate) fn ask_agent_for_issue(issue: Issue, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    let brief = issue_brief(&issue);
    let w = Workspace::get(cx);
    if w.session_repos().is_empty() {
        Activity::global(cx).update(cx, |a, cx| {
            a.say("Select a repository to chat about", false, cx)
        });
        return;
    }
    if w.session_id() != MAIN
        && let Some(first) = w.session_repos().first()
    {
        crate::chat::compose(first.path.clone(), brief, cx);
        return;
    }
    crate::search::choose_checkout(
        "Choose checkout for issue chat",
        move |repo, _, cx| crate::chat::compose(repo, brief, cx),
        window,
        cx,
    );
}

pub(crate) fn start_mission_for_issue(issue: Issue, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    let brief = issue_brief(&issue);
    crate::chat::new_mission_with(brief, window, cx);
}
