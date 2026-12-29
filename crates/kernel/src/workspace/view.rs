use std::collections::HashSet;

use detached_core::git::files::folder_name;
use detached_core::sessions::{MAIN, MAIN_NAME, Workset};
use detached_core::types::RepoInfo;
use gpui::{App, Entity};

use super::{Source, Sources, Workspace};
use crate::calls::{Scope, ScopeId};
use crate::doc::Doc;
use crate::repo::Repo;
use crate::settings::Settings;

/// What the workspace of one window shows, read together with what all windows share.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub(super) window: &'a Workspace,
    pub(super) sources: &'a Sources,
}

impl<'a> View<'a> {
    pub(super) fn source(self) -> &'a Source {
        &self.sources.0[&self.window.active]
    }

    /// The workspace on screen.
    pub fn scope_id(self) -> &'a ScopeId {
        &self.window.active
    }

    pub fn scope(self) -> &'a Scope {
        &self.source().scope
    }

    pub fn scope_in(self, id: &ScopeId) -> Option<&'a Scope> {
        self.sources.0.get(id).map(|source| &source.scope)
    }

    pub fn local_id(self) -> &'a ScopeId {
        &self.window.local
    }

    pub fn id(self) -> Option<&'a str> {
        (!self.window.active.workspace.is_empty()).then_some(self.window.active.workspace.as_str())
    }

    pub fn name(self, cx: &App) -> Option<&str> {
        Settings::in_scope(cx, &self.window.active)?
            .workspaces
            .iter()
            .find(|w| Some(w.id.as_str()) == self.id())
            .map(|w| w.name.as_str())
    }

    pub(crate) fn wanted(self) -> Option<String> {
        self.window.to.clone().or_else(|| {
            (!self.window.local.workspace.is_empty()).then(|| self.window.local.workspace.clone())
        })
    }

    pub fn switching(self) -> bool {
        self.window.to.is_some()
    }

    pub fn loaded(self) -> bool {
        self.source().loaded
    }

    pub fn loaded_in(self, scope: &ScopeId) -> bool {
        self.sources
            .0
            .get(scope)
            .is_some_and(|source| source.loaded)
    }

    /// Known workspaces on `scope`'s machine.
    pub fn scopes_on(self, scope: &ScopeId) -> impl Iterator<Item = &'a ScopeId> {
        self.sources
            .0
            .keys()
            .filter(move |id| id.machine == scope.machine)
    }

    pub fn repos(self) -> &'a [RepoInfo] {
        &self.source().repos
    }

    pub fn repo(self, path: &str) -> Option<&'a Entity<Repo>> {
        self.source().repo(path)
    }

    pub fn repo_in(self, id: &ScopeId, path: &str) -> Option<&'a Entity<Repo>> {
        self.sources.0.get(id)?.repo(path)
    }

    pub fn sessions(self) -> &'a [Workset] {
        &self.source().sessions
    }

    pub fn sessions_in(self, scope: &ScopeId) -> &'a [Workset] {
        self.sources
            .0
            .get(scope)
            .map_or(&[], |source| &source.sessions)
    }

    pub(crate) fn sessions_on(
        self,
        scope: &ScopeId,
    ) -> impl Iterator<Item = (&'a ScopeId, &'a Workset)> {
        self.sources
            .0
            .iter()
            .filter(move |(id, _)| id.machine == scope.machine)
            .flat_map(|(id, source)| source.sessions.iter().map(move |set| (id, set)))
    }

    pub fn session_id(self) -> &'a str {
        &self.source().session
    }

    pub fn session_id_in(self, scope: &ScopeId) -> &'a str {
        self.sources
            .0
            .get(scope)
            .map_or(MAIN, |source| &source.session)
    }

    pub fn session_tab_only(self) -> bool {
        self.sessions()
            .iter()
            .any(|s| s.id == self.session_id() && s.tab_only())
    }

    pub fn session_name(self) -> &'a str {
        self.sessions()
            .iter()
            .find(|s| s.id == self.session_id())
            .map_or(MAIN_NAME, |s| &s.name)
    }

    pub fn session_repos(self) -> &'a [RepoInfo] {
        &self.source().session_repos
    }

    /// Its repositories, one that is listed under two paths only once.
    pub fn session_checkouts(self) -> impl Iterator<Item = &'a RepoInfo> {
        let mut seen = HashSet::new();
        self.session_repos()
            .iter()
            .filter(move |r| seen.insert(self.path_key(&r.path)))
    }

    /// The mission's repositories, or the workspace's while the mission has none.
    pub fn repos_at_hand(self) -> &'a [RepoInfo] {
        match self.session_repos() {
            [] => self.repos(),
            repos => repos,
        }
    }

    pub fn session_current(self) -> Option<&'a str> {
        self.current()
            .filter(|p| self.session_repos().iter().any(|r| r.path == *p))
            .or_else(|| self.session_repos().first().map(|r| r.path.as_str()))
    }

    pub(crate) fn listed_repos_in(self, scope: &ScopeId) -> impl Iterator<Item = &'a RepoInfo> {
        self.sources
            .0
            .get(scope)
            .into_iter()
            .flat_map(Source::listed_repos)
    }

    pub(crate) fn current_in(self, scope: &ScopeId) -> Option<&'a str> {
        self.sources.0.get(scope)?.current.as_deref()
    }

    pub fn repos_in(self, scope: &ScopeId) -> &'a [RepoInfo] {
        self.sources
            .0
            .get(scope)
            .map_or(&[], |source| &source.repos)
    }

    pub fn excluded_missing(self, path: &str) -> bool {
        self.excluded_missing_in(self.scope_id(), path)
    }

    pub fn excluded_missing_in(self, scope: &ScopeId, path: &str) -> bool {
        self.sources
            .0
            .get(scope)
            .is_some_and(|source| source.missing_excluded.contains(path))
    }

    pub(crate) fn session_repos_in(self, scope: &ScopeId) -> &'a [RepoInfo] {
        let source = self.sources.0.get(scope);
        source.map_or(&[], |source| &source.session_repos)
    }

    pub fn path_key<'p>(self, path: &'p str) -> &'p str
    where
        'a: 'p,
    {
        self.source().path_key(path)
    }

    pub fn path_key_in<'p>(self, scope: &ScopeId, path: &'p str) -> &'p str
    where
        'a: 'p,
    {
        self.sources.0.get(scope).map_or(path, |s| s.path_key(path))
    }

    pub(crate) fn main_repo_in<'p>(self, scope: &ScopeId, path: &'p str) -> &'p str
    where
        'a: 'p,
    {
        let key = self.path_key_in(scope, path);
        let main = self
            .repos_in(scope)
            .iter()
            .find(|r| self.path_key_in(scope, &r.path) == key)
            .and_then(|r| r.worktree_of.as_deref())
            .or_else(|| {
                self.sessions_in(scope)
                    .iter()
                    .flat_map(|s| &s.members)
                    .find(|m| self.path_key_in(scope, &m.path) == key)
                    .map(|m| m.repo.as_str())
            });
        self.path_key_in(scope, main.unwrap_or(key))
    }

    pub(crate) fn local_key<'p>(self, path: &'p str) -> &'p str
    where
        'a: 'p,
    {
        self.sources
            .0
            .iter()
            .find_map(|(id, s)| id.is_local().then(|| s.aliases.get(path)).flatten())
            .map_or(path, String::as_str)
    }

    pub(crate) fn local_has(self, workspace: &str, repo: &str) -> bool {
        self.sources
            .0
            .get(&ScopeId::local(workspace.into()))
            .is_some_and(|s| s.has_repo(repo))
    }

    pub(crate) fn local_workspace_of(self, repo: &str) -> Option<&'a str> {
        self.sources
            .0
            .iter()
            .find(|(id, source)| id.is_local() && source.has_repo(repo))
            .map(|(id, _)| id.workspace.as_str())
    }

    pub fn name_of<'p>(self, repo: &'p str) -> &'p str
    where
        'a: 'p,
    {
        self.name_of_in(self.scope().id(), repo)
    }

    /// As `billing/api`: no two repositories of a workspace share it. One that is not listed has the
    /// name of its folder.
    pub fn name_of_in<'p>(self, scope: &ScopeId, repo: &'p str) -> &'p str
    where
        'a: 'p,
    {
        self.sources
            .0
            .get(scope)
            .into_iter()
            .flat_map(|s| s.session_repos.iter().chain(&s.repos))
            .find(|r| r.path == repo)
            .map_or_else(|| folder_name(repo), |r| &r.name)
    }

    pub fn is_read_only(self, repo: &str) -> bool {
        self.is_read_only_in(self.scope().id(), repo)
    }

    pub fn is_read_only_in(self, scope: &ScopeId, repo: &str) -> bool {
        let Some(source) = self.sources.0.get(scope) else {
            return false;
        };
        let key = source.path_key(repo);
        source
            .repos
            .iter()
            .chain(&source.session_repos)
            .any(|r| r.read_only && source.path_key(&r.path) == key)
    }

    pub fn current(self) -> Option<&'a str> {
        self.source().current.as_deref()
    }

    pub fn shown(self) -> Option<&'a Doc> {
        self.source().shown.as_ref()
    }

    pub(crate) fn projection(
        self,
        id: &ScopeId,
        cx: &App,
    ) -> Option<(crate::remote::Listing, crate::remote::Statuses)> {
        let source = self.sources.0.get(id).filter(|source| source.loaded)?;
        Some((
            crate::remote::Listing {
                repos: source.repos.clone(),
                aliases: source.aliases.clone(),
                sessions: source.sessions.clone(),
                missing_excluded: source.missing_excluded.clone(),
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
}
