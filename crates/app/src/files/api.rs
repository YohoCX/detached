//! What other verticals call to show files, diffs and markdown.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use detached_core::error::Result as CoreResult;
use gpui_kit::{AnyView, App, AppContext, FocusHandle, Global, WeakEntity, Window};

pub use detached_core::types::Side;
pub use gpui_kit::component::diff::DiffSide;

pub use super::changes::open_compare_for;
pub(crate) use super::changes::{Compared, compared, patch, select_change};
pub(crate) use super::content::format as image_format;
pub use super::diff::DiffView;
pub use super::markdown::web::ImageFetch;
pub(crate) use super::markdown::{agent_link_menu, first_agent_file_link, reveal_agent_link};
pub use super::markdown::{markdown_options, markdown_options_in};
pub use super::open::{cli_paths, listen, open_paths, url_paths};
pub use super::report::open as open_report;
pub(crate) use super::settings::restore_hidden;
pub(crate) use super::tree::{DragFile, ExplorerMode, choose_explorer};
use super::viewer::FocusDiff;
use super::{RevealRunner, RevealTargets, reveal_error, run_reveal};
use kernel::calls::Scope;
use kernel::doc::Doc;
pub use kernel::doc::{DiffDoc, DocRef, Location};
use kernel::nav;
use kernel::workspace::Workspace;
use kit::markdown::Markdown;

/// The OS-specific label for `file.reveal`.
pub const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else {
    "Show in Folder"
};

/// Test hook replacing `detached_core::os::reveal_path`.
pub fn set_reveal_runner(
    runner: impl Fn(&Path) -> CoreResult<()> + Send + Sync + 'static,
    cx: &mut App,
) {
    cx.set_global(RevealRunner(Arc::new(runner)));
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
        md: WeakEntity<Markdown>,
        folder: PathBuf,
    },
}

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
    cx.new(|cx| super::tree::Tree::new(true, window, cx)).into()
}

/// Records `loc` in back/forward and shows it.
pub fn open(cx: &mut App, loc: Location) {
    nav::open(cx, loc);
}

/// Shows a diff without recording it. `focus` moves focus into the diff once it loads (a double
/// click or Enter); `false` leaves it in the caller's list (a click, arrow keys).
pub fn show_diff(cx: &mut App, doc: DiffDoc, focus: bool) {
    cx.set_global(FocusDiff(focus));
    Workspace::global(cx).update(cx, |w, cx| w.show(Doc::Diff(doc), cx));
}

pub(crate) fn show_companion_diff(doc: DiffDoc, focus: bool, w: &mut Window, cx: &mut App) {
    cx.set_global(FocusDiff(focus));
    crate::dock::open_beside(Doc::Diff(doc), focus, w, cx);
}

type PlanCouncilOpener = Rc<dyn Fn(Scope, String, String, &mut Window, &mut App)>;

struct PlanCouncil(PlanCouncilOpener);

impl Global for PlanCouncil {}

/// Registers the handler that opens Council's start form for a markdown file.
pub fn register_plan_council(
    open: impl Fn(Scope, String, String, &mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    cx.set_global(PlanCouncil(Rc::new(open)));
}

pub(super) fn open_plan_council(
    scope: Scope,
    repo: String,
    path: String,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(open) = cx.try_global::<PlanCouncil>().map(|g| g.0.clone()) {
        open(scope, repo, path, window, cx);
    }
}

/// Gets a line's side, its number and, when it is unchanged, its number on the other side.
pub type OnAdd = Rc<dyn Fn(DiffSide, u32, Option<u32>, &mut Window, &mut App)>;

/// A view under one line of a diff: an MR thread or the comment draft.
pub struct Annotation {
    pub side: DiffSide,
    pub line: u32,
    pub view: AnyView,
}

#[derive(Default)]
pub struct DiffOptions {
    /// Forced on or off; None follows `viewer.sideBySide`.
    pub side_by_side: Option<bool>,
    pub annotations: Vec<Annotation>,
    /// Clicking the "+" beside a line; None shows no "+".
    pub on_add: Option<OnAdd>,
    /// The lines that get a "+"; None allows every line.
    pub commentable: Option<Rc<dyn Fn(DiffSide, u32) -> bool>>,
    /// Omit `viewer.header`; the caller embeds `DiffView::controls` in its own bar.
    pub hide_header: bool,
}

/// Where a markdown text's relative links and images resolve.
#[derive(Clone, Debug, PartialEq)]
pub enum Links {
    /// `folder` is the chat working directory and must be the repo root when `rev` is set.
    Agent {
        folder: PathBuf,
        rev: Option<String>,
    },
    /// A file at `rev` (None is the working tree).
    Repo {
        repo: String,
        rev: Option<String>,
        path: String,
    },
    Loose {
        path: PathBuf,
    },
    /// MR and thread text; GitLab resolves `/uploads/…` under the project.
    Forge {
        project_url: String,
        base_url: String,
        gitlab: bool,
    },
}
