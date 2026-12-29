//! Merge requests, pipelines and job logs.

mod ansi;
mod api;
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
use detached_core::said::{Refusal, Setup};
use gpui_kit::{
    AnyView, App, AppContext, Div, IntoElement, ParentElement, SharedString, Styled, Window, div,
};
use kit::basis::{column, row, small};
use kit::controls::{Button, button};
use kit::patterns::{Empty, empty};
use kit::tokens::{space, width};

use crate::actions::{self, Registration};
use crate::dock::{self, DocKind};
use crate::pages::{self, PageSpec, Place};
use crate::panel::{self, Shelf, ToolSpec};
use crate::settings;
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
        shown: None,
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
        shown: None,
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
    dock::register_doc(cx, "mr", MrDocs);
    dock::register_doc(cx, "job", JobDocs);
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
        actions::register(cx, "pipeline.run", |w, cx| {
            dock::with_active_repo("Run Pipeline", run_pipeline, w, cx)
        }),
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
        let base = named.unwrap_or_else(|| format!("!{number}"));
        let w = Workspace::get(cx);
        if w.session_repos().len() >= 2 {
            format!("{} · {base}", w.name_of(repo)).into()
        } else {
            base.into()
        }
    }

    fn activated(&self, view: &AnyView, _: &mut Window, cx: &mut App) {
        if let Ok(mr) = view.clone().downcast::<MrPage>() {
            mr.read(cx).raise(cx);
        }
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

    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::Job {
            repo, project, id, ..
        } = doc
        else {
            unreachable!()
        };
        format!("doc.job.{repo}.{}:{}.{id}", project.host, project.path).into()
    }

    fn title(&self, doc: &Doc, _: Option<&AnyView>, _: &App) -> SharedString {
        let Doc::Job { name, .. } = doc else {
            unreachable!()
        };
        name.clone().into()
    }

    fn replace(&self, view: &AnyView, old: &Doc, new: &Doc, _: &mut Window, cx: &mut App) -> bool {
        if old == new
            && let Ok(log) = view.clone().downcast::<JobLog>()
        {
            log.update(cx, |log, cx| log.start(cx));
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

/// Which of the repositories that cannot be read to tell of, with the reason: one that can be
/// mended, when there is any.
fn to_mend(troubles: impl Iterator<Item = (String, Setup)>) -> Option<(String, Setup)> {
    troubles.min_by_key(|(_, problem)| matches!(problem, Setup::NoRemote(_)))
}

/// Why a forge view is empty, and the way to Settings; `name` is the repository's, in a view of
/// several.
fn setup_empty((repo, problem): (String, Setup), name: Option<&str>, what: &str) -> Empty {
    let none = matches!(problem, Setup::NoAccount(_));
    let alone = matches!(problem, Setup::NoRemote(_));
    let text = match name {
        Some(name) if none => format!("Connect GitLab or GitHub to see {what} of {name}"),
        None if none => format!("Connect GitLab or GitHub to see {what}"),
        Some(_) if alone => "No repository here has a remote on GitLab or GitHub".into(),
        Some(name) => format!("{name}: {problem}"),
        None => problem.into(),
    };
    let words = if none { "Connect…" } else { "Settings…" };
    let connect = button("forge.connect", words).on_click(move |_, _, cx| match none {
        true => settings::open(cx, "accounts"),
        false => settings::open_project(cx, repo.clone()),
    });
    match alone {
        true => empty(text),
        false => empty(text).button(connect),
    }
}

pub(super) fn is_login(error: &str) -> bool {
    matches!(Refusal::from(error), Refusal::Login(_))
        || error
            .split_once(": ")
            .is_some_and(|(_, rest)| matches!(Refusal::from(rest), Refusal::Login(_)))
}

pub(super) fn note_login(scope: &ScopeId, error: &str, cx: &mut App) {
    if is_login(error) {
        settings::mark_token_refused(scope, cx);
    }
}

pub(super) fn error_action(id: &'static str, error: &str, retry: Button) -> Button {
    if is_login(error) {
        button(id, "Open Accounts").on_click(|_, _, cx| settings::open(cx, "accounts"))
    } else {
        retry
    }
}
