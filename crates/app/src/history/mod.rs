//! Log, graph and commit details.

mod api;
mod graph;
mod log;

pub use api::*;
use log::Log;

use std::collections::HashSet;

use detached_core::types::LogRow;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};

use crate::actions::{self, Group, Registration};
use crate::dock::{self, AppSpec, DocKind};
use crate::ui::space;
use kernel::{doc::Doc, workspace::Workspace};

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

pub fn register(cx: &mut App) -> Vec<Registration> {
    let log = AppSpec {
        name: "log",
        id: "bottom.Log",
        title: "Log",
        action: Some("panel.log"),
        view: |w, cx| cx.new(|cx| Log::new(w, cx)).into(),
        shown: None,
        repo: Some(|v, cx| v.clone().downcast::<Log>().ok()?.read(cx).picked_repo()),
    };
    dock::register_app(cx, log);
    dock::register_doc(cx, "log", LogDoc);
    vec![
        log::register(cx),
        actions::register_when(
            cx,
            "panel.log",
            "Git Log",
            Group::View,
            |cx| dock::active_repo(cx).is_some() || !Workspace::get(cx).session_repos().is_empty(),
            |w, cx| {
                dock::with_active_repo(
                    "Choose checkout for log",
                    |repo, w, cx| dock::open_doc(Doc::Log { repo }, true, w, cx),
                    w,
                    cx,
                );
            },
        ),
    ]
}

struct LogDoc;

impl DocKind for LogDoc {
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

    fn view(&self, doc: &mut Doc, _: bool, w: &mut Window, cx: &mut App) -> AnyView {
        let repo = doc.repo().map(String::from);
        cx.new(|cx| Log::for_repo(w, repo, cx)).into()
    }

    fn id(&self, _: &Doc) -> SharedString {
        "doc.log".into()
    }

    fn title(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> SharedString {
        let repo = view
            .and_then(|v| v.clone().downcast::<Log>().ok())
            .and_then(|log| log.read(cx).picked_repo());
        let path = repo.as_deref().or(doc.repo()).unwrap_or_default();
        format!("Log · {}", Workspace::get(cx).name_of(path)).into()
    }

    fn repo(&self, view: &AnyView, cx: &App) -> Option<String> {
        view.clone().downcast::<Log>().ok()?.read(cx).picked_repo()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chip {
    Head,
    Branch,
    Tag,
}

/// A state, an error or a hint in place of a list.
fn message(id: &'static str, label: impl Into<SharedString>, color: Hsla) -> impl IntoElement {
    let label = label.into();
    div()
        .id(id)
        .test_support()
        .aria_label(label.clone())
        .flex_1()
        .px(space::XL)
        .py(space::LG)
        .text_color(color)
        .child(label)
}

/// `HEAD -> main` and a detached `HEAD` mark the current commit; `tag: v1` is a tag.
fn chip(r: &str) -> (Chip, &str) {
    if let Some(branch) = r.strip_prefix("HEAD -> ") {
        (Chip::Head, branch)
    } else if r == "HEAD" {
        (Chip::Head, r)
    } else if let Some(tag) = r.strip_prefix("tag: ") {
        (Chip::Tag, tag)
    } else {
        (Chip::Branch, r)
    }
}

/// Lanes a row needs: its dot and every edge crossing it.
fn lanes(r: &LogRow) -> usize {
    let edges = r.top.iter().chain(&r.bottom).flat_map(|e| [e.from, e.to]);
    edges.fold(r.column, u32::max) as usize + 1
}

#[derive(Clone, Copy, PartialEq)]
enum Pick {
    One,
    Toggle,
    Range,
}

/// Click selects one row, Cmd toggles one, Shift selects the range from the anchor.
fn pick(
    rows: &[LogRow],
    sel: &HashSet<String>,
    anchor: usize,
    i: usize,
    how: Pick,
) -> HashSet<String> {
    let sha = rows[i].sha.clone();
    match how {
        Pick::One => HashSet::from([sha]),
        Pick::Toggle => {
            let mut next = sel.clone();
            if !next.remove(&sha) {
                next.insert(sha);
            }
            next
        }
        // The anchor can be past the rows of a reload that brought fewer.
        Pick::Range => rows[anchor.min(i)..=anchor.max(i).min(rows.len() - 1)]
            .iter()
            .map(|r| r.sha.clone())
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use detached_core::types::Edge;

    use super::*;

    fn row(column: u32, top: &[(u32, u32)], bottom: &[(u32, u32)]) -> LogRow {
        let edges = |e: &[(u32, u32)]| {
            e.iter()
                .map(|&(from, to)| Edge { from, to, color: 0 })
                .collect()
        };
        LogRow {
            sha: String::new(),
            parents: vec![],
            author: String::new(),
            email: String::new(),
            time: 0,
            refs: vec![],
            subject: String::new(),
            column,
            color: 0,
            top: edges(top),
            bottom: edges(bottom),
        }
    }

    #[test]
    fn reads_ref_labels() {
        let chips = ["HEAD -> main", "HEAD", "tag: v1", "origin/main"].map(chip);
        assert_eq!(
            chips,
            [
                (Chip::Head, "main"),
                (Chip::Head, "HEAD"),
                (Chip::Tag, "v1"),
                (Chip::Branch, "origin/main"),
            ]
        );
    }

    #[test]
    fn counts_the_lanes_of_the_dot_and_the_edges_crossing_a_row() {
        assert_eq!(lanes(&row(0, &[], &[])), 1);
        assert_eq!(lanes(&row(1, &[(0, 0)], &[])), 2);
        assert_eq!(lanes(&row(0, &[(2, 0)], &[(0, 0), (0, 3)])), 4);
    }

    #[test]
    fn selects_one_toggles_with_cmd_and_ranges_with_shift() {
        let rows: Vec<_> = ["a", "b", "c", "d"]
            .map(|sha| LogRow {
                sha: sha.into(),
                ..row(0, &[], &[])
            })
            .into();
        let set = |shas: &[&str]| shas.iter().map(|s| s.to_string()).collect::<HashSet<_>>();
        let one = pick(&rows, &set(&[]), 0, 1, Pick::One);
        assert_eq!(one, set(&["b"]));
        let two = pick(&rows, &one, 1, 3, Pick::Toggle);
        assert_eq!(two, set(&["b", "d"]));
        assert_eq!(pick(&rows, &two, 1, 3, Pick::Toggle), set(&["b"]));
        assert_eq!(pick(&rows, &two, 3, 1, Pick::Range), set(&["b", "c", "d"]));
    }
}
