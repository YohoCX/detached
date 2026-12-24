mod api;
mod finding;
mod fix;
pub mod flow;
mod list;
pub mod live;
mod outcome;
mod owner;
mod round;
mod task;
pub mod timeline;

pub use api::*;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClickEvent, Context, ElementId, Entity,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use kernel::calls::ScopeId;
use kernel::council::Rounds;
use kernel::doc::Doc;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row};
use kit::controls::{Button, button};
use kit::tokens::space;

use crate::dock::{self, DocKind};
use crate::panel::{self, Shelf, ToolSpec};

pub fn register(cx: &mut App) {
    panel::register_tool(
        cx,
        ToolSpec {
            name: "council",
            id: "tab.council",
            title: "Council",
            icon: Icon::Conductor,
            shelf: Shelf::Hidden,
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
    crate::files::register_plan_council(
        |scope, repo, path, window, cx| {
            open_form(scope, repo, Prefill::Document(path), window, cx);
        },
        cx,
    );
}

/// The second click of a confirm in place: `Cancel`, then `label`.
fn confirm(
    id: impl Into<ElementId>,
    label: &'static str,
    cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    sure: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> [Button; 2] {
    [
        button("council.confirm.cancel", "Cancel")
            .quiet()
            .on_click(cancel),
        button(id, label).bad().on_click(sure),
    ]
}

/// "Plan review" for `plan-review`.
fn mode_name(mode: &str) -> String {
    capital(&mode.replace('-', " "))
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

fn selection_key(scope: &kernel::calls::ScopeId, repo: &str, task: &str, round: &str) -> String {
    if scope.is_local() {
        format!("council.selection.{repo}.{task}.{round}")
    } else {
        scope.ui_key("council.selection", &[repo, task, round])
    }
}
