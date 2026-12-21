//! What other verticals call to show commits and file history.

use gpui_kit::{App, Window};
use kernel::doc::Doc;

pub use super::details::CommitDetails;
use super::log::Log;
use crate::dock;

pub(crate) fn open_commit(repo: &str, sha: &str, window: &mut Window, cx: &mut App) {
    let doc = Doc::Log { repo: repo.into() };
    if let Some(log) =
        dock::open_doc_view(doc, window, cx).and_then(|view| view.downcast::<Log>().ok())
    {
        log.update(cx, |log, cx| log.select_commit(sha, cx));
    }
}

pub(crate) fn open_file_history(repo: String, path: String, window: &mut Window, cx: &mut App) {
    if let Some(log) = dock::open_doc_view(Doc::Log { repo }, window, cx)
        .and_then(|view| view.downcast::<Log>().ok())
    {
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
    if let Some(log) = dock::open_doc_view(Doc::Log { repo }, window, cx)
        .and_then(|view| view.downcast::<Log>().ok())
    {
        log.update(cx, |log, cx| log.select_lines(path, lines, window, cx));
    }
}
