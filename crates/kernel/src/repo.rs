//! One listed repo: its status, branch names, compare base, tree ref and last sync's outcome.

use std::collections::HashMap;

use detached_core::error::Error;
use detached_core::types::{Branches, PullResult, RepoStatus, WorkingLineCounts};
use gpui::{App, Context, Entity};

use crate::calls::{FileStamp, Scope, ScopeId};
use crate::resource::{self, On, Policy, Resource};
use crate::workspace::Workspace;

pub fn compare_line_counts(
    cx: &mut App,
    repo: &str,
    base: Option<String>,
) -> Entity<Resource<WorkingLineCounts>> {
    let scope = Workspace::get(cx).scope().clone();
    let path = repo.to_owned();
    resource::named_for_view(
        cx,
        scope,
        format!(
            "working-line-counts\0{repo}\0{}",
            base.as_deref().unwrap_or("HEAD")
        ),
        Policy {
            fresh_for: None,
            poll: None,
        },
        vec![On::Status(repo.into())],
        move |scope, cx| scope.compare_line_counts(cx, path.clone(), base.clone()),
    )
}

pub fn file_stamps(
    cx: &mut App,
    repo: &str,
    paths: Vec<String>,
) -> Entity<Resource<HashMap<String, Option<FileStamp>>>> {
    let scope = Workspace::get(cx).scope().clone();
    let path = repo.to_owned();
    let key = format!("file-stamps\0{repo}\0{}", paths.join("\0"));
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: None,
        },
        vec![On::Status(repo.into())],
        move |scope, cx| scope.file_stamps(cx, path.clone(), paths.clone()),
    )
}

/// `repo`'s branches in `scope`, read again when its refs, head or fetch move.
pub fn branches(cx: &mut App, scope: &Scope, repo: &str) -> Entity<Resource<Branches>> {
    let path = repo.to_owned();
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    let on = vec![
        On::Refs(repo.into()),
        On::Head(repo.into()),
        On::Fetched(repo.into()),
    ];
    let key = format!("branches\0{repo}");
    resource::named_for_view(cx, scope.clone(), key, policy, on, move |scope, cx| {
        scope.branches(cx, path.clone())
    })
}

/// How the last manual or automatic sync failed; none when it succeeded or has not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncError {
    /// A pull found diverged branches; cleared once ahead or behind is 0.
    Diverged(String),
    /// A manual fetch, pull or prune failed.
    Failed(String),
    /// A background auto-fetch failed.
    AutoFetch(String),
}

impl SyncError {
    pub fn text(&self) -> &str {
        match self {
            Self::Diverged(text) | Self::Failed(text) | Self::AutoFetch(text) => text,
        }
    }

    pub fn is_auto_fetch(&self) -> bool {
        matches!(self, Self::AutoFetch(_))
    }
}

pub struct Repo {
    scope: ScopeId,
    pub path: String,
    /// None while loading; the error's text when it failed.
    pub status: Option<Result<RepoStatus, String>>,
    /// Local names, then `remote/name`, loaded by `load_branch_names`.
    pub branch_names: Option<Vec<String>>,
    /// Changes compare with this base branch; "" is the default branch, None is Local.
    pub compare: Option<String>,
    /// The ref the tree browses; None is the working tree.
    pub tree_ref: Option<String>,
    pub last_sync: Option<SyncError>,
    /// How many times the branch names were asked for; only the last answer counts.
    names_asked: u64,
    #[cfg(test)]
    branches_loading: usize,
    #[cfg(test)]
    branches_finished: usize,
}

impl Repo {
    pub(crate) fn new(scope: ScopeId, path: String) -> Repo {
        Repo {
            scope,
            path,
            status: None,
            branch_names: None,
            compare: None,
            tree_ref: None,
            last_sync: None,
            names_asked: 0,
            #[cfg(test)]
            branches_loading: 0,
            #[cfg(test)]
            branches_finished: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn branches_loading(&self) -> bool {
        self.branches_loading > 0
    }

    #[cfg(test)]
    pub(crate) fn branches_finished(&self) -> usize {
        self.branches_finished
    }

    pub fn scope(&self) -> &ScopeId {
        &self.scope
    }

    pub fn get_in<'a>(cx: &'a App, scope: &ScopeId, path: &str) -> Option<&'a Repo> {
        Some(Workspace::get(cx).repo_in(scope, path)?.read(cx))
    }

    /// The listed repo at `path`.
    pub fn get<'a>(cx: &'a App, path: &str) -> Option<&'a Repo> {
        Some(Workspace::get(cx).repo(path)?.read(cx))
    }

    /// The current repo.
    pub fn current(cx: &App) -> Option<&Repo> {
        Repo::get(cx, Workspace::get(cx).current()?)
    }

    /// Updates the listed repo at `path`; None when it is not listed.
    pub fn update<R>(
        cx: &mut App,
        path: &str,
        f: impl FnOnce(&mut Repo, &mut Context<Repo>) -> R,
    ) -> Option<R> {
        let scope = Workspace::get(cx).scope().id().clone();
        Self::update_in(cx, &scope, path, f)
    }

    pub fn update_in<R>(
        cx: &mut App,
        scope: &ScopeId,
        path: &str,
        f: impl FnOnce(&mut Repo, &mut Context<Repo>) -> R,
    ) -> Option<R> {
        let repo = Workspace::get(cx).repo_in(scope, path)?.clone();
        Some(repo.update(cx, f))
    }

    /// None while loading or when it failed.
    pub fn status(&self) -> Option<&RepoStatus> {
        self.status.as_ref()?.as_ref().ok()
    }

    pub fn branch(&self) -> Option<String> {
        self.status()?.branch.clone()
    }

    pub(crate) fn set_status(&mut self, status: Option<Result<RepoStatus, String>>) {
        if let Some(Ok(s)) = &status
            && (s.ahead == 0 || s.behind == 0)
            && matches!(self.last_sync, Some(SyncError::Diverged(_)))
        {
            self.last_sync = None;
        }
        self.status = status;
    }

    pub(crate) fn record_sync(
        &mut self,
        result: &detached_core::error::Result<Option<PullResult>>,
        cx: &mut Context<Self>,
    ) {
        let next = match result {
            Err(Error::Cancelled) => return,
            Ok(Some(PullResult::Diverged { ahead, behind })) => Some(SyncError::Diverged(format!(
                "Diverged (↑{ahead} ↓{behind}), not updated"
            ))),
            Ok(_) => None,
            Err(e) => Some(SyncError::Failed(e.to_string())),
        };
        if self.last_sync != next {
            self.last_sync = next;
            cx.notify();
        }
    }

    pub(crate) fn record_auto_fetch(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        let next = error.map(SyncError::AutoFetch);
        if self.last_sync != next {
            self.last_sync = next;
            cx.notify();
        }
    }

    pub fn load_branch_names(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = Workspace::get(cx).scope_in(&self.scope) else {
            return;
        };
        #[cfg(test)]
        {
            self.branches_loading += 1;
        }
        self.names_asked += 1;
        let asked = self.names_asked;
        let branches = scope.branches(cx, self.path.clone());
        crate::spawn_entity(cx, async move |this, cx| {
            let branches = branches.await;
            this.update(cx, |r, cx| {
                #[cfg(test)]
                {
                    r.branches_loading -= 1;
                    r.branches_finished += 1;
                }
                if r.names_asked != asked {
                    return;
                }
                match branches {
                    Ok(b) => {
                        let local = b.local.into_iter().map(|l| l.name);
                        let remote = b
                            .remote
                            .into_iter()
                            .map(|r| format!("{}/{}", r.remote, r.name));
                        r.branch_names = Some(local.chain(remote).collect());
                        cx.notify();
                    }
                    Err(Error::Cancelled) => {}
                    Err(e) => crate::activity::background(e.to_string(), cx),
                }
            })
            .ok();
        })
        .detach();
    }
}
