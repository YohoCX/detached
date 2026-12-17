use std::collections::BTreeMap;

use detached_core::error::Result;
use detached_core::jira::{
    self, JiraAccount, JiraAccountInput, JiraBoard, JiraBoardData, JiraIssue, JiraSearchPage,
    JiraTransition,
};
use detached_core::state::AppState;
use detached_core::types::VerifyResult;
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, invalid};
use crate::blocking;
use crate::invalidate;
use crate::resource::On;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraIssueDetail {
    pub issue: JiraIssue,
    pub transitions: Vec<JiraTransition>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraBoards {
    pub boards: Vec<JiraBoard>,
    pub me: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JiraRead {
    Verify(String),
    Projects,
    Search {
        account_id: Option<String>,
        jql: String,
        start_at: u32,
        max_results: u32,
        #[serde(default)]
        page_token: Option<String>,
    },
    IssueDetail {
        account_id: Option<String>,
        key: String,
    },
    Transitions {
        account_id: Option<String>,
        key: String,
    },
    Boards {
        account_id: Option<String>,
        project: Option<String>,
    },
    BoardData {
        account_id: Option<String>,
        board: Option<JiraBoard>,
        fallback_jql: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JiraView {
    Verify(VerifyResult),
    Projects(BTreeMap<String, String>),
    Search(JiraSearchPage),
    IssueDetail(Box<JiraIssueDetail>),
    Transitions(Vec<JiraTransition>),
    Boards(JiraBoards),
    BoardData(Box<JiraBoardData>),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JiraEdit {
    SaveAccount(JiraAccountInput),
    RemoveAccount(String),
    Transition {
        account_id: Option<String>,
        key: String,
        transition_id: String,
    },
    RememberMrTransition {
        project: String,
        transition_name: Option<String>,
    },
}

impl Scope {
    pub fn jira_read<T: 'static>(
        &self,
        cx: &App,
        read: JiraRead,
        view: impl FnOnce(JiraView) -> Option<T> + 'static,
    ) -> Task<Result<T>> {
        self.query(cx, Call::JiraRead(read), |reply| match reply {
            Reply::JiraRead(reply) => view(*reply).ok_or_else(invalid),
            _ => Err(invalid()),
        })
    }

    pub fn verify_jira_account(&self, cx: &App, id: String) -> Task<Result<VerifyResult>> {
        self.jira_read(cx, JiraRead::Verify(id), |view| match view {
            JiraView::Verify(result) => Some(result),
            _ => None,
        })
    }

    pub fn save_jira_account(
        &self,
        cx: &App,
        input: JiraAccountInput,
    ) -> Task<Result<JiraAccount>> {
        self.edit(
            cx,
            Call::JiraEdit(JiraEdit::SaveAccount(input)),
            |reply| match reply {
                Reply::JiraAccountSaved(account) => Ok(account),
                _ => Err(invalid()),
            },
        )
    }

    pub fn edit_jira(&self, cx: &App, edit: JiraEdit) -> Task<Result<()>> {
        self.edit(cx, Call::JiraEdit(edit), |reply| match reply {
            Reply::Written => Ok(()),
            _ => Err(invalid()),
        })
    }
}

pub(super) fn read(core: &AppState, read: JiraRead) -> Result<Reply> {
    let view = match read {
        JiraRead::Verify(id) => JiraView::Verify(jira::verify_account(core, &id)?),
        JiraRead::Projects => JiraView::Projects(jira::all_known_projects(core)?),
        JiraRead::Search {
            account_id,
            jql,
            start_at,
            max_results,
            page_token,
        } => JiraView::Search(jira::search(
            core,
            account_id.as_deref(),
            &jql,
            start_at,
            max_results,
            page_token.as_deref(),
        )?),
        JiraRead::IssueDetail { account_id, key } => {
            let issue = jira::get_issue(core, account_id.as_deref(), &key)?;
            let transitions =
                jira::transitions(core, account_id.as_deref(), &key).unwrap_or_default();
            JiraView::IssueDetail(Box::new(JiraIssueDetail { issue, transitions }))
        }
        JiraRead::Transitions { account_id, key } => {
            JiraView::Transitions(jira::transitions(core, account_id.as_deref(), &key)?)
        }
        JiraRead::Boards {
            account_id,
            project,
        } => {
            let boards = jira::boards(core, account_id.as_deref(), project.as_deref())?;
            let me = jira::myself(core, account_id.as_deref())
                .ok()
                .map(|u| u.name);
            JiraView::Boards(JiraBoards { boards, me })
        }
        JiraRead::BoardData {
            account_id,
            board,
            fallback_jql,
        } => JiraView::BoardData(Box::new(jira::load_board(
            core,
            account_id.as_deref(),
            board.as_ref(),
            &fallback_jql,
        )?)),
    };
    Ok(Reply::JiraRead(Box::new(view)))
}

pub(super) fn edit(edit: JiraEdit, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    let scope = scope.clone();
    let invalidations: Vec<On> = match &edit {
        JiraEdit::SaveAccount(_) | JiraEdit::RemoveAccount(_) => vec![On::Jira],
        JiraEdit::Transition { key, .. } => vec![On::Jira, On::JiraIssue(key.clone())],
        JiraEdit::RememberMrTransition { .. } => vec![],
    };
    let done = blocking::run(cx, move || match edit {
        JiraEdit::SaveAccount(input) => {
            jira::save_account(&core, input).map(Reply::JiraAccountSaved)
        }
        JiraEdit::RemoveAccount(id) => jira::remove_account(&core, &id).map(|()| Reply::Written),
        JiraEdit::Transition {
            account_id,
            key,
            transition_id,
        } => jira::transition_issue(&core, account_id.as_deref(), &key, &transition_id)
            .map(|()| Reply::Written),
        JiraEdit::RememberMrTransition {
            project,
            transition_name,
        } => jira::remember_mr_transition(&core, project, transition_name).map(|()| Reply::Written),
    });
    cx.spawn(async move |cx| {
        let result = done.await;
        if result.is_ok() && !invalidations.is_empty() {
            cx.update(|cx| {
                invalidate::publish(cx, &scope, invalidations.into_iter().collect());
            });
        }
        result
    })
}
