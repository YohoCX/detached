//! A document in a tab; the object its feature registers for its kind does what differs by kind.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use detached_core::drafts::{Draft, Key};
use gpui_kit::base::dock::{Panel, PanelEvent, PanelInfo, PanelState, PanelView};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    Global, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, Task,
    Window, div, prelude::FluentBuilder,
};
use serde::{Deserialize, Serialize};

use kernel::calls::{Machine, ScopeId};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use kit::basis::small;
use kit::tokens::space;

use crate::pages::Badge;

pub const NAME: &str = "doc";

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct ViewPosition {
    pub line: u32,
    pub column: u32,
    pub x: f32,
    pub y: f32,
}

/// What a document's tab does that differs by kind. It is given docs of its own kind, but for
/// `replace`'s `new`, which may be any kind that shares the preview tab.
pub trait DocKind {
    /// Whether a saved tab still has what it needs when loaded again.
    fn keeps(&self, _: &Doc, _: &App) -> bool {
        true
    }
    /// Built when the tab is first on screen; it may update `doc`, as a restored shell its id.
    fn view(&self, doc: &mut Doc, read_only: bool, window: &mut Window, cx: &mut App) -> AnyView;
    /// Like `view`, with the tab's own workspace scope.
    fn view_in(
        &self,
        _: &ScopeId,
        doc: &mut Doc,
        read_only: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        self.view(doc, read_only, window, cx)
    }
    /// The tab's element id, stable for tests.
    fn id(&self, doc: &Doc) -> SharedString;
    fn title(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> SharedString;
    /// The tab's tooltip.
    fn tip(&self, _: &Doc, _: &App) -> Option<SharedString> {
        None
    }
    /// A mark before the title.
    fn badge(&self, _: &Doc, _: &App) -> Option<AnyElement> {
        None
    }
    /// What it says after the title.
    fn says(&self, _: &Doc, _: &App) -> Option<Badge> {
        None
    }
    /// The tab came forward.
    fn activated(&self, _: &AnyView, _: &mut Window, _: &mut App) {}
    /// Whether the mounted view is currently visible on screen.
    fn set_visible(&self, _: &AnyView, _: bool, _: &mut App) {}
    /// The control that receives keyboard input when the dock focuses a mounted tab.
    fn input_focus(&self, _: &AnyView, _: &App) -> Option<FocusHandle> {
        None
    }
    fn running(&self, _: &Doc, _: Option<&AnyView>, _: &App) -> Option<String> {
        None
    }
    /// Like `running`, asking this machine anew at the moment of closing.
    fn running_now(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> Option<String> {
        self.running(doc, view, cx)
    }
    /// Why this tab cannot be closed right now.
    fn close_blocked(&self, _: &Doc, _: &ScopeId, _: &App) -> Option<String> {
        None
    }
    fn closing(&self, _: &Doc, _: &ScopeId, _: &str, _: &mut App) {}
    /// As `closing`, for a tab that has no view: it was not looked at since the start.
    fn closing_unseen(&self, _: &Doc, _: &ScopeId, _: &mut App) {}
    /// A person gave the tab another name.
    fn renamed(&self, _: &Entity<DocTab>, _: Option<String>, _: &mut App) {}
    fn position(&self, _: &AnyView, _: &App) -> Option<ViewPosition> {
        None
    }
    fn restore_position(&self, _: &AnyView, _: ViewPosition, _: &mut App) {}
    /// The tab was closed.
    fn removed(&self, _: &AnyView, _: &mut Window, _: &mut App) {}
    /// Whether `a` and `b` belong in the same tab.
    fn same(&self, a: &Doc, b: &Doc) -> bool {
        a == b
    }
    /// Whether it shares the center's preview tab.
    fn preview(&self) -> bool {
        false
    }
    /// Shows `new` in `view`, which shows `old`; false when `new` needs a view of its own.
    fn replace(&self, _: &AnyView, old: &Doc, new: &Doc, _: &mut Window, _: &mut App) -> bool {
        old == new
    }
    /// Whether the view holds changes not written yet.
    fn unsaved(&self, _: &AnyView, _: &App) -> bool {
        false
    }
    /// Whether something the person began runs in the view.
    fn runs(&self, _: &AnyView, _: &App) -> bool {
        false
    }
    /// The unsaved file's path and draft, when the view holds unwritten changes.
    fn draft(&self, _: &AnyView, _: &App) -> Option<(PathBuf, Draft)> {
        None
    }
    /// Drops unwritten changes and any saved draft after the user chose Discard.
    fn discard(&self, _: &AnyView, _: &mut App) -> Task<()> {
        Task::ready(())
    }
    /// Writes the view's changes; false when that failed.
    fn save(&self, _: &AnyView, _: &mut Window, _: &mut App) -> Task<bool> {
        Task::ready(true)
    }
    /// Takes `doc` from the app it was dragged out of, as it is dropped on the dock.
    fn adopt(&self, _: &Doc, _: &mut App) {}
    /// The single repo the mounted view targets, if it picks its own.
    fn repo(&self, _: &AnyView, _: &App) -> Option<String> {
        None
    }
    /// Whether the mounted view explicitly aggregates all session repos.
    fn all_repos(&self, _: &AnyView, _: &App) -> bool {
        false
    }
}

#[derive(Default)]
struct Kinds(HashMap<&'static str, Rc<dyn DocKind>>);

impl Global for Kinds {}

/// Gives the documents of `kind` (`Doc::kind`) their behavior; a later call replaces it.
pub fn register_doc(cx: &mut App, kind: &'static str, object: impl DocKind + 'static) {
    cx.default_global::<Kinds>().0.insert(kind, Rc::new(object));
}

pub fn doc_kind(kind: &str, cx: &App) -> Option<Rc<dyn DocKind>> {
    cx.try_global::<Kinds>()?.0.get(kind).cloned()
}

pub struct DocTab {
    pub doc: Doc,
    pub(super) machine: Machine,
    pub workspace: Option<String>,
    pub session: Option<String>,
    archived: bool,
    /// A preview tab takes the next file or diff shown; a double click on it keeps it.
    pub keep: bool,
    pub(super) kind: Rc<dyn DocKind>,
    /// Built when first on screen, so a restored tab loads nothing until it is looked at.
    pub(super) view: Option<AnyView>,
    position: Option<ViewPosition>,
    focus: FocusHandle,
    pub(super) visited: u64,
    /// What is not saved in it is kept as a draft.
    pub(crate) kept: bool,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Saved {
    pub(super) doc: Doc,
    keep: bool,
    #[serde(default)]
    pub(super) workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Machine::is_local")]
    machine: Machine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) session: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    position: Option<ViewPosition>,
}

impl DocTab {
    pub(crate) fn scope(&self) -> ScopeId {
        ScopeId {
            machine: self.machine.clone(),
            workspace: self.workspace.clone().unwrap_or_default(),
        }
    }

    pub(crate) fn layout_key(&self) -> String {
        let session = self
            .session
            .as_deref()
            .unwrap_or(detached_core::sessions::MAIN);
        self.scope().ui_key("session", &[session, "layout"])
    }

    pub(super) fn mount(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some(view) = &self.view {
            return view.clone();
        }
        let kind = self.kind.clone();
        let scope = self.scope();
        let view = kind.view_in(&scope, &mut self.doc, self.archived, window, cx);
        if let Ok(stub) = view.clone().downcast::<super::ToolStub>() {
            let owner = cx.weak_entity();
            stub.update(cx, |stub, _| stub.owner = Some(owner));
        }
        if let Some(at) = self.position {
            kind.restore_position(&view, at, cx);
        }
        self.view = Some(view.clone());
        if self.focus.is_focused(window) {
            let (view, focus) = (view.clone(), self.focus.clone());
            window.defer(cx, move |w, cx| {
                if focus.is_focused(w) && !super::hooks::focus_blocked(cx) {
                    kind.activated(&view, w, cx);
                }
            });
        }
        window.defer(cx, |_, cx| super::sync_chat_visibility(cx));
        view
    }

    pub(super) fn new(
        doc: Doc,
        kind: Rc<dyn DocKind>,
        open: super::panes::Open,
        cx: &mut App,
    ) -> Entity<DocTab> {
        let w = Workspace::get(cx);
        let scope = w.scope().id().clone();
        let session = w.session_id().to_owned();
        Self::new_in(&scope, &session, doc, kind, open, cx)
    }

    pub(super) fn new_in(
        scope: &ScopeId,
        session: &str,
        doc: Doc,
        kind: Rc<dyn DocKind>,
        open: super::panes::Open,
        cx: &mut App,
    ) -> Entity<DocTab> {
        let workspace = (!scope.workspace.is_empty()).then(|| scope.workspace.clone());
        let machine = scope.machine.clone();
        let archived = open == super::panes::Open::Archived;
        let keep = open != super::panes::Open::Preview || !kind.preview();
        cx.new(|cx| DocTab {
            doc,
            machine,
            workspace,
            session: Some(session.into()),
            archived,
            keep,
            kind,
            view: None,
            position: None,
            focus: cx.focus_handle(),
            visited: 0,
            kept: false,
        })
    }

    /// The tabs of ended or remote shells still need ids apart from each other.
    pub(super) fn number(&mut self, cx: &mut Context<Self>) {
        if let Doc::Terminal { id, .. } = &mut self.doc
            && kernel::pty::Id::from_durable_id(*id).is_none()
        {
            *id = cx.entity_id().as_u64();
        }
    }

    pub fn set_doc(
        &mut self,
        doc: Doc,
        kind: Rc<dyn DocKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(v) = &self.view
            && !self.kind.replace(v, &self.doc, &doc, window, cx)
        {
            self.view = None;
        }
        if self.doc != doc {
            self.position = None;
        }
        self.doc = doc;
        self.kind = kind;
        cx.notify();
    }

    pub fn keep(&mut self, cx: &mut Context<Self>) {
        self.keep = true;
        cx.notify();
    }

    pub(super) fn preview(&mut self, cx: &mut Context<Self>) {
        self.keep = false;
        cx.notify();
    }

    pub(super) fn take_focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(view) = &self.view {
            self.kind.activated(view, window, cx);
        }
    }

    pub(super) fn running(&self, cx: &App) -> Option<String> {
        self.kind.running(&self.doc, self.view.as_ref(), cx)
    }

    pub(super) fn running_now(&self, cx: &App) -> Option<String> {
        self.kind.running_now(&self.doc, self.view.as_ref(), cx)
    }

    pub(super) fn repo(&self, cx: &App) -> Option<String> {
        self.view.as_ref().and_then(|v| self.kind.repo(v, cx))
    }

    pub(super) fn all_repos(&self, cx: &App) -> bool {
        self.view
            .as_ref()
            .is_some_and(|v| self.kind.all_repos(v, cx))
    }

    pub fn id(&self) -> SharedString {
        self.kind.id(&self.doc)
    }

    pub fn title(&self, cx: &App) -> SharedString {
        self.kind.title(&self.doc, self.view.as_ref(), cx)
    }

    pub fn unsaved(&self, cx: &App) -> bool {
        !self.archived && self.view.as_ref().is_some_and(|v| self.kind.unsaved(v, cx))
    }

    pub fn runs(&self, cx: &App) -> bool {
        self.view.as_ref().is_some_and(|v| self.kind.runs(v, cx))
    }

    pub fn draft(&self, cx: &App) -> Option<(Key, Draft)> {
        if self.archived {
            return None;
        }
        let (path, draft) = self.kind.draft(self.view.as_ref()?, cx)?;
        Some((self.scope().draft_key(path), draft))
    }

    pub fn discard(&self, cx: &mut App) -> Task<()> {
        match &self.view {
            Some(v) if !self.archived => self.kind.discard(v, cx),
            _ => Task::ready(()),
        }
    }

    pub fn save(&self, window: &mut Window, cx: &mut App) -> Task<bool> {
        match &self.view {
            Some(v) if !self.archived => self.kind.save(v, window, cx),
            _ => Task::ready(true),
        }
    }

    pub fn badge(&self, cx: &App) -> Option<AnyElement> {
        self.kind.badge(&self.doc, cx)
    }

    pub fn says(&self, cx: &App) -> Option<Badge> {
        self.kind.says(&self.doc, cx)
    }

    pub fn tip(&self, cx: &App) -> Option<SharedString> {
        self.kind.tip(&self.doc, cx)
    }

    pub(super) fn kind(&self) -> Rc<dyn DocKind> {
        self.kind.clone()
    }

    pub(crate) fn archived(&self) -> bool {
        self.archived
    }

    pub(crate) fn close_blocked(&self, cx: &App) -> Option<String> {
        if self.archived {
            return None;
        }
        self.kind.close_blocked(&self.doc, &self.scope(), cx)
    }
}

pub fn load(state: &PanelState, cx: &mut App) -> Option<Arc<dyn PanelView>> {
    let PanelInfo::Panel(v) = &state.info else {
        return None;
    };
    let s: Saved = serde_json::from_value(v.clone()).ok()?;
    let kind = doc_kind(s.doc.kind(), cx)?;
    let open = if s.archived {
        super::panes::Open::Archived
    } else {
        super::panes::Open::live(s.keep)
    };
    let tab = DocTab::new(s.doc, kind, open, cx);
    tab.update(cx, |t, cx| {
        t.number(cx);
        t.workspace = s.workspace;
        t.machine = s.machine;
        t.session = s.session;
        t.position = s.position;
    });
    Some(Arc::new(tab))
}

impl EventEmitter<PanelEvent> for DocTab {}

impl Focusable for DocTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view
            .as_ref()
            .and_then(|view| self.kind.input_focus(view, cx))
            .unwrap_or_else(|| self.focus.clone())
    }
}

impl Render for DocTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let archive = self
            .archived
            .then_some(match &self.doc {
                Doc::Chat { .. } => Some("Read earlier conversations from the History page."),
                Doc::Terminal { .. } => {
                    Some("Terminal output was kept only while the shell was open.")
                }
                _ => None,
            })
            .flatten();
        if self.view.is_none() && archive.is_none() {
            self.mount(window, cx);
        }
        let compact = matches!(self.doc, Doc::Chat { .. }) && super::terminal_expanded(cx);
        div()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .map(|d| if compact { d.w_full() } else { d.size_full() })
            .min_h_0()
            .when_some(archive, |d, message| {
                d.child(div().p(space::MD).child(small(message).dim().wraps()))
            })
            .children(self.view.clone())
    }
}

impl Panel for DocTab {
    fn panel_name(&self) -> &'static str {
        NAME
    }

    fn closable(&self, cx: &App) -> bool {
        if self.archived {
            return true;
        }
        !super::pinned(cx).contains(&self.doc)
            && !super::chats::only_chat(&self.doc, &self.scope(), self.session.as_deref(), cx)
    }

    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if active
            && super::tabs::mine(self, cx)
            && self.focus.is_focused(window)
            && !super::hooks::focus_blocked(cx)
        {
            self.take_focus(window, cx);
        }
    }

    fn on_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.archived {
            let scope = self.scope();
            let workset = self
                .session
                .as_deref()
                .unwrap_or(detached_core::sessions::MAIN);
            self.kind.closing(&self.doc, &scope, workset, cx);
            if self.view.is_none() {
                self.kind.closing_unseen(&self.doc, &scope, cx);
            }
        }
        if let Some(v) = &self.view {
            if !self.archived && !self.kept {
                self.kind.discard(v, cx).detach();
            }
            self.kind.removed(v, window, cx);
        }
        let doc = self.doc.clone();
        Workspace::global(cx).update(cx, |w, cx| {
            if self.machine == w.view(cx).scope().id().machine
                && self.workspace.as_deref() == w.view(cx).id()
                && self.session.as_deref() == Some(w.view(cx).session_id())
                && w.view(cx).shown() == Some(&doc)
            {
                w.set_shown(None, cx);
            }
        });
    }

    fn dump(&self, cx: &App) -> PanelState {
        let saved = Saved {
            doc: match &self.doc {
                Doc::Terminal {
                    id,
                    cwd,
                    title,
                    hosted,
                } if kernel::pty::Id::from_durable_id(*id).is_none() => Doc::Terminal {
                    id: 0,
                    cwd: cwd.clone(),
                    title: title.clone(),
                    // The next run counts its own shells anew.
                    hosted: hosted.clone().filter(|pty| !pty.is_local()),
                },
                doc => doc.clone(),
            },
            keep: self.keep,
            workspace: self.workspace.clone(),
            machine: self.machine.clone(),
            session: self.session.clone(),
            archived: self.archived,
            position: self
                .view
                .as_ref()
                .and_then(|v| self.kind.position(v, cx))
                .or(self.position),
        };
        PanelState {
            info: PanelInfo::Panel(serde_json::to_value(saved).unwrap_or_default()),
            ..PanelState::new(NAME)
        }
    }
}
