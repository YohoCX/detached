mod api;
mod fix;
pub mod flow;
mod list;
pub mod live;
mod outcome;
mod round;
mod stats;
mod task;
pub mod timeline;

pub use api::*;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClickEvent, Context, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use kernel::calls::ScopeId;
use kernel::council::Rounds;
use kernel::doc::{DiffDoc, Doc};
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use crate::dock::{self, DocKind};
use crate::files::{DiffOptions, DiffView, Side};
use crate::panel::{self, Shelf, ToolSpec};
use ui::key_hints::HintClick;
use ui::theme::{GAP, space, text};
use ui::{self, theme};

pub fn register(cx: &mut App) {
    panel::register_tool(
        cx,
        ToolSpec {
            name: "council",
            id: "tab.council",
            title: "Council",
            icon: kit::basis::Icon::Conductor,
            shelf: Shelf::Add(40),
            action: None,
            badge: None,
            view: |_, cx| cx.new(list::List::new).into(),
            shown: None,
            repo: Some(|v, cx| {
                v.clone()
                    .downcast::<list::List>()
                    .ok()?
                    .read(cx)
                    .repo
                    .clone()
            }),
        },
    );
    dock::register_doc(cx, "council", round::CouncilDocs);
    dock::register_doc(cx, "council-task", task::TaskDocs);
    dock::register_doc(cx, "council-stats", stats::StatsDocs);
    crate::files::register_plan_council(
        |scope, repo, path, window, cx| {
            open_form(scope, repo, Prefill::Document(path), window, cx);
        },
        cx,
    );
}

fn count_badges(c: detached_core::council::Counts, cx: &App) -> impl IntoElement {
    div().flex().gap(GAP).children(
        [
            (c.critical, "C", theme(cx).error),
            (c.major, "M", theme(cx).warning),
            (c.minor, "m", theme(cx).accent),
        ]
        .into_iter()
        .filter(|(n, _, _)| *n > 0)
        .map(|(n, label, color)| ui::badge(format!("{n}{label}"), color, cx)),
    )
}

/// The second click of a confirm in place: `Cancel`, then `label` as the danger button `id`.
fn confirm(
    id: impl Into<gpui_kit::ElementId>,
    label: &'static str,
    cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    sure: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> gpui_kit::Div {
    div()
        .flex()
        .gap(space::SM)
        .child(
            ui::button("council.confirm.cancel", "Cancel", cx)
                .test_support()
                .on_hint_click(cancel),
        )
        .child(
            ui::danger_button(id, label, cx)
                .test_support()
                .on_hint_click(sure),
        )
}

fn severity(s: &str, cx: &App) -> gpui_kit::Hsla {
    match s {
        "critical" => theme(cx).error,
        "major" => theme(cx).warning,
        _ => theme(cx).accent,
    }
}

fn selection_key(scope: &kernel::calls::ScopeId, repo: &str, task: &str, round: &str) -> String {
    if scope.is_local() {
        format!("council.selection.{repo}.{task}.{round}")
    } else {
        scope.ui_key("council.selection", &[repo, task, round])
    }
}
