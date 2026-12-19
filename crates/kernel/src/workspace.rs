//! The window's workspace facade and its local and host sources.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use detached_core::sessions::{Listing, MAIN, Workset};
use detached_core::settings;
use detached_core::types::{RepoInfo, RepoStatus};
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Subscription, Task};

use crate::activity::Activity;
use crate::calls::{Scope, ScopeId};
use crate::doc::Doc;
use crate::invalidate::RepoList;
use crate::repo::Repo;
use crate::settings::Settings;
use crate::ui_state;

const CURRENT: &str = "workspace.current";

pub enum Event {
    /// `show` ran, even with the same doc: its tab comes forward and focuses it.
    Shown {
        scope: ScopeId,
        session: String,
        doc: Box<Doc>,
        keep: bool,
    },
    /// A repo's status was refreshed, changed or not; views showing its files reload.
    Status(String),
    /// A listed repo's entity changed. Views that follow a repo by path take this.
    Changed(String),
    /// Another workspace is current, its repos listed and its current repo back.
    Switched,
    SessionChanged,
}

pub(crate) enum ProjectionChanged {
    Listing(ScopeId),
    Status(ScopeId),
}

type Held = (Entity<Repo>, Subscription);

pub struct Workspace {
    active: ScopeId,
    local: ScopeId,
    to: Option<String>,
    reveal: Option<(ScopeId, String, Doc, bool)>,
    sources: HashMap<ScopeId, Source>,
}

struct Source {
    scope: Scope,
    repos: Vec<RepoInfo>,
    entities: HashMap<String, Held>,
    aliases: HashMap<String, String>,
    sessions: Vec<Workset>,
    pending_session: Option<String>,
    session_problems: HashSet<PathBuf>,
    session: String,
    session_repos: Vec<RepoInfo>,
    current: Option<String>,
    shown: Option<Doc>,
    held: HashMap<String, usize>,
    loaded: bool,
}

struct GlobalWorkspace(Entity<Workspace>);

impl Global for GlobalWorkspace {}

impl EventEmitter<Event> for Workspace {}
impl EventEmitter<ProjectionChanged> for Workspace {}

/// Makes the workspace global and lists the repos of the one current at the last quit.
pub(crate) fn init(cx: &mut App) {
    let to = ui_state::get(CURRENT, cx);
    let local = Scope::local(String::new());
    let id = local.id().clone();
    let workspace = cx.new(|_| Workspace {
        active: id.clone(),
        local: id.clone(),
        to,
        reveal: None,
        sources: [(id, Source::new(local))].into(),
    });
    cx.set_global(GlobalWorkspace(workspace));
    crate::invalidate::rescan(cx);
}

/// `want` when it is a workspace, else the first one on, else the first.
pub(crate) fn pick(all: &[settings::Workspace], want: Option<&str>) -> Option<String> {
    let found = all.iter().find(|w| Some(w.id.as_str()) == want);
    let found = found
        .or_else(|| all.iter().find(|w| w.active))
        .or(all.first());
    found.map(|w| w.id.clone())
}

impl Workspace {
    pub fn global(cx: &App) -> Entity<Workspace> {
        cx.global::<GlobalWorkspace>().0.clone()
    }

    pub(crate) fn try_get(cx: &App) -> Option<&Workspace> {
        cx.try_global::<GlobalWorkspace>().map(|g| g.0.read(cx))
    }

    /// Calls `f` when the workspace changes or emits: its list, current repo or shown doc, or a
    /// listed repo's state.
    pub fn observe<V: 'static>(
        cx: &mut Context<V>,
        f: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) -> Subscription {
        let w = Workspace::global(cx);
        let f = Rc::new(f);
        let g = f.clone();
        Subscription::join(
            cx.observe(&w, move |v, _, cx| f(v, cx)),
            cx.subscribe(&w, move |v, _, _: &Event, cx| g(v, cx)),
        )
    }

    pub fn get(cx: &App) -> &Workspace {
        cx.global::<GlobalWorkspace>().0.read(cx)
    }

    fn source(&self) -> &Source {
        &self.sources[&self.active]
    }

    pub fn scope(&self) -> &Scope {
        &self.source().scope
    }

    pub fn scope_in(&self, id: &ScopeId) -> Option<&Scope> {
        self.sources.get(id).map(|source| &source.scope)
    }

    pub fn local_id(&self) -> &ScopeId {
        &self.local
    }

    pub fn id(&self) -> Option<&str> {
        (!self.active.workspace.is_empty()).then_some(self.active.workspace.as_str())
    }

    pub fn name<'a>(&self, cx: &'a App) -> Option<&'a str> {
        Settings::in_scope(cx, &self.active)?
            .workspaces
            .iter()
            .find(|w| Some(w.id.as_str()) == self.id())
            .map(|w| w.name.as_str())
    }

    pub(crate) fn wanted(&self) -> Option<String> {
        self.to
            .clone()
            .or_else(|| (!self.local.workspace.is_empty()).then(|| self.local.workspace.clone()))
    }

    pub fn switching(&self) -> bool {
        self.to.is_some()
    }

    pub fn switch(&mut self, id: String, cx: &mut Context<Self>) {
        if id == self.local.workspace && self.sources[&self.local].loaded {
            if self.to.take().is_some() {
                self.reveal = None;
                crate::invalidate::relist(cx);
            }
            self.activate(self.local.clone(), cx);
        } else if self.wanted().as_ref() != Some(&id) {
            self.reveal = None;
            crate::autofetch::cancel(cx);
            self.to = Some(id);
            crate::invalidate::relist(cx);
        }
    }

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

    /// Selects a local workspace or an installed host projection.
    pub fn switch_scope(&mut self, id: &ScopeId, cx: &mut Context<Self>) {
        if id.is_local() {
            self.switch(id.workspace.clone(), cx);
        } else if self.sources.contains_key(id) {
            self.to = None;
            self.reveal = None;
            self.activate(id.clone(), cx);
        }
    }

    /// Selects a local workspace or a remote scope, installing an empty source when not yet projected.
    pub fn open_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        let id = scope.id().clone();
        if id.is_local() {
            return self.switch(id.workspace, cx);
        }
        self.sources
            .entry(id.clone())
            .or_insert_with(|| Source::new(scope));
        self.to = None;
        self.reveal = None;
        self.activate(id, cx);
    }

    /// Removes a remote scope, returning to the local workspace when it was active.
    pub fn remove_scope(&mut self, id: &ScopeId, cx: &mut Context<Self>) {
        if id.is_local() {
            return;
        }
        if self.active == *id {
            let local = self.local.clone();
            self.activate(local, cx);
        }
        if self.sources.remove(id).is_some() {
            crate::waiting::clear_scope(id, cx);
            cx.notify();
        }
    }

    #[cfg(test)]
    fn set_repos(&mut self, repos: Vec<RepoInfo>, cx: &mut Context<Self>) {
        let source = self.sources.get_mut(&self.active).unwrap();
        source.repos = repos;
        source.apply_repos(cx);
        cx.notify();
    }

    fn activate(&mut self, id: ScopeId, cx: &mut Context<Self>) {
        if self.active != id {
            self.active = id;
            cx.emit(Event::Switched);
            cx.notify();
        }
    }

    pub fn loaded(&self) -> bool {
        self.source().loaded
    }

    pub fn loaded_in(&self, scope: &ScopeId) -> bool {
        self.sources.get(scope).is_some_and(|source| source.loaded)
    }

    pub fn repos(&self) -> &[RepoInfo] {
        &self.source().repos
    }

    pub fn repo(&self, path: &str) -> Option<&Entity<Repo>> {
        self.source().repo(path)
    }

    pub fn repo_in(&self, id: &ScopeId, path: &str) -> Option<&Entity<Repo>> {
        self.sources.get(id)?.repo(path)
    }

    pub fn sessions(&self) -> &[Workset] {
        &self.source().sessions
    }

    pub fn sessions_in(&self, scope: &ScopeId) -> &[Workset] {
        self.sources
            .get(scope)
            .map_or(&[], |source| &source.sessions)
    }

    pub(crate) fn local_sessions(&self) -> impl Iterator<Item = (&ScopeId, &Workset)> {
        self.sources
            .iter()
            .filter(|(id, _)| id.is_local())
            .flat_map(|(id, source)| source.sessions.iter().map(move |set| (id, set)))
    }

    pub fn session_id(&self) -> &str {
        &self.source().session
    }

    pub fn session_id_in(&self, scope: &ScopeId) -> &str {
        self.sources
            .get(scope)
            .map_or(MAIN, |source| &source.session)
    }

    pub fn session_tab_only(&self) -> bool {
        self.sessions()
            .iter()
            .any(|s| s.id == self.session_id() && s.tab_only())
    }

    pub fn session_name(&self) -> &str {
        self.sessions()
            .iter()
            .find(|s| s.id == self.session_id())
            .map_or("Main checkouts", |s| &s.name)
    }

    pub fn session_repos(&self) -> &[RepoInfo] {
        &self.source().session_repos
    }

    pub fn session_current(&self) -> Option<&str> {
        self.current()
            .filter(|p| self.session_repos().iter().any(|r| r.path == *p))
            .or_else(|| self.session_repos().first().map(|r| r.path.as_str()))
    }

    pub fn switch_session(&mut self, id: &str, cx: &mut Context<Self>) {
        self.sources.get_mut(&self.active).unwrap().pending_session = None;
        self.switch_session_in(&self.active.clone(), id, cx);
    }

    pub fn select_saved_session(&mut self, scope: &ScopeId, id: &str, cx: &mut Context<Self>) {
        if self.active == *scope {
            let source = self.sources.get_mut(scope).expect("active workspace");
            if id == MAIN || source.sessions.iter().any(|s| s.id == id && s.visible()) {
                self.switch_session(id, cx);
            } else {
                source.pending_session = Some(id.to_owned());
            }
        } else if scope.is_local() {
            let source = self
                .sources
                .entry(scope.clone())
                .or_insert_with(|| Source::new(Scope::local(scope.workspace.clone())));
            source.pending_session = Some(id.to_owned());
        }
    }

    fn switch_session_in(&mut self, scope: &ScopeId, id: &str, cx: &mut Context<Self>) {
        let Some(source) = self.sources.get_mut(scope) else {
            return;
        };
        if id != MAIN && !source.sessions.iter().any(|s| s.id == id && s.visible()) {
            return;
        }
        let key = scope.ui_key("session.current", &[]);
        if ui_state::get::<String>(&key, cx).as_deref() != Some(id) {
            ui_state::set(&key, id, cx);
        }
        if source.session == id {
            return;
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
        if self.active == *scope {
            cx.emit(Event::SessionChanged);
            cx.notify();
        }
    }

    pub fn session_adopted(&mut self, ws: &str, session: Workset, cx: &mut Context<Self>) {
        self.session_saved(ws, session, true, cx);
    }

    pub fn session_saved(
        &mut self,
        ws: &str,
        session: Workset,
        select: bool,
        cx: &mut Context<Self>,
    ) {
        let scope = ScopeId::local(ws.into());
        let Some(source) = self.sources.get_mut(&scope) else {
            return;
        };
        let id = session.id.clone();
        let visible = session.visible();
        if let Some(old) = source.sessions.iter_mut().find(|s| s.id == id) {
            *old = session;
        } else {
            source.sessions.push(session);
        }
        source.apply_repos(cx);
        cx.emit(ProjectionChanged::Listing(scope.clone()));
        if select && visible {
            self.switch_session_in(&scope, &id, cx);
        } else if source.session == id && !visible {
            self.switch_session_in(&scope, MAIN, cx);
        }
        if self.active == scope {
            cx.notify();
        }
        if crate::invalidate::rescanning(cx) {
            crate::invalidate::relist(cx);
        }
    }

    pub(crate) fn listed_repos_in(&self, scope: &ScopeId) -> impl Iterator<Item = &RepoInfo> {
        self.sources
            .get(scope)
            .into_iter()
            .flat_map(Source::listed_repos)
    }

    pub(crate) fn current_in(&self, scope: &ScopeId) -> Option<&str> {
        self.sources.get(scope)?.current.as_deref()
    }

    pub fn repos_in(&self, scope: &ScopeId) -> &[RepoInfo] {
        self.sources.get(scope).map_or(&[], |source| &source.repos)
    }

    pub(crate) fn local_repos(&self) -> &[RepoInfo] {
        self.repos_in(&self.local)
    }

    pub(crate) fn local_session_repos(&self) -> &[RepoInfo] {
        &self.sources[&self.local].session_repos
    }

    pub fn path_key<'a>(&'a self, path: &'a str) -> &'a str {
        self.source().path_key(path)
    }

    pub(crate) fn path_key_in<'a>(&'a self, scope: &ScopeId, path: &'a str) -> &'a str {
        self.sources.get(scope).map_or(path, |s| s.path_key(path))
    }

    pub(crate) fn local_has(&self, workspace: &str, repo: &str) -> bool {
        self.sources
            .get(&ScopeId::local(workspace.into()))
            .is_some_and(|s| s.has_repo(repo))
    }

    pub(crate) fn local_workspace_of(&self, repo: &str) -> Option<&str> {
        self.sources
            .iter()
            .find(|(id, source)| id.is_local() && source.has_repo(repo))
            .map(|(id, _)| id.workspace.as_str())
    }

    /// Keeps a checkout available to a running local session across switches.
    pub(crate) fn hold_in(&mut self, scope: &ScopeId, repo: &str, cx: &mut Context<Self>) {
        let source = self
            .sources
            .entry(scope.clone())
            .or_insert_with(|| Source::new(Scope::local(scope.workspace.clone())));
        *source.held.entry(repo.into()).or_default() += 1;
        let key = source.path_key(repo).to_string();
        if !source.entities.contains_key(&key) {
            source.ensure_repo(key, repo.into(), cx);
        }
    }

    pub(crate) fn release_in(&mut self, scope: &ScopeId, repo: &str) {
        if let Some(source) = self.sources.get_mut(scope) {
            source.release(repo);
        }
    }

    pub fn name_of<'a>(&'a self, repo: &'a str) -> &'a str {
        self.name_of_in(self.scope().id(), repo)
    }

    pub fn name_of_in<'a>(&'a self, scope: &ScopeId, repo: &'a str) -> &'a str {
        self.sources
            .get(scope)
            .into_iter()
            .flat_map(|s| s.session_repos.iter().chain(&s.repos))
            .find(|r| r.path == repo)
            .map_or(repo, |r| &r.name)
    }

    pub fn is_read_only(&self, repo: &str) -> bool {
        self.is_read_only_in(self.scope().id(), repo)
    }

    pub fn is_read_only_in(&self, scope: &ScopeId, repo: &str) -> bool {
        let Some(source) = self.sources.get(scope) else {
            return false;
        };
        let key = source.path_key(repo);
        source
            .repos
            .iter()
            .chain(&source.session_repos)
            .any(|r| r.read_only && source.path_key(&r.path) == key)
    }

    pub fn current(&self) -> Option<&str> {
        self.source().current.as_deref()
    }

    pub fn set_current(&mut self, repo: Option<String>, cx: &mut Context<Self>) {
        let source = self
            .sources
            .get_mut(&self.active)
            .expect("active workspace");
        if source.session != MAIN
            && !repo
                .as_ref()
                .is_some_and(|p| source.session_repos.iter().any(|r| &r.path == p))
        {
            return;
        }
        if let Some(repo) = &repo {
            ui_state::set(&source.repo_key(), repo, cx);
        }
        source.current = repo;
        cx.notify();
    }

    pub fn shown(&self) -> Option<&Doc> {
        self.source().shown.as_ref()
    }

    /// Brings a document forward in its original workspace and live session.
    pub fn show_in_session(
        &mut self,
        workspace: String,
        session: String,
        doc: Doc,
        cx: &mut Context<Self>,
    ) {
        self.show_in_session_tab(workspace, session, doc, false, cx);
    }

    /// As `show_in_session`; `keep` opens a tab of its own, not the preview tab.
    pub fn show_in_session_tab(
        &mut self,
        workspace: String,
        session: String,
        doc: Doc,
        keep: bool,
        cx: &mut Context<Self>,
    ) {
        self.show_in_scope(ScopeId::local(workspace), session, doc, keep, cx);
    }

    pub fn show_in_scope(
        &mut self,
        scope: ScopeId,
        session: String,
        doc: Doc,
        keep: bool,
        cx: &mut Context<Self>,
    ) {
        self.switch_scope(&scope, cx);
        if self.active != scope {
            if scope.is_local() && self.wanted().as_ref() == Some(&scope.workspace) {
                self.reveal = Some((scope, session, doc, keep));
            }
            return;
        }
        if self.session_id() == session {
            self.show_tab(doc, keep, cx);
            return;
        }
        self.switch_session(&session, cx);
        cx.defer(move |cx| {
            Self::global(cx).update(cx, |w, cx| {
                if w.active == scope && !w.switching() && w.session_id() == session {
                    w.show_tab(doc, keep, cx);
                }
            })
        });
    }

    pub fn show(&mut self, doc: Doc, cx: &mut Context<Self>) {
        self.show_tab(doc, false, cx);
    }

    pub fn show_tab(&mut self, doc: Doc, keep: bool, cx: &mut Context<Self>) {
        self.set_shown(Some(doc.clone()), cx);
        cx.emit(Event::Shown {
            scope: self.active.clone(),
            session: self.session_id().into(),
            doc: Box::new(doc),
            keep,
        });
        cx.notify();
    }

    pub fn set_shown(&mut self, doc: Option<Doc>, cx: &mut Context<Self>) {
        let source = self
            .sources
            .get_mut(&self.active)
            .expect("active workspace");
        if source.shown != doc {
            ui_state::set(&source.doc_key(), &doc, cx);
            source.shown = doc;
            cx.notify();
        }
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

impl Source {
    fn new(scope: Scope) -> Self {
        Self {
            scope,
            repos: vec![],
            entities: HashMap::new(),
            aliases: HashMap::new(),
            sessions: vec![],
            pending_session: None,
            session_problems: HashSet::new(),
            session: MAIN.into(),
            session_repos: vec![],
            current: None,
            shown: None,
            held: HashMap::new(),
            loaded: false,
        }
    }

    fn repo(&self, path: &str) -> Option<&Entity<Repo>> {
        self.entities.get(self.path_key(path)).map(|e| &e.0)
    }

    fn path_key<'a>(&'a self, path: &'a str) -> &'a str {
        self.aliases.get(path).map_or(path, String::as_str)
    }

    fn has_repo(&self, repo: &str) -> bool {
        let key = self.path_key(repo);
        self.repos.iter().any(|r| self.path_key(&r.path) == key)
            || self
                .sessions
                .iter()
                .any(|s| s.members.iter().any(|m| self.path_key(&m.path) == key))
    }

    fn listed_repos(&self) -> impl Iterator<Item = &RepoInfo> {
        let mut seen = HashSet::new();
        self.repos
            .iter()
            .chain(&self.session_repos)
            .find(|r| Some(&r.path) == self.current.as_ref())
            .into_iter()
            .chain(&self.session_repos)
            .chain(&self.repos)
            .filter(move |r| seen.insert(self.path_key(&r.path)))
    }

    fn repo_key(&self) -> String {
        let id = self.scope.id();
        if self.session == MAIN {
            id.ui_key("workspace.repo", &[])
        } else {
            id.ui_key("session.repo", &[&self.session])
        }
    }

    fn doc_key(&self) -> String {
        self.scope.id().ui_key("session.doc", &[&self.session])
    }

    fn restore_selection(&mut self, cx: &App) {
        self.current = ui_state::get(&self.repo_key(), cx);
        self.shown = ui_state::get(&self.doc_key(), cx);
    }

    fn report_problems(
        &mut self,
        sessions: Option<&Result<Listing, settings::FileProblem>>,
        cx: &mut App,
    ) {
        if let Some(problems) = sessions.map(|result| match result {
            Ok(listing) => listing.problems.as_slice(),
            Err(problem) => std::slice::from_ref(problem),
        }) {
            let seen = std::mem::replace(
                &mut self.session_problems,
                problems.iter().map(|p| p.file.clone()).collect(),
            );
            for problem in problems.iter().filter(|p| !seen.contains(&p.file)) {
                Activity::config_problem(problem, cx);
            }
        }
    }

    fn apply_listing(
        &mut self,
        list: RepoList,
        sessions: Option<Vec<Workset>>,
        complete: bool,
        cx: &mut Context<Workspace>,
    ) {
        self.aliases.retain(|path, _| self.held.contains_key(path));
        self.aliases.extend(list.aliases);
        let previous = self.session.clone();
        if let Some(sessions) = sessions {
            self.sessions = sessions;
            let key = self.scope.id().ui_key("session.current", &[]);
            let saved: Option<String> = ui_state::get(&key, cx);
            let want = saved.as_deref().unwrap_or(MAIN);
            let selected = self.pending_session.take_if(|id| {
                id == MAIN || self.sessions.iter().any(|s| s.id == *id && s.visible())
            });
            let next = if let Some(id) = selected.as_deref() {
                id
            } else if self.sessions.iter().any(|s| s.id == want && s.visible()) {
                want
            } else {
                MAIN
            };
            self.session = next.into();
            if complete && next != want {
                ui_state::set(&key, next, cx);
            }
        }
        if !self.loaded || self.session != previous {
            self.restore_selection(cx);
        }
        self.repos = list.repos;
        self.loaded = true;
        self.apply_repos(cx);
    }

    fn release(&mut self, repo: &str) {
        let Some(n) = self.held.get_mut(repo) else {
            return;
        };
        *n -= 1;
        if *n == 0 {
            self.held.remove(repo);
            let key = self.aliases.get(repo).map_or(repo, String::as_str);
            if !self.listed_repos().any(|r| self.path_key(&r.path) == key)
                && !self.held.keys().any(|r| self.path_key(r) == key)
            {
                self.entities.remove(key);
            }
        }
    }

    fn apply_repos(&mut self, cx: &mut Context<Workspace>) {
        self.session_repos = match self.sessions.iter().find(|s| s.id == self.session) {
            Some(set) => set
                .members
                .iter()
                .filter(|m| m.state.usable())
                .filter_map(|m| {
                    let main = self.repos.iter().find(|r| {
                        r.worktree_of.is_none() && self.path_key(&r.path) == self.path_key(&m.repo)
                    })?;
                    Some(RepoInfo {
                        name: main.name.clone(),
                        folder: main.folder.clone(),
                        path: m.path.clone(),
                        worktree_of: Some(m.repo.clone()),
                        read_only: main.read_only,
                    })
                })
                .collect(),
            None => self
                .repos
                .iter()
                .filter(|r| r.worktree_of.is_none())
                .cloned()
                .collect(),
        };
        let mut paths = HashMap::new();
        for r in self.repos.iter().chain(&self.session_repos) {
            paths
                .entry(self.path_key(&r.path).to_string())
                .or_insert_with(|| r.path.clone());
        }
        let held: HashSet<_> = self
            .held
            .keys()
            .map(|r| self.path_key(r).to_string())
            .collect();
        self.entities
            .retain(|p, _| paths.contains_key(p) || held.contains(p));
        for (key, path) in paths {
            self.ensure_repo(key, path, cx);
        }
        if !self
            .current
            .as_ref()
            .is_some_and(|p| self.session_repos.iter().any(|r| &r.path == p))
        {
            self.current = self.session_repos.first().map(|r| r.path.clone());
        }
    }

    fn ensure_repo(&mut self, key: String, path: String, cx: &mut Context<Workspace>) {
        let (repo, _) = self.entities.entry(key).or_insert_with(|| {
            let id = self.scope.id().clone();
            let repo = cx.new(|_| Repo::new(id.clone(), path.clone()));
            let sub = cx.observe(&repo, move |w, repo, cx| {
                let path = &repo.read(cx).path;
                if w.active == id && w.repo(path) == Some(&repo) {
                    cx.emit(Event::Changed(path.clone()));
                }
            });
            (repo, sub)
        });
        if repo.read(cx).path != path {
            repo.update(cx, |r, cx| {
                r.path = path;
                cx.notify();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;

    use std::path::Path;

    use detached_core::git::runner::{Kind, out};
    use detached_core::git::testutil::Sandbox;
    use gpui::TestAppContext;
    use tempfile::TempDir;

    use super::*;
    use crate::activity::Activity;
    use crate::repo::{Outcome, Repo};
    use crate::settings::Settings;
    use crate::{wait_until, wait_watched};

    /// The kernel over repos `a` and `b` in an active workspace, every status loaded; `a` is current.
    fn boot(cx: &mut TestAppContext) -> (TempDir, String, String) {
        let sb = Sandbox::new();
        // `later/c` is moved into the folder by a test.
        for dir in ["repos/a", "repos/b", "later/c"] {
            let repo = sb.path(dir);
            std::fs::create_dir_all(&repo).unwrap();
            sb.git(&repo, &["init", "-q"]);
            sb.commit(&repo, "f", "x\n", "initial");
        }
        let Sandbox { dir, state } = sb;
        let folder = dir.path().join("repos").display().to_string();
        state.add_folder(None, folder).unwrap();
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| {
            let w = Workspace::get(cx);
            let loaded = w.repos().len() == 2 && w.repos().iter().all(|r| status(cx, &r.path));
            loaded && !crate::invalidate::rescanning(cx) && !Settings::get(cx).workspaces.is_empty()
        });
        let path = |name| cx.read(|cx| path_of(cx, name));
        (dir, path("a"), path("b"))
    }

    fn path_of(cx: &App, name: &str) -> String {
        let repos = Workspace::get(cx).repos();
        repos.iter().find(|r| r.name == name).unwrap().path.clone()
    }

    fn status(cx: &App, repo: &str) -> bool {
        Repo::get(cx, repo).is_some_and(|r| r.status().is_some())
    }

    #[gpui::test]
    fn a_show_event_keeps_its_doc_when_the_dock_changes_the_shown_tab(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let workspace = cx.read(Workspace::global);
        let docs = Rc::new(RefCell::new(vec![]));
        let seen = docs.clone();
        let _sub = cx.update(|cx| {
            cx.subscribe(&workspace, move |_, event: &Event, _| {
                if let Event::Shown { doc, .. } = event {
                    seen.borrow_mut().push(doc.as_ref().clone());
                }
            })
        });
        workspace.update(cx, |w, cx| {
            w.show(Doc::NewTab, cx);
            w.set_shown(Some(Doc::SessionOverview), cx);
        });
        assert_eq!(*docs.borrow(), [Doc::NewTab]);
    }

    /// Counts the notifications of `entity` from now on.
    fn count<T: 'static>(
        cx: &mut TestAppContext,
        entity: &Entity<T>,
    ) -> (Rc<Cell<usize>>, Subscription) {
        let n = Rc::new(Cell::new(0));
        let seen = n.clone();
        let sub = cx.update(|cx| cx.observe(entity, move |_, _| seen.set(seen.get() + 1)));
        (n, sub)
    }

    fn entity(cx: &mut TestAppContext, repo: &str) -> Entity<Repo> {
        cx.read(|cx| Workspace::get(cx).repo(repo).unwrap().clone())
    }

    fn rescan(cx: &mut TestAppContext) {
        cx.update(crate::invalidate::rescan);
        wait_until(cx, |cx| !crate::invalidate::rescanning(cx));
    }

    #[gpui::test]
    fn a_host_with_equal_ids_has_its_own_selection_and_late_status(cx: &mut TestAppContext) {
        let (_client, a, b) = boot(cx);
        let mut host_cx = cx.new_app();
        let mut host = Sandbox::new();
        let repo = host.path("host");
        host.git(host.dir.path(), &["init", "-q", "host"]);
        let head = host.commit(&repo, "host.txt", "host", "host");
        host.state.env.get_mut().unwrap().vars.extend([
            ("GIT_DIR".into(), repo.join(".git").display().to_string()),
            ("GIT_WORK_TREE".into(), repo.display().to_string()),
        ]);
        host_cx.update(|cx| crate::init(Arc::new(host.state), cx));
        wait_until(&mut host_cx, |cx| !crate::invalidate::rescanning(cx));

        let (workspace, local, repos) = cx.read(|cx| {
            let w = Workspace::get(cx);
            (
                Workspace::global(cx),
                w.local_id().clone(),
                w.repos().to_vec(),
            )
        });
        let scope =
            host_cx.update(|cx| Scope::loopback("home".into(), local.workspace.clone(), cx));
        let remote = scope.id().clone();
        let local_repo = entity(cx, &a);
        let local_head = cx.read(|cx| local_repo.read(cx).status().unwrap().head.clone());
        let core = cx.read(|cx| crate::core(cx).clone());
        let (_, local_set) =
            detached_core::sessions::new_mission(&core, Some(&local.workspace)).unwrap();
        let mut remote_set = local_set.clone();
        remote_set.name = "Host session".into();
        let events = Rc::new(Cell::new((0, 0)));
        let seen = events.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&workspace, move |_, e: &Event, _| {
                let (switches, statuses) = seen.get();
                match e {
                    Event::Switched => seen.set((switches + 1, statuses)),
                    Event::Status(_) => seen.set((switches, statuses + 1)),
                    _ => {}
                }
            })
        });
        workspace.update(cx, |w, cx| {
            w.session_saved(&local.workspace, local_set.clone(), false, cx);
            w.set_current(Some(b.clone()), cx);
            w.set_shown(Some(Doc::Log { repo: b.clone() }), cx);
            w.project(scope, repos, HashMap::new(), vec![remote_set], cx);
            w.switch_scope(&remote, cx);
            assert_eq!(w.id(), Some(local.workspace.as_str()));
            assert_eq!(w.current(), Some(a.as_str()));
            assert_eq!(w.shown(), None);
            w.switch_session(&local_set.id, cx);
            assert_eq!(w.session_name(), "Host session");
            w.set_shown(Some(Doc::NewTab), cx);
        });
        let load = cx.update(|cx| crate::invalidate::status_in(cx, &remote, &a));
        workspace.update(cx, |w, cx| w.switch_scope(&local, cx));
        cx.foreground_executor().block_test(load);
        cx.read(|cx| {
            let w = Workspace::get(cx);
            assert_eq!(w.session_id(), MAIN);
            assert_eq!(w.current(), Some(b.as_str()));
            assert_eq!(w.shown(), Some(&Doc::Log { repo: b.clone() }));
            assert_eq!(
                ui_state::get::<String>(CURRENT, cx),
                Some(local.workspace.clone())
            );
            assert_eq!(w.repo(&a), Some(&local_repo));
            assert_eq!(local_repo.read(cx).status().unwrap().head, local_head);
            let host_repo = w.repo_in(&remote, &a).unwrap();
            assert_ne!(*host_repo, local_repo);
            assert_eq!(host_repo.read(cx).scope(), &remote);
            assert_eq!(
                host_repo.read(cx).status().unwrap().head.as_ref(),
                Some(&head)
            );
        });
        workspace.update(cx, |w, cx| {
            w.switch_scope(&remote, cx);
            assert_eq!(w.session_id(), local_set.id);
            assert_eq!(w.shown(), Some(&Doc::NewTab));
        });
        assert_eq!(events.get(), (3, 0));
    }

    #[gpui::test]
    fn a_new_projection_supersedes_an_in_flight_status(cx: &mut TestAppContext) {
        let (_dir, a, _) = boot(cx);
        let workspace = cx.read(Workspace::global);
        let task = workspace.update(cx, |w, cx| {
            let id = w.local_id().clone();
            let load = w.refresh(&id, a.clone(), cx);
            w.project_status(&id, &a, Err("newer".into()), cx);
            load
        });
        assert!(!cx.foreground_executor().block_test(task));
        cx.read(|cx| {
            assert!(matches!(
                &Repo::get(cx, &a).unwrap().status,
                Some(Err(e)) if e == "newer"
            ));
        });
    }

    #[gpui::test]
    fn an_empty_mission_is_selectable_and_survives_a_rescan(cx: &mut TestAppContext) {
        use detached_core::sessions;

        let (_dir, a, _) = boot(cx);
        let (core, ws) = cx.read(|cx| {
            let w = Workspace::get(cx);
            assert_eq!(w.session_current(), Some(a.as_str()));
            (crate::core(cx).clone(), w.id().unwrap().to_owned())
        });
        let (_, set) = sessions::new_mission(&core, Some(&ws)).unwrap();
        let id = set.id.clone();
        let cwd = sessions::chat_root(&core, &ws, &id).unwrap().join("chat");
        let doc = Doc::Chat {
            repo: cwd.to_string_lossy().into_owned(),
            n: 0,
        };
        cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| {
                w.session_saved(&ws, set, false, cx);
                w.show_in_session(ws, id.clone(), doc.clone(), cx);
            });
        });
        rescan(cx);
        cx.read(|cx| {
            let w = Workspace::get(cx);
            assert_eq!(w.session_id(), id);
            assert!(w.session_tab_only());
            assert!(w.session_repos().is_empty());
            assert_eq!(w.session_current(), None);
            assert_eq!(w.shown(), Some(&doc));
        });
    }

    #[gpui::test]
    fn a_session_is_restored_from_ui_state_and_keeps_workspace_discovery(cx: &mut TestAppContext) {
        use detached_core::sessions;
        let sb = Sandbox::new();
        let a = sb.clone_pair("a");
        let b = sb.clone_pair("b");
        let ws = sb.state.save_workspace("Default".into(), None).unwrap();
        for repo in [&a, &b] {
            sb.state
                .add_folder(Some(ws.clone()), repo.display().to_string())
                .unwrap();
        }
        let linked = sb.path("linked").display().to_string();
        sb.git(&a, &["worktree", "add", "-b", "topic", &linked]);
        std::fs::create_dir(sb.path("alias")).unwrap();
        let alias = sb.path("alias/../linked").display().to_string();
        sb.state
            .add_folder(Some(ws.clone()), alias.clone())
            .unwrap();
        let set = sessions::adopt(&sb.state, &ws, "Topic", &[linked]).unwrap();
        let member = &set.members[0].path;
        cx.update(|cx| {
            ui_state::set(&format!("session.current.{ws}"), &set.id, cx);
            ui_state::set(&format!("workspace.repo.{ws}"), &alias, cx);
            crate::init(Arc::new(sb.state), cx);
        });
        wait_until(cx, |cx| !crate::invalidate::rescanning(cx));
        cx.update(|cx| {
            let w = Workspace::get(cx);
            assert_eq!(w.session_id(), set.id);
            assert_eq!(w.repos().len(), 3);
            assert!(w.repos().iter().any(|r| r.path == alias));
            assert_eq!(w.session_repos()[0].path, *member);
            assert_eq!(w.source().listed_repos().count(), 3);
            assert_eq!(w.repo(&alias), w.repo(member));
            assert!(status(cx, member));
            let workspace = Workspace::global(cx);
            workspace.update(cx, |w, cx| w.switch_session(MAIN, cx));
            assert_eq!(Workspace::get(cx).session_repos().len(), 2);
            assert_eq!(Workspace::get(cx).current(), Some(a.to_str().unwrap()));
            assert!(!crate::invalidate::rescanning(cx));
            assert!(
                Workspace::get(cx)
                    .session_repos()
                    .iter()
                    .all(|r| r.worktree_of.is_none())
            );
            assert_eq!(
                ui_state::get::<String>(&format!("session.current.{ws}"), cx).as_deref(),
                Some(MAIN)
            );
        });
    }

    #[gpui::test]
    fn a_broken_session_is_reported_once_and_its_selection_is_restored(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let main = sb.clone_pair("api");
        let ws = sb.state.save_workspace("Default".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), main.display().to_string())
            .unwrap();
        let linked = sb.path("linked").display().to_string();
        sb.git(&main, &["worktree", "add", "-b", "topic", &linked]);
        let set = detached_core::sessions::adopt(&sb.state, &ws, "Topic", &[linked]).unwrap();
        let manifest = sb
            .state
            .data_dir
            .join("workspaces")
            .join(&ws)
            .join("sessions")
            .join(&set.id)
            .join("manifest.json");
        let saved = std::fs::read(&manifest).unwrap();
        std::fs::write(&manifest, "{").unwrap();
        let key = format!("session.current.{ws}");
        cx.update(|cx| {
            ui_state::set(&key, &set.id, cx);
            crate::init(Arc::new(sb.state), cx);
        });
        wait_until(cx, |cx| !crate::invalidate::rescanning(cx));
        rescan(cx);
        cx.read(|cx| {
            assert_eq!(Workspace::get(cx).session_id(), MAIN);
            assert_eq!(
                ui_state::get::<String>(&key, cx).as_deref(),
                Some(set.id.as_str())
            );
            let activity = Activity::global(cx);
            let notices = &activity.read(cx).notices;
            assert_eq!(
                notices
                    .iter()
                    .filter(|n| n.reveal.as_ref() == Some(&manifest))
                    .count(),
                1
            );
        });
        std::fs::write(&manifest, saved).unwrap();
        rescan(cx);
        cx.read(|cx| assert_eq!(Workspace::get(cx).session_id(), set.id));
    }

    #[gpui::test]
    fn boots_with_the_first_repo_current_and_its_status(cx: &mut TestAppContext) {
        let (_dir, a, _) = boot(cx);
        cx.read(|cx| {
            let w = Workspace::get(cx);
            assert!(w.loaded());
            assert_eq!(w.repos()[0].name, "a");
            assert_eq!(w.current(), Some(a.as_str()));
            let branch = Repo::get(cx, &a).unwrap().status().unwrap().branch.clone();
            assert_eq!(branch.as_deref(), Some("main"));
        });
    }

    #[gpui::test]
    fn a_status_change_notifies_its_repo_and_no_other(cx: &mut TestAppContext) {
        use crate::resource::{self, Interest, On, Policy, Resource};

        let (_dir, a, b) = boot(cx);
        let workspace = cx.read(Workspace::global);
        let held = cx.update(|cx| {
            let repo = a.clone();
            let resource = resource::get(cx, "change count".into(), || {
                Resource::new(
                    Policy {
                        fresh_for: None,
                        poll: None,
                    },
                    move |cx| {
                        let repo = Workspace::get(cx).repo(&repo).unwrap().read(cx);
                        let count = repo.status().unwrap().changes.len();
                        move || Ok(count)
                    },
                )
                .on(On::Status(a.clone()))
            });
            Interest::new(resource, cx)
        });
        wait_until(cx, |cx| held.read(cx).value == Some(0));
        let e = entity(cx, &a);
        let (of_a, _a) = count(cx, &e);
        let e = entity(cx, &b);
        let (of_b, _b) = count(cx, &e);
        let (of_w, _w) = count(cx, &workspace);
        let events = Rc::new(RefCell::new(vec![]));
        let seen = events.clone();
        let _events = cx.update(|cx| {
            cx.subscribe(&workspace, move |_, e: &Event, _| match e {
                Event::Status(r) => seen.borrow_mut().push(format!("status {r}")),
                Event::Changed(r) => seen.borrow_mut().push(format!("changed {r}")),
                Event::Shown { .. } => seen.borrow_mut().push("shown".into()),
                Event::Switched => seen.borrow_mut().push("switched".into()),
                Event::SessionChanged => seen.borrow_mut().push("session changed".into()),
            })
        });
        std::fs::write(Path::new(&a).join("f"), "y\n").unwrap();
        let task = workspace.update(cx, |w, cx| w.refresh(&w.active.clone(), a.clone(), cx));
        assert!(cx.foreground_executor().block_test(task));
        wait_until(cx, |cx| held.read(cx).value == Some(1));
        let changes = cx.read(|cx| Repo::get(cx, &a).unwrap().status().unwrap().changes.len());
        assert_eq!(changes, 1);
        assert_eq!((of_a.get(), of_b.get(), of_w.get()), (1, 0, 0));
        assert_eq!(
            *events.borrow(),
            [format!("status {a}"), format!("changed {a}")]
        );
    }

    #[gpui::test]
    fn a_fetch_progress_line_notifies_activity_and_no_repo(cx: &mut TestAppContext) {
        // The status bar observes `Activity`; the sidebar the workspace and its repos.
        let (_dir, a, b) = boot(cx);
        let (activity, workspace) = cx.read(|cx| (Activity::global(cx), Workspace::global(cx)));
        let (of_activity, _s) = count(cx, &activity);
        let (of_w, _w) = count(cx, &workspace);
        let e = entity(cx, &a);
        let (of_a, _a) = count(cx, &e);
        let e = entity(cx, &b);
        let (of_b, _b) = count(cx, &e);
        let events = Rc::new(Cell::new(0));
        let seen = events.clone();
        let _events = cx
            .update(|cx| cx.subscribe(&workspace, move |_, _: &Event, _| seen.set(seen.get() + 1)));
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (r, task) = (
            a.clone(),
            cx.update(|cx| {
                let r = a.clone();
                activity.update(cx, |act, cx| {
                    act.run_op(
                        &r,
                        "Fetch",
                        move |_, _, progress| {
                            progress("Receiving objects: 50%");
                            wait.recv().unwrap();
                        },
                        cx,
                    )
                })
            }),
        );
        wait_until(cx, |cx| {
            let ops = &Activity::global(cx).read(cx).ops;
            ops.first().is_some_and(|o| !o.line.is_empty())
        });
        assert!(of_activity.get() >= 2, "the op and its line");
        assert_eq!(
            (of_w.get(), of_a.get(), of_b.get(), events.get()),
            (0, 0, 0, 0)
        );
        go.send(()).unwrap();
        cx.foreground_executor().block_test(task);
        wait_until(cx, |_| of_a.get() == 1);
        assert_eq!(
            (of_w.get(), of_b.get()),
            (0, 0),
            "the op's end refreshes {r} alone"
        );
    }

    #[gpui::test]
    fn a_repo_appearing_on_disk_gains_its_entity_and_one_removed_loses_it(cx: &mut TestAppContext) {
        let (dir, a, b) = boot(cx);
        let kept = entity(cx, &a).downgrade();
        let gone = entity(cx, &b).downgrade();
        std::fs::rename(dir.path().join("later/c"), dir.path().join("repos/c")).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
        rescan(cx);
        cx.read(|cx| {
            let names: Vec<_> = Workspace::get(cx)
                .repos()
                .iter()
                .map(|r| r.name.clone())
                .collect();
            assert_eq!(names, ["a", "c"]);
            let c = path_of(cx, "c");
            assert_eq!(Repo::get(cx, &c).unwrap().path, c);
            assert!(Workspace::get(cx).repo(&b).is_none());
        });
        assert!(kept.upgrade().is_some_and(|k| k == entity(cx, &a)));
        assert!(gone.upgrade().is_none());
    }

    #[gpui::test]
    fn a_status_load_reloads_what_follows_that_repo_and_nothing_else(cx: &mut TestAppContext) {
        use crate::resource::{self, Interest, On, Policy, Resource};
        let (_dir, a, b) = boot(cx);
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let loads = n.clone();
        let r = cx.update(|cx| {
            let policy = Policy {
                fresh_for: None,
                poll: None,
            };
            let load = move |_: &App| {
                let n = loads.clone();
                move || Ok(n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1)
            };
            let r = resource::get(cx, "follows a".into(), || {
                Resource::new(policy, load).on(On::Status(a.clone()))
            });
            Interest::new(r, cx)
        });
        let value = |cx: &mut TestAppContext| {
            wait_until(cx, |cx| !r.read(cx).loading());
            cx.read(|cx| r.read(cx).value)
        };
        assert_eq!(value(cx), Some(1));
        for (repo, want) in [(&b, 1), (&a, 2)] {
            let task = cx.update(|cx| crate::invalidate::status(cx, repo));
            cx.foreground_executor().block_test(task);
            assert_eq!(value(cx), Some(want));
        }
    }

    #[gpui::test]
    fn switching_the_current_repo_notifies_once(cx: &mut TestAppContext) {
        let (_dir, a, b) = boot(cx);
        let workspace = cx.read(Workspace::global);
        let (of_w, _w) = count(cx, &workspace);
        let e = entity(cx, &a);
        let (of_a, _a) = count(cx, &e);
        workspace.update(cx, |w, cx| w.set_current(Some(b.clone()), cx));
        cx.run_until_parked();
        assert_eq!((of_w.get(), of_a.get()), (1, 0));
        assert_eq!(
            cx.read(|cx| Workspace::get(cx).current().map(str::to_owned)),
            Some(b)
        );
    }

    #[gpui::test]
    fn a_switch_relists_emits_once_and_brings_back_each_workspace_s_current_repo(
        cx: &mut TestAppContext,
    ) {
        let (dir, _a, b) = boot(cx);
        let core = cx.read(|cx| crate::core(cx).clone());
        let first = cx.read(|cx| Workspace::get(cx).id().unwrap().to_string());
        let other = core.save_workspace("Other".into(), None).unwrap();
        let later = dir.path().join("later").display().to_string();
        core.add_folder(Some(other.clone()), later).unwrap();
        let workspace = cx.read(Workspace::global);
        workspace.update(cx, |w, cx| w.set_current(Some(b.clone()), cx));
        let switched = Rc::new(Cell::new(0));
        let n = switched.clone();
        let _s = cx.update(|cx| {
            cx.subscribe(&workspace, move |_, e: &Event, _| {
                if matches!(e, Event::Switched) {
                    n.set(n.get() + 1)
                }
            })
        });
        let switch = |cx: &mut TestAppContext, id: &str| {
            let id = id.to_string();
            workspace.update(cx, |w, cx| w.switch(id.clone(), cx));
            wait_until(cx, |cx| {
                Workspace::get(cx).id() == Some(id.as_str()) && !crate::invalidate::rescanning(cx)
            });
        };
        switch(cx, &other);
        assert_eq!(switched.get(), 1);
        cx.read(|cx| {
            let w = Workspace::get(cx);
            let names: Vec<_> = w.repos().iter().map(|r| r.name.as_str()).collect();
            assert_eq!(names, ["c"]);
            assert_eq!(w.current(), Some(w.repos()[0].path.as_str()));
            assert_eq!(w.name(cx), Some("Other"));
            assert!(w.repo(&b).is_none(), "nothing holds it");
            assert_eq!(ui_state::get::<String>(CURRENT, cx), Some(other.clone()));
        });
        switch(cx, &first);
        assert_eq!(switched.get(), 2);
        cx.read(|cx| {
            let w = Workspace::get(cx);
            assert_eq!(w.repos().len(), 2);
            assert_eq!(w.current(), Some(b.as_str()), "its current repo is back");
        });
    }

    #[gpui::test]
    fn a_held_repo_keeps_its_entity_off_the_list_until_released(cx: &mut TestAppContext) {
        let (_dir, a, b) = boot(cx);
        let workspace = cx.read(Workspace::global);
        let kept = entity(cx, &a);
        workspace.update(cx, |w, cx| {
            w.hold_in(&w.active.clone(), &a, cx);
            let rb = w.repos()[1].clone();
            w.set_repos(vec![rb.clone()], cx);
            assert!(w.repo(&a).is_some_and(|e| *e == kept));
            assert!(w.repos().iter().all(|r| r.path != a));
            w.release_in(&w.active.clone(), &a);
            assert!(w.repo(&a).is_none());
            assert_eq!(w.current(), Some(b.as_str()));
        });
    }

    #[gpui::test]
    fn a_listing_moves_current_off_a_repo_gone(cx: &mut TestAppContext) {
        let (_dir, a, b) = boot(cx);
        let workspace = cx.read(Workspace::global);
        workspace.update(cx, |w, cx| {
            let (ra, rb) = (w.repos()[0].clone(), w.repos()[1].clone());
            w.set_current(Some(b.clone()), cx);
            w.set_repos(vec![ra.clone()], cx);
            assert_eq!(w.current(), Some(a.as_str()));
            w.set_repos(vec![rb, ra], cx);
            assert_eq!(w.current(), Some(a.as_str()), "a listed current stays");
            w.set_repos(vec![], cx);
            assert_eq!(w.current(), None);
            assert!(w.source().entities.is_empty());
        });
    }

    #[gpui::test]
    fn an_op_shows_its_latest_progress_then_refreshes_the_status(cx: &mut TestAppContext) {
        let (_dir, repo, _) = boot(cx);
        cx.update(|cx| Repo::update(cx, &repo, |r, _| r.status = None));
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let r = repo.clone();
        let task = cx.update(|cx| {
            Activity::global(cx).update(cx, |a, cx| {
                a.run_op(
                    &r,
                    "Fetch",
                    move |_, id, progress| {
                        progress("one");
                        progress("two");
                        wait.recv().unwrap();
                        id
                    },
                    cx,
                )
            })
        });
        wait_until(cx, |cx| {
            let ops = &Activity::global(cx).read(cx).ops;
            ops.first().is_some_and(|o| o.line == "two")
        });
        let id = cx.read(|cx| {
            let op = &Activity::global(cx).read(cx).ops[0];
            assert_eq!(
                (op.label.as_str(), op.repo.as_str()),
                ("Fetch", repo.as_str())
            );
            op.id
        });
        go.send(()).unwrap();
        assert_eq!(cx.foreground_executor().block_test(task), id);
        wait_until(cx, |cx| {
            Activity::global(cx).read(cx).ops.is_empty() && status(cx, &repo)
        });
    }

    fn watch(cx: &mut TestAppContext) {
        cx.update(crate::invalidate::watch);
        wait_until(cx, crate::invalidate::watching);
    }

    fn changes(cx: &App, repo: &str) -> usize {
        Repo::get(cx, repo)
            .and_then(|r| r.status())
            .map_or(0, |s| s.changes.len())
    }

    #[gpui::test]
    fn the_watcher_follows_the_current_repo_and_a_commit_anywhere(cx: &mut TestAppContext) {
        let (_dir, a, b) = boot(cx);
        watch(cx);
        std::fs::write(Path::new(&a).join("new"), "x").unwrap();
        wait_watched(cx, |cx| changes(cx, &a) == 1);
        let head = |cx: &App| {
            Repo::get(cx, &b)
                .and_then(|r| r.status())
                .and_then(|s| s.head.clone())
        };
        let before = cx.read(head);
        let env = cx.read(|cx| crate::core(cx).env());
        let git = |args: &[&str]| out(&env, Path::new(&b), args, Kind::Write).unwrap();
        git(&["commit", "-qm", "outside", "--allow-empty"]);
        wait_watched(cx, |cx| head(cx) != before);
        let workspace = cx.read(Workspace::global);
        workspace.update(cx, |w, cx| w.set_current(Some(b.clone()), cx));
        wait_until(cx, crate::invalidate::watching);
        std::fs::write(Path::new(&b).join("new"), "x").unwrap();
        wait_watched(cx, |cx| changes(cx, &b) == 1);
    }

    #[gpui::test]
    fn a_branch_made_outside_shows_in_the_branch_list(cx: &mut TestAppContext) {
        let (_dir, a, _) = boot(cx);
        watch(cx);
        cx.update(|cx| Repo::update(cx, &a, |r, cx| r.load_branch_names(cx)));
        let names = |cx: &App| Repo::get(cx, &a).and_then(|r| r.branch_names.clone());
        wait_until(cx, |cx| names(cx).is_some());
        let env = cx.read(|cx| crate::core(cx).env());
        out(&env, Path::new(&a), &["branch", "topic"], Kind::Write).unwrap();
        wait_watched(cx, |cx| {
            names(cx).is_some_and(|n| n.contains(&"topic".into()))
        });
    }

    #[gpui::test]
    fn a_success_fades_and_a_failure_stays(cx: &mut TestAppContext) {
        let (_dir, a, _) = boot(cx);
        let set = |cx: &mut TestAppContext, ok| {
            let a = a.clone();
            cx.update(|cx| {
                let text = format!("{ok}");
                Repo::update(cx, &a, |r, cx| r.set_outcome(Outcome { ok, text }, cx));
            })
        };
        let outcome = |cx: &mut TestAppContext| {
            cx.read(|cx| Repo::get(cx, &a).unwrap().outcome.as_ref().map(|o| o.ok))
        };
        set(cx, true);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        set(cx, true);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        assert_eq!(
            outcome(cx),
            Some(true),
            "the first's fade leaves the second"
        );
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        assert_eq!(outcome(cx), None);
        set(cx, false);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(60));
        assert_eq!(outcome(cx), Some(false));
    }

    #[gpui::test]
    fn open_scope_switches_before_projection_and_remove_scope_returns_to_local(
        cx: &mut TestAppContext,
    ) {
        let (_dir, _, _) = boot(cx);
        let local = cx.read(|cx| Workspace::get(cx).local_id().clone());
        let remote = Scope::remote("home".into(), "ws".into(), || async {
            Err(detached_core::error::Error::Other("offline".into()))
        });
        let remote_id = remote.id().clone();
        cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.open_scope(remote, cx));
        });
        cx.read(|cx| {
            let w = Workspace::get(cx);
            assert_eq!(w.scope().id(), &remote_id);
            assert!(!w.loaded());
        });
        cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.remove_scope(&remote_id, cx));
        });
        cx.read(|cx| {
            let w = Workspace::get(cx);
            assert_eq!(w.scope().id(), &local);
            assert!(w.scope_in(&remote_id).is_none());
        });
    }

    #[gpui::test]
    fn switch_session_refreshes_all_session_repos_and_set_current_clamps(cx: &mut TestAppContext) {
        let (dir, a, b) = boot(cx);
        let env = cx.read(|cx| crate::core(cx).env());
        let wt_a = dir.path().join("wt-a");
        let wt_b = dir.path().join("wt-b");
        out(
            &env,
            Path::new(&a),
            &["worktree", "add", "-b", "topic-a", wt_a.to_str().unwrap()],
            Kind::Write,
        )
        .unwrap();
        out(
            &env,
            Path::new(&b),
            &["worktree", "add", "-b", "topic-b", wt_b.to_str().unwrap()],
            Kind::Write,
        )
        .unwrap();
        let wt_a_str = detached_core::os::canonical(&wt_a)
            .unwrap()
            .display()
            .to_string();
        let wt_b_str = detached_core::os::canonical(&wt_b)
            .unwrap()
            .display()
            .to_string();

        let (core, ws) = cx.read(|cx| {
            (
                crate::core(cx).clone(),
                Workspace::get(cx).id().unwrap().to_owned(),
            )
        });
        let set = detached_core::sessions::adopt(
            &core,
            &ws,
            "Feature",
            &[wt_a_str.clone(), wt_b_str.clone()],
        )
        .unwrap();
        let sid = set.id.clone();

        let workspace = cx.read(Workspace::global);
        workspace.update(cx, |w, cx| w.session_saved(&ws, set, true, cx));
        wait_until(cx, |cx| status(cx, &wt_a_str) && status(cx, &wt_b_str));

        // set_current clamps out-of-session paths and None in named sessions.
        workspace.update(cx, |w, cx| {
            assert_eq!(w.current(), Some(wt_a_str.as_str()));
            assert_eq!(w.session_current(), Some(wt_a_str.as_str()));
            w.set_current(Some(a.clone()), cx);
            assert_eq!(w.current(), Some(wt_a_str.as_str()));
            assert_eq!(w.session_current(), Some(wt_a_str.as_str()));
            w.set_current(None, cx);
            assert_eq!(w.current(), Some(wt_a_str.as_str()));
            w.set_current(Some(wt_b_str.clone()), cx);
            assert_eq!(w.current(), Some(wt_b_str.as_str()));
            assert_eq!(w.session_current(), Some(wt_b_str.as_str()));
        });

        // Switch away so worktrees are unwatched, dirty both, then switch back.
        workspace.update(cx, |w, cx| w.switch_session(MAIN, cx));
        std::fs::write(wt_a.join("dirty-a.txt"), "a\n").unwrap();
        std::fs::write(wt_b.join("dirty-b.txt"), "b\n").unwrap();

        workspace.update(cx, |w, cx| w.switch_session(&sid, cx));
        wait_until(cx, |cx| {
            changes(cx, &wt_a_str) == 1 && changes(cx, &wt_b_str) == 1
        });
    }
}
