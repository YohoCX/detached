//! A tab's file or diff.

use std::path::PathBuf;

use detached_core::drafts::Draft;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, IntoElement, Render, SharedString, Task, Window, div,
};

use super::api::{DiffDoc, DiffOptions, DiffView, Side, show_diff};
use super::changes;
use super::file::FileView;
use crate::actions::{self, Registration};
use crate::dock::{DocKind, ViewPosition};
use crate::util::base_name;
use kernel::calls::ScopeId;
use kernel::doc::{Doc, Location};
use kernel::invalidate;
use kernel::own::take_own;
use kernel::repo::Repo;
use kernel::workspace::Workspace;

/// Set by `show_diff`, read by the next show.
pub(super) struct FocusDiff(pub(super) bool);

enum Shown {
    File(Entity<FileView>),
    Diff(Entity<DiffView>),
}

pub struct Viewer {
    shown: Option<Shown>,
    /// An archived tab's: its file is not edited.
    pub(super) read_only: bool,
    _actions: Vec<Registration>,
}

pub(super) const STAND_INS: [&str; 7] = [
    "diff.next",
    "diff.prev",
    "editor.gotoLine",
    "markdown.preview",
    "file.save",
    "file.edit",
    "file.run",
];

impl Viewer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Views register their own; these keep keys quiet when nothing takes them.
        let actions = STAND_INS
            .into_iter()
            .map(|id| actions::register_silent(cx, id))
            .collect();
        Viewer {
            shown: None,
            read_only: false,
            _actions: actions,
        }
    }

    /// Its keys go to this viewer's file or diff, over any other tab's.
    pub fn raise(&self, cx: &App) {
        crate::actions::raise(&self._actions, cx);
        match &self.shown {
            Some(Shown::File(v)) => v.read(cx).raise(cx),
            Some(Shown::Diff(v)) => v.read(cx).raise(cx),
            None => {}
        }
    }

    pub fn show(&mut self, shown: Option<Doc>, window: &mut Window, cx: &mut Context<Self>) {
        let focus = take_own::<FocusDiff>(cx).is_some_and(|f| f.0);
        match shown {
            Some(Doc::File(loc)) => {
                if let Some(Shown::File(view)) = &self.shown {
                    view.update(cx, |v, cx| v.show(loc, window, cx));
                } else {
                    let viewer = cx.entity_id();
                    let read_only = self.read_only;
                    let view = cx.new(|cx| FileView::new(viewer, loc, read_only, window, cx));
                    self.shown = Some(Shown::File(view));
                }
            }
            Some(Doc::Diff(doc)) => {
                // One view for every diff, so the last one stays until the next has loaded.
                let view = match self.shown.take() {
                    Some(Shown::Diff(view)) => {
                        view.update(cx, |v, cx| v.show(doc, cx));
                        view
                    }
                    other => {
                        let left = match other {
                            Some(Shown::File(file)) => file.read(cx).leaving(cx),
                            _ => None,
                        };
                        if let Some((scope, prev, line)) = left {
                            kernel::nav::remember_line(cx, &scope, &prev, line);
                        }
                        cx.new(|cx| {
                            DiffView::new(
                                doc,
                                DiffOptions {
                                    in_tab: true,
                                    ..DiffOptions::default()
                                },
                                cx,
                            )
                        })
                    }
                };
                // A show asking for focus wins over one in the same frame that does not.
                if focus {
                    let viewer = cx.entity_id();
                    let since = crate::window::Since::now(window, cx);
                    view.update(cx, |v, _| v.focus_viewer = Some((viewer, since)));
                }
                self.shown = Some(Shown::Diff(view));
            }
            _ => return,
        }
        self.raise(cx);
        cx.notify();
    }
}

impl Render for Viewer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.shown {
            Some(Shown::File(view)) => view.clone().into_any_element(),
            Some(Shown::Diff(view)) => view.clone().into_any_element(),
            None => div().into_any_element(),
        }
    }
}

/// Whether Show Diff has a selected change or a visible repository file.
pub(super) fn can_diff_shown(window: Option<&Window>, cx: &App) -> bool {
    if window.is_some_and(|w| changes::selected_diff(w, cx).is_some()) {
        return true;
    }
    matches!(
        Workspace::get(cx).shown(),
        Some(doc @ Doc::File(_)) if super::shown_on_screen(doc, window, cx)
    )
}

/// Show Diff: the selected change, or the shown file against its ref, or against HEAD from where
/// the status says it was.
pub(super) fn diff_shown(window: &mut Window, cx: &mut App) {
    if let Some((doc, from_changes)) = changes::selected_diff(window, cx) {
        if from_changes {
            return super::api::show_companion_diff(doc, false, window, cx);
        }
        return show_diff(cx, doc, false);
    }
    let Some(Doc::File(loc)) = Workspace::get(cx).shown().cloned() else {
        return;
    };
    let unread = Repo::get(cx, &loc.repo).is_some_and(|r| r.status.is_none());
    if loc.rev.is_some() || !unread {
        return diff_of(&loc, cx);
    }
    let (scope, session) = {
        let w = Workspace::get(cx);
        (w.scope().id().clone(), w.session_id().to_owned())
    };
    let read = invalidate::status_in(cx, &scope, &loc.repo);
    crate::spawn_window(window, cx, async move |cx| {
        read.await;
        _ = cx.update(|window, cx| {
            let same = {
                let w = Workspace::get(cx);
                w.scope().id() == &scope
                    && w.session_id() == session
                    && matches!(
                        w.shown(),
                        Some(doc @ Doc::File(now))
                            if *now == loc && super::shown_on_screen(doc, Some(window), cx)
                    )
            };
            if same {
                diff_of(&loc, cx);
            }
        });
    })
    .detach();
}

fn diff_of(loc: &Location, cx: &mut App) {
    let (left, orig_path) = match &loc.rev {
        Some(rev) => (Side::Rev { rev: rev.clone() }, None),
        None => {
            let changes = Repo::get(cx, &loc.repo).and_then(|r| Some(&r.status()?.changes[..]));
            let change = changes.and_then(|c| c.iter().find(|c| c.path == loc.path));
            (Side::Head, change.and_then(|c| c.orig_path.clone()))
        }
    };
    let doc = DiffDoc {
        repo: loc.repo.clone(),
        path: loc.path.clone(),
        orig_path,
        left,
        right: Side::Worktree,
    };
    show_diff(cx, doc, false);
}

pub(super) fn is_single_repo(scope: &ScopeId, repo: &str, cx: &App) -> bool {
    let w = Workspace::get(cx);
    w.scope().id() == scope && matches!(w.session_repos(), [only] if only.path == repo)
}

/// Files and diffs: they share the center's preview tab, whose viewer shows the next in place.
pub struct ViewerDocs;

impl DocKind for ViewerDocs {
    /// Markdown files are Docs; other files and diffs are Code.
    fn view(&self, doc: &mut Doc, read_only: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let v = cx.new(Viewer::new);
        v.update(cx, |v, cx| {
            v.read_only = read_only;
            v.show(Some(doc.clone()), window, cx)
        });
        v.into()
    }

    fn id(&self, doc: &Doc) -> SharedString {
        match doc {
            Doc::File(l) => format!("doc.file.{}", l.path).into(),
            Doc::Diff(d) => format!("doc.diff.{}", d.path).into(),
            _ => unreachable!(),
        }
    }

    fn title(&self, doc: &Doc, _: Option<&AnyView>, _: &App) -> SharedString {
        match doc {
            Doc::File(l) => base_name(&l.path).to_string().into(),
            Doc::Diff(d) => format!("{} (diff)", base_name(&d.path)).into(),
            _ => unreachable!(),
        }
    }

    fn closing(&self, doc: &Doc, scope: &ScopeId, _: &str, cx: &mut App) {
        if let Doc::File(loc) = doc
            && loc.rev.is_none()
        {
            let scope = scope.clone();
            let path = crate::util::checkout_path(&loc.repo, &loc.path);
            cx.defer(move |cx| super::result::forget_file(&scope, &path, cx));
        }
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<Viewer>() {
            v.read(cx).raise(cx);
        }
        if let Some(focus) = self.input_focus(view, cx) {
            window.focus(&focus, cx);
        }
    }

    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<gpui_kit::FocusHandle> {
        let viewer = view.clone().downcast::<Viewer>().ok()?;
        match &viewer.read(cx).shown {
            Some(Shown::File(file)) => file.read(cx).input_focus(cx),
            _ => None,
        }
    }

    fn unsaved(&self, view: &AnyView, cx: &App) -> bool {
        let Ok(v) = view.clone().downcast::<Viewer>() else {
            return false;
        };
        matches!(&v.read(cx).shown, Some(Shown::File(f)) if f.read(cx).unsaved(cx))
    }

    fn runs(&self, view: &AnyView, cx: &App) -> bool {
        let Ok(v) = view.clone().downcast::<Viewer>() else {
            return false;
        };
        matches!(&v.read(cx).shown, Some(Shown::File(f)) if f.read(cx).runs(cx))
    }

    fn draft(&self, view: &AnyView, cx: &App) -> Option<(PathBuf, Draft)> {
        let v = view.clone().downcast::<Viewer>().ok()?;
        match &v.read(cx).shown {
            Some(Shown::File(f)) => f.read(cx).draft(cx),
            _ => None,
        }
    }

    fn discard(&self, view: &AnyView, cx: &mut App) -> Task<()> {
        let file = view
            .clone()
            .downcast::<Viewer>()
            .ok()
            .and_then(|v| match &v.read(cx).shown {
                Some(Shown::File(file)) => Some(file.clone()),
                _ => None,
            });
        file.map_or_else(|| Task::ready(()), |f| f.update(cx, |f, cx| f.discard(cx)))
    }

    fn save(&self, view: &AnyView, _: &mut Window, cx: &mut App) -> Task<bool> {
        let file = view
            .clone()
            .downcast::<Viewer>()
            .ok()
            .and_then(|v| match &v.read(cx).shown {
                Some(Shown::File(file)) => Some(file.clone()),
                _ => None,
            });
        file.map_or_else(|| Task::ready(true), |f| f.update(cx, |f, cx| f.save(cx)))
    }

    fn position(&self, view: &AnyView, cx: &App) -> Option<ViewPosition> {
        let viewer = view.clone().downcast::<Viewer>().ok()?;
        match &viewer.read(cx).shown {
            Some(Shown::File(file)) => file.read(cx).position(cx),
            _ => None,
        }
    }

    fn restore_position(&self, view: &AnyView, at: ViewPosition, cx: &mut App) {
        if let Ok(viewer) = view.clone().downcast::<Viewer>()
            && let Some(Shown::File(file)) = &viewer.read(cx).shown
        {
            file.clone().update(cx, |file, _| file.restore(at));
        }
    }

    fn removed(&self, view: &AnyView, _: &mut Window, cx: &mut App) {
        let left = view.clone().downcast::<Viewer>().ok().and_then(|viewer| {
            match &viewer.read(cx).shown {
                Some(Shown::File(file)) => file.read(cx).leaving(cx),
                _ => None,
            }
        });
        if let Some((scope, prev, line)) = left {
            kernel::nav::remember_line(cx, &scope, &prev, line);
        }
    }

    /// A file at another line.
    fn same(&self, a: &Doc, b: &Doc) -> bool {
        match (a, b) {
            (Doc::File(a), Doc::File(b)) => {
                (&a.repo, &a.rev, &a.path) == (&b.repo, &b.rev, &b.path)
            }
            _ => a == b,
        }
    }

    fn preview(&self) -> bool {
        true
    }

    fn replace(
        &self,
        view: &AnyView,
        old: &Doc,
        new: &Doc,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Ok(v) = view.clone().downcast::<Viewer>() else {
            return false;
        };
        let file = matches!(new, Doc::File(_) | Doc::Diff(_));
        if file {
            if !self.same(old, new)
                && let Doc::File(loc) = old
                && loc.rev.is_none()
            {
                let scope = Workspace::get(cx).scope().id().clone();
                let path = crate::util::checkout_path(&loc.repo, &loc.path);
                cx.defer(move |cx| super::result::forget_file(&scope, &path, cx));
            }
            v.update(cx, |v, cx| v.show(Some(new.clone()), window, cx));
        }
        file
    }
}
