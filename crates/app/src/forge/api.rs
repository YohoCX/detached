//! What other verticals and tests call on `forge`.

use detached_core::types::PipelineStatus;
use gpui_kit::{App, Window};

pub use super::chip::{MrChip, create_mr_for};
pub use super::job_log::JobLog;
pub(crate) use super::mr::{number, show_mr};
pub use super::mr_list::MrList;
pub use super::mr_page::MrPage;
pub use super::pipelines::Pipelines;
pub(crate) use super::runs::{Runs, runs, watch_runs};

/// Shows the runs of `repo` alone.
pub(crate) fn show_runs(repo: String, window: &mut Window, cx: &mut App) {
    if let Some(view) = crate::dock::open_view::<Pipelines>("pipelines", window, cx) {
        view.update(cx, |p, cx| p.show_repo(repo, cx));
    }
}

pub(crate) fn name(s: &PipelineStatus) -> String {
    match s {
        PipelineStatus::Success => "passed".into(),
        _ => format!("{s:?}").to_lowercase(),
    }
}
