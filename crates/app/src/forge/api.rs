//! What other verticals and tests call on `forge`.

use detached_core::types::PipelineStatus;
use gpui_kit::{App, Hsla, Window};
use ui::theme;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn took_formats_durations() {
        let got = [None, Some(0), Some(59), Some(65), Some(3600 + 125)].map(took);
        assert_eq!(got, ["", "0s", "59s", "1m 05s", "1h 02m"]);
    }
}
