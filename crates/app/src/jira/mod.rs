//! Issues app, page, actions, and issue-key chips over any tracker provider.

mod api;
mod board;
mod chip;
mod view;

pub use api::*;

use detached_core::sessions::MAIN;
use detached_core::tracker::{Issue, TrackerSource, branch_name, issue_brief};
use gpui_kit::{App, AppContext, ClipboardItem, Window};
use kernel::activity::{Level, Notice};
use kernel::calls::{BranchEdit, BranchResult, JiraRead, JiraView as KernelJiraView, Scope};
use kernel::invalidate;
use kernel::workspace::Workspace;

use crate::actions::{self, Registration};
use crate::pages;
use crate::panel::{self, Shelf, ToolSpec};
use crate::window::{self, Foot};

pub fn register(cx: &mut App) -> Vec<Registration> {
    let app = ToolSpec {
        name: "jira",
        id: "tool.Jira",
        title: "Issues",
        icon: kit::basis::Icon::Issue,
        shelf: Shelf::Add(80),
        action: Some("panel.jira"),
        badge: None,
        view: |w, cx| cx.new(|cx| JiraView::new(w, cx)).into(),
        keys: None,
        repo: None,
    };
    panel::register_tool(cx, app);
    pages::focuses(cx, pages::ISSUES, pages::focus_for::<JiraView>);
    crate::seen::on::<JiraView>(JiraView::set_seen, cx);
    window::foot(cx, Foot::Head, 0, |w, cx| {
        cx.new(|cx| chip::BranchJiraChip::new(w, cx)).into()
    });
    vec![actions::register(cx, "panel.jira", show_page)]
}

/// Shows Issues in a float over a mission, or as a page.
fn show_page(window: &mut Window, cx: &mut App) {
    window::sink(window, cx);
    pages::over(pages::Page::new(pages::ISSUES), window, cx);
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
    window::sink(window, cx);
    crate::search::choose_checkout(
        "Create branch for issue",
        true,
        move |repo, _, cx| {
            let scope_id = scope.id().clone();
            let before = kernel::repo::Repo::get_in(cx, &scope_id, &repo)
                .and_then(kernel::repo::Repo::branch);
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
                        Ok(BranchResult::Created(Some(Ok(
                            detached_core::types::CheckoutResult::Switched { warning: None },
                        )))) => {
                            crate::repos::remember_recent(cx, &scope_id, &repo, &branch, before);
                            kernel::activity::say(format!("Created branch {branch}"), false, cx);
                        }
                        Ok(BranchResult::Created(Some(checkout))) => {
                            let checkout = checkout.map_err(detached_core::error::Error::Other);
                            crate::repos::finish_checkout(
                                cx, &scope_id, &repo, &branch, before, false, checkout,
                            );
                        }
                        Ok(_) => {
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
    window::sink(window, cx);
    let brief = issue_brief(&issue);
    let ask = move |repo, window: &mut Window, cx: &mut App| {
        pages::close_over(window, cx);
        crate::chat::compose(repo, brief, cx);
    };
    let w = Workspace::get(cx);
    let mut writable = w
        .session_repos()
        .iter()
        .filter(|r| !w.is_read_only(&r.path));
    let Some(first) = writable.next().map(|r| r.path.clone()) else {
        kernel::activity::say("Select a repository to chat about", false, cx);
        return;
    };
    if w.session_id() != MAIN {
        return ask(first, window, cx);
    }
    crate::search::choose_checkout("Choose checkout for issue chat", true, ask, window, cx);
}

fn start_mission_for_issue(issue: Issue, window: &mut Window, cx: &mut App) {
    window::sink(window, cx);
    pages::new_work(new_work(&issue), window, cx);
}

fn with_full_issue(
    scope: Scope,
    source: Option<TrackerSource>,
    issue: Issue,
    window: &mut Window,
    cx: &mut App,
    run: fn(Issue, &mut Window, &mut App),
) {
    if !issue.description.is_empty() || !issue.comments.is_empty() {
        run(issue, window, cx);
        return;
    }
    let fetch = scope.jira_read(
        cx,
        JiraRead::IssueDetail {
            source,
            key: issue.key.clone(),
        },
        |view| match view {
            KernelJiraView::IssueDetail(detail) => Some(detail.issue),
            _ => None,
        },
    );
    let since = window::Since::now(window, cx);
    crate::spawn_window(window, cx, async move |cx| {
        let full = fetch.await.unwrap_or(issue);
        _ = cx.update(|window, cx| {
            if since.here(window, cx) {
                run(full, window, cx);
            }
        });
    })
    .detach();
}
