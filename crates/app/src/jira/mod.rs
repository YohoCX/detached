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
use crate::window::{self, Foot};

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
    window::foot(cx, Foot::Branch, 1, |w, cx| {
        cx.new(|cx| chip::BranchJiraChip::new(w, cx)).into()
    });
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
    crate::pages::new_work(new_work(&issue), window, cx);
}
