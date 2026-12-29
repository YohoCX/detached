//! What other verticals and tests call on `forge`.

use detached_core::types::{MrState, PipelineStatus};
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use kit::basis::{Icon, spinner_in};
use kit::controls::{dot, tip};
use kit::tokens::ICON_SMALL;
use kit::{TestSupportExt, Tone};

pub(crate) use super::bare::{Bare, bare};
pub use super::chip::MrChip;
pub(crate) use super::chip::create_mrs_for;
pub use super::job_log::JobLog;
pub(crate) use super::merge::held;
pub(crate) use super::mr::{number, show_mr};
pub use super::mr_list::MrList;
pub use super::mr_page::MrPage;
pub use super::pipelines::Pipelines;
pub(crate) use super::request::{COMMIT, seen_key, seen_mrs, uncommitted};
pub(crate) use super::runs::{Runs, runs, watch_runs};

/// Shows the runs of `repo` alone.
pub(crate) fn show_runs(repo: String, window: &mut Window, cx: &mut App) {
    if let Some(view) = crate::dock::open_view::<Pipelines>("pipelines", window, cx) {
        view.update(cx, |p, cx| p.show_repo(repo, cx));
    }
}

/// How a merge request stands.
pub(super) fn state(s: &MrState) -> (&'static str, Tone) {
    match s {
        MrState::Open => ("Open", Tone::Runs),
        MrState::Merged => ("Merged", Tone::Good),
        MrState::Closed => ("Closed", Tone::Dim),
    }
}

/// The word for how a check or a pipeline stands.
pub(super) fn word(s: &PipelineStatus) -> &'static str {
    use PipelineStatus::*;
    match s {
        Success => "Passed",
        Failed => "Failed",
        Running => "Running",
        Pending => "Waiting",
        Manual => "Starts by hand",
        Cancelled => "Cancelled",
        Skipped => "Skipped",
    }
}

/// The same inside a sentence.
pub(crate) fn name(s: &PipelineStatus) -> String {
    word(s).to_lowercase()
}

/// Its mark, told apart by the shape too; the word is under the pointer.
pub(crate) fn mark(s: &PipelineStatus, cx: &App) -> AnyElement {
    mark_said(s, word(s).into(), cx)
}

/// The same with `words` under the pointer, where nothing around it says what it is of.
pub(super) fn mark_said(s: &PipelineStatus, words: SharedString, cx: &App) -> AnyElement {
    use PipelineStatus::*;
    let place = div().id("status").test_support().flex_none();
    let place = place.aria_label(word(s));
    let icon = |icon: Icon, tone: Tone| {
        div()
            .text_color(tone.color(cx))
            .child(icon.size(ICON_SMALL))
    };
    let shape = match s {
        Success => icon(Icon::Check, Tone::Good),
        Failed => icon(Icon::Close, Tone::Bad),
        Running => spinner_in(ICON_SMALL, Tone::Runs.color(cx)),
        Pending | Manual => return place.child(dot(Tone::Waits, words)).into_any_element(),
        Cancelled | Skipped => return place.child(dot(Tone::Dim, words)).into_any_element(),
    };
    let place = place.role(Role::Image).tooltip(tip(words));
    place.child(shape).into_any_element()
}
