//! A tab's file or diff.

use std::path::PathBuf;

use detached_core::drafts::Draft;
use gpui_kit::base::{ObservedElement, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Div, Entity, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder,
};

use super::api::{DiffDoc, DiffOptions, DiffView, Side, show_diff};
use super::changes;
use super::file::FileView;
use crate::actions::{Group, Registration, register};
use crate::dock::{DocKind, ViewPosition};
use crate::util::{base_name, dir_name};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use ui::{self, text, theme};

/// Set by `show_diff`, read by the next show.
pub(super) struct FocusDiff(pub(super) bool);

impl Global for FocusDiff {}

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

impl Viewer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let none = |_: &mut Window, _: &mut App| {};
        let actions = vec![
            // The views register their own; these keep the keys quiet when nothing takes them.
            register(cx, "diff.next", "Next Change", Group::Diff, none),
            register(cx, "diff.prev", "Previous Change", Group::Diff, none),
            register(cx, "editor.gotoLine", "Go to Line", Group::Navigate, none),
            crate::actions::register_when(
                cx,
                "markdown.preview",
                "Toggle Markdown Preview",
                Group::View,
                |_| false,
                none,
            ),
            register(cx, "file.save", "Save", Group::View, none),
            register(cx, "diff.show", "Show Diff", Group::Diff, diff_shown),
        ];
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
        let focus = cx.try_global::<FocusDiff>().is_some_and(|f| f.0);
        cx.set_global(FocusDiff(false));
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
                    _ => cx.new(|cx| DiffView::new(doc, DiffOptions::default(), cx)),
                };
                // A show asking for focus wins over one in the same frame that does not.
                if focus {
                    let viewer = cx.entity_id();
                    view.update(cx, |v, _| v.focus_viewer = Some(viewer));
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

/// Show Diff: the selected change, or the shown file against its ref, or against HEAD from where
/// the status says it was.
fn diff_shown(window: &mut Window, cx: &mut App) {
    if let Some((doc, from_changes)) = changes::selected_diff(window, cx) {
        if from_changes {
            return super::api::show_companion_diff(doc, false, window, cx);
        }
        return show_diff(cx, doc, false);
    }
    let Some(Doc::File(loc)) = Workspace::get(cx).shown() else {
        return;
    };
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

/// Slim `repo / dir / name` header shared by file and diff viewers.
pub(super) fn header(
    path: &str,
    repo: impl Into<SharedString>,
    show_repo: bool,
    extra: Option<AnyElement>,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    let name: SharedString = base_name(path).to_string().into();
    let dir: SharedString = dir_name(path).to_string().into();
    let repo: SharedString = repo.into();
    let full_tip: SharedString = if repo.is_empty() || std::path::Path::new(path).is_absolute() {
        path.to_string().into()
    } else {
        format!("{repo} / {path}").into()
    };
    let tip = |text: SharedString| {
        move |window: &mut Window, cx: &mut App| {
            let t = text.clone();
            Tooltip::element(move |_, _| t.clone().test_text(t.clone())).build(window, cx)
        }
    };
    let sep = || div().flex_none().text_color(t.muted).child("/");
    let muted = |id: &'static str, s: SharedString, hint: SharedString| {
        div()
            .id(id)
            .aria_label(s.clone())
            .min_w_0()
            .map(|mut d| {
                // Folder and repo give way before the filename.
                d.style().flex_shrink = Some(3.);
                d
            })
            .truncate()
            .text_color(t.muted)
            .tooltip(tip(hint))
            .test_support()
            .child(s)
    };
    let show_repo = show_repo && !repo.is_empty();
    let show_dir = !dir.is_empty();
    let name_tip = full_tip.clone();
    ui::band(div(), cx)
        .id("viewer.header")
        .test_support()
        .flex()
        .flex_none()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap(ui::space::SM)
        .h(ui::theme::control::height() + ui::space::XS)
        .px(ui::space::LG)
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(ui::space::XS)
                .overflow_hidden()
                .text_size(text::small())
                .when(show_repo, |d| {
                    d.child(muted("viewer.repo", repo.clone(), repo.clone()))
                        .child(sep())
                })
                .when(show_dir, |d| {
                    d.child(muted("viewer.dir", dir, full_tip.clone()))
                        .child(sep())
                })
                .child(
                    div()
                        .id("viewer.name")
                        .aria_label(name.clone())
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(tip(name_tip))
                        .test_support()
                        .child(name),
                )
                .children(extra),
        )
}

pub(super) fn markdown_toggle(
    on: bool,
    change: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    ui::segmented(
        "viewer.md",
        &[(false, "Source"), (true, "Preview")],
        on,
        change,
        cx,
    )
    .flex_none()
}

pub(super) fn conflict_bar(cx: &App) -> impl IntoElement {
    let t = theme(cx);
    let text = "This file has merge conflicts.";
    div()
        .id("viewer.conflict")
        .test_support()
        .aria_label(text)
        .flex()
        .flex_none()
        .items_center()
        .gap(ui::space::MD)
        .px(ui::space::XL)
        .py(ui::space::SM)
        .bg(t.conflict.opacity(0.14))
        .border_b_1()
        .border_color(t.line)
        .child(text)
}

/// Files and diffs: they share the center's preview tab, whose viewer shows the next in place.
pub struct ViewerDocs;

impl DocKind for ViewerDocs {
    /// Markdown files are Docs; other files and diffs are Code.
    fn category(&self, doc: &Doc) -> &'static str {
        let md = |p: &str| {
            [".md", ".mdx", ".markdown"]
                .iter()
                .any(|x| p.to_lowercase().ends_with(x))
        };
        match doc {
            Doc::File(l) if md(&l.path) => "docs",
            _ => "code",
        }
    }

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
        _: &Doc,
        new: &Doc,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Ok(v) = view.clone().downcast::<Viewer>() else {
            return false;
        };
        let file = matches!(new, Doc::File(_) | Doc::Diff(_));
        if file {
            v.update(cx, |v, cx| v.show(Some(new.clone()), window, cx));
        }
        file
    }
}
