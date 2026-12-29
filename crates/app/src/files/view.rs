//! Files: the tree on the left, what is open on the right. A tool of a mission, a tab of a
//! repository's page, and without the tree the page of a file opened from outside.

use crate::keymap::act_item;
use crate::util::checkout_path;
use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, Global, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, Styled, Subscription, Task, Window, div, px,
};
use kernel::doc::Doc;
use kernel::own::{owned, take_own};
use kernel::workspace::{self, Workspace};
use kit::basis::{Icon, column, row};
use kit::controls::{FieldEvent, FieldState, Menu, field, icon_button, item, menu};
use kit::find::when_drawn;
use kit::frame::split;
use kit::patterns::{empty, tab, tabs};
use kit::tokens::{files, space};

use super::tree::{Opened, Tree};
use crate::dock::{self, DocTab, move_file, select_file};
use crate::sizes;
use crate::{actions, pages, repos};

const TREE_HIDDEN: &str = "files.tree.hidden";
const TREE_WIDTH: &str = "size.files.tree";

/// Whose files are shown.
pub(super) enum Of {
    /// Those of the session.
    Session,
    Repo(String),
    /// Only what is open.
    Open,
}

pub(super) struct Files {
    of: Of,
    tree: Option<Entity<Tree>>,
    seen: bool,
    tree_seen: bool,
    /// The tree is in sight in a place too narrow for both.
    over: bool,
    /// The file of the last frame: another one comes in the tree's place.
    last: Option<Doc>,
    width: Pixels,
    ask: Entity<FieldState>,
    /// What is asked is on its way.
    asking: bool,
    _subs: Vec<Subscription>,
}

/// Gives a message to the agent of the session; true once its machine has it.
pub(crate) type Tell = fn(String, &mut App) -> Task<bool>;

struct Teller(Tell);

impl Global for Teller {}

pub(crate) fn register_tell(cx: &mut App, tell: Tell) {
    cx.set_global(Teller(tell));
}

pub(crate) fn tell(words: String, cx: &mut App) -> Task<bool> {
    let tell = cx.try_global::<Teller>().map(|t| t.0);
    tell.map_or(Task::ready(false), |tell| tell(words, cx))
}

/// A file from outside that is to be shown on a page of its own.
pub(super) struct FromOutside(pub Doc);

/// Whether the page in sight shows `doc`, or the page of files from outside when it came so.
pub(super) fn on_page(doc: &Doc, window: &mut Window, cx: &mut App) -> bool {
    if owned::<FromOutside>(cx).is_some_and(|f| f.0 == *doc) {
        take_own::<FromOutside>(cx);
        pages::open(pages::FILE, window, cx);
    }
    if pages::is_open(pages::FILE, window, cx) {
        return true;
    }
    match repos::shown(window, cx) {
        Some((repo, tab)) if doc.repo() == Some(&repo) => {
            if tab != TAB {
                repos::open_tab(&repo, TAB, window, cx);
            }
            true
        }
        _ => false,
    }
}

/// The name of the tab on a repository's page.
pub(super) const TAB: &str = "files";

pub(super) fn tree_keys(view: &AnyView, cx: &App) -> Option<FocusHandle> {
    let files = view.clone().downcast::<Files>().ok()?;
    let tree = files.read(cx).tree.as_ref()?;
    Some(tree.read(cx).focus().clone())
}

impl Files {
    pub fn new(of: Of, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = match &of {
            Of::Session => Some(None),
            Of::Repo(repo) => Some(Some(repo.clone())),
            Of::Open => None,
        };
        let ask = cx.new(|cx| FieldState::new(window, cx).placeholder("Ask to change this file"));
        let asked = cx.subscribe_in(&ask, window, |this, _, e: &FieldEvent, window, cx| {
            if matches!(e, FieldEvent::PressEnter { .. }) {
                this.send(window, cx);
            }
        });
        let tree_seen = !workspace::kept(TREE_HIDDEN, cx).unwrap_or(false);
        let tree = tree.map(|only| cx.new(|cx| Tree::new(only, tree_seen, cx)));
        let mut subs = vec![
            asked,
            Workspace::observe(cx, |_: &mut Self, cx| cx.notify()),
        ];
        subs.extend(tree.as_ref().map(|tree| {
            cx.subscribe(tree, |this, _, _: &Opened, cx| {
                this.over = false;
                cx.notify();
            })
        }));
        Self {
            tree,
            seen: true,
            tree_seen,
            of,
            over: false,
            last: None,
            width: px(0.),
            ask,
            asking: false,
            _subs: subs,
        }
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        let visible = seen && self.tree_shown(cx);
        self.sync_tree(visible, cx);
    }

    fn tree_shown(&self, cx: &App) -> bool {
        let (tabs, at) = self.open(cx);
        let narrow = self.narrow();
        let hidden = workspace::kept(TREE_HIDDEN, cx).unwrap_or(false);
        match narrow {
            _ if tabs.is_empty() => true,
            true => self.over || at.is_none(),
            false => !hidden,
        }
    }

    fn sync_tree(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.tree_seen == visible {
            return;
        }
        self.tree_seen = visible;
        if let Some(tree) = &self.tree {
            tree.update(cx, |t, cx| t.set_seen(visible, cx));
        }
    }

    fn narrow(&self) -> bool {
        self.width < files::tree() + files::code_least()
    }

    /// Brings the tree into sight with the keyboard in it.
    pub fn show_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        workspace::keep(TREE_HIDDEN, false, cx);
        self.over = true;
        self.sync_tree(self.seen, cx);
        let focus = tree.read(cx).focus().clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    /// The open files that are shown here, and the one in sight.
    fn open(&self, cx: &App) -> (Vec<Entity<DocTab>>, Option<usize>) {
        let (tabs, at) = dock::files(cx);
        let shown = tabs.get(at).cloned();
        let mine = |tab: &Entity<DocTab>| match &self.of {
            Of::Repo(repo) => tab.read(cx).doc.repo() == Some(repo),
            _ => true,
        };
        let tabs: Vec<_> = tabs.into_iter().filter(mine).collect();
        let at = shown.and_then(|shown| tabs.iter().position(|t| *t == shown));
        (tabs, at)
    }

    /// The file the agent can be asked about: its repository and its path in it.
    fn asked(&self, cx: &App) -> Option<(String, String)> {
        let (tabs, at) = self.open(cx);
        let w = Workspace::get(cx);
        match &tabs.get(at?)?.read(cx).doc {
            Doc::File(loc) if loc.rev.is_none() && !w.is_read_only(&loc.repo) => {
                Some((loc.repo.clone(), loc.path.clone()))
            }
            _ => None,
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let words = self.ask.read(cx).value().trim().to_owned();
        let may = !words.is_empty() && !self.asking;
        let Some((repo, path)) = self.asked(cx).filter(|_| may) else {
            return;
        };
        let prompt = format!("In `{}`: {words}", checkout_path(&repo, &path));
        self.asking = true;
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let Ok(told) = cx.update(|_, cx| tell(prompt, cx)) else {
                return;
            };
            let told = told.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.asking = false;
                if told && this.ask.read(cx).value().trim() == words {
                    this.ask.update(cx, |ask, cx| ask.set_value("", window, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn strip(
        &self,
        tabs_open: &[Entity<DocTab>],
        at: Option<usize>,
        tree_shown: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let narrow = self.narrow();
        let toggle = self.tree.is_some().then(|| {
            let words = if tree_shown {
                "Hide the tree"
            } else {
                "Show the tree"
            };
            icon_button("files.tree", Icon::Tree, words)
                .toggles(tree_shown)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !tree_shown {
                        return this.show_tree(window, cx);
                    }
                    this.over = false;
                    if !narrow {
                        workspace::keep(TREE_HIDDEN, true, cx);
                    }
                    this.sync_tree(false, cx);
                    cx.notify();
                }))
        });
        let faces = tabs_open.iter().map(|tab_of| {
            let of = tab_of.read(cx);
            let face = tab(of.id(), of.title(cx))
                .file()
                .dirty(of.unsaved(cx))
                .passing(!of.keep);
            match of.tip(cx) {
                Some(tip) => face.tip(tip),
                None => face,
            }
        });
        let strip = tabs("files.tabs", faces).picked(at.unwrap_or(usize::MAX));
        let act = |f: fn(&Entity<DocTab>, &mut Window, &mut App)| {
            let tabs = tabs_open.to_vec();
            move |ix: usize, window: &mut Window, cx: &mut App| {
                if let Some(tab) = tabs.get(ix) {
                    f(tab, window, cx);
                }
            }
        };
        let of = tabs_open.to_vec();
        let strip = strip
            .on_pick(act(select_file))
            .on_again(act(|tab, window, cx| {
                tab.update(cx, |tab, cx| tab.keep(cx));
                select_file(tab, window, cx);
            }))
            .on_move({
                let tabs = tabs_open.to_vec();
                move |from, to, window, cx| {
                    if let (Some(tab), Some(to)) = (tabs.get(from), tabs.get(to)) {
                        move_file(tab, to, window, cx);
                    }
                }
            })
            .on_close(act(|tab, window, cx| {
                dock::close_doc(tab.clone(), window, cx)
            }))
            .menu(move |ix, cx| of.get(ix).map_or_else(menu, |tab| acts(tab, cx)));
        row()
            .flex_none()
            .w_full()
            .min_w_0()
            .gap(space::XS)
            .children(toggle)
            .child(div().flex_1().min_w_0().child(strip))
    }
}

/// What can be done with an open file.
fn acts(tab: &Entity<DocTab>, cx: &App) -> Menu {
    let (keep, others, close, find) = (tab.clone(), tab.clone(), tab.clone(), tab.clone());
    let of = tab.read(cx);
    let mut all = menu();
    if !of.keep {
        all = all.item(item("keep", "Keep open").on_click(move |_, cx| {
            keep.update(cx, |tab, cx| tab.keep(cx));
        }));
    }
    all = all
        .item(
            item("close", "Close")
                .on_click(move |window, cx| dock::close_doc(close.clone(), window, cx)),
        )
        .item(
            item("close-others", "Close the others")
                .on_click(move |window, cx| dock::close_other_files(&others, window, cx)),
        )
        .line()
        .item(
            act_item("find.here", "Find", cx).on_click(move |window, cx| {
                select_file(&find, window, cx);
                when_drawn(window, |w, cx| actions::dispatch(w, cx, "find.here"));
            }),
        );
    let (path, full) = match &of.doc {
        Doc::File(loc) => (Some(loc.path.clone()), checkout_path(&loc.repo, &loc.path)),
        Doc::Loose(path) => (None, path.clone()),
        _ => return all,
    };
    super::path_items(all, path.as_ref(), &full, cx)
}

impl Render for Files {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tabs, at) = self.open(cx);
        let shown = at.map(|at| tabs[at].clone());
        let doc = shown.as_ref().map(|tab| tab.read(cx).doc.clone());
        if self.last != doc {
            self.over &= doc.is_none();
            self.last = doc;
        }
        let narrow = self.narrow();
        let hidden = workspace::kept(TREE_HIDDEN, cx).unwrap_or(false);
        let tree = self.tree.clone().filter(|_| match narrow {
            _ if tabs.is_empty() => true,
            true => self.over || shown.is_none(),
            false => !hidden,
        });
        let tree_seen = self.seen && tree.is_some();
        if self.tree_seen != tree_seen {
            self.tree_seen = tree_seen;
            if let Some(tree) = self.tree.clone() {
                cx.defer(move |cx| tree.update(cx, |t, cx| t.set_seen(tree_seen, cx)));
            }
        }
        let strip = (!tabs.is_empty()).then(|| self.strip(&tabs, at, tree.is_some(), cx));
        let ask = self.asked(cx).filter(|_| cx.has_global::<Teller>());
        let ask = ask.map(|_| {
            let empty = self.ask.read(cx).value().trim().is_empty();
            let send = icon_button("files.ask.send", Icon::Up, "Send to the chat")
                .grey(match self.asking {
                    true => Some("It is on its way"),
                    false => empty.then_some("Write what to change first"),
                })
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
            let field = field("files.ask", &self.ask, "Ask to change this file").trail(send);
            div()
                .flex_none()
                .pt(space::SM)
                .child(field)
                .child(kit::basis::anchor("files.foot"))
        });
        let nothing = match self.tree {
            Some(_) => "Pick a file in the tree.",
            None => "The file is closed.",
        };
        let file = |shown: Option<Entity<DocTab>>| match shown {
            Some(tab) => div().size_full().min_h_0().child(tab).into_any_element(),
            None => empty(nothing).into_any_element(),
        };
        let body = match (tree, narrow) {
            (Some(tree), true) => tree.into_any_element(),
            (None, _) => file(shown).into_any_element(),
            (Some(tree), false) => {
                let width = sizes::size(TREE_WIDTH, files::tree(), cx);
                let main = div()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .pl(space::SM)
                    .child(file(shown));
                let side = div().size_full().min_h_0().pr(space::SM).child(tree);
                let this = cx.weak_entity();
                split("files.split", width, main, side, sizes::keep(TREE_WIDTH))
                    .first()
                    .folds(move |_, cx| {
                        workspace::keep(TREE_HIDDEN, true, cx);
                        _ = this.update(cx, |this, cx| this.sync_tree(false, cx));
                        cx.refresh_windows();
                    })
                    .into_any_element()
            }
        };
        let view = cx.entity();
        column()
            .id("files")
            .test_support()
            .size_full()
            .min_h_0()
            .gap(space::SM)
            .p(space::SM)
            .on_prepaint(move |bounds, _, cx| {
                let (view, width) = (view.clone(), bounds.size.width);
                if view.read(cx).width != width {
                    cx.defer(move |cx| {
                        view.update(cx, |this, cx| {
                            this.width = width;
                            cx.notify();
                        })
                    });
                }
            })
            .children(strip)
            .child(div().flex_1().min_h_0().min_w_0().child(body))
            .children(ask)
    }
}
