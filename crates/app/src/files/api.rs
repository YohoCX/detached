//! What other verticals call to show files, diffs and markdown.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::{AnyView, App, FocusHandle, Global, WeakEntity, Window};

pub use detached_core::types::Side;

pub(crate) use super::changes::{
    Compared, FIND, changed_menu, changed_row, compared, history_path, select_change,
};
pub(crate) use super::content::format as image_format;
pub use super::diff::DiffView;
pub(crate) use super::markdown::policy::open_local_link;
pub use super::markdown::web::ImageFetch;
pub(crate) use super::markdown::{agent_link_menu, first_agent_file_link, reveal_agent_link};
pub use super::markdown::{markdown_options, markdown_options_in};
pub use super::open::{cli_paths, listen, open_paths, url_paths};
pub(crate) use super::open::{open_file_in, open_link_in};
pub(crate) use super::patch::{Landed, Patch, Shown};
pub(crate) use super::pictures::Pictures;
pub use super::report::open as open_report;
pub(crate) use super::settings::restore_hidden;
pub(crate) use super::tree::DragFile;
pub(crate) use super::view::{register_tell, tell};
use super::viewer::FocusDiff;
use super::{RevealTargets, reveal_error, run_reveal};
use crate::util::copy_path;
pub use crate::util::{REVEAL_LABEL, set_reveal_runner};
use kernel::calls::{Scope, ScopeId};
use kernel::doc::Doc;
pub use kernel::doc::{DiffDoc, DocRef, Location};
use kernel::nav;
use kernel::own::set_own;
use kernel::workspace::Workspace;
use kit::controls::{Item, Menu, item};
use kit::diff::Line;
use kit::markdown::Markdown;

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

/// Opens the log at the commits of the file at `path`.
pub(crate) fn history_item(repo: &str, path: &str) -> Item {
    let (repo, path) = (repo.to_owned(), path.to_owned());
    item("history", "File history").on_click(move |w, cx| {
        crate::history::open_file_history(repo.clone(), path.clone(), w, cx);
    })
}

/// Adds what can be done with a place on the disk, and with its path in its repository.
pub(crate) fn path_items(
    all: Menu,
    path: Option<&String>,
    full: &str,
    reveal: bool,
    cx: &App,
) -> Menu {
    let all = match path {
        Some(path) => all.item(item("copy-path", "Copy path").on_click(copy_path(path))),
        None => all,
    };
    let all = all.item(item("copy-full-path", "Copy full path").on_click(copy_path(full)));
    match reveal && Workspace::get(cx).scope().id().is_local() {
        true => all.item(item("reveal", REVEAL_LABEL).on_click(reveal_menu_item(full.into()))),
        false => all,
    }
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

/// Opens the files of the session with the keyboard in the tree.
pub(crate) fn show_tree(window: &mut Window, cx: &mut App) {
    if let Some(files) = crate::dock::open_view::<super::view::Files>("project", window, cx) {
        files.update(cx, |files, cx| files.show_tree(window, cx));
    }
}

/// Opens the files of `session` in `scope`, waiting for its listing when it is not here yet.
pub(crate) fn show_tree_in(scope: ScopeId, session: String, cx: &mut App) {
    kernel::workspace::keep(super::view::TREE_HIDDEN, false, cx);
    let doc = Doc::Tool {
        name: "project".into(),
        tab: "tool.Project".into(),
    };
    Workspace::global(cx).update(cx, |w, cx| w.show_in_scope(scope, session, doc, true, cx));
}

/// Records `loc` in back/forward and shows it.
pub fn open(cx: &mut App, loc: Location) {
    nav::open(cx, loc);
}

/// Shows a diff without recording it. `focus` moves focus into the diff once it loads (a double
/// click or Enter); `false` leaves it in the caller's list (a click, arrow keys).
pub fn show_diff(cx: &mut App, doc: DiffDoc, focus: bool) {
    set_own(FocusDiff(focus), cx);
    Workspace::global(cx).update(cx, |w, cx| w.show(Doc::Diff(doc), cx));
}

pub(crate) fn show_companion_diff(doc: DiffDoc, focus: bool, w: &mut Window, cx: &mut App) {
    set_own(FocusDiff(focus), cx);
    crate::dock::open_companion(Doc::Diff(doc), focus, w, cx);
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

/// Gets a line and, when it is unchanged, its number on the other side.
pub type OnAdd = Rc<dyn Fn(Line, Option<usize>, &mut Window, &mut App)>;

/// A view under one line of a diff: an MR thread or the comment draft.
pub struct Annotation {
    pub line: Line,
    pub view: AnyView,
}

pub type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Default)]
pub struct DiffOptions {
    /// Forced on or off; None follows `viewer.sideBySide`.
    pub side_by_side: Option<bool>,
    pub annotations: Vec<Annotation>,
    /// Clicking the "+" beside a line; None shows no "+".
    pub on_add: Option<OnAdd>,
    /// The lines that get a "+"; None allows every line.
    pub commentable: Option<Rc<dyn Fn(Line) -> bool>>,
    /// Shown inside a tab that already names the file.
    pub in_tab: bool,
    /// What its × does; None shows no ×.
    pub on_close: Option<OnClose>,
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
