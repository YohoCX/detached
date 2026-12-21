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
pub(crate) use settings::restore_hidden;
mod tree;
mod viewer;

pub use api::*;
pub use open::{cli_paths, listen, open_paths, url_paths};
pub use report::open as open_report;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use detached_core::error::Result as CoreResult;
use gpui_kit::{
    AnyView, App, AppContext, FocusHandle, Global, Task, WeakEntity, WeakFocusHandle, Window,
};
use kernel::activity::{Level, Notice};
use kernel::blocking;
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use crate::actions::{self, Group, Registration};
use crate::dock::{self, AppSpec};
use changes::Changes;
pub use changes::open_compare_for;
pub(crate) use changes::{Compared, compared};
pub(crate) use content::format as image_format;
use loose::LooseDocs;
pub(crate) use markdown::{agent_link_menu, first_agent_file_link, reveal_agent_link};
use tree::Tree;
pub(crate) use tree::{DragFile, ExplorerMode, choose_explorer, explorer_mode};
use viewer::ViewerDocs;

/// The OS-specific label for `file.reveal`.
pub const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else {
    "Show in Folder"
};

type RevealFn = Arc<dyn Fn(&Path) -> CoreResult<()> + Send + Sync>;

#[derive(Clone)]
struct RevealRunner(RevealFn);

impl Global for RevealRunner {}

/// Test hook replacing `detached_core::os::reveal_path`.
pub fn set_reveal_runner(
    runner: impl Fn(&Path) -> CoreResult<()> + Send + Sync + 'static,
    cx: &mut App,
) {
    cx.set_global(RevealRunner(Arc::new(runner)));
}

pub(super) fn run_reveal(path: PathBuf, cx: &App) -> Task<CoreResult<()>> {
    let runner = cx.try_global::<RevealRunner>().map(|r| r.0.clone());
    blocking::run(cx, move || match runner {
        Some(run) => run(&path),
        None => detached_core::os::reveal_path(&path),
    })
}

pub(super) fn reveal_error(err: detached_core::error::Error, cx: &mut App) {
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

pub(crate) fn reveal_path(path: PathBuf, cx: &mut App) {
    let job = run_reveal(path, cx);
    kernel::spawn(cx, async move |cx| {
        if let Err(err) = job.await {
            cx.update(|cx| reveal_error(err, cx));
        }
    })
    .detach();
}

pub(crate) fn reveal_menu_item(path: PathBuf) -> impl Fn(&mut Window, &mut App) + 'static {
    move |_, cx| reveal_path(path.clone(), cx)
}

#[derive(Clone)]
pub(crate) enum RevealTarget {
    Path(PathBuf),
    AgentLink {
        md: WeakEntity<render::Markdown>,
        folder: PathBuf,
    },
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

pub(crate) fn bind_reveal(focus: &FocusHandle, target: RevealTarget, cx: &mut App) {
    let targets = &mut cx.default_global::<RevealTargets>().0;
    targets.retain(|(w, _)| w.upgrade().is_some());
    let weak = focus.downgrade();
    if let Some((_, slot)) = targets.iter_mut().find(|(w, _)| *w == weak) {
        *slot = target;
    } else {
        targets.push((weak, target));
    }
}

pub(crate) fn unbind_reveal(focus: &FocusHandle, cx: &mut App) {
    if cx.has_global::<RevealTargets>() {
        let targets = cx.global_mut::<RevealTargets>();
        let weak = focus.downgrade();
        targets
            .0
            .retain(|(w, _)| *w != weak && w.upgrade().is_some());
    }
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

pub(crate) fn change_menu(doc: DiffDoc, status: ui::Status, cx: &App) -> ui::Menu {
    let abs = ui::menu::checkout_path(&doc.repo, &doc.path);
    let rel = doc.path.clone();
    let local = Workspace::get(cx).scope().id().is_local();
    let rev = match &doc.right {
        Side::Worktree | Side::Index => None,
        Side::Head => Some("HEAD".into()),
        Side::Rev { rev } => Some(rev.clone()),
    };
    let loc = Location {
        repo: doc.repo.clone(),
        rev,
        path: doc.path.clone(),
        line: None,
        doc: None,
    };
    let (hist_repo, hist_path) = (doc.repo.clone(), doc.path.clone());
    let mut menu = ui::Menu::default()
        .item("Show Diff", move |w, cx| {
            crate::dock::open_doc(Doc::Diff(doc.clone()), true, w, cx);
        })
        .item_if(status != ui::Status::Deleted, "Open File", move |w, cx| {
            crate::dock::open_doc(Doc::File(loc.clone()), true, w, cx);
        })
        .item("File History", move |w, cx| {
            crate::history::open_file_history(hist_repo.clone(), hist_path.clone(), w, cx);
        });
    if local && status != ui::Status::Deleted {
        menu = menu
            .separator()
            .item(REVEAL_LABEL, reveal_menu_item(PathBuf::from(&abs)));
    }
    menu.separator()
        .item("Copy Relative Path", ui::menu::copy_path(&rel))
        .item("Copy Absolute Path", ui::menu::copy_path(&abs))
}

pub(crate) fn explorer(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Tree::new(true, window, cx)).into()
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    crate::settings::register_page(
        cx,
        "files",
        "Files",
        crate::settings::Group::App,
        settings::page,
    );
    let changes = AppSpec {
        name: "changes",
        id: "tool.Changes",
        title: "Changes",
        action: None,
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
    let project = AppSpec {
        name: "project",
        id: "tool.Project",
        title: "Project",
        action: None,
        view: |w, cx| cx.new(|cx| Tree::new(false, w, cx)).into(),
        shown: None,
        repo: None,
    };
    dock::register_app(cx, changes);
    dock::register_app(cx, project);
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
