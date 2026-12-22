//! The branches of a repository, for a list of them.

use detached_core::types::{CommitSummary, LocalBranch, RemoteBranch};
use gpui_kit::{App, Context, Subscription};
use kernel::calls::Scope;
use kernel::repo::Repo;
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
    pub(super) load_seq: u64,
    pub(super) branches: Option<(Vec<Branch>, Vec<Branch>)>,
    pub(super) jira: JiraKeyCache,
    pub(super) commits: BranchCommits,
    pub(super) busy: bool,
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
                this.branches = None;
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
            load_seq: 0,
            branches: None,
            jira: JiraKeyCache::default(),
            commits: BranchCommits::default(),
            busy: false,
            _workspace,
            _settings,
        };
        this.jira.sync(&this.scope.clone(), cx);
        this.load(cx);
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
        self.branches = None;
        self.load(cx);
        cx.notify();
    }

    pub(super) fn load(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        self.load_seq += 1;
        let seq = self.load_seq;
        self.commits.clear();
        let done = self.scope.branches(cx, repo.clone());
        kernel::spawn_entity(cx, async move |this, cx| {
            let loaded = done.await;
            this.update(cx, |this, cx| {
                if this.load_seq != seq {
                    return;
                }
                match loaded {
                    Ok(b) => {
                        let scope = this.scope.clone();
                        let known = this.jira.known_projects(cx);
                        this.commits
                            .load(&scope, repo, b.clone(), known, cx, |s| &mut s.commits);
                        let local = b.local.into_iter().map(Branch::Local).collect();
                        let remote = b.remote.into_iter().map(|r| {
                            let full = format!("{}/{}", r.remote, r.name);
                            Branch::Remote(r, full)
                        });
                        this.branches = Some((local, remote.collect()));
                    }
                    Err(e) => notify_error("Couldn't load branches", e.to_string(), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn has_recent(&self, cx: &App) -> bool {
        let Some(repo) = &self.repo else {
            return false;
        };
        State::recent_for(self.scope.id(), repo, cx)
            .iter()
            .any(|n| n != &self.head)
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

    pub(super) fn find_by_id(&self, id: &str) -> Option<Branch> {
        let (local, remote) = self.branches.as_ref()?;
        local
            .iter()
            .chain(remote.iter())
            .find(|b| b.id() == id)
            .cloned()
    }
}
