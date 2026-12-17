//! Merge requests, pipelines and job logs.

mod ansi;
mod badge;
mod chip;
mod job_log;
mod merge;
mod mr;
mod mr_list;
mod mr_page;
mod pipelines;
mod screens;
mod thread;

use detached_core::error::Result;
use detached_core::types::PipelineStatus;
use gpui_kit::base::{ObservedElement, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Div, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
};

pub use badge::PipelineBadge;
pub use chip::{MrChip, create_mr_for};
pub use job_log::JobLog;
pub(crate) use mr::{bare_title, number, show_mr};
pub use mr_list::MrList;
pub use mr_page::MrPage;
pub use pipelines::Pipelines;

use crate::actions::{self, Group, Registration};
use crate::dock::{self, AppSpec, DocKind};
use crate::settings;
use crate::shell::{self, TopBar};
use crate::util::{first_line, now};
use kernel::activity::{Activity, Level, Notice};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::page::labeled;
use ui::{self, theme};

pub fn register(cx: &mut App) -> Vec<Registration> {
    let mrs = AppSpec {
        name: "mrs",
        id: "tool.MRs",
        title: "Merge Requests",
        action: Some("panel.mergeRequests"),
        view: |w, cx| cx.new(|cx| MrList::new(w, cx)).into(),
        shown: None,
        repo: Some(|v, cx| {
            v.clone()
                .downcast::<MrList>()
                .ok()?
                .read(cx)
                .picked_repo(cx)
        }),
    };
    let pipelines = AppSpec {
        name: "pipelines",
        id: "bottom.Pipelines",
        title: "Pipelines",
        action: Some("panel.pipelines"),
        view: |w, cx| cx.new(|cx| Pipelines::new(None, None, false, w, cx)).into(),
        shown: None,
        repo: Some(|v, cx| {
            v.clone()
                .downcast::<Pipelines>()
                .ok()?
                .read(cx)
                .picked_repo(cx)
        }),
    };
    dock::register_app(cx, mrs);
    dock::register_app(cx, pipelines);
    dock::register_doc(cx, "mr", MrDocs);
    dock::register_doc(cx, "job", JobDocs);
    shell::top_bar(cx, TopBar::Center, 0, |w, cx| {
        cx.new(|cx| MrChip::new(w, cx)).into()
    });
    shell::top_bar(cx, TopBar::Center, 1, |w, cx| {
        cx.new(|cx| PipelineBadge::new(w, cx)).into()
    });
    vec![
        actions::register(
            cx,
            "panel.mergeRequests",
            "Merge Requests",
            Group::View,
            screens::toggle_mrs,
        ),
        actions::register(
            cx,
            "panel.pipelines",
            "Pipelines",
            Group::View,
            screens::toggle_pipelines,
        ),
    ]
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

pub fn glyph(s: &PipelineStatus) -> &'static str {
    use PipelineStatus::*;
    match s {
        Success => "✓",
        Failed => "✕",
        Running => "●",
        Pending => "○",
        Manual => "▶",
        Canceled => "⊘",
        Skipped => "»",
    }
}

pub fn color(s: &PipelineStatus, cx: &App) -> Hsla {
    use PipelineStatus::*;
    let t = theme(cx);
    match s {
        Success => t.success,
        Failed => t.error,
        Running => t.accent,
        Pending => t.warning,
        Manual | Canceled | Skipped => t.muted,
    }
}

pub(crate) fn name(s: &PipelineStatus) -> String {
    format!("{s:?}").to_lowercase()
}

/// `Ns`, `Mm SSs` or `Hh MMm`; empty for None.
pub fn took(secs: Option<u64>) -> String {
    let Some(secs) = secs else {
        return String::new();
    };
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m {s:02}s"),
        _ => format!("{h}h {m:02}m"),
    }
}

fn action_notice<T>(result: &Result<T>, success: &str, failure: &str, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| match result {
        Ok(_) => a.say(success, false, cx),
        Err(error) => {
            a.notify(
                Notice {
                    level: Level::Error,
                    title: failure.into(),
                    body: Some(error.to_string()),
                    ..Notice::default()
                },
                cx,
            );
        }
    });
}

/// A tooltip whose text is also recorded for UI tests.
fn tooltip(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> AnyView {
    let text = text.into();
    Tooltip::element(move |_, _| text.clone().test_text(text.clone())).build(window, cx)
}

/// An element tests find by `id` and read by `label`.
fn labelled(id: &'static str, label: impl Into<SharedString>) -> ObservedElement<Stateful<Div>> {
    div().id(id).test_support().aria_label(label)
}

/// A line of text in place of content.
fn note(id: &'static str, text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    labeled(id, text)
        .px(ui::space::XL)
        .py(ui::space::LG)
        .text_color(color)
        .into_any_element()
}

/// Why a repo's forge view is empty, and the way to Settings.
fn setup_note(
    id: &'static str,
    button: &'static str,
    text: String,
    repo: String,
    cx: &App,
) -> AnyElement {
    labelled(id, text.clone())
        .flex()
        .flex_col()
        .items_start()
        .gap(ui::space::MD)
        .px(ui::space::XL)
        .py(ui::space::LG)
        .child(div().text_color(theme(cx).muted).child(text))
        .child(
            ui::button(button, "Open Settings", cx)
                .test_support()
                .on_hint_click(move |_, _, cx| {
                    settings::open_repo(cx, "repository", repo.clone());
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn took_formats_durations() {
        let got = [None, Some(0), Some(59), Some(65), Some(3600 + 125)].map(took);
        assert_eq!(got, ["", "0s", "59s", "1m 05s", "1h 02m"]);
    }
}
