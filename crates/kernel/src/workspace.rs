//! The workspace that each window has open, over the local and host sources all windows share.

mod source;
mod sync;
#[cfg(test)]
mod tests;
mod view;
mod windows;

use std::collections::HashMap;
use std::rc::Rc;

use detached_core::sessions::{MAIN, Workset};
use gpui::{App, Context, Entity, EventEmitter, Subscription};

use source::Source;
pub(crate) use sync::{Asked, Found, Listed, asked, list, listed, pick};
pub use view::View;
pub use windows::{
    attach, came_forward, closed, free_slot, give_up, in_front, keep, kept, key_of_next, last,
    observe_all, own_key, prepare, window, windows,
};

use crate::calls::{Scope, ScopeId};
use crate::doc::Doc;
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
    /// The missions are known now, and the one that was open the last time is again.
    SessionBack,
    /// The mission in front is no longer there.
    SessionGone,
    /// Another window was asked for what is open in this one.
    Raised,
    /// Its workspace is gone and every other one is open in another window.
    Homeless,
}

pub(crate) enum ProjectionChanged {
    Listing(ScopeId),
    Status(ScopeId),
}

/// What one window has open. A scope is on screen in one window at most.
pub struct Workspace {
    slot: usize,
    sources: Entity<Sources>,
    active: ScopeId,
    local: ScopeId,
    to: Option<String>,
    reveal: Option<(ScopeId, String, Doc, bool)>,
}

/// The repositories and missions of every workspace, here and on hosts.
pub struct Sources(HashMap<ScopeId, Source>);

impl EventEmitter<Event> for Workspace {}
impl EventEmitter<ProjectionChanged> for Sources {}

/// Lists the repos of the workspace that was current at the last quit.
pub(crate) fn init(cx: &mut App) {
    windows::init(cx);
    crate::invalidate::rescan(cx);
}

impl Workspace {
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

    /// Calls `f` when any workspace's listing changes, here or on a host.
    pub fn observe_listings<V: 'static>(
        cx: &mut Context<V>,
        f: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) -> Subscription {
        cx.observe(&Self::sources(cx), move |v, _, cx| f(v, cx))
    }

    pub fn view<'a>(&'a self, cx: &'a App) -> View<'a> {
        View {
            window: self,
            sources: self.sources.read(cx),
        }
    }

    /// The window that already has `scope`, when it is another one: it comes forward instead.
    fn raise_other(&self, scope: &ScopeId, cx: &mut Context<Self>) -> Option<Entity<Self>> {
        let other = self.other_with(scope, cx)?;
        let raised = other.clone();
        cx.defer(move |cx| raised.update(cx, |_, cx| cx.emit(Event::Raised)));
        Some(other)
    }

    pub fn switch(&mut self, id: String, cx: &mut Context<Self>) {
        let target = ScopeId::local(id.clone());
        if self.raise_other(&target, cx).is_some() {
            return;
        }
        if self.view(cx).loaded_in(&target) {
            let switched = self.local != target;
            let pending = self.to.take().is_some();
            if switched {
                crate::nav::migrate(&target, cx);
                crate::autofetch::cancel(&self.local, cx);
                self.local = target.clone();
            }
            if switched || pending || self.active != target {
                self.reveal = None;
            }
            self.activate(target, cx);
            if switched || pending {
                crate::invalidate::relist(cx);
            }
        } else if !self.shows_local() || self.view(cx).wanted().as_ref() != Some(&id) {
            self.reveal = None;
            crate::autofetch::cancel(&self.local, cx);
            self.to = Some(id);
            crate::invalidate::relist(cx);
        }
    }

    /// Selects a local workspace or an installed host projection.
    pub fn switch_scope(&mut self, id: &ScopeId, cx: &mut Context<Self>) {
        if id.is_local() {
            self.switch(id.workspace.clone(), cx);
        } else if let Some(scope) = self.view(cx).scope_in(id).cloned() {
            self.open_scope(scope, cx);
        }
    }

    /// Selects a local workspace or a remote scope, installing an empty source when not yet projected.
    pub fn open_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        let id = scope.id().clone();
        if id.is_local() {
            return self.switch(id.workspace, cx);
        }
        if self.raise_other(&id, cx).is_some() {
            return;
        }
        self.sources.update(cx, |s, _| _ = s.ensure(scope));
        if let Some(to) = self.to.take()
            && self.local.workspace.is_empty()
        {
            self.local = ScopeId::local(to);
        }
        self.reveal = None;
        self.activate(id, cx);
    }

    /// Removes a remote scope; the window that shows it returns to a local workspace.
    pub fn remove_scope(id: &ScopeId, cx: &mut App) {
        let _ = Self::leave_scope(id, None, cx);
    }

    /// Removes a remote scope; a window showing it moves to `next`, else returns to a local
    /// workspace. Returns whether a window was showing `id`.
    pub fn leave_scope(id: &ScopeId, next: Option<Scope>, cx: &mut App) -> bool {
        if id.is_local() {
            return false;
        }
        let mut moved = false;
        Self::update_showing(id, cx, |w, cx| {
            moved = true;
            match next {
                Some(scope) => w.open_scope(scope, cx),
                None => w.go_home(cx),
            }
        });
        let sources = Self::sources(cx);
        if sources.update(cx, |s, _| s.0.remove(id)).is_some() {
            crate::waiting::clear_scope(id, cx);
            Self::redraw(cx, |_| true);
        }
        moved
    }

    fn go_home(&mut self, cx: &mut Context<Self>) {
        let local = &self.local;
        if local.workspace.is_empty() || self.other_with(local, cx).is_some() {
            self.local = ScopeId::local(String::new());
            crate::invalidate::relist(cx);
        }
        self.activate(self.local.clone(), cx);
    }

    fn activate(&mut self, id: ScopeId, cx: &mut Context<Self>) {
        if self.active != id {
            self.active = id;
            self.remember(cx);
            cx.emit(Event::Switched);
            cx.notify();
        }
    }

    pub fn switch_session(&mut self, id: &str, cx: &mut Context<Self>) {
        let scope = self.active.clone();
        if self
            .reveal
            .as_ref()
            .is_some_and(|(s, m, ..)| *s != scope || m != id)
        {
            self.reveal = None;
        }
        self.sources.update(cx, |s, _| {
            s.0.get_mut(&scope).unwrap().pending_session = None
        });
        self.switch_session_in(&scope, id, cx);
    }

    pub fn select_saved_session(&mut self, scope: &ScopeId, id: &str, cx: &mut Context<Self>) {
        if self.active == *scope {
            let known = |s: &Workset| s.id == id && s.visible();
            if id == MAIN || self.view(cx).sessions().iter().any(known) {
                return self.switch_session(id, cx);
            }
        } else if !scope.is_local() {
            return;
        }
        self.sources.update(cx, |s, _| {
            let source = match self.active == *scope {
                true => s.0.get_mut(scope).expect("active workspace"),
                false => s.local(scope),
            };
            source.pending_session = Some(id.to_owned());
        });
    }

    fn switch_session_in(&mut self, scope: &ScopeId, id: &str, cx: &mut Context<Self>) {
        self.select(scope, id, Event::SessionChanged, cx);
    }

    fn select(&mut self, scope: &ScopeId, id: &str, how: Event, cx: &mut Context<Self>) {
        if self.sources.update(cx, |s, cx| s.select(scope, id, cx)) {
            self.tell(scope, Some(how), cx);
        }
    }

    pub fn session_saved(
        &mut self,
        ws: &str,
        session: Workset,
        select: bool,
        cx: &mut Context<Self>,
    ) {
        let scope = ScopeId::local(ws.into());
        let id = session.id.clone();
        let visible = session.visible();
        if !self.sources.update(cx, |s, cx| s.save(&scope, session, cx)) {
            return;
        }
        if select && visible {
            self.switch_session_in(&scope, &id, cx);
        } else if !visible && self.view(cx).session_id_in(&scope) == id {
            self.select(&scope, MAIN, Event::SessionGone, cx);
        }
        self.tell(&scope, None, cx);
        if crate::invalidate::rescanning(cx) {
            crate::invalidate::relist(cx);
        }
    }

    /// `scope` changed: the window that shows it hears so, this one at once.
    fn tell(&self, scope: &ScopeId, event: Option<Event>, cx: &mut Context<Self>) {
        if self.active != *scope {
            return windows::tell(scope, event, cx);
        }
        if let Some(event) = event {
            cx.emit(event);
        }
        cx.notify();
    }

    pub fn set_current(&mut self, repo: Option<String>, cx: &mut Context<Self>) {
        let set = self.sources.update(cx, |s, cx| {
            let source = s.0.get_mut(&self.active).expect("active workspace");
            if source.session != MAIN
                && !repo
                    .as_ref()
                    .is_some_and(|p| source.session_repos.iter().any(|r| &r.path == p))
            {
                return false;
            }
            if let Some(repo) = &repo {
                ui_state::set(&source.repo_key(), repo, cx);
            }
            source.current = repo;
            true
        });
        if set {
            cx.notify();
        }
    }

    pub fn show_in_scope(
        &mut self,
        scope: ScopeId,
        session: String,
        doc: Doc,
        keep: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(other) = self.raise_other(&scope, cx) {
            return cx.defer(move |cx| {
                other.update(cx, |w, cx| w.show_in_scope(scope, session, doc, keep, cx));
            });
        }
        self.switch_scope(&scope, cx);
        if self.active != scope {
            if scope.is_local() && self.view(cx).wanted().as_ref() == Some(&scope.workspace) {
                self.reveal = Some((scope, session, doc, keep));
            }
            return;
        }
        if self.view(cx).session_id() == session {
            self.show_tab(doc, keep, cx);
            return;
        }
        let known = session == MAIN
            || self
                .view(cx)
                .sessions()
                .iter()
                .any(|s| s.id == session && s.visible());
        if !known {
            self.select_saved_session(&scope, &session, cx);
            self.reveal = Some((scope, session, doc, keep));
            return;
        }
        self.switch_session(&session, cx);
        let this = cx.entity();
        cx.defer(move |cx| {
            this.update(cx, |w, cx| {
                if w.active == scope && w.to.is_none() && w.view(cx).session_id() == session {
                    w.show_tab(doc, keep, cx);
                }
            })
        });
    }

    pub(super) fn flush_reveal(&mut self, cx: &mut Context<Self>) {
        let ready = self.reveal.as_ref().is_some_and(|(scope, session, ..)| {
            self.active == *scope && self.to.is_none() && self.view(cx).session_id() == session
        });
        if !ready {
            return;
        }
        let Some((scope, session, doc, keep)) = self.reveal.take() else {
            return;
        };
        let this = cx.entity();
        cx.defer(move |cx| {
            this.update(cx, |w, cx| {
                if w.active == scope && w.to.is_none() {
                    w.show_in_scope(scope, session, doc, keep, cx);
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
            session: self.view(cx).session_id().into(),
            doc: Box::new(doc),
            keep,
        });
        cx.notify();
    }

    pub fn set_shown(&mut self, doc: Option<Doc>, cx: &mut Context<Self>) {
        let changed = self.sources.update(cx, |s, cx| {
            let source = s.0.get_mut(&self.active).expect("active workspace");
            let changed = source.shown != doc;
            if changed {
                ui_state::set(&source.doc_key(), &doc, cx);
                source.shown = doc;
            }
            changed
        });
        if changed {
            cx.notify();
        }
    }
}

#[cfg(test)]
impl Workspace {
    fn set_repos(&mut self, repos: Vec<detached_core::types::RepoInfo>, cx: &mut Context<Self>) {
        self.sources.update(cx, |s, cx| {
            let source = s.0.get_mut(&self.active).unwrap();
            source.repos = repos;
            source.apply_repos(cx);
        });
        cx.notify();
    }
}
