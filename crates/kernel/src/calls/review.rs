use detached_core::council::run::Preview;
use detached_core::error::{Error, Result};
use detached_core::sessions;
use detached_core::sessions::acceptance::draft::Staged;
use detached_core::sessions::acceptance::{self, Action, Row, Selection};
use detached_core::state::AppState;
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, invalid, written};
use crate::council::fixes;
use crate::workset::acceptance as review;

#[derive(Serialize, Deserialize)]
pub enum DraftEdit {
    Start {
        selection: Box<Selection>,
        staged: Staged,
    },
    Cancel {
        checkout: String,
        op: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FindingRef {
    pub repo: String,
    pub task: String,
    pub run: String,
    pub finding: String,
}

impl From<[&str; 4]> for FindingRef {
    fn from([repo, task, run, finding]: [&str; 4]) -> Self {
        Self {
            repo: repo.into(),
            task: task.into(),
            run: run.into(),
            finding: finding.into(),
        }
    }
}

impl FindingRef {
    pub(crate) fn ids(&self) -> [&str; 3] {
        [&self.repo, &self.task, &self.run]
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub enum FixAction {
    Preview,
    Start {
        preview: Box<Preview>,
        brief: String,
    },
    Merge {
        branch: String,
        head: String,
        force: bool,
    },
    Discard {
        branch: String,
    },
    Recheck {
        branch: String,
    },
    Trust,
}

impl Scope {
    pub fn preview_acceptance(&self, cx: &App, id: String) -> Task<Result<Vec<Row>>> {
        self.query(cx, Call::PreviewAcceptance(id), |reply| match reply {
            Reply::AcceptanceRows(rows) => Ok(rows),
            _ => Err(invalid()),
        })
    }

    pub fn accept_session(
        &self,
        cx: &App,
        id: String,
        rows: Vec<Selection>,
        action: Action,
    ) -> Task<Result<()>> {
        self.edit(cx, Call::AcceptSession { id, rows, action }, written)
    }

    pub fn draft_commit_message(
        &self,
        cx: &App,
        id: String,
        selection: Selection,
        staged: Staged,
    ) -> Task<Result<()>> {
        let draft = DraftEdit::Start {
            selection: Box::new(selection),
            staged,
        };
        self.edit(cx, Call::DraftAcceptance { id, draft }, written)
    }

    pub fn cancel_commit_draft(
        &self,
        cx: &App,
        id: String,
        checkout: String,
        op: u64,
    ) -> Task<Result<()>> {
        let draft = DraftEdit::Cancel { checkout, op };
        self.edit(cx, Call::DraftAcceptance { id, draft }, written)
    }

    pub fn preview_fix(&self, cx: &App, finding: FindingRef) -> Task<Result<(Preview, String)>> {
        self.edit(
            cx,
            Call::FixAction {
                finding,
                action: FixAction::Preview,
            },
            |reply| match reply {
                Reply::FixPreview(preview) => Ok(*preview),
                _ => Err(invalid()),
            },
        )
    }

    pub fn fix_action(&self, cx: &App, finding: FindingRef, action: FixAction) -> Task<Result<()>> {
        self.edit(cx, Call::FixAction { finding, action }, written)
    }
}

pub(super) fn draft(
    scope: ScopeId,
    id: String,
    draft: DraftEdit,
    cx: &mut App,
) -> Task<Result<Reply>> {
    match draft {
        DraftEdit::Start { selection, staged } => {
            let done = review::start_draft(cx, scope, id, *selection, staged);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        DraftEdit::Cancel { checkout, op } => {
            review::cancel_draft(cx, &scope, &id, &checkout, op);
            Task::ready(Ok(Reply::Written))
        }
    }
}

pub(super) fn preview(core: &AppState, workspace: &str, id: &str) -> Result<Reply> {
    let set = sessions::get(core, workspace, id)?;
    if !set.visible() {
        return Err(Error::Other("Session is no longer open".into()));
    }
    Ok(Reply::AcceptanceRows(acceptance::review(
        core, workspace, &set,
    )))
}

pub(super) fn fix(
    finding: FindingRef,
    action: FixAction,
    scope: &ScopeId,
    remote: bool,
    cx: &mut App,
) -> Task<Result<Reply>> {
    use super::council::{component, repo_in};

    if ![&finding.task, &finding.run, &finding.finding]
        .into_iter()
        .all(|part| component(part))
    {
        return Task::ready(Err(Error::Other("Invalid Council finding".into())));
    }
    if remote && !repo_in(scope, &finding.repo, cx) {
        return Task::ready(Err(Error::Other(
            "Repository is outside this workspace".into(),
        )));
    }
    if matches!(action, FixAction::Preview) {
        let done = fixes::preview_in(scope.clone(), finding, cx);
        return cx.spawn(async move |_| {
            done.await
                .map(|preview| Reply::FixPreview(Box::new(preview)))
        });
    }
    let done = fixes::action(scope.clone(), finding, action, cx);
    cx.spawn(async move |_| done.await.map(|()| Reply::Written))
}
