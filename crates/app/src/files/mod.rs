//! Viewer, diff, tree and Changes.

mod api;
mod changes;
mod code;
mod content;
mod diff;
mod file;
mod form;
mod goto;
mod head;
mod lines;
mod loose;
mod markdown;
mod open;
mod patch;
mod pictures;
mod plugin;
mod reading;
mod report;
mod result;
mod settings;
mod tree;
mod view;
mod viewer;

pub use api::*;

use std::path::PathBuf;

use detached_core::error::Result as CoreResult;
use gpui_kit::{App, AppContext, Global, Task, WeakFocusHandle, Window};
use kernel::activity::{Level, Notice};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use crate::actions::{self, Registration};
use crate::dock;
use crate::pages::{self, PageSpec, Place};
use crate::panel::{self, Shelf, ToolSpec};
use crate::repos::{self, RepoTab};
use loose::LooseDocs;
use view::{Files, Of};
use viewer::ViewerDocs;

pub(crate) fn forget_results(scope: &kernel::calls::ScopeId, cx: &mut App) {
    result::forget_workspace(scope, cx);
}

fn run_reveal(path: PathBuf, cx: &App) -> Task<CoreResult<()>> {
    crate::util::outside(path, detached_core::os::reveal_path, cx)
}

fn reveal_error(err: detached_core::error::Error, cx: &mut App) {
    kernel::activity::notify(
        Notice {
            level: Level::Error,
            title: if cfg!(target_os = "macos") {
                "Could not reveal in Finder"
            } else {
                "Could not show in folder"
            }
            .into(),
            body: Some(err.to_string()),
            ..Notice::default()
        },
        cx,
    );
}

enum ResolvedReveal {
    Path(PathBuf),
    AgentLink { url: String, folder: PathBuf },
}

fn resolve_target(target: &RevealTarget, cx: &App) -> Option<ResolvedReveal> {
    match target {
        RevealTarget::Path(path) => Some(ResolvedReveal::Path(path.clone())),
        RevealTarget::AgentLink { md, folder } => {
            let md = md.upgrade()?;
            let url = first_agent_file_link(md.read(cx).links(), true)?.to_owned();
            Some(ResolvedReveal::AgentLink {
                url,
                folder: folder.clone(),
            })
        }
    }
}

#[derive(Default)]
struct RevealTargets(Vec<(WeakFocusHandle, RevealTarget)>);

impl Global for RevealTargets {}

pub(super) fn shown_on_screen(doc: &Doc, window: Option<&Window>, cx: &App) -> bool {
    let Some(window) = window else {
        return false;
    };
    if crate::window::covered(window, cx) {
        return false;
    }
    if pages::is_open(pages::FILE, window, cx) {
        return true;
    }
    if let Some((repo, tab)) = repos::shown(window, cx) {
        return tab == view::TAB && doc.repo() == Some(&repo);
    }
    pages::is_open(pages::MISSION, window, cx)
        && !pages::is_floating(window, cx)
        && dock::doc_visible(doc, cx)
}

fn resolve_reveal(window: Option<&Window>, cx: &App) -> Option<ResolvedReveal> {
    let workspace = Workspace::get(cx);
    if !workspace.scope().id().is_local() {
        return None;
    }
    if let Some(window) = window
        && let Some(targets) = cx.try_global::<RevealTargets>()
    {
        let mut nested = None;
        for (weak, target) in &targets.0 {
            let Some(handle) = weak.upgrade() else {
                continue;
            };
            if handle.is_focused(window) {
                if let Some(resolved) = resolve_target(target, cx) {
                    return Some(resolved);
                }
                continue;
            }
            if handle.contains_focused(window, cx)
                && let Some(resolved) = resolve_target(target, cx)
            {
                nested = Some(resolved);
            }
        }
        if nested.is_some() {
            return nested;
        }
    }
    let shown = workspace
        .shown()
        .filter(|doc| shown_on_screen(doc, window, cx));
    match shown {
        Some(Doc::File(loc)) if loc.rev.is_none() => Some(ResolvedReveal::Path(PathBuf::from(
            crate::util::checkout_path(&loc.repo, &loc.path),
        ))),
        Some(Doc::Diff(diff)) if diff.right == Side::Worktree => Some(ResolvedReveal::Path(
            PathBuf::from(crate::util::checkout_path(&diff.repo, &diff.path)),
        )),
        Some(Doc::Loose(path)) => Some(ResolvedReveal::Path(PathBuf::from(path))),
        _ => None,
    }
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    markdown::web::register(cx);
    crate::settings::register_page(
        cx,
        "files",
        "Hidden files",
        crate::settings::Group::Repositories,
        settings::page,
    );
    let project = ToolSpec {
        name: "project",
        id: "tool.Project",
        title: "Files",
        icon: kit::basis::Icon::Folder,
        shelf: Shelf::Pinned(30),
        action: Some("panel.project"),
        badge: None,
        view: |w, cx| cx.new(|cx| Files::new(Of::Session, w, cx)).into(),
        keys: Some(view::tree_keys),
        repo: None,
    };
    panel::register_tool(cx, project);
    pages::register(
        cx,
        PageSpec {
            id: pages::FILE.into(),
            title: "File".into(),
            icon: kit::basis::Icon::File,
            place: Place::Hidden,
            badge: None,
            view: |_, w, cx| cx.new(|cx| Files::new(Of::Open, w, cx)).into(),
            whole: false,
            floats: false,
        },
    );
    repos::register_tab(
        cx,
        RepoTab {
            name: view::TAB,
            title: "Files",
            order: 10,
            view: |repo, w, cx| {
                let of = Of::Repo(repo.to_owned());
                cx.new(|cx| Files::new(of, w, cx)).into()
            },
        },
    );
    dock::register_file_page(cx, view::on_page);
    dock::register_doc(cx, "file", ViewerDocs);
    dock::register_doc(cx, "diff", ViewerDocs);
    dock::register_doc(cx, "loose", LooseDocs);
    crate::seen::on::<Files>(Files::set_seen, cx);
    dock::register_path_reveal(
        cx,
        dock::PathReveal {
            bind: |focus, path, cx| bind_reveal(focus, RevealTarget::Path(path), cx),
            unbind: unbind_reveal,
            items: |menu, path, cx| path_items(menu, None, path, true, cx),
        },
    );
    let mut regs: Vec<_> = viewer::STAND_INS
        .into_iter()
        .map(|id| actions::register_silent(cx, id))
        .collect();
    regs.extend([
        actions::register(cx, "panel.project", |w, cx| {
            show_tree(w, cx);
        }),
        actions::register_with_context(cx, "diff.show", viewer::can_diff_shown, viewer::diff_shown),
        actions::register_with_context(
            cx,
            "file.reveal",
            |window, cx| resolve_reveal(window, cx).is_some(),
            |window, cx| {
                let Some(target) = resolve_reveal(Some(window), cx) else {
                    return;
                };
                match target {
                    ResolvedReveal::Path(path) => reveal_path(path, cx),
                    ResolvedReveal::AgentLink { url, folder } => {
                        reveal_agent_link(&url, &folder, cx).detach();
                    }
                }
            },
        ),
    ]);
    regs
}
