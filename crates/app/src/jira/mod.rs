//! Issues app, overlay screen, actions, and issue-key chips over any tracker provider.

mod api;
mod board;
mod chip;
mod view;

pub use api::*;

use detached_core::sessions::MAIN;
use detached_core::tracker::{Issue, TrackerSource, branch_name, issue_brief};
use gpui_kit::{App, AppContext, ClipboardItem, Global, Window};
use kernel::activity::{Level, Notice};
use kernel::calls::{BranchEdit, BranchResult};
use kernel::invalidate;
use kernel::workspace::Workspace;
use ui::{self, overlay};

use crate::actions::{self, Group, Registration};
use crate::dock;
use crate::panel::{self, Shelf, ToolSpec};
use crate::window::{self, TopBar};

#[derive(Default)]
struct PendingIssue {
    key: Option<String>,
    source: Option<TrackerSource>,
}
impl Global for PendingIssue {}

pub fn register(cx: &mut App) -> Vec<Registration> {
    let app = ToolSpec {
        name: "jira",
        id: "tool.Jira",
        title: "Issues",
        icon: kit::basis::Icon::Overview,
        shelf: Shelf::Add(80),
        action: Some("panel.jira"),
        badge: None,
        view: |w, cx| {
            let pending = cx.default_global::<PendingIssue>();
            let (key, source) = (pending.key.take(), pending.source.take());
            cx.new(|cx| JiraView::new(key, source, false, w, cx)).into()
        },
        shown: None,
        repo: None,
    };
    panel::register_tool(cx, app);
    window::top_bar(cx, TopBar::Branch, 1, |w, cx| {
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
    window::open_overlay(layer, window, cx);
}

fn open_as_tab(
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

fn open_in_browser(url: String, cx: &mut App) {
    crate::util::open_link(&url, cx);
}

fn copy_issue_key(key: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(key.clone()));
    kernel::activity::say(format!("Copied {key}"), false, cx);
}

fn create_branch_for_issue(issue: Issue, window: &mut Window, cx: &mut App) {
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
                    match result {
                        Ok(BranchResult::Created(_)) | Ok(_) => {
                            kernel::activity::say(format!("Created branch {branch}"), false, cx);
                        }
                        Err(e) => {
                            kernel::activity::notify(
                                Notice {
                                    level: Level::Error,
                                    title: format!("Could not create branch {branch}"),
                                    body: Some(e.to_string()),
                                    ..Notice::default()
                                },
                                cx,
                            );
                        }
                    }
                });
            })
            .detach();
        },
        window,
        cx,
    );
}

fn new_session_for_issue(issue: Issue, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    let branch = branch_name(&issue.key, &issue.summary);
    let name = format!("{} {}", issue.key, issue.summary);
    crate::sessions::provision::new_for_issue(&name, &branch, window, cx);
}

fn ask_agent_for_issue(issue: Issue, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    let brief = issue_brief(&issue);
    let w = Workspace::get(cx);
    if w.session_repos().is_empty() {
        kernel::activity::say("Select a repository to chat about", false, cx);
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

fn start_mission_for_issue(issue: Issue, window: &mut Window, cx: &mut App) {
    overlay::close(window, cx);
    let brief = issue_brief(&issue);
    crate::chat::new_mission_with(brief, window, cx);
}
