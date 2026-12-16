//! Jira issues app, overlay screen, actions, and issue-key chips.

pub(crate) mod chip;
mod view;

use detached_core::jira::{JiraIssue, StatusCategory, branch_name, issue_brief};
use detached_core::sessions::MAIN;
use gpui_kit::{App, AppContext, Global, Hsla, Window};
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
    account_id: Option<String>,
}
impl Global for PendingIssue {}

pub fn register(cx: &mut App) -> Vec<Registration> {
    let app = AppSpec {
        name: "jira",
        id: "tool.Jira",
        title: "Jira",
        action: Some("panel.jira"),
        view: |w, cx| {
            let pending = cx.default_global::<PendingIssue>();
            let (key, account_id) = (pending.key.take(), pending.account_id.take());
            cx.new(|cx| JiraView::new(key, account_id, false, w, cx))
                .into()
        },
        shown: None,
        repo: None,
    };
    dock::register_app(cx, app);
    shell::top_bar(cx, TopBar::Branch, 1, |w, cx| {
        cx.new(|cx| chip::BranchJiraChip::new(w, cx)).into()
    });
    vec![actions::register(
        cx,
        "panel.jira",
        "Jira",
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

/// Opens the Jira screen focused on `key` (and `account_id` when known).
pub fn open_issue(key: String, account_id: Option<String>, window: &mut Window, cx: &mut App) {
    open_screen(Some(key), account_id, window, cx);
}

fn open_screen(
    initial_key: Option<String>,
    initial_account: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| JiraView::new(initial_key, initial_account, true, window, cx));
    let body_view = view.clone();
    let focus_view = view.clone();
    let layer = ui::Layer::new(
        SCREEN_ID,
        "Jira",
        overlay::Kind::Screen {
            width: overlay::size::SCREEN_W,
            height: overlay::size::SCREEN_H,
        },
        move |_, _| gpui_kit::IntoElement::into_any_element(body_view.clone()),
    )
    .watch(&view)
    .focus_with(move |cx| focus_view.read(cx).focus_handle());
    shell::open_overlay(layer, window, cx);
}

pub(crate) fn open_as_tab(
    selected_key: Option<String>,
    account_id: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    cx.set_global(PendingIssue {
        key: selected_key,
        account_id,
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

pub(crate) fn apply_transition(
    scope: Scope,
    account_id: Option<String>,
    key: String,
    transition_id: String,
    transition_name: String,
    cx: &mut App,
) {
    let done = scope.edit_jira(
        cx,
        JiraEdit::Transition {
            account_id,
            key: key.clone(),
            transition_id,
        },
    );
    cx.spawn(async move |cx| {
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

pub(crate) fn create_branch_for_issue(issue: JiraIssue, window: &mut Window, cx: &mut App) {
    let name = branch_name(&issue.key, &issue.summary);
    let scope = Workspace::get(cx).scope().clone();
    overlay::close(window, cx);
    crate::search::choose_checkout(
        "Create branch for Jira issue",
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
            cx.spawn(async move |cx| {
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

pub(crate) fn new_session_for_issue(issue: JiraIssue, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    let branch = branch_name(&issue.key, &issue.summary);
    let name = format!("{} {}", issue.key, issue.summary);
    crate::sessions::provision::new_for_issue(&name, &branch, window, cx);
}

pub(crate) fn ask_agent_for_issue(issue: JiraIssue, window: &mut Window, cx: &mut App) {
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
        "Choose checkout for Jira chat",
        move |repo, _, cx| crate::chat::compose(repo, brief, cx),
        window,
        cx,
    );
}

pub(crate) fn start_mission_for_issue(issue: JiraIssue, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    let brief = issue_brief(&issue);
    crate::chat::new_mission_with(brief, window, cx);
}
