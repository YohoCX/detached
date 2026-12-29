use std::path::{Component, Path};

use detached_core::council::marks::Branch;
use detached_core::council::record::Disposition;
use detached_core::council::run::{Preview, Start};
use detached_core::error::{Error, Result};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, invalid, written};
use crate::council::{Rounds, live};
use crate::workspace::Workspace;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CouncilRef {
    pub repo: String,
    pub task: String,
    pub run: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum CouncilAction {
    Stop,
    Resume,
    Retry(String),
    Dispose {
        finding: String,
        disposition: Disposition,
        reason: Option<String>,
    },
    CloseInterrupted,
    /// Its findings were read.
    Seen,
}

impl Scope {
    pub fn council_history(&self, cx: &App, repo: String, read_only: bool) -> Task<Result<Rounds>> {
        self.query(cx, Call::CouncilHistory { repo, read_only }, |r| match r {
            Reply::CouncilHistory(rounds) => Ok(*rounds),
            _ => Err(invalid()),
        })
    }

    pub fn preview_council(&self, cx: &App, start: Start) -> Task<Result<Preview>> {
        self.edit(cx, Call::PreviewCouncil(start), |r| match r {
            Reply::CouncilPreview(preview) => Ok(*preview),
            _ => Err(invalid()),
        })
    }

    pub fn start_council(&self, cx: &App, start: Start) -> Task<Result<CouncilRef>> {
        self.edit(cx, Call::StartCouncil(start), |r| match r {
            Reply::CouncilStarted(run) => Ok(run),
            _ => Err(invalid()),
        })
    }

    pub fn accept_council(&self, cx: &App, preview: Preview) -> Task<Result<()>> {
        self.edit(cx, Call::AcceptCouncil(Box::new(preview)), written)
    }

    pub fn mark_council_branch(&self, cx: &App, branch: Branch) -> Task<Result<()>> {
        self.edit(cx, Call::MarkCouncilBranch(branch), written)
    }

    pub fn council_action(
        &self,
        cx: &App,
        run: CouncilRef,
        action: CouncilAction,
    ) -> Task<Result<()>> {
        self.edit(cx, Call::CouncilAction { run, action }, written)
    }
}

pub(super) fn edit(call: Call, scope: &ScopeId, remote: bool, cx: &mut App) -> Task<Result<Reply>> {
    let repo = match &call {
        Call::StartCouncil(s) | Call::PreviewCouncil(s) => Some(&s.repo),
        Call::AcceptCouncil(p) => Some(&p.subject.repo),
        Call::MarkCouncilBranch(b) => Some(&b.repo),
        Call::CouncilAction {
            run,
            action:
                CouncilAction::Dispose { .. } | CouncilAction::CloseInterrupted | CouncilAction::Seen,
        } => Some(&run.repo),
        Call::CouncilAction { .. } => None,
        _ => unreachable!(),
    };
    if remote && repo.is_some_and(|repo| !repo_in(scope, repo, cx)) {
        return Task::ready(Err(Error::Other(
            "Repository is outside this workspace".into(),
        )));
    }
    let done = match call {
        Call::StartCouncil(s) | Call::PreviewCouncil(s) if !component(&s.mode) => {
            return Task::ready(Err(Error::Other("Invalid Council mode".into())));
        }
        Call::StartCouncil(start) => {
            let run = live::start_in(scope.clone(), start, cx);
            return Task::ready(Ok(Reply::CouncilStarted(run.read(cx).id())));
        }
        Call::PreviewCouncil(start) => {
            let preview = live::preview_in(scope.clone(), start, cx);
            return cx
                .spawn(async move |_| preview.await.map(|p| Reply::CouncilPreview(Box::new(p))));
        }
        Call::AcceptCouncil(preview) => live::accept(*preview, cx),
        Call::MarkCouncilBranch(branch) => live::change(cx, move |p| {
            p.branches
                .retain(|b| !(b.repo == branch.repo && b.branch == branch.branch));
            p.branches.push(branch);
        }),
        Call::CouncilAction { run, action } => act(run, action, scope, cx),
        _ => unreachable!(),
    };
    cx.spawn(async move |_| done.await.map(|()| Reply::Written))
}

pub(super) fn component(value: &str) -> bool {
    matches!(Path::new(value).components().next(), Some(Component::Normal(part)) if part == value)
}

pub(super) fn repo_in(scope: &ScopeId, repo: &str, cx: &App) -> bool {
    let workspace = Workspace::get(cx);
    let key = workspace.path_key_in(scope, repo);
    workspace
        .listed_repos_in(scope)
        .any(|r| workspace.path_key_in(scope, &r.path) == key)
        || workspace
            .sessions_in(scope)
            .iter()
            .filter(|set| set.visible())
            .flat_map(|set| &set.members)
            .any(|member| {
                member.state.usable() && workspace.path_key_in(scope, &member.path) == key
            })
}

fn act(id: CouncilRef, action: CouncilAction, scope: &ScopeId, cx: &mut App) -> Task<Result<()>> {
    let CouncilRef { repo, task, run } = id;
    if !component(&task) || !component(&run) {
        return Task::ready(Err(Error::Other("Invalid Council record".into())));
    }
    match action {
        CouncilAction::Dispose {
            finding,
            disposition,
            reason,
        } => {
            let event = detached_core::council::track::dispose(&finding, disposition, reason);
            live::append_in(scope, [&repo, &task, &run], cx, move |_, _| event)
        }
        CouncilAction::CloseInterrupted => live::close_in(scope.clone(), &repo, &task, &run, cx),
        CouncilAction::Seen => {
            crate::waiting::mark_council_seen(&repo, &task, &run, cx);
            Task::ready(Ok(()))
        }
        _ => {
            let Some(p) = live::find_in(scope, cx, &repo, &task, &run) else {
                return Task::ready(Err(Error::Other("Council run no longer exists".into())));
            };
            let result = p.update(cx, |p, cx| match action {
                CouncilAction::Stop => p
                    .cancel(cx)
                    .then_some(())
                    .ok_or_else(|| Error::Other("Council can no longer be cancelled".into())),
                CouncilAction::Resume => p
                    .resume(cx)
                    .then_some(())
                    .ok_or_else(|| Error::Other("Council is not paused".into())),
                CouncilAction::Retry(name) => p
                    .retry(&name, cx)
                    .then_some(())
                    .ok_or_else(|| Error::Other("Participant can no longer be retried".into())),
                _ => unreachable!(),
            });
            Task::ready(result)
        }
    }
}
