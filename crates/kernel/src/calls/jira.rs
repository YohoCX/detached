use std::collections::{BTreeMap, BTreeSet};

use detached_core::error::Result;
use detached_core::jira::{self, JiraAccount, JiraAccountInput, JiraAvatar};
use detached_core::state::AppState;
use detached_core::tracker::{
    self, Board, BoardData, IssueDetail, SearchPage, TrackerInfo, TrackerSource, Transition,
};
use detached_core::types::VerifyResult;
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, invalid};
use crate::blocking;
use crate::invalidate;
use crate::resource::On;

pub type JiraIssueDetail = IssueDetail;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraBoards {
    pub boards: Vec<Board>,
    pub me: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub me_error: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JiraRead {
    Verify(String),
    Sources,
    Projects,
    Search {
        source: Option<TrackerSource>,
        query: String,
        #[serde(default)]
        cursor: Option<String>,
        limit: u32,
    },
    IssueDetail {
        source: Option<TrackerSource>,
        key: String,
    },
    Transitions {
        source: Option<TrackerSource>,
        key: String,
    },
    Boards {
        source: Option<TrackerSource>,
        project: Option<String>,
    },
    BoardData {
        source: Option<TrackerSource>,
        board: Option<Board>,
        fallback_query: String,
    },
    Avatar {
        source: Option<TrackerSource>,
        url: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JiraView {
    Verify(VerifyResult),
    Sources(Vec<TrackerInfo>),
    Projects(BTreeMap<String, TrackerSource>),
    Search(SearchPage),
    IssueDetail(Box<JiraIssueDetail>),
    Transitions(Vec<Transition>),
    Boards(JiraBoards),
    BoardData(Box<BoardData>),
    Avatar(JiraAvatar),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JiraEdit {
    SaveAccount(JiraAccountInput),
    RemoveAccount(String),
    Transition {
        source: Option<TrackerSource>,
        key: String,
        to: String,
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

fn open_or_default<'a>(
    core: &'a AppState,
    ws: Option<&str>,
    source: Option<&TrackerSource>,
) -> Result<Box<dyn tracker::TrackerProvider + 'a>> {
    match source {
        Some(src) => tracker::open(core, ws, src),
        None => {
            let info = tracker::resolve_source(core, ws, None)?;
            tracker::open(core, ws, &info.source)
        }
    }
}

pub(super) fn read(core: &AppState, workspace: &str, read: JiraRead) -> Result<Reply> {
    let ws = (!workspace.is_empty()).then_some(workspace);
    let view = match read {
        JiraRead::Verify(id) => JiraView::Verify(jira::verify_account(core, &id)?),
        JiraRead::Sources => {
            let sources = tracker::sources(core, ws);
            if sources.is_empty() {
                detached_core::plugins::list(core, ws)?;
            }
            JiraView::Sources(sources)
        }
        JiraRead::Projects => JiraView::Projects(tracker::project_sources_checked(core, ws)?),
        JiraRead::Search {
            source,
            query,
            cursor,
            limit,
        } => {
            let provider = open_or_default(core, ws, source.as_ref())?;
            JiraView::Search(provider.search(&query, cursor.as_deref(), limit)?)
        }
        JiraRead::IssueDetail { source, key } => {
            let (info, mut detail) = tracker::get_issue(core, ws, source.as_ref(), &key)?;
            detail.source = Some(info.source);
            JiraView::IssueDetail(Box::new(detail))
        }
        JiraRead::Transitions { source, key } => {
            JiraView::Transitions(tracker::transitions(core, ws, source.as_ref(), &key)?)
        }
        JiraRead::Boards { source, project } => {
            let src = match source {
                Some(src) => src,
                None => tracker::resolve_source(core, ws, None)?.source,
            };
            let boards = tracker::open(core, ws, &src)?.boards(project.as_deref())?;
            let (me, me_error) = match tracker::verified_user(core, ws, &src) {
                Ok(user) => (Some(user), None),
                Err(e) => (None, Some(e.to_string())),
            };
            JiraView::Boards(JiraBoards {
                boards,
                me,
                me_error,
            })
        }
        JiraRead::BoardData {
            source,
            board,
            fallback_query,
        } => {
            let provider = open_or_default(core, ws, source.as_ref())?;
            JiraView::BoardData(Box::new(provider.board(board.as_ref(), &fallback_query)?))
        }
        JiraRead::Avatar { source, url } => {
            let account_id = match source.as_ref() {
                Some(TrackerSource::Jira { account_id }) => Some(account_id.as_str()),
                Some(TrackerSource::Plugin { .. }) => {
                    return Err(detached_core::error::Error::Other(
                        "Avatars are only fetched for Jira accounts".into(),
                    ));
                }
                None => None,
            };
            JiraView::Avatar(jira::fetch_avatar(core, account_id, &url)?)
        }
    };
    Ok(Reply::JiraRead(Box::new(view)))
}

pub(super) fn edit(edit: JiraEdit, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    let scope = scope.clone();
    let workspace = scope.workspace.clone();
    let transitioned = match &edit {
        JiraEdit::Transition { key, to, .. } => Some((key.clone(), to.clone())),
        _ => None,
    };
    let invalidations: BTreeSet<On> = match &edit {
        JiraEdit::SaveAccount(_) | JiraEdit::RemoveAccount(_) => [On::Jira].into(),
        JiraEdit::Transition { key, .. } => [On::JiraIssue(key.clone())].into(),
        JiraEdit::RememberMrTransition { .. } => BTreeSet::new(),
    };
    let ask = matches!(edit, JiraEdit::SaveAccount(_) | JiraEdit::Transition { .. });
    let done = blocking::run_as(cx, ask, move || {
        let ws = (!workspace.is_empty()).then_some(workspace.as_str());
        let mut account = None;
        let reply = match edit {
            JiraEdit::SaveAccount(input) => {
                jira::sign_in(&core, input).map(Reply::JiraAccountSaved)
            }
            JiraEdit::RemoveAccount(id) => {
                jira::remove_account(&core, &id).map(|()| Reply::Written)
            }
            JiraEdit::Transition { source, key, to } => {
                let src = match source {
                    Some(s) => s,
                    None => tracker::source_for_key(&core, ws, None, &key)?.source,
                };
                account = src.account_id().map(str::to_owned);
                tracker::open(&core, ws, &src)?
                    .transition(&key, &to)
                    .map(|_| Reply::Written)
            }
            JiraEdit::RememberMrTransition {
                project,
                transition_name,
            } => jira::remember_mr_transition(&core, project, transition_name)
                .map(|()| Reply::Written),
        };
        reply.map(|reply| (reply, account))
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let (reply, account) = done.await?;
            cx.update(|cx| {
                if let Some((key, to)) = transitioned {
                    let (ws, account) = (&scope.workspace, account.as_deref());
                    crate::hooks::issue_transitioned(ws, &key, &to, account, cx);
                }
                invalidate::publish_local(cx, invalidations);
            });
            Ok(reply)
        },
    )
}
