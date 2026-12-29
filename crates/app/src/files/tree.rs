//! The files of the session's repositories, or of one of them, in the working tree or at a ref.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use detached_core::git::error_summary;
use detached_core::git::files::TreeSettings;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window,
    div, prelude::FluentBuilder,
};
use kernel::blocking;
use kernel::calls::ScopeId;
use kernel::doc::{Doc, Location};
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy, Resource};
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::{Event, Workspace};
use kit::basis::{Icon, column, raised, row, small};
use kit::controls::{Menu, button, icon_button, item, menu, menu_button};
use kit::patterns::{empty, tree};
use kit::tokens::space;

use super::plugin;
use crate::dock;

mod at;
mod model;
mod private;
mod rows;
#[cfg(test)]
mod tests;

use model::{Dir, Row, build_tree, directory, flatten, rules};
use rows::{Kind, Line};

const NESTING: &str = "tree.nesting";

/// A file was picked in the tree.
pub(super) struct Opened;

/// A file row dragged out of the tree: its path on disk.
#[derive(Clone)]
pub struct DragFile(pub PathBuf);

impl Render for DragFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.0.file_name().map(|n| n.to_string_lossy().into_owned());
        raised(cx)
            .px(space::MD)
            .py(space::XS)
            .child(small(name.unwrap_or_default()))
    }
}

struct Listing {
    rev: Option<String>,
    files: Interest<Dir>,
    private: Interest<Vec<kernel::plugins::files::PrivateGroup>>,
    children: HashMap<String, Interest<Dir>>,
    /// What is shown until `files` are read, with its ref.
    prev: Option<(Option<String>, Entity<Resource<Dir>>)>,
}

impl Listing {
    fn listed<'a>(&self, cx: &'a App) -> Option<&'a Resource<Dir>> {
        self.files
            .loaded(cx)
            .or_else(|| Some(self.prev.as_ref()?.1.read(cx)))
    }

    /// The ref the rows on screen are of.
    fn listed_rev(&self, cx: &App) -> Option<&String> {
        match &self.prev {
            Some((rev, _)) if self.files.loaded(cx).is_none() => rev.as_ref(),
            _ => self.rev.as_ref(),
        }
    }
}

type HiddenMatcher = Rc<dyn Fn(&str) -> bool>;
type LinesKey = (bool, Option<u64>);

pub(super) struct Tree {
    /// The one repository to show; without it those of the session.
    only: Option<String>,
    seen: bool,
    focus: FocusHandle,
    roots: HashMap<String, Listing>,
    scope: ScopeId,
    hidden: Option<(ScopeId, Option<u64>, HiddenMatcher)>,
    lines: Option<(LinesKey, Rc<Vec<Line>>)>,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<Opened> for Tree {}

impl Tree {
    pub fn new(only: Option<String>, seen: bool, cx: &mut Context<Self>) -> Self {
        let workspace = Workspace::global(cx);
        let subscriptions = [
            cx.observe(&workspace, |this, _, cx| this.sync(cx)),
            cx.subscribe(&workspace, |this, _, _: &Event, cx| this.sync(cx)),
            cx.observe(&Settings::global(cx), |this, _, cx| {
                this.hidden = None;
                this.lines = None;
                cx.notify();
            }),
        ];
        let mut this = Tree {
            only,
            seen,
            focus: cx.focus_handle().tab_stop(true),
            roots: HashMap::new(),
            scope: workspace.read(cx).view(cx).scope().id().clone(),
            hidden: None,
            lines: None,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.sync(cx);
        }
        for listing in self.roots.values_mut() {
            listing.files.hold(seen, cx);
            listing.private.hold(seen, cx);
            for child in listing.children.values_mut() {
                child.hold(seen, cx);
            }
        }
    }

    pub fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// The paths of the repositories whose files it shows.
    fn repos(&self, cx: &App) -> Vec<String> {
        if let Some(only) = &self.only {
            return vec![only.clone()];
        }
        let repos = Workspace::get(cx).session_repos().iter();
        repos.map(|r| r.path.clone()).collect()
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let scope = Workspace::get(cx).scope().id();
        if scope != &self.scope {
            self.scope = scope.clone();
            self.roots.clear();
        }
        self.sync_roots(cx);
        cx.notify();
    }

    fn sync_roots(&mut self, cx: &mut Context<Self>) {
        self.lines = None;
        let current = Workspace::get(cx).session_current();
        let repos = self.repos(cx);
        let alone = repos.len() == 1;
        let roots: Vec<_> = repos
            .into_iter()
            .filter(|r| alone || root_open(r, current, cx))
            .map(|r| {
                let rev = Repo::get(cx, &r).and_then(|r| r.tree_ref.clone());
                (r, rev)
            })
            .collect();
        self.roots
            .retain(|path, _| roots.iter().any(|(repo, _)| repo == path));
        for (repo, rev) in roots {
            let old = self.roots.get(&repo);
            if old.is_some_and(|r| r.rev == rev) {
                continue;
            }
            let prev = old.and_then(|root| {
                let loaded = root.files.loaded(cx);
                loaded
                    .map(|_| (root.rev.clone(), root.files.resource().clone()))
                    .or_else(|| root.prev.clone())
            });
            let file = files(cx, &repo, rev.clone());
            let files = Interest::observe_view(file, true, |this, _| this.lines = None, cx);
            let priv_res = private_files(cx, &repo);
            let private = Interest::observe_view(priv_res, true, |this, _| this.lines = None, cx);
            let listing = Listing {
                rev,
                files,
                private,
                children: HashMap::new(),
                prev,
            };
            self.roots.insert(repo, listing);
        }
    }

    fn settings_rev(&self, cx: &App) -> Option<u64> {
        Settings::entity_in(cx, &self.scope).and_then(|s| s.read(cx).revision())
    }

    fn hidden_matcher(&mut self, cx: &App) -> HiddenMatcher {
        let rev = self.settings_rev(cx);
        if let Some((scope, cached_rev, matcher)) = &self.hidden
            && *scope == self.scope
            && *cached_rev == rev
        {
            return Rc::clone(matcher);
        }
        let matcher: HiddenMatcher = Rc::new(
            Settings::in_scope(cx, &self.scope)
                .and_then(|s| s.block::<TreeSettings>("files"))
                .unwrap_or_default()
                .matcher(),
        );
        self.hidden = Some((self.scope.clone(), rev, Rc::clone(&matcher)));
        matcher
    }

    fn file_rows(
        &self,
        repo: &str,
        listing: &Listing,
        nest: bool,
        hidden: &dyn Fn(&str) -> bool,
        cx: &App,
    ) -> Vec<Row> {
        let Some(listed) = listing.listed(cx) else {
            return vec![];
        };
        // Keep cached rows during reconnect reloads so a stale offline error does not wipe them.
        let connected = Workspace::get(cx).scope().is_connected();
        if let Some(error) = &listed.error
            && (listed.value.is_none() || (connected && !listed.loading()))
        {
            return vec![Row {
                path: String::new(),
                depth: 0,
                dir: false,
                ignored: false,
                lazy: false,
                status: None,
                open: false,
                kids: false,
                error: Some(error_summary(error).into()),
            }];
        }
        let Some(root) = &listed.value else {
            return vec![];
        };
        let settings = Settings::in_scope(cx, &self.scope);
        let rules = settings
            .filter(|_| nest)
            .map_or_else(Vec::new, |s| rules(&s.file_nesting));
        let expanded: HashSet<String> = tree_state("tree.expanded", repo, cx).unwrap_or_default();
        let loaded = listing
            .children
            .iter()
            .filter_map(|(path, interest)| {
                let r = interest.loaded(cx)?;
                let dir = match &r.error {
                    Some(e) if r.value.is_none() || (connected && !r.loading()) => Err(e.as_str()),
                    _ => Ok(directory(r.value.as_ref()?, path)?),
                };
                Some((path.as_str(), dir))
            })
            .collect();
        flatten(root, &expanded, &rules, &loaded, hidden)
    }

    fn lines(&mut self, cx: &App) -> Rc<Vec<Line>> {
        let nest = ui_state::get(NESTING, cx).unwrap_or(true);
        let key = (nest, self.settings_rev(cx));
        if let Some((cached, lines)) = &self.lines
            && *cached == key
        {
            return Rc::clone(lines);
        }
        let hidden = self.hidden_matcher(cx);
        let lines = Rc::new(self.build_lines(nest, hidden.as_ref(), cx));
        self.lines = Some((key, Rc::clone(&lines)));
        lines
    }

    fn expand(&mut self, repo: &str, path: &str, on: bool, cx: &mut Context<Self>) {
        self.lines = None;
        if path.is_empty() {
            ui_state::set(&self.scope.ui_key("tree.root", &[repo]), on, cx);
            self.sync_roots(cx);
        } else {
            let key = self.scope.ui_key("tree.expanded", &[repo]);
            let mut set: HashSet<String> =
                tree_state("tree.expanded", repo, cx).unwrap_or_default();
            if on {
                set.insert(path.into());
            } else {
                let sub = format!("{path}/");
                set.retain(|p| p != path && !p.starts_with(&sub));
            }
            ui_state::set(&key, set, cx);
        }
        cx.notify();
    }

    /// Shows the file; `keep` when it is to stay open and take the keyboard.
    fn open(&mut self, line: &Line, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let doc = match &line.kind {
            Kind::PrivateNew {
                kind, default_ext, ..
            } => {
                let (repo, kind) = (line.repo.clone(), kind.clone());
                return private::new_file(repo, kind, default_ext.clone(), window, cx);
            }
            Kind::PrivateFile { item, .. } => {
                let doc = private_doc(&line.repo, item);
                if let Doc::Loose(path) = &doc {
                    let scope = Workspace::get(cx).scope().clone();
                    plugin::opens_from(&scope, path, &line.repo, cx);
                }
                doc
            }
            _ => {
                let Some(listing) = self.roots.get(&line.repo).filter(|_| line.is_file()) else {
                    return;
                };
                let loc = Location {
                    repo: line.repo.clone(),
                    rev: listing.listed_rev(cx).cloned(),
                    path: line.path().into(),
                    line: None,
                    doc: None,
                };
                kernel::nav::visit(cx, &loc);
                loc.into()
            }
        };
        cx.emit(Opened);
        window.defer(cx, move |w, cx| dock::open_doc(doc, keep, w, cx));
    }

    pub(super) fn move_private(
        &self,
        repo: String,
        entry: detached_core::store::PrivateItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let share = entry.scope == detached_core::store::Scope::Local;
        let old = private_doc(&repo, &entry);
        let old_loose = Doc::Loose(entry.path.to_string_lossy().into_owned());
        let (kind, name) = (entry.kind, entry.name);
        let scope = Workspace::get(cx).scope().clone();
        let moved = scope.plugin_private_move(cx, repo.clone(), kind.clone(), name.clone(), share);
        crate::spawn_window(window, cx, async move |cx| match moved.await {
            Err(err) => _ = cx.update(|_, cx| kernel::activity::say(err.to_string(), true, cx)),
            Ok(path) => {
                let new = match share {
                    true => Doc::File(Location {
                        repo: repo.clone(),
                        rev: None,
                        path: private_rel(&kind, &name),
                        line: None,
                        doc: None,
                    }),
                    false => Doc::Loose(path.to_string_lossy().into_owned()),
                };
                _ = cx.update(|window, cx| {
                    if let Doc::Loose(path) = &new {
                        plugin::opens_from(&scope, path, &repo, cx);
                    }
                    crate::panel::replace_file(old.clone(), new.clone(), window, cx);
                    if old_loose != old {
                        crate::panel::replace_file(old_loose, new, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn choose_ref(&self, repo: String, window: &mut Window, cx: &mut Context<Self>) {
        let (this, of) = (cx.weak_entity(), repo.clone());
        let picked = move |cx: &mut App| {
            _ = this.update(cx, |this, cx| {
                if this.repos(cx).len() > 1 {
                    this.expand(&of, "", true, cx);
                }
            });
        };
        at::choose(repo, picked, window, cx);
    }

    /// Reads the folders of the open lines that are listed only on demand.
    fn sync_children(&mut self, lines: &[Line], cx: &mut Context<Self>) {
        let mut changed = false;
        for (repo, listing) in &mut self.roots {
            let open = lines.iter().filter_map(|line| match &line.kind {
                Kind::File(row) if line.repo == *repo && row.lazy && row.open => Some(&row.path),
                _ => None,
            });
            let open: HashSet<_> = open.collect();
            let before = listing.children.len();
            listing.children.retain(|path, _| open.contains(path));
            changed |= listing.children.len() != before;
            if listing.rev.is_some() {
                continue;
            }
            for path in open {
                if !listing.children.contains_key(path) {
                    let child = children(cx, repo, path);
                    let child =
                        Interest::observe_view(child, true, |this, _| this.lines = None, cx);
                    listing.children.insert(path.clone(), child);
                    changed = true;
                }
            }
        }
        if changed {
            self.lines = None;
        }
    }

    fn more(&self, repos: &[String], this: &WeakEntity<Self>, cx: &App) -> Menu {
        let nest = ui_state::get(NESTING, cx).unwrap_or(true);
        let find = crate::keymap::act_item("find.inFiles", "Find in files…", cx);
        let nesting = item("nesting", "Related files under their main one")
            .checked(nest)
            .on_click(move |_, cx| {
                ui_state::set(NESTING, !nest, cx);
                cx.refresh_windows();
            });
        let at = |repo: &String| Repo::get(cx, repo).is_some_and(|r| r.tree_ref.is_some());
        let away: Vec<_> = repos.iter().filter(|r| at(r)).cloned().collect();
        let all = menu().item(find);
        let all = match repos {
            [] => all,
            [repo] => all.item(rows::browse(repo, this)),
            _ => all.item(item("browse", "Browse a branch or tag").inside(
                repos.iter().enumerate().fold(menu(), |all, (ix, repo)| {
                    let name = Workspace::get(cx).name_of(repo).to_owned();
                    all.item(item(("browse", ix), name).on_click(rows::browses(repo, this)))
                }),
            )),
        };
        let all = match away.is_empty() {
            true => all,
            false => all.item(
                item("back", "Back to the working tree").on_click(move |_, cx| {
                    for repo in &away {
                        set_ref(repo, "", cx);
                    }
                }),
            ),
        };
        all.line().item(nesting)
    }

    fn header(&self, repos: Vec<String>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let head = row()
            .id("tree.header")
            .test_support()
            .flex_none()
            .w_full()
            .min_w_0()
            .gap(space::XS);
        let head = match &repos[..] {
            [repo] => {
                let at = Repo::get(cx, repo).and_then(|r| r.tree_ref.clone());
                let away = at.is_some();
                let (choose, back) = (repo.clone(), repo.clone());
                let words = at.unwrap_or_else(|| "Working tree".into());
                head.child(
                    div().min_w_0().child(
                        button("tree.ref", words)
                            .quiet()
                            .shrinks(kit::tokens::width::tag())
                            .icon(Icon::Branch)
                            .opens()
                            .tip("Browse a branch, tag or commit")
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.choose_ref(choose.clone(), w, cx);
                            })),
                    ),
                )
                .when(away, |d| {
                    d.child(
                        icon_button("tree.back", Icon::Close, "Back to the working tree")
                            .on_click(move |_, _, cx| set_ref(&back, "", cx)),
                    )
                })
            }
            repos => {
                let count = kit::fmt::count(repos.len(), "repository", "repositories");
                head.pl(space::SM).child(small(count).dim())
            }
        };
        let more = icon_button("tree.more", Icon::More, "More");
        let this = cx.weak_entity();
        head.child(div().flex_1())
            .child(menu_button(more, move |cx| {
                let tree = this.upgrade();
                tree.map_or_else(menu, |tree| tree.read(cx).more(&repos, &this, cx))
            }))
    }
}

impl Render for Tree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = column()
            .id("tree")
            .test_support()
            .size_full()
            .min_h_0()
            .gap(space::XS);
        let panel = panel.when(self.only.is_none(), |d| {
            d.on_key_down(|e: &gpui_kit::KeyDownEvent, window, cx| {
                if !e.keystroke.modifiers.modified()
                    && e.keystroke.key == "escape"
                    && crate::panel::return_to_chat(window, cx)
                {
                    cx.stop_propagation();
                }
            })
        });
        let lines = self.lines(cx);
        self.sync_children(&lines, cx);
        let repos = self.repos(cx);
        let panel = panel.child(self.header(repos.clone(), cx));
        if lines.is_empty() {
            let read = |l: &Listing| l.listed(cx).is_some_and(|r| !r.loading());
            let words = match (repos.is_empty(), self.roots.values().all(read)) {
                (true, _) => "No repositories here.",
                (_, true) => "No files yet.",
                _ => "Reading the files…",
            };
            // Holds the keyboard while the tree is read again.
            return panel.child(
                div()
                    .id("tree.empty")
                    .test_support()
                    .aria_label(words)
                    .track_focus(&self.focus)
                    .child(empty(words)),
            );
        }
        let w = Workspace::get(cx);
        let local = w.scope().id().is_local();
        let shown = w.shown().and_then(|doc| {
            lines.iter().position(|line| match (&line.kind, doc) {
                (Kind::PrivateFile { item, .. }, Doc::Loose(path)) => {
                    path.as_str() == item.path.to_string_lossy().as_ref()
                }
                (Kind::PrivateFile { item, .. }, Doc::File(loc)) => {
                    item.scope == detached_core::store::Scope::Shared
                        && loc.rev.is_none()
                        && line.repo == loc.repo
                        && loc.path == private_rel(&item.kind, &item.name)
                }
                (Kind::File(_), Doc::File(loc)) => {
                    let rev = self.roots.get(&line.repo).and_then(|r| r.listed_rev(cx));
                    line.repo == loc.repo && line.path() == loc.path && rev == loc.rev.as_ref()
                }
                _ => false,
            })
        });
        let open = |keep: bool| {
            let (lines, this) = (lines.clone(), cx.weak_entity());
            move |ix: usize, w: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.open(&lines[ix], keep, w, cx))
                    .ok();
            }
        };
        let (pick, keep) = (open(false), open(true));
        let (nodes, menus, folds) = (lines.clone(), lines.clone(), lines.clone());
        let (this, tree_of) = (cx.weak_entity(), cx.weak_entity());
        let files = tree("tree.files", "Files", lines.len(), move |ix, _| {
            nodes[ix].node(local)
        })
        .focus(&self.focus)
        .picked(shown)
        .on_pick(pick)
        .on_open(keep)
        .on_fold(move |ix, open, _, cx| {
            let line = &folds[ix];
            let fold = |this: &mut Self, cx: &mut Context<Self>| {
                this.expand(&line.repo, line.path(), open, cx);
            };
            this.update(cx, fold).ok();
        })
        .menu(move |ix, cx| menus[ix].menu(&tree_of, cx));
        panel.child(div().flex_1().min_h_0().child(files))
    }
}

fn private_rel(kind: &str, name: &str) -> String {
    format!(".detached/private/{kind}/{name}")
}

fn private_doc(repo: &str, item: &detached_core::store::PrivateItem) -> Doc {
    match item.scope {
        detached_core::store::Scope::Shared => Doc::File(Location {
            repo: repo.into(),
            rev: None,
            path: private_rel(&item.kind, &item.name),
            line: None,
            doc: None,
        }),
        _ => Doc::Loose(item.path.to_string_lossy().into_owned()),
    }
}

/// Browses `value`, trimmed, in `repo`'s tree; empty goes back to the working tree.
fn set_ref(repo: &str, value: &str, cx: &mut App) {
    let v = value.trim();
    Repo::update(cx, repo, |r, cx| {
        r.tree_ref = (!v.is_empty()).then(|| v.into());
        cx.notify();
    });
}

fn tree_state<T: serde::de::DeserializeOwned>(prefix: &str, repo: &str, cx: &App) -> Option<T> {
    let scope = Workspace::get(cx).scope().id();
    ui_state::get(&scope.ui_key(prefix, &[repo]), cx).or_else(|| {
        if scope.is_local() {
            ui_state::get(&format!("{prefix}.{repo}"), cx)
        } else {
            None
        }
    })
}

fn root_open(repo: &str, current: Option<&str>, cx: &App) -> bool {
    tree_state("tree.root", repo, cx).unwrap_or(current == Some(repo))
}

fn files(cx: &mut App, repo: &str, rev: Option<String>) -> Entity<Resource<Dir>> {
    listing(cx, repo, rev, None)
}

fn private_files(
    cx: &mut App,
    repo: &str,
) -> Entity<Resource<Vec<kernel::plugins::files::PrivateGroup>>> {
    let key = format!("tree.private\0{repo}");
    let scope = Workspace::get(cx).scope().clone();
    let repo = repo.to_string();
    let status = On::status_changed(scope.id(), repo.clone());
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: None,
        },
        vec![status, On::Plugins],
        move |scope, cx| scope.plugin_private_files(cx, repo.clone()),
    )
}

fn children(cx: &mut App, repo: &str, path: &str) -> Entity<Resource<Dir>> {
    listing(cx, repo, None, Some(path.into()))
}

fn listing(
    cx: &mut App,
    repo: &str,
    rev: Option<String>,
    dir: Option<String>,
) -> Entity<Resource<Dir>> {
    let key = format!("tree\0{repo}\0{rev:?}\0{dir:?}");
    let scope = Workspace::get(cx).scope().clone();
    let on = if rev.is_some() {
        vec![On::Refs(repo.into()), On::Head(repo.into())]
    } else {
        vec![On::status_changed(scope.id(), repo)]
    };
    let repo = repo.to_string();
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: None,
        },
        on,
        move |scope, cx| {
            let list = scope.file_tree(cx, repo.clone(), rev.clone(), dir.clone());
            kernel::spawn_or(
                cx,
                || Err(kernel::app_closed()),
                async move |cx| {
                    let entries = list.await?;
                    Ok(cx
                        .update(|cx| blocking::run(cx, move || build_tree(entries)))
                        .await)
                },
            )
        },
    )
}
