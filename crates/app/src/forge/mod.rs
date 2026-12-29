//! Merge requests, pipelines and job logs.

mod ansi;
mod api;
mod bare;
mod chip;
mod job_log;
mod merge;
mod mr;
mod mr_council;
mod mr_list;
mod mr_page;
mod pipelines;
mod request;
mod runs;
mod thread;

pub use api::*;

use detached_core::error::Error;
use detached_core::said::Refusal;
use gpui_kit::{
    AnyView, App, AppContext, Div, FocusHandle, Focusable, IntoElement, ParentElement,
    SharedString, Styled, Window, div,
};
use kit::basis::{column, row, small};
use kit::controls::{Button, button};
use kit::tokens::{space, width};

use crate::actions::{self, Registration};
use crate::dock::{self, DocKind, active_repo, register_doc, register_show_mr};
use crate::pages::{self, PageSpec, Place};
use crate::panel::{self, Shelf, ToolSpec};
use crate::util::now;
use crate::window::{self, Foot};
use kernel::activity::{Level, Notice};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::workspace::Workspace;

pub fn register(cx: &mut App) -> Vec<Registration> {
    let mrs = ToolSpec {
        name: "mrs",
        id: "tool.MRs",
        title: "Merge requests",
        icon: kit::basis::Icon::Mr,
        shelf: Shelf::Add(90),
        action: Some("panel.mergeRequests"),
        badge: None,
        view: |w, cx| cx.new(|cx| MrList::new(w, cx)).into(),
        keys: None,
        repo: Some(mrs_repo),
    };
    let pipelines = ToolSpec {
        name: "pipelines",
        id: "bottom.Pipelines",
        title: "Pipelines",
        icon: kit::basis::Icon::Pipeline,
        shelf: Shelf::Add(30),
        action: Some("panel.pipelines"),
        badge: None,
        view: |w, cx| cx.new(|cx| Pipelines::new(None, None, false, w, cx)).into(),
        keys: None,
        repo: Some(pipelines_repo),
    };
    panel::register_tool(cx, mrs);
    panel::register_tool(cx, pipelines);
    pages::register(
        cx,
        PageSpec {
            id: pages::MERGE_REQUEST.into(),
            title: "Merge request".into(),
            icon: kit::basis::Icon::Mr,
            place: Place::Hidden,
            badge: None,
            view: mr::page_view,
            whole: false,
            floats: false,
        },
    );
    pages::picks_repo(cx, pages::MERGE_REQUESTS, mrs_repo);
    pages::picks_repo(cx, pages::PIPELINES, pipelines_repo);
    pages::focuses(cx, pages::MERGE_REQUESTS, pages::focus_for::<MrList>);
    pages::focuses(cx, pages::PIPELINES, pages::focus_for::<Pipelines>);
    crate::seen::on::<MrList>(MrList::set_seen, cx);
    crate::seen::on::<Pipelines>(Pipelines::set_seen, cx);
    crate::seen::on::<MrPage>(MrPage::set_seen, cx);
    crate::seen::on::<JobLog>(JobLog::set_seen, cx);
    pages::on_shown(cx, pages::MERGE_REQUEST, |view, _, cx| {
        if let Ok(mr) = view.clone().downcast::<MrPage>() {
            mr.update(cx, |mr, cx| mr.shown(cx));
        }
    });
    register_doc(cx, "mr", MrDocs);
    register_doc(cx, "job", JobDocs);
    register_doc(cx, "check-log", JobDocs);
    register_show_mr(cx, mr::show_mr);
    window::foot(cx, Foot::Center, 0, |w, cx| {
        cx.new(|cx| MrChip::new(w, cx)).into()
    });
    vec![
        actions::register(cx, "panel.mergeRequests", |w, cx| {
            pages::over(pages::Page::new(pages::MERGE_REQUESTS), w, cx)
        }),
        actions::register(cx, "panel.pipelines", |w, cx| {
            pages::over(pages::Page::new(pages::PIPELINES), w, cx)
        }),
        actions::register_when(
            cx,
            "pipeline.run",
            |cx| active_repo(cx).is_some() || !Workspace::get(cx).session_repos().is_empty(),
            |w, cx| dock::with_active_repo("Run Pipeline", run_pipeline, w, cx),
        ),
    ]
}

fn mrs_repo(view: &AnyView, cx: &App) -> Option<String> {
    let list = view.clone().downcast::<MrList>().ok()?;
    list.read(cx).picked_repo(cx)
}

fn pipelines_repo(view: &AnyView, cx: &App) -> Option<String> {
    let list = view.clone().downcast::<Pipelines>().ok()?;
    list.read(cx).picked_repo(cx)
}

/// Asks what to run in `repo`: on the floating or open Pipelines page, else in the panel.
fn run_pipeline(repo: String, window: &mut Window, cx: &mut App) {
    let page = pages::floating_view::<Pipelines>(pages::PIPELINES, window, cx).or_else(|| {
        pages::is_open(pages::PIPELINES, window, cx)
            .then(|| pages::view(window, cx)?.downcast::<Pipelines>().ok())
            .flatten()
    });
    if let Some(view) = page.or_else(|| dock::open_view::<Pipelines>("pipelines", window, cx)) {
        view.update(cx, |p, cx| p.open_run_for(Some(repo), window, cx));
    }
}

/// An MR's page.
struct MrDocs;

impl DocKind for MrDocs {
    fn view(&self, doc: &mut Doc, read_only: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Mr { repo, number } = doc.clone() else {
            unreachable!()
        };
        cx.new(|cx| MrPage::new(repo, number, read_only, window, cx))
            .into()
    }

    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::Mr { repo, number } = doc else {
            unreachable!()
        };
        format!("doc.mr.{repo}.{number}").into()
    }

    fn title(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> SharedString {
        let Doc::Mr { repo, number } = doc else {
            unreachable!()
        };
        let page = view.and_then(|v| v.clone().downcast::<MrPage>().ok());
        let named = page.and_then(|p| p.read(cx).title());
        let w = Workspace::get(cx);
        let base = named.unwrap_or_else(|| mr::number_in(w.scope().id(), repo, *number, cx));
        if w.session_repos().len() >= 2 {
            format!("{} · {base}", w.name_of(repo)).into()
        } else {
            base.into()
        }
    }

    fn activated(&self, view: &AnyView, _: &mut Window, cx: &mut App) {
        if let Ok(mr) = view.clone().downcast::<MrPage>() {
            mr.update(cx, |mr, cx| {
                mr.raise(cx);
                mr.shown(cx);
            });
        }
    }

    fn set_visible(&self, view: &AnyView, visible: bool, cx: &mut App) {
        crate::seen::tell(view, visible, cx);
    }

    fn replace(&self, view: &AnyView, old: &Doc, new: &Doc, _: &mut Window, cx: &mut App) -> bool {
        old == new
            && view
                .clone()
                .downcast::<MrPage>()
                .is_ok_and(|mr| mr.read(cx).matches_remote(cx))
    }
}

/// A job's log.
struct JobDocs;

impl DocKind for JobDocs {
    fn view(&self, doc: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        cx.new(|cx| JobLog::new(doc.clone(), cx)).into()
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Some(focus) = self.input_focus(view, cx) {
            window.focus(&focus, cx);
        }
    }

    fn set_visible(&self, view: &AnyView, visible: bool, cx: &mut App) {
        crate::seen::tell(view, visible, cx);
    }

    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<FocusHandle> {
        Some(view.clone().downcast::<JobLog>().ok()?.focus_handle(cx))
    }

    fn id(&self, doc: &Doc) -> SharedString {
        match doc {
            Doc::Job {
                repo, project, id, ..
            } => format!("doc.job.{repo}.{}:{}.{id}", project.host, project.path).into(),
            Doc::CheckLog { repo, id, .. } => format!("doc.check-log.{repo}.{id}").into(),
            _ => unreachable!(),
        }
    }

    fn title(&self, doc: &Doc, _: Option<&AnyView>, _: &App) -> SharedString {
        match doc {
            Doc::Job { name, .. } | Doc::CheckLog { name, .. } => name.clone().into(),
            _ => unreachable!(),
        }
    }

    fn replace(&self, view: &AnyView, old: &Doc, new: &Doc, _: &mut Window, cx: &mut App) -> bool {
        if old == new
            && let Ok(log) = view.clone().downcast::<JobLog>()
        {
            log.update(cx, |log, cx| log.reopen(cx));
        }
        old == new
    }

    /// A job with a new name.
    fn same(&self, a: &Doc, b: &Doc) -> bool {
        match (a, b) {
            (
                Doc::Job {
                    repo, project, id, ..
                },
                Doc::Job {
                    repo: r,
                    project: p,
                    id: i,
                    ..
                },
            ) => (repo, project, id) == (r, p, i),
            (Doc::CheckLog { repo, id, .. }, Doc::CheckLog { repo: r, id: i, .. }) => {
                (repo, id) == (r, i)
            }
            _ => a == b,
        }
    }
}

/// Says a failure whose place has closed.
fn failed(title: &str, error: &Error, cx: &mut App) {
    let notice = Notice {
        level: Level::Error,
        title: title.into(),
        body: Some(error.to_string()),
        ..Notice::default()
    };
    kernel::activity::notify(notice, cx);
}

/// A field of a form under its name.
fn named(name: &'static str, field: impl IntoElement) -> impl IntoElement {
    column()
        .gap(space::XS)
        .child(small(name).dim())
        .child(field)
}

fn framed(inner: impl IntoElement) -> Div {
    let inner = div().w_full().min_w_0().max_w(width::page()).child(inner);
    row().w_full().justify_center().px(space::XL).child(inner)
}

pub(super) fn is_login(error: &str) -> bool {
    matches!(Refusal::from(error), Refusal::Login(_))
        || error
            .split_once(": ")
            .is_some_and(|(_, rest)| matches!(Refusal::from(rest), Refusal::Login(_)))
}

pub(super) fn note_login(scope: &ScopeId, error: &str, cx: &mut App) {
    if is_login(error) {
        crate::settings::mark_token_refused(scope, cx);
    }
}

pub(super) fn error_action(id: &'static str, error: &str, retry: Button) -> Button {
    if is_login(error) {
        button(id, "Open Accounts").on_click(|_, _, cx| crate::settings::open(cx, "accounts"))
    } else {
        retry
    }
}
