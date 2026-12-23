//! The branches of a repository, for a list of them.

use detached_core::types::{Branches, CommitSummary, LocalBranch, RemoteBranch};
use gpui_kit::{App, Context, Subscription};
use kernel::calls::Scope;
use kernel::repo::{self, Repo};
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use super::Intent;
use super::edits::notify_error;
use super::own_commits::BranchCommits;
use crate::jira::JiraKeyCache;
use crate::repos::{RepoScope, State};

#[derive(Clone)]
pub(super) enum Branch {
    Local(LocalBranch),
    Remote(RemoteBranch, String),
}

impl Branch {
    pub(super) fn id(&self) -> String {
        match self {
            Branch::Local(b) => format!("local:{}", b.name),
            Branch::Remote(_, full) => format!("remote:{full}"),
        }
    }

    pub(super) fn full(&self) -> &str {
        match self {
            Branch::Local(b) => &b.name,
            Branch::Remote(_, full) => full,
        }
    }

    pub(super) fn current(&self) -> bool {
        matches!(self, Branch::Local(b) if b.current)
    }

    pub(super) fn last(&self) -> &CommitSummary {
        match self {
            Branch::Local(b) => &b.last_commit,
            Branch::Remote(b, _) => &b.last_commit,
        }
    }
}

pub(super) struct BranchState {
    pub(super) scope: Scope,
    pub(super) repo_scope: RepoScope,
    pub(super) repo: Option<String>,
    pub(super) intent: Intent,
    pub(super) head: String,
    /// Local and remote ones; None before they were read.
    pub(super) branches: Option<(Vec<Branch>, Vec<Branch>)>,
    /// Why they could not be read.
    pub(super) error: Option<String>,
    read: Option<Branches>,
    source: Option<Interest<Branches>>,
    pub(super) jira: JiraKeyCache,
    pub(super) commits: BranchCommits,
    pub(super) busy: bool,
    /// Its list was shown, to come back to.
    pub(super) listed: bool,
    _workspace: Subscription,
    _settings: Subscription,
}

pub(super) fn head_branch(scope: &Scope, repo: Option<&str>, cx: &App) -> String {
    repo.and_then(|r| Repo::get_in(cx, scope.id(), r)?.status()?.branch.clone())
        .unwrap_or_else(|| "HEAD".into())
}

impl BranchState {
    pub(super) fn new(intent: Intent, repo: Option<String>, cx: &mut Context<Self>) -> Self {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repo_scope = match repo {
            Some(path) => RepoScope::Pinned(path),
            None => RepoScope::Follow,
        };
        let repo = repo_scope.resolve(w).map(String::from);
        let head = head_branch(&scope, repo.as_deref(), cx);
        let _workspace = Workspace::observe(cx, |this: &mut Self, cx| {
            let w = Workspace::get(cx);
            if w.scope().id() != this.scope.id() {
                this.forget();
                this.repo = None;
                this.commits.clear();
                cx.notify();
            } else {
                this.head = head_branch(&this.scope, this.repo.as_deref(), cx);
                cx.notify();
            }
        });
        let _settings = cx.observe(
            &kernel::settings::Settings::global(cx),
            |this: &mut Self, _, cx| {
                let scope = this.scope.clone();
                this.jira.sync(&scope, cx);
                cx.notify();
            },
        );
        let mut this = Self {
            scope,
            repo_scope,
            repo,
            intent,
            head,
            branches: None,
            error: None,
            read: None,
            source: None,
            jira: JiraKeyCache::default(),
            commits: BranchCommits::default(),
            busy: false,
            listed: false,
            _workspace,
            _settings,
        };
        this.jira.sync(&this.scope.clone(), cx);
        this.follow(cx);
        this
    }

    pub(super) fn switch_repo(&mut self, next: RepoScope, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let prev = self.repo.clone();
        self.repo_scope = next;
        let repo = self
            .repo_scope
            .resolve(Workspace::get(cx))
            .map(String::from);
        if repo == prev {
            return;
        }
        self.repo = repo;
        self.head = head_branch(&self.scope, self.repo.as_deref(), cx);
        self.follow(cx);
        cx.notify();
    }

    fn forget(&mut self) {
        (self.branches, self.error, self.read, self.source) = (None, None, None, None);
        self.commits.clear();
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        self.forget();
        if let Some(repo) = &self.repo {
            let source = repo::branches(cx, &self.scope, repo);
            self.source = Some(Interest::observe_view(source, true, Self::take, cx));
        }
    }

    pub(super) fn refresh(&self, cx: &mut Context<Self>) {
        if let Some(source) = &self.source {
            source.refresh(cx);
        }
    }

    fn take(&mut self, cx: &mut Context<Self>) {
        let source = self.source.as_ref().and_then(|s| s.loaded(cx));
        let (Some(source), Some(repo)) = (source, self.repo.clone()) else {
            return;
        };
        let (read, error) = (source.value.clone(), source.error.clone());
        if self.error != error {
            self.error = error;
            if let Some(e) = self.error.clone() {
                notify_error("Couldn't load branches", e, cx);
            }
        }
        if self.branches.is_some() && self.read == read {
            return;
        }
        self.read = read.clone();
        let Some(b) = read else {
            self.branches = Some((vec![], vec![]));
            return;
        };
        let (scope, known) = (self.scope.clone(), self.jira.known_projects(cx));
        self.commits
            .load(&scope, repo, b.clone(), known, cx, |s| &mut s.commits);
        let remote = b.remote.into_iter().map(|r| {
            let full = format!("{}/{}", r.remote, r.name);
            Branch::Remote(r, full)
        });
        let remote = remote.collect();
        self.branches = Some((b.local.into_iter().map(Branch::Local).collect(), remote));
    }

    pub(super) fn recent(&self, cx: &App) -> Vec<Branch> {
        let Some((local, _)) = &self.branches else {
            return vec![];
        };
        let Some(repo) = &self.repo else {
            return vec![];
        };
        State::recent_for(self.scope.id(), repo, cx)
            .into_iter()
            .filter_map(|name| {
                local
                    .iter()
                    .find(|b| b.full() == name && !b.current())
                    .cloned()
            })
            .collect()
    }
}
