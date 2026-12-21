use std::collections::{HashMap, HashSet};

use detached_core::error::Error;
use detached_core::sessions::{Listing, Workset};
use detached_core::settings;
use detached_core::types::{RepoInfo, RepoStatus};
use gpui::{App, Context, Task};

use super::{CURRENT, Event, ProjectionChanged, Source, Workspace};
use crate::calls::{Scope, ScopeId};
use crate::invalidate::RepoList;
use crate::repo::Repo;
use crate::ui_state;

impl Workspace {
    /// Installs a host's listing and route. Paths and aliases come from the host.
    pub fn project(
        &mut self,
        scope: Scope,
        repos: Vec<RepoInfo>,
        aliases: HashMap<String, String>,
        sessions: Vec<Workset>,
        cx: &mut Context<Self>,
    ) {
        let id = scope.id().clone();
        if id.is_local() {
            return;
        }
        let source = self
            .sources
            .entry(id.clone())
            .or_insert_with(|| Source::new(scope.clone()));
        source.scope = scope;
        let session = source.session.clone();
        source.apply_listing(RepoList { repos, aliases }, Some(sessions), true, cx);
        if self.active == id {
            if source.session != session {
                cx.emit(Event::SessionChanged);
            }
            cx.notify();
        }
    }

    pub(crate) fn clear_projection(&mut self, id: &ScopeId, cx: &mut Context<Self>) {
        let Some(source) = self.sources.get_mut(id) else {
            return;
        };
        for (repo, _) in source.entities.values() {
            repo.update(cx, |repo, cx| {
                *repo = Repo::new(id.clone(), repo.path.clone());
                cx.notify();
            });
        }
        let mut empty = Source::new(source.scope.clone());
        empty.held = std::mem::take(&mut source.held);
        *source = empty;
        if self.active == *id {
            cx.emit(Event::SessionChanged);
            cx.notify();
        }
    }

    pub(crate) fn projection(
        &self,
        id: &ScopeId,
        cx: &App,
    ) -> Option<(crate::remote::Listing, crate::remote::Statuses)> {
        let source = self.sources.get(id).filter(|source| source.loaded)?;
        Some((
            crate::remote::Listing {
                repos: source.repos.clone(),
                aliases: source.aliases.clone(),
                sessions: source.sessions.clone(),
            },
            source
                .entities
                .values()
                .filter_map(|(repo, _)| {
                    let repo = repo.read(cx);
                    Some((repo.path.clone(), repo.status.clone()?))
                })
                .collect(),
        ))
    }

    pub(crate) fn refresh(
        &mut self,
        scope: &ScopeId,
        repo: String,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let Some(source) = self.sources.get(scope) else {
            return Task::ready(false);
        };
        let Some(stamp) = source.scope.stamp() else {
            return Task::ready(false);
        };
        let seq = crate::invalidate::bump_status(cx, scope, source.path_key(&repo));
        let status = source.scope.status(cx, repo.clone());
        let scope = scope.clone();
        crate::spawn_entity_or(
            cx,
            || false,
            async move |this, cx| {
                let status = match status.await {
                    Ok(status) => Ok(status),
                    Err(Error::Cancelled) => return false,
                    Err(_) if stamp.is_some() => return false,
                    Err(error) => Err(error.to_string()),
                };
                this.update(cx, |w, cx| {
                    let key = w.path_key_in(&scope, &repo).to_string();
                    w.scope_in(&scope).and_then(Scope::stamp) == Some(stamp)
                        && crate::invalidate::accept_status(cx, &scope, &key, seq)
                        && w.apply_status(&scope, &repo, Some(status), cx)
                })
                .unwrap_or(false)
            },
        )
    }

    pub fn project_status(
        &mut self,
        scope: &ScopeId,
        repo: &str,
        status: Result<RepoStatus, String>,
        cx: &mut Context<Self>,
    ) {
        self.project_status_value(scope, repo, Some(status), cx);
    }

    pub(crate) fn project_status_value(
        &mut self,
        scope: &ScopeId,
        repo: &str,
        status: Option<Result<RepoStatus, String>>,
        cx: &mut Context<Self>,
    ) {
        crate::invalidate::bump_status(cx, scope, self.path_key_in(scope, repo));
        self.apply_status(scope, repo, status, cx);
    }

    fn apply_status(
        &self,
        scope: &ScopeId,
        repo: &str,
        status: Option<Result<RepoStatus, String>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(source) = self.sources.get(scope) else {
            return false;
        };
        let key = source.path_key(repo);
        let head = |s: Option<&RepoStatus>| {
            s.map(|s| (s.head.clone(), s.branch.clone(), s.upstream.clone()))
        };
        let new = head(status.as_ref().and_then(|status| status.as_ref().ok()));
        let moved = source.repo(repo).is_some_and(|r| {
            r.update(cx, |r, cx| {
                let moved = r.status().is_some() && head(r.status()) != new;
                r.status = status;
                cx.notify();
                moved
            })
        });
        let mut seen = HashSet::new();
        let paths = source
            .repos
            .iter()
            .chain(&source.session_repos)
            .map(|r| r.path.as_str());
        for path in std::iter::once(repo)
            .chain(paths)
            .filter(|p| source.path_key(p) == key && seen.insert(*p))
        {
            if scope.is_local() {
                let (scope, path) = (scope.clone(), path.to_owned());
                cx.defer(move |cx| crate::invalidate::status_loaded(cx, &scope, &path, moved));
            }
            if self.active == *scope {
                cx.emit(Event::Status(path.into()));
            }
        }
        if scope.is_local() {
            if !seen.contains(key) {
                let (scope, key) = (scope.clone(), key.to_owned());
                cx.defer(move |cx| crate::invalidate::status_loaded(cx, &scope, &key, moved));
            }
            cx.emit(ProjectionChanged::Status(scope.clone()));
        }
        true
    }

    pub(crate) fn listed(
        &mut self,
        asked: Option<String>,
        id: Option<String>,
        list: RepoList,
        sessions: Option<Result<Listing, settings::FileProblem>>,
        cx: &mut Context<Self>,
    ) {
        if asked != self.wanted() {
            return;
        }
        let select = self.to.take().is_some() || self.active.is_local();
        let scope = Scope::local(id.unwrap_or_default());
        let id = scope.id().clone();
        let first = !self.sources[&self.local].loaded;
        if first && !id.workspace.is_empty() {
            crate::nav::migrate(&id, cx);
        }
        if self.local != id {
            if !id.workspace.is_empty() {
                ui_state::set(CURRENT, &id.workspace, cx);
            }
            crate::autofetch::cancel(cx);
            self.local = id.clone();
        }
        let source = self
            .sources
            .entry(id.clone())
            .or_insert_with(|| Source::new(scope));
        source.report_problems(sessions.as_ref(), cx);
        self.listed_backing(id.clone(), list, sessions.and_then(Result::ok), cx);
        if select && self.active != id {
            self.activate(id, cx);
        }
        if let Some((scope, session, doc, keep)) = self.reveal.take()
            && self.active == scope
        {
            cx.defer(move |cx| {
                Self::global(cx).update(cx, |w, cx| {
                    if w.active == scope && !w.switching() {
                        w.show_in_scope(scope, session, doc, keep, cx);
                    }
                })
            });
        }
    }

    pub(crate) fn listed_backing(
        &mut self,
        id: ScopeId,
        list: RepoList,
        sessions: Option<Listing>,
        cx: &mut Context<Self>,
    ) {
        let source = self
            .sources
            .entry(id.clone())
            .or_insert_with(|| Source::new(Scope::local(id.workspace.clone())));
        let session = source.session.clone();
        let complete = sessions.as_ref().is_some_and(|s| s.problems.is_empty());
        source.apply_listing(list, sessions.map(|s| s.sets), complete, cx);
        cx.emit(ProjectionChanged::Listing(id.clone()));
        if self.active == id {
            if session != source.session {
                cx.emit(Event::SessionChanged);
            }
            cx.notify();
        }
    }

    pub(crate) fn clear_removed(&mut self, ids: &HashSet<String>, cx: &mut Context<Self>) {
        for (id, source) in &mut self.sources {
            if id.is_local()
                && (!id.workspace.is_empty() || self.local != *id)
                && !ids.contains(&id.workspace)
                && (!source.repos.is_empty() || !source.sessions.is_empty())
            {
                source.apply_listing(RepoList::new(vec![]), Some(vec![]), true, cx);
                cx.emit(ProjectionChanged::Listing(id.clone()));
            }
        }
    }
}
