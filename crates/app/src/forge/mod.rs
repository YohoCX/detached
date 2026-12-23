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
mod runs;
mod thread;

pub use api::*;

use detached_core::error::Result;
use detached_core::types::PipelineStatus;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Div, Focusable, Hsla, IntoElement, ParentElement,
    SharedString, Styled, Window, div,
};
use kit::Tone;
use kit::basis::{column, row, small};
use kit::controls::button;
use kit::patterns::{Empty, empty};
use kit::tokens::{space, width};

use crate::actions::{self, Group, Registration};
use crate::dock::{self, DocKind};
use crate::pages;
use crate::panel::{self, Shelf, ToolSpec};
use crate::settings;
use crate::util::{first_line, now};
use crate::window::{self, Foot};
use kernel::activity::{Level, Notice};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use ui::page::labeled;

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
    pages::picks_repo(cx, pages::MERGE_REQUESTS, mrs_repo);
    pages::picks_repo(cx, pages::PIPELINES, pipelines_repo);
    dock::register_doc(cx, "mr", MrDocs);
    dock::register_doc(cx, "job", JobDocs);
    window::foot(cx, Foot::Center, 0, |w, cx| {
        cx.new(|cx| MrChip::new(w, cx)).into()
    });
    vec![
        actions::register(
            cx,
            "panel.mergeRequests",
            "Merge Requests",
            Group::View,
            |w, cx| open_list::<MrList>(pages::MERGE_REQUESTS, w, cx),
        ),
        actions::register(cx, "panel.pipelines", "Pipelines", Group::View, |w, cx| {
            open_list::<Pipelines>(pages::PIPELINES, w, cx)
        }),
        actions::register(
            cx,
            "pipeline.run",
            "Run Pipeline…",
            Group::Vcs,
            |w, cx| dock::with_active_repo("Run Pipeline", run_pipeline, w, cx),
        ),
    ]
}

/// Opens the page `id` with the keyboard in its list.
fn open_list<V: Focusable>(id: &'static str, window: &mut Window, cx: &mut App) {
    pages::open(id, window, cx);
    if let Some(Ok(list)) = pages::view(window, cx).map(|v| v.downcast::<V>()) {
        window.focus(&list.focus_handle(cx), cx);
    }
}

fn mrs_repo(view: &AnyView, cx: &App) -> Option<String> {
    let list = view.clone().downcast::<MrList>().ok()?;
    list.read(cx).picked_repo(cx)
}

fn pipelines_repo(view: &AnyView, cx: &App) -> Option<String> {
    let list = view.clone().downcast::<Pipelines>().ok()?;
    list.read(cx).picked_repo(cx)
}

/// Asks what to run in `repo`: on the page of pipelines when it is open, else in the panel.
fn run_pipeline(repo: String, window: &mut Window, cx: &mut App) {
    let page = pages::is_open(pages::PIPELINES, window, cx)
        .then(|| pages::view(window, cx)?.downcast::<Pipelines>().ok())
        .flatten();
    if let Some(view) = page.or_else(|| dock::open_view::<Pipelines>("pipelines", window, cx)) {
        view.update(cx, |p, cx| p.open_run_for(Some(repo), window, cx));
    }
}

/// An MR's page.
struct MrDocs;

impl DocKind for MrDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }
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
        let base = match page
            .as_ref()
            .and_then(|p| p.read(cx).title().map(first_line))
        {
            Some(t) => format!("!{number} {t}"),
            None => format!("!{number}"),
        };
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
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }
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

fn action_notice<T>(result: &Result<T>, success: &str, failure: &str, cx: &mut App) {
    match result {
        Ok(_) => kernel::activity::say(success, false, cx),
        Err(error) => {
            kernel::activity::notify(
                Notice {
                    level: Level::Error,
                    title: failure.into(),
                    body: Some(error.to_string()),
                    ..Notice::default()
                },
                cx,
            );
        }
    }
}

/// A line of text in place of content.
fn note(id: &'static str, text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    labeled(id, text)
        .px(ui::space::XL)
        .py(ui::space::LG)
        .text_color(color)
        .into_any_element()
}

fn pipeline_tone(s: &PipelineStatus) -> Tone {
    match s {
        PipelineStatus::Success => Tone::Good,
        PipelineStatus::Failed => Tone::Bad,
        PipelineStatus::Running => Tone::Runs,
        PipelineStatus::Pending | PipelineStatus::Manual => Tone::Waits,
        PipelineStatus::Canceled | PipelineStatus::Skipped => Tone::Dim,
    }
}

/// A field of a form under its name.
fn named(name: &'static str, field: impl IntoElement) -> impl IntoElement {
    column()
        .gap(space::XS)
        .child(small(name).dim())
        .child(field)
}

fn middle(inner: impl IntoElement) -> Div {
    let inner = div().w_full().min_w_0().max_w(width::page()).child(inner);
    row().w_full().justify_center().px(space::XL).child(inner)
}

/// Why a repo's forge view is empty, and the way to Settings.
fn setup_empty(repo: String, problem: String, what: &str, can_setup: bool) -> Empty {
    let text = match problem.starts_with("No account for ") {
        true => format!("Connect GitLab or GitHub to see {what}"),
        false => problem,
    };
    let connect = button("forge.connect", "Connect…").on_click(move |_, _, cx| {
        settings::open_repo(cx, "repository", repo.clone());
    });
    match can_setup {
        true => empty(text).button(connect),
        false => empty(text),
    }
}
