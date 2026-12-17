//! Cached Jira projects, JQL search results, boards, and per-key issue details as kernel Resources.

use std::collections::BTreeMap;
use std::time::Duration;

use detached_core::backend::{self, Answer, Reply, Tool};
use detached_core::host::{Act, JiraAct};
use detached_core::jira::{self, Assignee, JiraBoard, JiraBoardData, JiraSearchPage};
use detached_core::state::AppState;
use futures::channel::oneshot;
use gpui::{App, Entity, Task};
use serde_json::{Value, json};

use crate::blocking;
use crate::calls::{JiraBoards, JiraIssueDetail, JiraRead, JiraView, Scope, ScopeId};
use crate::invalidate;
use crate::resource::{self, On, Policy, Resource};
use crate::session::Session;
use crate::settings::Settings;

pub const ACT_KIND: &str = "jira";
const CANCELLED: &str = "The turn ended or was stopped before the Jira action ran.";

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

enum Prepared {
    Transition {
        key: String,
        summary: String,
        from: String,
        transition_id: String,
        to_status: String,
    },
    Comment {
        key: String,
        summary: String,
        status: String,
        body: String,
    },
    Assign {
        key: String,
        summary: String,
        status: String,
        assignee: Assignee,
    },
    Create {
        project: String,
        issue_type: String,
        summary: String,
        description: String,
    },
}

fn prepare_act(core: &AppState, act: &JiraAct) -> Result<Prepared, String> {
    if jira::list_accounts(core).is_empty() {
        return Err("No Jira account configured. Connect one in Settings › Accounts.".into());
    }
    match act {
        JiraAct::Transition { key, to } => {
            let key = key.trim();
            if key.is_empty() {
                return Err("Issue key cannot be empty.".into());
            }
            let issue = jira::get_issue(core, None, key).map_err(|e| e.to_string())?;
            let list = jira::transitions(core, None, &issue.key).map_err(|e| e.to_string())?;
            let tr = jira::resolve_transition(&list, to).map_err(|e| e.to_string())?;
            Ok(Prepared::Transition {
                key: issue.key,
                summary: issue.summary,
                from: issue.status,
                transition_id: tr.id.clone(),
                to_status: tr.to_status.clone(),
            })
        }
        JiraAct::Comment { key, body } => {
            let key = key.trim();
            if key.is_empty() {
                return Err("Issue key cannot be empty.".into());
            }
            if body.trim().is_empty() {
                return Err("Comment body cannot be empty.".into());
            }
            let issue = jira::get_issue(core, None, key).map_err(|e| e.to_string())?;
            Ok(Prepared::Comment {
                key: issue.key,
                summary: issue.summary,
                status: issue.status,
                body: body.clone(),
            })
        }
        JiraAct::Assign { key, assignee } => {
            let key = key.trim();
            if key.is_empty() {
                return Err("Issue key cannot be empty.".into());
            }
            let issue = jira::get_issue(core, None, key).map_err(|e| e.to_string())?;
            Ok(Prepared::Assign {
                key: issue.key,
                summary: issue.summary,
                status: issue.status,
                assignee: *assignee,
            })
        }
        JiraAct::Create {
            project,
            issue_type,
            summary,
            description,
        } => {
            let (project, issue_type, summary) =
                (project.trim(), issue_type.trim(), summary.trim());
            if project.is_empty() || issue_type.is_empty() || summary.is_empty() {
                return Err("Project, type, and summary are required.".into());
            }
            Ok(Prepared::Create {
                project: project.to_string(),
                issue_type: issue_type.to_string(),
                summary: summary.to_string(),
                description: description.clone(),
            })
        }
    }
}

fn act_card(prepared: &Prepared) -> Tool {
    let (title, input) = match prepared {
        Prepared::Transition {
            key,
            summary,
            from,
            to_status,
            ..
        } => (
            format!("Transition {key} to {to_status}"),
            json!({
                "op": "transition",
                "key": key,
                "summary": summary,
                "from": from,
                "to": to_status,
            }),
        ),
        Prepared::Comment {
            key, summary, body, ..
        } => (
            format!("Comment on {key}"),
            json!({
                "op": "comment",
                "key": key,
                "summary": summary,
                "body": body,
            }),
        ),
        Prepared::Assign {
            key,
            summary,
            assignee,
            ..
        } => (
            match assignee {
                Assignee::Me => format!("Assign {key} to me"),
                Assignee::None => format!("Unassign {key}"),
            },
            json!({
                "op": "assign",
                "key": key,
                "summary": summary,
                "assignee": assignee,
            }),
        ),
        Prepared::Create {
            project,
            issue_type,
            summary,
            description,
        } => (
            format!("Create {issue_type} in {project}"),
            json!({
                "op": "create",
                "project": project,
                "type": issue_type,
                "summary": summary,
                "description": description,
            }),
        ),
    };
    Tool {
        id: backend::random(),
        kind: Some(ACT_KIND.into()),
        title: Some(title),
        input: Some(input),
        ..Default::default()
    }
}

fn apply_act(core: &AppState, prepared: Prepared) -> Result<(String, String), String> {
    match prepared {
        Prepared::Transition {
            key,
            transition_id,
            to_status,
            ..
        } => {
            jira::transition_issue(core, None, &key, &transition_id).map_err(|e| e.to_string())?;
            let status = jira::get_issue(core, None, &key)
                .map(|i| i.status)
                .unwrap_or(to_status);
            Ok((key, status))
        }
        Prepared::Comment {
            key, status, body, ..
        } => {
            jira::add_comment(core, None, &key, &body).map_err(|e| e.to_string())?;
            Ok((key, status))
        }
        Prepared::Assign {
            key,
            status,
            assignee,
            ..
        } => {
            jira::assign(core, None, &key, assignee).map_err(|e| e.to_string())?;
            Ok((key, status))
        }
        Prepared::Create {
            project,
            issue_type,
            summary,
            description,
        } => {
            let key = jira::create_issue(core, None, &project, &issue_type, &summary, &description)
                .map_err(|e| e.to_string())?;
            let status = jira::get_issue(core, None, &key)
                .map(|i| i.status)
                .unwrap_or_default();
            Ok((key, status))
        }
    }
}

pub(crate) fn act(cx: &mut App, me: Entity<Session>, act: JiraAct) -> Task<Result<Value, String>> {
    let (at, scope) = {
        let s = me.read(cx);
        let Some(at) = s.turn_at() else {
            return Task::ready(Err(CANCELLED.into()));
        };
        (at, s.workspace().clone())
    };
    let core = crate::core(cx).clone();
    let preview_act = act.clone();
    let prepared = blocking::run(cx, move || prepare_act(&core, &preview_act));
    cx.spawn(async move |cx| {
        let prepared = prepared.await?;
        let (said, answer) = oneshot::channel();
        cx.update(|cx| {
            if !me.read(cx).same_turn(Some(at)) {
                return Err(CANCELLED.to_string());
            }
            let tool = act_card(&prepared);
            let reply = Reply::new(move |a| _ = said.send(a));
            me.update(cx, |s, cx| s.ask_action(tool, None, reply, cx));
            Ok(())
        })?;
        match answer.await {
            Ok(Answer::Allow) => {}
            Ok(Answer::Reject) => return Err("Declined by the user.".into()),
            _ => return Err(CANCELLED.into()),
        }
        let run = cx.update(|cx| {
            if !me.read(cx).same_turn(Some(at)) {
                return Err(CANCELLED.to_string());
            }
            let core = crate::core(cx).clone();
            Ok(blocking::run(cx, move || apply_act(&core, prepared)))
        })?;
        let (key, status) = run.await?;
        cx.update(|cx| {
            invalidate::publish(
                cx,
                &scope,
                [On::Jira, On::JiraIssue(key.clone())].into_iter().collect(),
            );
            me.update(cx, |s, cx| s.acted(Act::Jira(act), cx));
        });
        Ok(json!({ "key": key, "status": status }))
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

    #[test]
    fn jira_act_without_account_returns_clear_error_and_card_includes_fields() {
        let sb = Sandbox::new();
        let err = prepare_act(
            &sb.state,
            &JiraAct::Transition {
                key: "DET-101".into(),
                to: "Done".into(),
            },
        )
        .err()
        .unwrap();
        assert!(err.contains("No Jira account configured"), "{err}");

        let comment_card = act_card(&Prepared::Comment {
            key: "DET-101".into(),
            summary: "Fix login".into(),
            status: "In Progress".into(),
            body: "Opened MR !9".into(),
        });
        let input = comment_card.input.unwrap();
        assert_eq!(input["op"], "comment");
        assert_eq!(input["key"], "DET-101");
        assert_eq!(input["summary"], "Fix login");
        assert_eq!(input["body"], "Opened MR !9");

        let create_card = act_card(&Prepared::Create {
            project: "DET".into(),
            issue_type: "Bug".into(),
            summary: "Crash".into(),
            description: "Repro steps".into(),
        });
        let input = create_card.input.unwrap();
        assert_eq!(input["op"], "create");
        assert_eq!(input["project"], "DET");
        assert_eq!(input["summary"], "Crash");
        assert_eq!(input["description"], "Repro steps");
    }
}
