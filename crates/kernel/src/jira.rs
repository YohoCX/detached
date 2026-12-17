//! Cached Jira projects, JQL search results, boards, and per-key issue details as kernel Resources.

use std::collections::BTreeMap;
use std::time::Duration;

use detached_core::jira::{self, JiraBoard, JiraBoardData, JiraSearchPage};
use gpui::{App, Entity};

use crate::calls::{JiraBoards, JiraIssueDetail, JiraRead, JiraView, Scope, ScopeId};
use crate::resource::{self, On, Policy, Resource};
use crate::settings::Settings;

const FRESH_PROJECTS: Duration = Duration::from_secs(300);
const FRESH_ISSUES: Duration = Duration::from_secs(60);

const PROJECTS_POLICY: Policy<BTreeMap<String, String>> = Policy {
    fresh_for: Some(FRESH_PROJECTS),
    poll: None,
};

const SEARCH_POLICY: Policy<JiraSearchPage> = Policy {
    fresh_for: Some(FRESH_ISSUES),
    poll: None,
};

const ISSUE_POLICY: Policy<JiraIssueDetail> = Policy {
    fresh_for: Some(FRESH_ISSUES),
    poll: None,
};

const BOARDS_POLICY: Policy<JiraBoards> = Policy {
    fresh_for: Some(FRESH_PROJECTS),
    poll: None,
};

const BOARD_DATA_POLICY: Policy<JiraBoardData> = Policy {
    fresh_for: Some(FRESH_ISSUES),
    poll: None,
};

pub fn has_accounts(cx: &App, scope: &ScopeId) -> bool {
    Settings::in_scope(cx, scope).is_some_and(|s| !jira::config_from(s).accounts.is_empty())
}

pub fn projects(cx: &mut App, scope: Scope) -> Entity<Resource<BTreeMap<String, String>>> {
    let key = "jira.projects".to_string();
    let on = vec![On::Jira];
    resource::named(cx, scope, key, PROJECTS_POLICY, on, move |scope, cx| {
        scope.jira_read(cx, JiraRead::Projects, |view| match view {
            JiraView::Projects(map) => Some(map),
            _ => None,
        })
    })
}

pub fn search(
    cx: &mut App,
    scope: Scope,
    account_id: Option<String>,
    jql: String,
    start_at: u32,
    page_token: Option<String>,
) -> Entity<Resource<JiraSearchPage>> {
    let acc = account_id.as_deref().unwrap_or("");
    let tok = page_token.as_deref().unwrap_or("");
    let key = format!("jira.search\0{acc}\0{jql}\0{start_at}\0{tok}");
    let on = vec![On::Jira];
    resource::named_for_view(cx, scope, key, SEARCH_POLICY, on, move |scope, cx| {
        scope.jira_read(
            cx,
            JiraRead::Search {
                account_id: account_id.clone(),
                jql: jql.clone(),
                start_at,
                max_results: 50,
                page_token: page_token.clone(),
            },
            |view| match view {
                JiraView::Search(page) => Some(page),
                _ => None,
            },
        )
    })
}

pub fn issue(
    cx: &mut App,
    scope: Scope,
    account_id: Option<String>,
    key: String,
) -> Entity<Resource<JiraIssueDetail>> {
    let acc = account_id.as_deref().unwrap_or("");
    let res_key = format!("jira.issue\0{acc}\0{key}");
    let on = vec![On::Jira, On::JiraIssue(key.clone())];
    resource::named(cx, scope, res_key, ISSUE_POLICY, on, move |scope, cx| {
        scope.jira_read(
            cx,
            JiraRead::IssueDetail {
                account_id: account_id.clone(),
                key: key.clone(),
            },
            |view| match view {
                JiraView::IssueDetail(detail) => Some(*detail),
                _ => None,
            },
        )
    })
}

pub fn boards(
    cx: &mut App,
    scope: Scope,
    account_id: Option<String>,
) -> Entity<Resource<JiraBoards>> {
    let acc = account_id.as_deref().unwrap_or("");
    let key = format!("jira.boards\0{acc}");
    let on = vec![On::Jira];
    resource::named(cx, scope, key, BOARDS_POLICY, on, move |scope, cx| {
        scope.jira_read(
            cx,
            JiraRead::Boards {
                account_id: account_id.clone(),
                project: None,
            },
            |view| match view {
                JiraView::Boards(boards) => Some(boards),
                _ => None,
            },
        )
    })
}

pub fn board_data(
    cx: &mut App,
    scope: Scope,
    account_id: Option<String>,
    board: Option<JiraBoard>,
    fallback_jql: String,
) -> Entity<Resource<JiraBoardData>> {
    let acc = account_id.as_deref().unwrap_or("");
    let key = match &board {
        Some(b) => format!("jira.board\0{acc}\0{}", b.id),
        None => format!("jira.board\0{acc}\0fallback\0{fallback_jql}"),
    };
    let on = vec![On::Jira];
    resource::named_for_view(cx, scope, key, BOARD_DATA_POLICY, on, move |scope, cx| {
        scope.jira_read(
            cx,
            JiraRead::BoardData {
                account_id: account_id.clone(),
                board: board.clone(),
                fallback_jql: fallback_jql.clone(),
            },
            |view| match view {
                JiraView::BoardData(data) => Some(*data),
                _ => None,
            },
        )
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use detached_core::jira::{JiraAccountInput, JiraFlavor};
    use detached_forge_fake::Forge;
    use gpui::TestAppContext;

    use super::*;
    use crate::calls::JiraEdit;
    use crate::resource::Interest;
    use crate::wait_until;
    use crate::workspace::Workspace;

    #[gpui::test]
    fn caches_issue_resource_and_refreshes_on_transition(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let cloud = jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, crate::settings::loaded);

        let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
        let projects = cx.update(|cx| Interest::new(super::projects(cx, scope.clone()), cx));
        wait_until(cx, |cx| projects.read(cx).value.is_some());
        let map = cx.read(|cx| projects.read(cx).value.clone().unwrap());
        assert_eq!(map.get("DET"), Some(&cloud.id));
        assert_eq!(map.get("OPS"), Some(&cloud.id));

        let issue = cx.update(|cx| {
            Interest::new(super::issue(cx, scope.clone(), None, "DET-101".into()), cx)
        });
        wait_until(cx, |cx| issue.read(cx).value.is_some());
        let detail = cx.read(|cx| issue.read(cx).value.clone().unwrap());
        assert_eq!(detail.issue.status, "In Progress");
        let to_review = detail
            .transitions
            .iter()
            .find(|t| t.name == "In Review")
            .unwrap()
            .id
            .clone();

        let done = cx.read(|cx| {
            scope.edit_jira(
                cx,
                JiraEdit::Transition {
                    account_id: None,
                    key: "DET-101".into(),
                    transition_id: to_review,
                },
            )
        });
        cx.foreground_executor().block_test(done).unwrap();

        wait_until(cx, |cx| {
            issue
                .read(cx)
                .value
                .as_ref()
                .is_some_and(|d| d.issue.status == "In Review")
        });

        let boards_res = cx.update(|cx| {
            Interest::new(super::boards(cx, scope.clone(), Some(cloud.id.clone())), cx)
        });
        wait_until(cx, |cx| boards_res.read(cx).value.is_some());
        let loaded_boards = cx.read(|cx| boards_res.read(cx).value.clone().unwrap());
        assert_eq!(loaded_boards.me.as_deref(), Some("Jane Dev"));
        assert_eq!(loaded_boards.boards.len(), 2);

        let board_res = cx.update(|cx| {
            Interest::new(
                super::board_data(
                    cx,
                    scope.clone(),
                    Some(cloud.id.clone()),
                    Some(loaded_boards.boards[0].clone()),
                    String::new(),
                ),
                cx,
            )
        });
        wait_until(cx, |cx| board_res.read(cx).value.is_some());
        let data = cx.read(|cx| board_res.read(cx).value.clone().unwrap());
        assert_eq!(data.columns.len(), 4);
        assert_eq!(data.issues[0].status, "In Review");
    }
}
