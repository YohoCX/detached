//! The branches of a repository, for a list of them.

use std::collections::VecDeque;

use detached_core::sessions::Member;
use detached_core::sessions::acceptance::{Merge, Row};
use detached_core::types::{Branches, CommitSummary, LocalBranch, RemoteBranch};
use gpui_kit::{App, Context, Subscription, Window};
use kernel::calls::Scope;
use kernel::repo::{self, Repo};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workset::{acceptance, has_commits_ahead};
use kernel::workspace::{View, Workspace};

use super::Intent;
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

type Next = Box<dyn FnOnce(&mut Window, &mut App)>;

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
    /// How the work of the missions here could go to its target branches.
    missions: Vec<(String, Interest<Vec<Row>>)>,
    pub(super) busy: bool,
    /// Edits asked for while another one runs.
    pub(super) next: VecDeque<Next>,
    /// Its list was shown, to come back to.
    pub(super) listed: bool,
    seen: bool,
    _workspace: Subscription,
    _settings: Subscription,
}

pub(super) fn head_branch(scope: &Scope, repo: Option<&str>, cx: &App) -> String {
    repo.and_then(|r| Repo::get_in(cx, scope.id(), r)?.branch())
        .unwrap_or_else(|| "HEAD".into())
}

impl BranchState {
    /// Where a new branch goes from: the commit that is checked out now, and its name.
    pub(super) fn from(&self, cx: &App) -> (String, String) {
        let repo = self.repo.as_deref();
        let repo = repo.and_then(|repo| Repo::get_in(cx, self.scope.id(), repo));
        let sha = repo.and_then(|repo| repo.status()?.head.clone());
        (sha.unwrap_or_else(|| "HEAD".into()), self.head.clone())
    }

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
            } else {
                this.head = head_branch(&this.scope, this.repo.as_deref(), cx);
                this.follow_missions(cx);
            }
            cx.notify();
        });
        let _settings = Settings::observe_shown(cx, |this: &mut Self, cx| {
            let scope = this.scope.clone();
            this.jira.sync(&scope, cx);
            cx.notify();
        });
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
            missions: Vec::new(),
            busy: false,
            next: VecDeque::new(),
            listed: false,
            seen: true,
            _workspace,
            _settings,
        };
        this.jira.sync(&this.scope.clone(), cx);
        this.follow(cx);
        this
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.head = head_branch(&self.scope, self.repo.as_deref(), cx);
            self.follow_missions(cx);
        }
        if let Some(source) = &mut self.source {
            source.hold(seen, cx);
        }
        for (_, mission) in &mut self.missions {
            mission.hold(seen, cx);
        }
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
        self.missions.clear();
    }

    /// The repository's own checkout where these branches are seen from a worktree.
    fn main<'a>(&'a self, w: View<'a>) -> Option<&'a str> {
        let repo = self.repo.as_deref()?;
        let mut members = w.sessions().iter().flat_map(|set| &set.members);
        let main = members
            .find(|m| m.path == repo)
            .map(|m| m.repo.as_str())
            .or_else(|| {
                w.repos_in(self.scope.id())
                    .iter()
                    .find(|r| r.path == repo)
                    .and_then(|r| r.worktree_of.as_deref())
            });
        Some(main.unwrap_or(repo))
    }

    fn follow_missions(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let w = Workspace::get(cx);
        let Some(main) = self.main(w) else {
            return;
        };
        let sets = w.sessions().iter().filter(|set| {
            let here = |m: &Member| {
                let shown = self.repo.as_ref() == Some(&m.path);
                m.repo == main && m.state.usable() && (shown || has_commits_ahead(cx, m))
            };
            set.visible() && set.members.iter().any(here)
        });
        let sets: Vec<_> = sets.cloned().collect();
        let mut old = std::mem::take(&mut self.missions);
        for set in sets {
            let rows = acceptance::preview(cx, self.scope.clone(), &set);
            let had = old.iter().position(|(_, had)| *had.resource() == rows);
            self.missions.push(match had {
                Some(at) => old.swap_remove(at),
                None => (set.id, Interest::shared_view(rows, cx)),
            });
        }
    }

    /// The mission whose branch `name` has work for its local target branch, and its row.
    pub(super) fn work<'a>(&self, name: &str, cx: &'a App) -> Option<(&'a str, &'a Row)> {
        let w = Workspace::get(cx);
        let main = self.main(w)?;
        let sets = w.sessions().iter();
        sets.filter(|set| self.missions.iter().any(|(id, _)| *id == set.id))
            .find_map(|set| {
                let mut rows = acceptance::loaded_preview(cx, set)?.iter();
                let row = rows.find(|r| {
                    r.repo == main && r.commit.as_ref().is_ok_and(|c| c.branch == name)
                })?;
                let there = matches!(row.merge, Ok(Merge::NoCommits | Merge::AlreadyMerged));
                let other = row.target.as_ref().is_ok_and(|target| target != name);
                (other && !there).then_some((set.id.as_str(), row))
            })
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        self.forget();
        if let Some(repo) = &self.repo {
            let source = repo::branches(cx, &self.scope, repo);
            self.source = Some(Interest::observe_view(source, true, Self::take, cx));
        }
        self.follow_missions(cx);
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
        let error = source.error.as_deref();
        let read = source.value.clone();
        self.error = error.map(detached_core::git::error_summary);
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
        let mut local: Vec<_> = b.local.into_iter().map(Branch::Local).collect();
        local.sort_by_key(|b| !b.current());
        self.branches = Some((local, remote));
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
