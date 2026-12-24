//! The window's workspace facade and its local and host sources.

mod source;
mod sync;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use detached_core::sessions::{MAIN, MAIN_NAME, Workset};
use detached_core::settings;
use detached_core::types::RepoInfo;
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Subscription};

use source::Source;

use crate::calls::{Scope, ScopeId};
use crate::doc::Doc;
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

pub struct Workspace {
    active: ScopeId,
    local: ScopeId,
    to: Option<String>,
    reveal: Option<(ScopeId, String, Doc, bool)>,
    sources: HashMap<ScopeId, Source>,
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
            .map_or(MAIN_NAME, |s| &s.name)
    }

    pub fn session_repos(&self) -> &[RepoInfo] {
        &self.source().session_repos
    }

    /// Its repositories, one that is listed under two paths only once.
    pub fn session_checkouts(&self) -> impl Iterator<Item = &RepoInfo> {
        let mut seen = HashSet::new();
        self.session_repos()
            .iter()
            .filter(move |r| seen.insert(self.path_key(&r.path)))
    }

    /// The mission's repositories, or the workspace's while the mission has none.
    pub fn repos_at_hand(&self) -> &[RepoInfo] {
        match self.session_repos() {
            [] => self.repos(),
            repos => repos,
        }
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
}
