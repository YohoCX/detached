use std::collections::{HashMap, HashSet};

use detached_core::error::Error;
use detached_core::sessions::{Listing, MAIN, Workset};
use detached_core::settings;
use detached_core::types::{RepoInfo, RepoStatus};
use gpui::{App, Context, EntityId, Task};

use super::{Event, ProjectionChanged, Source, Sources, Workspace, windows};
use crate::calls::{Scope, ScopeId};
use crate::invalidate::RepoList;
use crate::repo::Repo;
use crate::ui_state;

type Sessions = Result<Listing, settings::FileProblem>;
/// A workspace of this computer by its id, with what was found in it.
pub(crate) type Found = (String, RepoList, Sessions);

/// What a rescan found.
pub(crate) struct Listed {
    /// Each window with the workspace it asked for and the one it gets.
    pub(crate) windows: Vec<(Asked, Option<String>)>,
    pub(crate) workspaces: Vec<Found>,
}

#[derive(Clone)]
pub(crate) struct Asked {
    window: EntityId,
    want: Option<String>,
    /// Whether the workspace goes on screen; a host's stays there while the one behind it is listed.
    shows: bool,
}

/// What each window wants to have open.
pub(crate) fn asked(cx: &App) -> Vec<Asked> {
    let asked = |w: gpui::Entity<Workspace>| {
        let window = w.read(cx);
        Asked {
            window: w.entity_id(),
            want: window.view(cx).wanted(),
            shows: window.shows_local(),
        }
    };
    Workspace::entities(cx).into_iter().map(asked).collect()
}

/// A workspace for each window, none in two: the one it wants when it exists, else a free one,
/// first of those that are on.
pub(crate) fn pick(all: &[settings::Workspace], asked: Vec<Asked>) -> Vec<(Asked, Option<String>)> {
    let is = |w: &&settings::Workspace, id: &Option<String>| Some(&w.id) == id.as_ref();
    let known = |want: &Option<String>| all.iter().any(|w| is(&w, want));
    let mut taken: HashSet<_> = (asked.iter())
        .filter(|a| a.shows && known(&a.want))
        .filter_map(|a| a.want.clone())
        .collect();
    let mut picked = Vec::new();
    for a in asked {
        let id = if known(&a.want) {
            a.want.clone()
        } else {
            let first = |only_free: bool| {
                let ok = |w: &settings::Workspace| !only_free || !taken.contains(&w.id);
                all.iter()
                    .filter(|w| ok(w))
                    .find(|w| w.active)
                    .or_else(|| all.iter().find(|w| ok(w)))
            };
            first(true)
                .or_else(|| (!a.shows).then(|| first(false)).flatten())
                .map(|w| w.id.clone())
        };
        if a.shows {
            taken.extend(id.clone());
        }
        picked.push((a, id));
    }
    picked
}

pub(crate) fn listed(found: Listed, cx: &mut App) {
    let sources = Workspace::sources(cx);
    let Listed {
        windows,
        workspaces,
    } = found;
    let ids: HashSet<String> = workspaces.iter().map(|(id, _, _)| id.clone()).collect();
    if ids.is_empty() {
        let none = ScopeId::local(String::new());
        list(&none, RepoList::new(vec![]), None, cx);
    }
    for (id, repos, sessions) in workspaces {
        let scope = ScopeId::local(id);
        if windows
            .iter()
            .any(|(_, w)| w.as_ref() == Some(&scope.workspace))
        {
            sources.update(cx, |s, cx| s.local(&scope).report_problems(&sessions, cx));
        }
        list(&scope, repos, sessions.ok(), cx);
    }
    let mut empty = false;
    for (asked, id) in windows {
        let homeless =
            asked.shows && id.is_none() && (!ids.is_empty() || std::mem::replace(&mut empty, true));
        let mut all = Workspace::entities(cx).into_iter();
        if let Some(w) = all.find(|w| w.entity_id() == asked.window) {
            w.update(cx, |w, cx| {
                if homeless && w.view(cx).wanted() == asked.want {
                    cx.emit(Event::Homeless);
                } else {
                    w.listed(asked.want, id, cx);
                }
            });
        }
    }
    let open: HashSet<_> = Workspace::all(cx).map(|w| w.local_id().clone()).collect();
    sources.update(cx, |s, cx| s.clear_removed(&ids, &open, cx));
}

/// Puts the repos and missions of a workspace of this computer in place.
pub(crate) fn list(scope: &ScopeId, repos: RepoList, sessions: Option<Listing>, cx: &mut App) {
    let moved = Workspace::sources(cx).update(cx, |s, cx| {
        let complete = sessions.as_ref().is_some_and(|s| s.problems.is_empty());
        let sessions = sessions.map(|s| s.sets);
        let moved = s.local(scope).apply_listing(repos, sessions, complete, cx);
        cx.emit(ProjectionChanged::Listing(scope.clone()));
        cx.notify();
        moved
    });
    windows::tell(scope, moved, cx);
    let scope = scope.clone();
    cx.defer(move |cx| Workspace::update_showing(&scope, cx, |w, cx| w.flush_reveal(cx)));
}

impl Workspace {
    pub(super) fn shows_local(&self) -> bool {
        self.to.is_some() || self.active.is_local()
    }

    /// Takes `id`, which was just listed.
    pub(crate) fn listed(
        &mut self,
        asked: Option<String>,
        id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if asked != self.view(cx).wanted() {
            return;
        }
        let select = self.shows_local();
        self.to = None;
        let id = ScopeId::local(id.unwrap_or_default());
        if self.local != id {
            crate::nav::migrate(&id, cx);
            crate::autofetch::cancel(&self.local, cx);
            self.local = id.clone();
            self.remember(cx);
        }
        if select {
            self.activate(id, cx);
        }
        if let Some((scope, session, doc, keep)) = self.reveal.take()
            && self.active == scope
        {
            let this = cx.entity();
            cx.defer(move |cx| {
                this.update(cx, |w, cx| {
                    if w.active == scope && w.to.is_none() {
                        w.show_in_scope(scope, session, doc, keep, cx);
                    }
                })
            });
        }
    }
}

/// What `Workspace` passes on, for callers that have a window's workspace at hand.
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
        self.project_listing(
            scope,
            crate::remote::Listing {
                repos,
                aliases,
                sessions,
                missing_excluded: HashSet::new(),
            },
            cx,
        );
    }

    pub(crate) fn project_listing(
        &mut self,
        scope: Scope,
        listing: crate::remote::Listing,
        cx: &mut Context<Self>,
    ) {
        let id = scope.id().clone();
        if id.is_local() {
            return;
        }
        let list = RepoList {
            repos: listing.repos,
            aliases: listing.aliases,
            missing_excluded: listing.missing_excluded,
        };
        let moved = self.sources.update(cx, |s, cx| {
            let source = s.ensure(scope.clone());
            source.scope = scope;
            let moved = source.apply_listing(list, Some(listing.sessions), true, cx);
            cx.notify();
            moved
        });
        self.tell(&id, moved, cx);
        if self.active == id {
            self.flush_reveal(cx);
        } else {
            cx.defer(move |cx| {
                Workspace::update_showing(&id, cx, |w, cx| w.flush_reveal(cx));
            });
        }
    }

    pub(crate) fn clear_projection(&mut self, id: &ScopeId, cx: &mut Context<Self>) {
        if self.sources.update(cx, |s, cx| s.clear_projection(id, cx)) {
            self.tell(id, Some(Event::SessionChanged), cx);
        }
        if self.active == *id {
            self.reveal = None;
        } else {
            let id = id.clone();
            cx.defer(move |cx| {
                Workspace::update_showing(&id, cx, |w, _| w.reveal = None);
            });
        }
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
        let key = self.view(cx).path_key_in(scope, repo).to_owned();
        crate::invalidate::bump_status(cx, scope, &key);
        self.sources
            .update(cx, |s, cx| s.apply_status(scope, repo, status, cx));
    }
}

impl Sources {
    pub(super) fn ensure(&mut self, scope: Scope) -> &mut Source {
        self.0
            .entry(scope.id().clone())
            .or_insert_with(|| Source::new(scope))
    }

    pub(super) fn local(&mut self, scope: &ScopeId) -> &mut Source {
        self.ensure(Scope::local(scope.workspace.clone()))
    }

    /// Whether another mission became the current one of `scope`.
    pub(super) fn select(&mut self, scope: &ScopeId, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(source) = self.0.get_mut(scope) else {
            return false;
        };
        if id != MAIN && !source.sessions.iter().any(|s| s.id == id && s.visible()) {
            return false;
        }
        let key = scope.ui_key("session.current", &[]);
        if ui_state::get::<String>(&key, cx).as_deref() != Some(id) {
            ui_state::set(&key, id, cx);
        }
        if source.session == id {
            return false;
        }
        source.session = id.into();
        source.restore_selection(cx);
        source.apply_repos(cx);
        if scope.is_local() {
            cx.emit(ProjectionChanged::Listing(scope.clone()));
        }
        for repo in &source.session_repos {
            let (path, scope) = (repo.path.clone(), scope.clone());
            cx.defer(move |cx| crate::invalidate::status_in(cx, &scope, &path).detach());
        }
        true
    }

    /// Puts a saved mission in its workspace; false when that is not listed.
    pub(super) fn save(&mut self, scope: &ScopeId, set: Workset, cx: &mut Context<Self>) -> bool {
        let Some(source) = self.0.get_mut(scope) else {
            return false;
        };
        if let Some(old) = source.sessions.iter_mut().find(|s| s.id == set.id) {
            *old = set;
        } else {
            source.sessions.push(set);
        }
        source.apply_repos(cx);
        cx.emit(ProjectionChanged::Listing(scope.clone()));
        cx.notify();
        true
    }

    /// Keeps a checkout available to a running local session across switches.
    pub(crate) fn hold_in(&mut self, scope: &ScopeId, repo: &str, cx: &mut Context<Self>) {
        let source = self.local(scope);
        *source.held.entry(repo.into()).or_default() += 1;
        let key = source.path_key(repo).to_string();
        if !source.entities.contains_key(&key) {
            source.ensure_repo(key, repo.into(), cx);
        }
    }

    pub(crate) fn release_in(&mut self, scope: &ScopeId, repo: &str) {
        if let Some(source) = self.0.get_mut(scope) {
            source.release(repo);
        }
    }

    fn clear_projection(&mut self, id: &ScopeId, cx: &mut Context<Self>) -> bool {
        let Some(source) = self.0.get_mut(id) else {
            return false;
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
        cx.notify();
        true
    }

    pub(crate) fn refresh(
        &mut self,
        scope: &ScopeId,
        repo: String,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let Some(source) = self.0.get(scope) else {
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
                this.update(cx, |s, cx| {
                    let Some(source) = s.0.get(&scope) else {
                        return false;
                    };
                    let key = source.path_key(&repo).to_string();
                    source.scope.stamp() == Some(stamp)
                        && crate::invalidate::accept_status(cx, &scope, &key, seq)
                        && s.apply_status(&scope, &repo, Some(status), cx)
                })
                .unwrap_or(false)
            },
        )
    }

    fn apply_status(
        &self,
        scope: &ScopeId,
        repo: &str,
        status: Option<Result<RepoStatus, String>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(source) = self.0.get(scope) else {
            return false;
        };
        let key = source.path_key(repo);
        let listed = source.repos.iter().chain(&source.session_repos);
        let mut paths: Vec<_> = std::iter::once(repo)
            .chain(listed.map(|r| r.path.as_str()))
            .filter(|p| source.path_key(p) == key)
            .collect();
        let mut seen = HashSet::new();
        paths.retain(|p| seen.insert(*p));
        let (at, shown) = (scope.clone(), paths.iter().map(|p| p.to_string()));
        let shown: Vec<_> = shown.map(Event::Status).collect();
        cx.defer(move |cx| {
            Workspace::update_showing(&at, cx, |_, cx| shown.into_iter().for_each(|e| cx.emit(e)));
        });
        let head = |s: Option<&RepoStatus>| {
            s.map(|s| (s.head.clone(), s.branch.clone(), s.upstream.clone()))
        };
        let new = head(status.as_ref().and_then(|status| status.as_ref().ok()));
        let (moved, changed) = source.repo(repo).map_or((false, true), |r| {
            r.update(cx, |r, cx| {
                let moved = r.status().is_some() && head(r.status()) != new;
                let changed = r.status != status;
                r.set_status(status);
                cx.notify();
                (moved, changed)
            })
        });
        if scope.is_local() && seen.insert(key) {
            paths.push(key);
        }
        for path in paths {
            let (scope, path) = (scope.clone(), path.to_owned());
            cx.defer(move |cx| {
                if changed {
                    crate::invalidate::status_changed(cx, &scope, &path);
                }
                if scope.is_local() {
                    crate::invalidate::status_loaded(cx, &scope, &path, moved);
                }
            });
        }
        if scope.is_local() {
            cx.emit(ProjectionChanged::Status(scope.clone()));
        }
        true
    }

    fn clear_removed(
        &mut self,
        ids: &HashSet<String>,
        open: &HashSet<ScopeId>,
        cx: &mut Context<Self>,
    ) {
        for (id, source) in &mut self.0 {
            if id.is_local()
                && (!id.workspace.is_empty() || !open.contains(id))
                && !ids.contains(&id.workspace)
                && (!source.repos.is_empty() || !source.sessions.is_empty())
            {
                source.apply_listing(RepoList::new(vec![]), Some(vec![]), true, cx);
                cx.emit(ProjectionChanged::Listing(id.clone()));
            }
        }
    }
}
