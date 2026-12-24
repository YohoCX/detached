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
use crate::pages::{self, PageSpec, Place};
use crate::panel::{self, Shelf, ToolSpec};
use crate::repos::{self, RepoTab};
use loose::LooseDocs;
use view::{Files, Of};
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
            crate::util::checkout_path(&loc.repo, &loc.path),
        ))),
        Some(Doc::Diff(diff)) => Some(ResolvedReveal::Path(PathBuf::from(
            crate::util::checkout_path(&diff.repo, &diff.path),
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
        shown: None,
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
    dock::register_path_reveal(
        cx,
        dock::PathReveal {
            bind: |focus, path, cx| bind_reveal(focus, RevealTarget::Path(path), cx),
            unbind: unbind_reveal,
            items: |menu, path, cx| path_items(menu, None, path, cx),
        },
    );
    vec![
        actions::register(cx, "panel.project", "Files", Group::View, |w, cx| {
            show_tree(w, cx);
        }),
        actions::register(
            cx,
            "diff.show",
            "Show Diff",
            Group::Diff,
            viewer::diff_shown,
        ),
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
