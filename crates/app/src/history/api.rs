//! What other verticals call to show commits and file history.

use gpui_kit::{App, Entity, Window};
use kernel::doc::Doc;

pub use super::details::CommitDetails;
use super::log::Log;
use crate::{dock, repos};

/// The log of `repo`: the tab of its page when that is in sight, else a tab of its own.
fn log_of(repo: String, window: &mut Window, cx: &mut App) -> Option<Entity<Log>> {
    let view = match repos::shown(window, cx).is_some_and(|(page, _)| page == repo) {
        true => repos::open_tab(&repo, "log", window, cx),
        false => dock::open_doc_view(Doc::Log { repo }, window, cx),
    };
    view?.downcast::<Log>().ok()
}

pub(crate) fn open_commit(repo: &str, sha: &str, window: &mut Window, cx: &mut App) {
    if let Some(log) = log_of(repo.into(), window, cx) {
        log.update(cx, |log, cx| log.select_commit(sha, cx));
    }
}

pub(crate) fn open_file_history(repo: String, path: String, window: &mut Window, cx: &mut App) {
    if let Some(log) = log_of(repo, window, cx) {
        log.update(cx, |log, cx| log.select_path(path, window, cx));
    }
}

pub(crate) fn open_line_history(
    repo: String,
    path: String,
    lines: detached_core::types::LogRefs,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(log) = log_of(repo, window, cx) {
        log.update(cx, |log, cx| log.select_lines(path, lines, window, cx));
    }
}
