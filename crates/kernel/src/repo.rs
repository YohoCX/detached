//! One listed repo: its status, branch names, compare base, tree ref and last sync's outcome.

use std::time::Duration;

use detached_core::api;
use detached_core::types::{RepoStatus, WorkingLineCounts};
use gpui::{App, Context, Entity};

use crate::activity::Activity;
use crate::blocking;
use crate::calls::ScopeId;
use crate::resource::{self, On, Policy, Resource};
use crate::workspace::Workspace;

/// How long a successful sync's outcome stays.
const FADE: Duration = Duration::from_secs(6);

pub fn working_line_counts(cx: &mut App, repo: &str) -> Entity<Resource<WorkingLineCounts>> {
    let scope = Workspace::get(cx).scope().id().clone();
    let path = repo.to_owned();
    let key = format!("working-line-counts\0{}", serde_json::json!([scope, repo]));
    resource::get(cx, key, || {
        let local = scope.is_local();
        let resource = Resource::new(
            Policy {
                fresh_for: None,
                poll: None,
            },
            move |cx| {
                let core = local.then(|| crate::core(cx).clone());
                let path = path.clone();
                move || {
                    let core = core.ok_or_else(|| {
                        detached_core::error::Error::Other("Host line counts unavailable".into())
                    })?;
                    api::working_line_counts(&core, &path)
                }
            },
        );
        if local {
            resource.on(On::Status(repo.into()))
        } else {
            resource
        }
    })
}

/// A sync's result.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub ok: bool,
    pub text: String,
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
    pub outcome: Option<Outcome>,
    pub auto_fetch_error: Option<String>,
    /// Bumped by each outcome, so a fade clears only the one it was set for.
    outcomes: u64,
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
            outcome: None,
            auto_fetch_error: None,
            outcomes: 0,
        }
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

    /// A failure stays until the next outcome; a success fades unless another replaced it.
    pub fn set_outcome(&mut self, o: Outcome, cx: &mut Context<Self>) {
        self.outcomes += 1;
        let (n, ok) = (self.outcomes, o.ok);
        self.outcome = Some(o);
        cx.notify();
        if ok {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FADE).await;
                this.update(cx, |r, cx| {
                    if r.outcomes == n {
                        r.outcome = None;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn load_branch_names(&mut self, cx: &mut Context<Self>) {
        if !self.scope.is_local() {
            return;
        }
        let (core, repo) = (crate::core(cx).clone(), self.path.clone());
        let branches = blocking::run(cx, move || api::list_branches(&core, &repo));
        cx.spawn(async move |this, cx| {
            let branches = branches.await;
            this.update(cx, |r, cx| match branches {
                Ok(b) => {
                    let local = b.local.into_iter().map(|l| l.name);
                    let remote = b
                        .remote
                        .into_iter()
                        .map(|r| format!("{}/{}", r.remote, r.name));
                    r.branch_names = Some(local.chain(remote).collect());
                    cx.notify();
                }
                Err(e) => Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx)),
            })
            .ok();
        })
        .detach();
    }
}
