//! Viewer, diff, tree and Changes.

mod api;
mod changes;
mod code;
mod content;
mod diff;
mod file;
mod goto;
mod loose;
mod markdown;
mod open;
mod report;
mod settings;
mod tree;
mod viewer;

pub use api::*;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use detached_core::error::Result as CoreResult;
use gpui_kit::{App, AppContext, Global, Task, WeakFocusHandle, Window};
use kernel::activity::{Level, Notice};
use kernel::blocking;
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use crate::actions::{self, Group, Registration};
use crate::dock;
use crate::panel::{self, Shelf, ToolSpec};
use changes::Changes;
use loose::LooseDocs;
use tree::Tree;
use viewer::ViewerDocs;

type RevealFn = Arc<dyn Fn(&Path) -> CoreResult<()> + Send + Sync>;

#[derive(Clone)]
struct RevealRunner(RevealFn);

impl Global for RevealRunner {}

fn run_reveal(path: PathBuf, cx: &App) -> Task<CoreResult<()>> {
    let runner = cx.try_global::<RevealRunner>().map(|r| r.0.clone());
    blocking::run(cx, move || match runner {
        Some(run) => run(&path),
        None => detached_core::os::reveal_path(&path),
    })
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
            let url = first_agent_file_link(md.read(cx).links())?.to_owned();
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
    match workspace.shown() {
        Some(Doc::File(loc)) => Some(ResolvedReveal::Path(PathBuf::from(
            ui::menu::checkout_path(&loc.repo, &loc.path),
        ))),
        Some(Doc::Diff(diff)) => Some(ResolvedReveal::Path(PathBuf::from(
            ui::menu::checkout_path(&diff.repo, &diff.path),
        ))),
        Some(Doc::Loose(path)) => Some(ResolvedReveal::Path(PathBuf::from(path))),
        _ => None,
    }
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    markdown::web::register(cx);
    crate::settings::register_page(
        cx,
        "files",
        "Files",
        crate::settings::Group::General,
        settings::page,
    );
    let changes = ToolSpec {
        name: "changes",
        id: "tool.Changes",
        title: "Changes",
        icon: kit::basis::Icon::Changes,
        shelf: Shelf::Pinned(20),
        action: None,
        badge: None,
        view: |w, cx| cx.new(|cx| Changes::new(w, cx)).into(),
        shown: None,
        repo: Some(|v, cx| {
            v.clone()
                .downcast::<Changes>()
                .ok()?
                .read(cx)
                .picked_repo(cx)
        }),
    };
    let project = ToolSpec {
        name: "project",
        id: "tool.Project",
        title: "Project",
        icon: kit::basis::Icon::Folder,
        shelf: Shelf::Pinned(30),
        action: None,
        badge: None,
        view: |w, cx| cx.new(|cx| Tree::new(false, w, cx)).into(),
        shown: None,
        repo: None,
    };
    panel::register_tool(cx, changes);
    panel::register_tool(cx, project);
    dock::register_doc(cx, "file", ViewerDocs);
    dock::register_doc(cx, "diff", ViewerDocs);
    dock::register_doc(cx, "loose", LooseDocs);
    dock::register_path_reveal(
        cx,
        dock::PathReveal {
            bind: |focus, path, cx| bind_reveal(focus, RevealTarget::Path(path), cx),
            unbind: unbind_reveal,
            menu_item: |menu, path| menu.item(REVEAL_LABEL, reveal_menu_item(path)),
        },
    );
    vec![
        actions::register(cx, "panel.project", "Project Tree", Group::View, |w, cx| {
            use crate::window::{self, Side::Explorer};
            if explorer_mode(cx) == ExplorerMode::Files && window::side_open(Explorer, w, cx) {
                window::set_side(Explorer, false, w, cx);
            } else {
                choose_explorer(ExplorerMode::Files, w, cx);
            }
        }),
        actions::register_with_context(
            cx,
            "file.reveal",
            REVEAL_LABEL,
            Group::Navigate,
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
    ]
}
