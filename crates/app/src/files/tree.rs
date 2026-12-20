//! The Project tool: the repo's files in the working tree or at a ref.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::iter::{self, Peekable};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::str::Chars;

use detached_core::git::files::TreeSettings;
use detached_core::sessions::MemberState;
use detached_core::types::{FileChange, FileEntry};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder, px, uniform_list,
};
use serde::{Deserialize, Serialize};

use super::api::{DiffDoc, Location, Side, show_diff};
use crate::actions;
use crate::shell::{self, Side as Column};
use crate::util::{Status, base_name, dir_name, letter, status_of};
use kernel::blocking;
use kernel::calls::ScopeId;
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy, Resource};
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::{Event, Workspace};
use ui::key_hints::HintClick;
use ui::suggest::{Commit, Focused};
use ui::theme::control::{ICON, SMALL_ICON};
use ui::{self, Icon, Suggest, segmented, space, text, theme};

const MODE: &str = "tree.mode";

/// A file row dragged out of the tree: its path on disk.
#[derive(Clone)]
pub struct DragFile(pub PathBuf);

impl Render for DragFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.0.file_name().map(|n| n.to_string_lossy().into_owned());
        ui::glass(div(), cx)
            .px(ui::theme::segment::PAD)
            .py(space::XS)
            .child(name.unwrap_or_default())
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
pub(crate) enum ExplorerMode {
    Files,
    Changes,
}

pub(crate) fn explorer_mode(cx: &App) -> ExplorerMode {
    ui_state::get(MODE, cx).unwrap_or_else(|| {
        if ui_state::get("tree.changes", cx).unwrap_or(false) {
            ExplorerMode::Changes
        } else {
            ExplorerMode::Files
        }
    })
}

pub(crate) fn choose_explorer(mode: ExplorerMode, window: &mut Window, cx: &mut App) {
    ui_state::set(MODE, mode, cx);
    if !shell::is_chat_only(window, cx) {
        shell::enter_session(window, cx);
    }
    shell::set_side(Column::Explorer, true, window, cx);
    cx.refresh_windows();
}

const NESTING: [(&str, &[&str]); 13] = [
    (".ts", &[".spec.ts", ".test.ts"]),
    (
        ".tsx",
        &[
            ".spec.tsx",
            ".test.tsx",
            ".stories.tsx",
            ".module.css",
            ".module.scss",
        ],
    ),
    (
        ".js",
        &[".spec.js", ".test.js", ".d.ts", ".js.map", ".min.js"],
    ),
    (".jsx", &[".spec.jsx", ".test.jsx", ".module.css"]),
    (".css", &[".css.map", ".min.css"]),
    (".scss", &[".css", ".css.map"]),
    (".go", &["_test.go"]),
    (
        "package.json",
        &[
            "package-lock.json",
            "bun.lock",
            "bun.lockb",
            "pnpm-lock.yaml",
            "yarn.lock",
        ],
    ),
    ("Cargo.toml", &["Cargo.lock"]),
    ("go.mod", &["go.sum"]),
    ("pyproject.toml", &["poetry.lock", "uv.lock"]),
    ("Gemfile", &["Gemfile.lock"]),
    ("composer.json", &["composer.lock"]),
];

#[derive(Default)]
struct Dir {
    path: String,
    /// Sorted, as are `files`.
    dirs: Vec<Dir>,
    files: Vec<FileEntry>,
    dirty: bool,
    ignored: bool,
    lazy: bool,
}

#[derive(Clone)]
struct Row {
    path: String,
    depth: usize,
    dir: bool,
    ignored: bool,
    lazy: bool,
    /// The change's; Modified for a directory or nesting parent with changes below.
    status: Option<Status>,
    open: bool,
    /// Files nest under it.
    kids: bool,
    /// The file it nests under.
    parent: Option<String>,
    /// Why its folder's listing failed; the row stands in for the folder's children.
    error: Option<SharedString>,
}

struct Listing {
    rev: Option<String>,
    files: Interest<Dir>,
    children: HashMap<String, Interest<Dir>>,
    prev: Option<Entity<Resource<Dir>>>,
}

impl Listing {
    fn listed<'a>(&self, cx: &'a App) -> Option<&'a Resource<Dir>> {
        self.files
            .loaded(cx)
            .or_else(|| Some(self.prev.as_ref()?.read(cx)))
    }
}

#[derive(Clone)]
struct TreeRow {
    repo: String,
    index: usize,
    kind: TreeRowKind,
}

#[derive(Clone)]
enum TreeRowKind {
    Root {
        name: String,
        detail: String,
        show_detail: bool,
        pinned_ref: bool,
        open: bool,
        available: bool,
        clean: bool,
    },
    File(Row),
    Change(FileChange),
    CleanGroup {
        count: usize,
        open: bool,
        tip: String,
    },
}

impl TreeRow {
    fn path(&self) -> &str {
        match &self.kind {
            TreeRowKind::Root { .. } | TreeRowKind::CleanGroup { .. } => "",
            TreeRowKind::File(row) => &row.path,
            TreeRowKind::Change(change) => &change.path,
        }
    }

    fn reveal_path(&self, cx: &App) -> Option<PathBuf> {
        if !Workspace::get(cx).scope().id().is_local() {
            return None;
        }
        match &self.kind {
            TreeRowKind::Root {
                available: true, ..
            }
            | TreeRowKind::File(_) => Some(PathBuf::from(ui::menu::checkout_path(
                &self.repo,
                self.path(),
            ))),
            TreeRowKind::Change(c) if status_of(c) != Status::Deleted => {
                Some(PathBuf::from(ui::menu::checkout_path(&self.repo, &c.path)))
            }
            _ => None,
        }
    }

    fn menu(&self, cx: &App) -> ui::Menu {
        if let TreeRowKind::Change(c) = &self.kind {
            let doc = DiffDoc {
                repo: self.repo.clone(),
                path: c.path.clone(),
                orig_path: c.orig_path.clone(),
                left: Side::Head,
                right: Side::Worktree,
            };
            return super::change_menu(doc, status_of(c), cx);
        }
        let repo = self.repo.clone();
        let rel = self.path().to_owned();
        let abs = ui::menu::checkout_path(&self.repo, &rel);
        let file = matches!(&self.kind, TreeRowKind::File(row) if !row.dir && !row.path.is_empty());
        let hidden = match &self.kind {
            TreeRowKind::File(row) => {
                Some(base_name(&row.path)).filter(|name| name.starts_with('.'))
            }
            _ => None,
        }
        .map(|name| (name.to_owned(), Workspace::get(cx).scope().clone()));
        let mut menu = ui::Menu::default();
        if matches!(
            &self.kind,
            TreeRowKind::Root {
                available: false,
                ..
            }
        ) {
            let w = Workspace::get(cx);
            if let Some(set) = w.sessions().iter().find(|s| s.id == w.session_id())
                && let Some(member) = set.members.iter().find(|m| m.path == self.repo)
            {
                let (drop_id, drop_repo, archive_id) =
                    (set.id.clone(), member.repo.clone(), set.id.clone());
                menu = menu
                    .item("Drop from session", move |_, cx| {
                        crate::sessions::provision::drop_members_now(
                            drop_id.clone(),
                            vec![drop_repo.clone()],
                            cx,
                        );
                    })
                    .item("Archive session", move |_, cx| {
                        crate::sessions::provision::archive_now(archive_id.clone(), cx);
                    })
                    .separator();
            }
        }
        if file {
            let (repo, rel) = (repo.clone(), rel.clone());
            menu = menu
                .item("File History", move |w, cx| {
                    crate::history::open_file_history(repo.clone(), rel.clone(), w, cx);
                })
                .separator();
        }
        if let Some(path) = self.reveal_path(cx) {
            menu = menu
                .item(super::REVEAL_LABEL, super::reveal_menu_item(path))
                .separator();
        }
        if !rel.is_empty() {
            menu = menu.item("Copy Relative Path", ui::menu::copy_path(&rel));
        }
        menu = menu.item("Copy Absolute Path", ui::menu::copy_path(&abs));
        if let Some((name, scope)) = hidden {
            menu = menu.item(
                format!("Hide '{name}' in every repository"),
                move |_, cx| {
                    super::settings::hide(&scope, name.clone(), cx);
                },
            );
        }
        menu
    }

    fn context_menu(&self) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + use<> {
        let row = self.clone();
        move |event, window, cx| {
            if event.is_secondary() {
                row.menu(cx).show(event.position(), window, cx);
            }
        }
    }

    fn expandable(&self) -> Option<bool> {
        match &self.kind {
            TreeRowKind::Root {
                open,
                available: true,
                clean: false,
                ..
            } => Some(*open),
            TreeRowKind::CleanGroup { open, .. } => Some(*open),
            TreeRowKind::File(r) if r.dir || r.kids => Some(r.open),
            _ => None,
        }
    }
}

type HiddenMatcher = Rc<dyn Fn(&str) -> bool>;
type RowsKey = (ExplorerMode, bool, Option<u64>);

pub struct Tree {
    live: bool,
    browse: bool,
    clean_open: bool,
    repo_scope: crate::repos::RepoScope,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    field: Entity<Suggest>,
    sel: Option<(String, String)>,
    opened: Option<(String, String)>,
    fade: Option<Task<()>>,
    key: Option<(String, Option<String>)>,
    roots: HashMap<String, Listing>,
    scope: ScopeId,
    hidden: Option<(ScopeId, Option<u64>, HiddenMatcher)>,
    rows: Option<(RowsKey, Rc<Vec<TreeRow>>)>,
    _subscriptions: Vec<Subscription>,
}

impl Tree {
    pub fn new(live: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = Workspace::global(cx);
        let this = cx.weak_entity();
        let field = cx.new(|cx| {
            let field = Suggest::new(
                move |cx| {
                    this.upgrade()
                        .and_then(|t| t.read(cx).ref_repo(cx))
                        .and_then(|repo| Repo::get(cx, &repo))
                        .and_then(|r| r.branch_names.as_ref())
                        .into_iter()
                        .flatten()
                        .map(|n| n.clone().into())
                        .collect()
                },
                window,
                cx,
            );
            field.set_placeholder("Working tree", window, cx);
            field
        });
        let subscriptions = vec![
            cx.observe_in(&workspace, window, |this, _, window, cx| {
                this.sync(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&workspace, window, |this, _, _: &Event, window, cx| {
                this.sync(window, cx);
                cx.notify();
            }),
            cx.observe(&Settings::global(cx), |this, _, cx| {
                this.hidden = None;
                this.rows = None;
                cx.notify();
            }),
            cx.subscribe(&field, |this, _, Commit(value), cx| {
                if let Some(repo) = this.ref_repo(cx) {
                    set_ref(&repo, value, cx);
                    if !value.trim().is_empty() {
                        this.expand(&repo, "", true, cx);
                    }
                }
            }),
            cx.subscribe(&field, |this, _, _: &Focused, cx| {
                if let Some(repo) = this.ref_repo(cx) {
                    Repo::update(cx, &repo, |r, cx| r.load_branch_names(cx));
                }
            }),
        ];
        let mut this = Tree {
            live,
            browse: false,
            clean_open: false,
            repo_scope: crate::repos::RepoScope::Follow,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            field,
            sel: None,
            opened: None,
            fade: None,
            key: None,
            roots: HashMap::new(),
            scope: workspace.read(cx).scope().id().clone(),
            hidden: None,
            rows: None,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    fn ref_repo(&self, cx: &App) -> Option<String> {
        self.repo_scope
            .resolve(Workspace::get(cx))
            .map(String::from)
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rows = None;
        let w = Workspace::get(cx);
        if w.scope().id() != &self.scope {
            self.scope = w.scope().id().clone();
            self.roots.clear();
            self.clean_open = false;
            self.sel = None;
            self.opened = None;
            self.fade = None;
            self.key = None;
        }
        let revision = |path: &str| Repo::get(cx, path).and_then(|r| r.tree_ref.clone());
        let key = self.ref_repo(cx).map(|path| {
            let rev = revision(&path);
            (path, rev)
        });
        self.sync_roots(cx);
        if key != self.key {
            self.key = key;
            let at = self.key.as_ref().and_then(|k| k.1.as_deref());
            self.field.update(cx, |f, cx| {
                f.set_value(at.unwrap_or(""), window, cx);
                f.set_highlighted(at.is_some());
            });
        }
    }

    fn sync_roots(&mut self, cx: &mut Context<Self>) {
        self.rows = None;
        let w = Workspace::get(cx);
        let current = w.session_current();
        let roots: Vec<_> = w
            .session_repos()
            .iter()
            .filter(|r| root_open(&r.path, current, cx))
            .map(|r| {
                (
                    r.path.clone(),
                    Repo::get(cx, &r.path).and_then(|r| r.tree_ref.clone()),
                )
            })
            .collect();
        self.roots
            .retain(|path, _| roots.iter().any(|(repo, _)| repo == path));
        for (repo, rev) in roots {
            if self.roots.get(&repo).is_none_or(|r| r.rev != rev) {
                let file = files(cx, &repo, rev.clone());
                let prev = self.roots.get(&repo).and_then(|root| {
                    root.files
                        .loaded(cx)
                        .map(|_| root.files.resource().clone())
                        .or_else(|| root.prev.clone())
                });
                self.roots.insert(
                    repo,
                    Listing {
                        rev,
                        files: Interest::observe_view(file, true, |this, _| this.rows = None, cx),
                        children: HashMap::new(),
                        prev,
                    },
                );
            }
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
        if let Some(error) = &listed.error
            && (listed.value.is_none() || Workspace::get(cx).scope().is_connected())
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
                parent: None,
                error: Some(error.clone().into()),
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
                    Some(e) if r.value.is_none() || Workspace::get(cx).scope().is_connected() => {
                        Err(e.as_str())
                    }
                    _ => Ok(directory(r.value.as_ref()?, path)?),
                };
                Some((path.as_str(), dir))
            })
            .collect();
        flatten(root, &expanded, &rules, &loaded, hidden)
    }

    fn cached_rows(&mut self, cx: &App) -> Rc<Vec<TreeRow>> {
        let key = (
            explorer_mode(cx),
            ui_state::get("tree.nesting", cx).unwrap_or(true),
            self.settings_rev(cx),
        );
        if let Some((cached_key, rows)) = &self.rows
            && *cached_key == key
        {
            return Rc::clone(rows);
        }
        let hidden = self.hidden_matcher(cx);
        let rows = Rc::new(self.build_rows(key.0, key.1, hidden.as_ref(), cx));
        self.rows = Some((key, Rc::clone(&rows)));
        rows
    }

    fn build_rows(
        &self,
        mode: ExplorerMode,
        nest: bool,
        hidden: &dyn Fn(&str) -> bool,
        cx: &App,
    ) -> Vec<TreeRow> {
        let w = Workspace::get(cx);
        let current = w.session_current();
        let mut rows = vec![];
        let mut file_index = 0;
        let changes = mode == ExplorerMode::Changes;
        let set = w.sessions().iter().find(|s| s.id == w.session_id());
        let mut roots: Vec<_> = w
            .session_repos()
            .iter()
            .map(|r| {
                let detail = Repo::get(cx, &r.path)
                    .and_then(|r| r.tree_ref.clone().or_else(|| r.status()?.branch.clone()));
                let count = changes
                    .then(|| {
                        Repo::get(cx, &r.path)
                            .and_then(Repo::status)
                            .map(|s| s.changes.len())
                    })
                    .flatten();
                (
                    r.path.clone(),
                    r.name.clone(),
                    true,
                    if changes {
                        count
                            .filter(|&n| n > 0)
                            .map_or_else(String::new, |n| n.to_string())
                    } else {
                        detail.unwrap_or_default()
                    },
                    count == Some(0),
                )
            })
            .collect();
        if let Some(set) = set {
            roots.extend(
                set.members
                    .iter()
                    .filter(|m| m.state != MemberState::Ready)
                    .map(|m| {
                        let name = if w.name_of(&m.repo) == m.repo {
                            crate::util::folder_name(&m.repo)
                        } else {
                            w.name_of(&m.repo)
                        };
                        let state = if m.state.is_gone() {
                            "Worktree removed"
                        } else {
                            m.state.label()
                        };
                        (m.path.clone(), name.into(), false, state.into(), false)
                    }),
            );
        }
        let shared = set.and_then(crate::sessions::shared_branch);
        let mut clean_roots = Vec::new();
        for (index, (repo, name, available, detail, clean)) in roots.into_iter().enumerate() {
            if changes && available && clean {
                clean_roots.push((index, repo, name));
                continue;
            }
            let pinned_ref =
                !changes && available && Repo::get(cx, &repo).is_some_and(|r| r.tree_ref.is_some());
            let show_detail = !detail.is_empty()
                && (!self.live
                    || changes
                    || !available
                    || Some(detail.as_str()) != shared
                    || pinned_ref);
            let open = available && root_open(&repo, current, cx);
            rows.push(TreeRow {
                repo: repo.clone(),
                index,
                kind: TreeRowKind::Root {
                    name,
                    detail,
                    show_detail,
                    pinned_ref,
                    open,
                    available,
                    clean: false,
                },
            });
            if open && changes {
                if let Some(status) = Repo::get(cx, &repo).and_then(Repo::status) {
                    for change in &status.changes {
                        rows.push(TreeRow {
                            repo: repo.clone(),
                            index: file_index,
                            kind: TreeRowKind::Change(change.clone()),
                        });
                        file_index += 1;
                    }
                }
                continue;
            }
            if open && let Some(listing) = self.roots.get(&repo) {
                for mut row in self.file_rows(&repo, listing, nest, hidden, cx) {
                    row.depth += 1;
                    rows.push(TreeRow {
                        repo: repo.clone(),
                        index: file_index,
                        kind: TreeRowKind::File(row),
                    });
                    file_index += 1;
                }
            }
        }
        if !clean_roots.is_empty() {
            let tip = clean_roots
                .iter()
                .map(|(_, _, name)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            rows.push(TreeRow {
                repo: String::new(),
                index: 0,
                kind: TreeRowKind::CleanGroup {
                    count: clean_roots.len(),
                    open: self.clean_open,
                    tip,
                },
            });
            if self.clean_open {
                for (index, repo, name) in clean_roots {
                    rows.push(TreeRow {
                        repo,
                        index,
                        kind: TreeRowKind::Root {
                            name,
                            detail: String::new(),
                            show_detail: false,
                            pinned_ref: false,
                            open: false,
                            available: true,
                            clean: true,
                        },
                    });
                }
            }
        }
        rows
    }

    fn expand(&mut self, repo: &str, path: &str, on: bool, cx: &mut Context<Self>) {
        self.rows = None;
        if repo.is_empty() {
            self.clean_open = on;
            cx.notify();
            return;
        }
        if path.is_empty() {
            ui_state::set(&self.scope.ui_key("tree.root", &[repo]), on, cx);
            self.sync_roots(cx);
        } else {
            let key = self.scope.ui_key("tree.expanded", &[repo]);
            let mut set: HashSet<String> =
                tree_state("tree.expanded", repo, cx).unwrap_or_default();
            if on {
                set.insert(path.into());
                self.opened = Some((repo.into(), path.into()));
                self.fade = Some(cx.spawn(async |this, cx| {
                    cx.background_executor().timer(ui::motion::FAST).await;
                    _ = this.update(cx, |t, _| t.opened = None);
                }));
            } else {
                let sub = format!("{path}/");
                set.retain(|p| p != path && !p.starts_with(&sub));
            }
            ui_state::set(&key, set, cx);
        }
        cx.notify();
    }

    fn activate(
        &mut self,
        repo: &str,
        path: &str,
        expand: Option<bool>,
        keep: bool,
        cx: &mut Context<Self>,
    ) {
        self.sel = Some((repo.into(), path.into()));
        if path.is_empty() {
            if let Some(open) = expand {
                self.expand(repo, path, !open, cx);
            }
        } else if let Some(listing) = self.roots.get(repo) {
            let rev = listing.rev.clone();
            if let Some(open) = expand {
                self.expand(repo, path, !open, cx);
            } else {
                let loc = Location {
                    repo: repo.into(),
                    rev,
                    path: path.into(),
                    line: None,
                    doc: None,
                };
                kernel::nav::visit(cx, &loc);
                Workspace::global(cx).update(cx, |w, cx| w.show_tab(loc.into(), keep, cx));
            }
        }
        cx.notify();
    }

    fn open_change(&mut self, repo: &str, change: &FileChange, cx: &mut Context<Self>) {
        self.sel = Some((repo.into(), change.path.clone()));
        show_diff(
            cx,
            DiffDoc {
                repo: repo.into(),
                path: change.path.clone(),
                orig_path: change.orig_path.clone(),
                left: Side::Head,
                right: Side::Worktree,
            },
            false,
        );
        cx.notify();
    }

    fn go(&mut self, rows: &[(usize, &TreeRow)], i: isize, cx: &mut Context<Self>) {
        let Some(last) = rows.len().checked_sub(1) else {
            return;
        };
        let (index, row) = rows[i.clamp(0, last as isize) as usize];
        self.sel = Some((row.repo.clone(), row.path().into()));
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn key_down(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let rows = self.cached_rows(cx);
        let selectable: Vec<_> = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| match &row.kind {
                TreeRowKind::File(row) => row.error.is_none(),
                _ => true,
            })
            .collect();
        let at = selectable
            .iter()
            .position(|(_, r)| self.selected(&r.repo, r.path()));
        if ui::menu::is_trigger(e) {
            if let Some((index, row)) = at
                .map(|i| selectable[i])
                .filter(|(_, r)| !matches!(r.kind, TreeRowKind::CleanGroup { .. }))
            {
                let pos = ui::menu::list_anchor(&self.scroll, index, theme::files::tree_row());
                row.menu(cx).show(pos, w, cx);
                cx.stop_propagation();
            }
            return;
        }
        let i = at.map_or(-1, |i| i as isize);
        let m = &e.keystroke.modifiers;
        match (e.keystroke.key.as_str(), at.map(|i| selectable[i].1)) {
            ("space", Some(r)) if !m.control && !m.alt && !m.platform => {
                if !self.quick_look(&rows, r, w, cx) {
                    return;
                }
            }
            ("down", _) => self.go(&selectable, i + 1, cx),
            ("up", _) => self.go(&selectable, i - 1, cx),
            ("right", Some(r)) if r.expandable().is_some() => {
                self.expand(&r.repo, r.path(), true, cx)
            }
            ("left", Some(r)) if r.expandable() == Some(true) => {
                self.expand(&r.repo, r.path(), false, cx)
            }
            ("left", Some(r)) => {
                let parent = match &r.kind {
                    TreeRowKind::Root { clean: true, .. } => {
                        selectable.iter().position(|(_, x)| x.repo.is_empty())
                    }
                    TreeRowKind::File(row) => {
                        let up = row.parent.as_deref().unwrap_or(dir_name(&row.path));
                        selectable
                            .iter()
                            .position(|(_, x)| x.repo == r.repo && x.path() == up)
                    }
                    _ => selectable
                        .iter()
                        .position(|(_, x)| x.repo == r.repo && x.path().is_empty()),
                };
                if let Some(p) = parent {
                    self.go(&selectable, p as isize, cx);
                }
            }
            ("enter", Some(r)) => match &r.kind {
                TreeRowKind::File(row) => {
                    self.activate(&r.repo, r.path(), row.dir.then_some(row.open), true, cx)
                }
                TreeRowKind::Change(change) => self.open_change(&r.repo, change, cx),
                _ => self.activate(&r.repo, r.path(), r.expandable(), true, cx),
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    fn quick_look(
        &self,
        rows: &[TreeRow],
        current: &TreeRow,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::shell::popups::{QuickLookItem, open_quick_look};
        let ws = Workspace::get(cx);
        let (items, positions): (Vec<QuickLookItem>, Vec<(usize, String, String)>) =
            match &current.kind {
                TreeRowKind::File(row) if !row.dir && row.error.is_none() => rows
                    .iter()
                    .enumerate()
                    .filter_map(|(row_ix, r)| {
                        let TreeRowKind::File(f) = &r.kind else {
                            return None;
                        };
                        if f.dir || f.error.is_some() {
                            return None;
                        }
                        let rev = self.roots.get(&r.repo).and_then(|l| l.rev.clone());
                        Some((
                            QuickLookItem::File {
                                repo: r.repo.clone(),
                                repo_name: ws.name_of(&r.repo).to_string(),
                                rev,
                                path: f.path.clone(),
                                status: f.status,
                            },
                            (row_ix, r.repo.clone(), f.path.clone()),
                        ))
                    })
                    .unzip(),
                TreeRowKind::Change(_) => rows
                    .iter()
                    .enumerate()
                    .filter_map(|(row_ix, r)| {
                        let TreeRowKind::Change(c) = &r.kind else {
                            return None;
                        };
                        Some((
                            QuickLookItem::Diff {
                                doc: DiffDoc {
                                    repo: r.repo.clone(),
                                    path: c.path.clone(),
                                    orig_path: c.orig_path.clone(),
                                    left: Side::Head,
                                    right: Side::Worktree,
                                },
                                repo_name: ws.name_of(&r.repo).to_string(),
                                status: Some(status_of(c)),
                            },
                            (row_ix, r.repo.clone(), c.path.clone()),
                        ))
                    })
                    .unzip(),
                _ => return false,
            };
        let Some(idx) = positions
            .iter()
            .position(|(_, r, p)| r == &current.repo && p == current.path())
        else {
            return false;
        };
        let weak = cx.weak_entity();
        let on_select: crate::shell::popups::OnSelect = Rc::new(move |next, _, cx| {
            if let Some((row_ix, repo, path)) = positions.get(next).cloned() {
                weak.update(cx, |tree, cx| {
                    tree.sel = Some((repo, path));
                    tree.scroll.scroll_to_item(row_ix, ScrollStrategy::Nearest);
                    cx.notify();
                })
                .ok();
            }
        });
        open_quick_look(items, idx, Some(on_select), w, cx);
        true
    }

    fn selected(&self, repo: &str, path: &str) -> bool {
        self.sel
            .as_ref()
            .is_some_and(|(r, p)| r == repo && p == path)
    }

    fn header(
        &self,
        current: ExplorerMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        use ExplorerMode::{Changes, Files};
        let t = theme(cx);
        let at = self.key.as_ref().is_some_and(|k| k.1.is_some());
        let any_at = at
            || Workspace::get(cx)
                .session_repos()
                .iter()
                .any(|r| Repo::get(cx, &r.path).is_some_and(|r| r.tree_ref.is_some()));
        let nest = ui_state::get("tree.nesting", cx).unwrap_or(true);
        let tip = |tip: &'static str| {
            move |window: &mut Window, cx: &mut App| Tooltip::new(tip).build(window, cx)
        };
        let mode_entity = cx.entity();
        let mode = |index, id, label, icon, value, count, action| {
            let entity = mode_entity.clone();
            let set_mode = move |next: ExplorerMode, cx: &mut App| {
                entity.update(cx, |this, cx| {
                    ui_state::set(MODE, next, cx);
                    this.sel = None;
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                });
            };
            let on_click = set_mode.clone();
            segmented::on_arrows(
                segmented::icon(id, label, icon, count, action, current == value, cx)
                    .test_support()
                    .on_hint_click(move |_, _, cx| on_click(value, cx)),
                index,
                2,
                move |next, _, cx| set_mode([Files, Changes][next], cx),
            )
        };
        let changes = if self.live {
            let mut seen = HashSet::new();
            Workspace::get(cx)
                .session_repos()
                .iter()
                .try_fold(0, |total, repo| {
                    let repo = Repo::get(cx, &repo.path)?;
                    if seen.insert(repo.path.as_str()) {
                        Some(total + repo.status()?.changes.len())
                    } else {
                        Some(total)
                    }
                })
        } else {
            None
        };
        let tools = div()
            .flex()
            .flex_none()
            .items_center()
            .ml_auto()
            .child(
                ui::titled(
                    ui::icon_button("tree.find", Icon::Search.size(ICON), cx).on_hint_click(
                        |_, window, cx| actions::dispatch(window, cx, "find.inFiles"),
                    ),
                    "Find in files",
                )
                .test_support(),
            )
            .when(self.live, |d| {
                let can_browse = self.key.is_some() && current == Files;
                let browse = ui::titled(
                    ui::icon_button("tree.browse", Icon::Branch.size(ICON), cx),
                    "Browse a branch, tag or commit",
                )
                .when(any_at && can_browse, |d| d.text_color(t.accent))
                .when(!can_browse, |d| d.opacity(0.4))
                .when(can_browse, |d| {
                    d.on_hint_click(cx.listener(|this, _, _, cx| {
                        this.browse = !this.browse;
                        cx.notify();
                    }))
                });
                let fold = ui::icon_button("explorer.fold", Icon::PanelLeft.size(ICON), cx);
                let fold = if current == Files {
                    ui::titled_action(fold, "Hide files", "panel.project")
                } else {
                    ui::titled(fold, "Hide explorer")
                };
                d.child(ui::disabled(browse, !can_browse).test_support())
                    .child(
                        fold.test_support()
                            .on_hint_click(|_, w, cx| shell::toggle_side(Column::Explorer, w, cx)),
                    )
            });
        let modes = div()
            .id("tree.header")
            .test_support()
            .flex()
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(space::XXS)
            .when(self.live, |d| d.px(space::XS).py(space::XS))
            .when(!self.live, |d| {
                ui::band(d, cx).h(ui::GAP * 4.).px(ui::GAP * 0.8)
            })
            .child(
                segmented::group("tree.modes", cx)
                    .flex_none()
                    .child(mode(
                        0,
                        "tree.files",
                        "Files",
                        Icon::Folder,
                        Files,
                        None,
                        Some("panel.project"),
                    ))
                    .child(mode(
                        1,
                        "tree.changes",
                        "Changes",
                        Icon::Changes,
                        Changes,
                        changes,
                        None,
                    )),
            )
            .child(tools);
        let entity = cx.entity();
        let repo_picker = crate::repos::repo_picker(
            "tree.repo",
            &self.repo_scope,
            false,
            move |next, window, cx| {
                entity.update(cx, |this, cx| {
                    if this.repo_scope != next {
                        this.repo_scope = next;
                        this.sync(window, cx);
                        cx.notify();
                    }
                });
            },
            window,
            cx,
        );
        let back = ui::icon_button("tree.back", Icon::Close.size(SMALL_ICON), cx)
            .test_support()
            .aria_label("Back to the working tree")
            .tooltip(tip("Back to the working tree"))
            .on_hint_click(cx.listener(|this, _, _, cx| {
                if let Some(repo) = this.ref_repo(cx) {
                    set_ref(&repo, "", cx);
                }
            }));
        let ref_input = div()
            .id("tree.ref")
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XS)
            .when(self.live, |d| d.min_w_0().flex_1())
            .when(!self.live, |d| d.w(px(120.)))
            .tooltip(tip("Browse a branch, tag or commit"))
            .child(
                div()
                    .flex()
                    .text_color(if at { t.accent } else { t.muted })
                    .child(Icon::Branch.size(SMALL_ICON)),
            )
            .child(div().flex_1().min_w_0().child(self.field.clone()));
        let nesting = ui::icon_button("tree.nesting", Icon::Tree.size(ICON), cx)
            .test_support()
            .role(Role::Button)
            .aria_label("Nest related files")
            .aria_toggled(nest.into())
            .when(nest, |b| b.text_color(t.accent))
            .tooltip(tip("Nest related files"))
            .on_hint_click(cx.listener(move |_, _, _, cx| {
                ui_state::set("tree.nesting", !nest, cx);
                cx.notify();
            }));
        let editing = self.live && self.browse && current == Files && self.key.is_some();
        let ref_bar = if self.live {
            let done = ui::quiet_button("tree.browse.done", "Done", cx)
                .test_support()
                .on_hint_click(cx.listener(|this, _, w, cx| {
                    this.browse = false;
                    w.focus(&this.focus, cx);
                    cx.notify();
                }));
            let bar = ui::band(div(), cx)
                .flex()
                .flex_col()
                .flex_none()
                .min_w_0()
                .overflow_hidden()
                .gap(space::XS)
                .px(space::MD)
                .py(space::XS);
            if let Some(picker) = repo_picker {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .min_w_0()
                        .child(picker)
                        .child(div().flex_1())
                        .child(nesting)
                        .child(done),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .min_w_0()
                        .child(ref_input)
                        .when(at, |d| d.child(back)),
                )
            } else {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .min_w_0()
                        .child(ref_input)
                        .when(at, |d| d.child(back))
                        .child(nesting)
                        .child(done),
                )
            }
        } else {
            ui::band(div(), cx)
                .flex()
                .flex_none()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap(space::SM)
                .h(theme::scale(px(36.)))
                .px(space::LG)
                .child(
                    div()
                        .flex_1()
                        .text_size(text::title())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Browse"),
                )
                .children(repo_picker)
                .child(ref_input)
                .when(at, |d| d.child(back))
                .child(nesting)
        };
        div()
            .flex()
            .flex_col()
            .when(!editing, |d| d.child(modes))
            .when(
                editing || (!self.live && current == Files && self.key.is_some()),
                |d| d.child(ref_bar),
            )
    }

    fn row(&self, entry: &TreeRow, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let on = self.selected(&entry.repo, entry.path());
        let i = entry.index;
        let r = match &entry.kind {
            TreeRowKind::CleanGroup { count, open, tip } => {
                let label: SharedString = format!("{count} clean").into();
                let tip: SharedString = tip.clone().into();
                let open = *open;
                return ui::list_row("tree.clean", on, focused, cx)
                    .role(Role::TreeItem)
                    .aria_label(label.clone())
                    .aria_expanded(open)
                    .tooltip(move |w, cx| {
                        let tip = tip.clone();
                        Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                            .build(w, cx)
                    })
                    .test_support()
                    .w_full()
                    .min_w_0()
                    .aria_selected(on)
                    .h(theme::files::tree_row())
                    .px(space::MD)
                    .gap(space::SM)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .on_hint_click(cx.listener(move |this, _, _, cx| {
                        this.activate("", "", Some(open), false, cx)
                    }))
                    .child(
                        div().w(theme::control::SMALL_ICON).flex_none().child(
                            if open { Icon::Down } else { Icon::Chevron }
                                .size(theme::control::SMALL_ICON),
                        ),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .into_any_element();
            }
            TreeRowKind::Change(change) => {
                let (repo, change) = (entry.repo.clone(), change.clone());
                let status = status_of(&change);
                let tip = ui::change_tip(&change.path, change.orig_path.as_deref());
                return ui::list_row(("tree.change", i), on, focused, cx)
                    .w_full()
                    .test_support()
                    .aria_label(change.path.clone())
                    .aria_selected(on)
                    .h(theme::files::tree_row())
                    .pl(space::MD + space::LG)
                    .pr(space::MD)
                    .gap(space::SM)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(
                        ui::status(status, cx)
                            .id("tree.changeStatus")
                            .test_support()
                            .aria_label(letter(status)),
                    )
                    .child(ui::change_label(
                        &change.path,
                        change.orig_path.as_deref(),
                        status,
                        cx,
                    ))
                    .on_aux_click(entry.context_menu())
                    .on_hint_click(
                        cx.listener(move |this, _, _, cx| this.open_change(&repo, &change, cx)),
                    )
                    .into_any_element();
            }
            TreeRowKind::File(r) => r,
            TreeRowKind::Root {
                name,
                detail,
                show_detail,
                pinned_ref,
                open,
                available,
                clean,
            } => {
                let (repo, open, available, clean) =
                    (entry.repo.clone(), *open, *available, *clean);
                let reset_repo = entry.repo.clone();
                let tip = if detail.is_empty() {
                    name.clone()
                } else {
                    format!("{name} · {detail}")
                };
                return ui::list_row(("tree.root", i), on, focused, cx)
                    .test_support()
                    .role(Role::TreeItem)
                    .aria_label(name.clone())
                    .aria_description(detail.clone())
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .w_full()
                    .min_w_0()
                    .aria_selected(on)
                    .when(available && !clean, |el| el.aria_expanded(open))
                    .on_aux_click(entry.context_menu())
                    .h(theme::files::tree_row())
                    .when(clean, |d| {
                        d.pl(space::MD + space::LG)
                            .pr(space::MD)
                            .text_color(t.muted)
                    })
                    .when(!clean, |d| d.px(space::MD))
                    .gap(space::SM)
                    .on_hint_click(cx.listener(move |this, _, _, cx| {
                        this.activate(&repo, "", (available && !clean).then_some(open), false, cx)
                    }))
                    .when(!clean, |d| {
                        d.child(
                            div()
                                .w(theme::control::SMALL_ICON)
                                .flex_none()
                                .text_color(t.muted)
                                .child(
                                    if open { Icon::Down } else { Icon::Chevron }
                                        .size(theme::control::SMALL_ICON),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(!clean, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(name.clone()),
                    )
                    .when(*show_detail, |d| {
                        d.child(
                            div()
                                .id(("tree.root.detail", i))
                                .test_support()
                                .aria_label(detail.clone())
                                .max_w(gpui_kit::relative(0.36))
                                .min_w_0()
                                .truncate()
                                .font_family(ui::theme::mono(cx))
                                .text_size(text::label())
                                .text_color(if !available {
                                    t.warning
                                } else if *pinned_ref {
                                    t.accent
                                } else {
                                    t.muted
                                })
                                .child(detail.clone()),
                        )
                    })
                    .when(*pinned_ref, |d| {
                        d.child(
                            ui::titled(
                                ui::icon_button(
                                    ("tree.root.reset", i),
                                    Icon::Close.size(theme::control::CHEVRON),
                                    cx,
                                ),
                                "Back to the working tree",
                            )
                            .test_support()
                            .h(theme::scale(px(18.)))
                            .min_w(theme::scale(px(18.)))
                            .px(space::XXS)
                            .on_hint_click(move |_, _, cx| {
                                cx.stop_propagation();
                                set_ref(&reset_repo, "", cx);
                            }),
                        )
                    })
                    .into_any_element();
            }
        };
        if let Some(e) = &r.error {
            return ui::list_row(("tree.error", i), on, focused, cx)
                .test_support()
                .aria_label(e.clone())
                .h(theme::files::tree_row())
                .pl(space::XXL + space::LG * r.depth)
                .pr(space::MD)
                .text_color(t.error)
                .child(div().min_w_0().truncate().child(e.clone()))
                .into_any_element();
        }
        let name = base_name(&r.path).to_string();
        let chevron = div()
            .flex()
            .flex_none()
            .w(theme::control::SMALL_ICON)
            .text_color(t.muted)
            .when(r.dir || r.kids, |d| {
                d.child(
                    if r.open { Icon::Down } else { Icon::Chevron }
                        .size(theme::control::SMALL_ICON),
                )
            });
        let chevron = match r.dir || r.kids {
            true => {
                let (repo, path, open) = (entry.repo.clone(), r.path.clone(), r.open);
                let toggle = cx.listener(move |this, _, _, cx| {
                    this.expand(&repo, &path, !open, cx);
                    cx.stop_propagation();
                });
                let chevron = chevron.id(("tree.chevron", i)).test_support();
                chevron.on_hint_click(toggle).into_any_element()
            }
            false => chevron.into_any_element(),
        };
        const NOT_INDEXED: &str = "Not indexed: ignored by git, so quick open and search skip it";
        let tip: SharedString = if r.ignored {
            NOT_INDEXED.into()
        } else {
            r.path.clone().into()
        };
        let repo = entry.repo.clone();
        let (path, expand) = (r.path.clone(), r.dir.then_some(r.open));
        let fresh = self.opened.as_ref().is_some_and(|(repo, folder)| {
            *repo == entry.repo
                && (r.parent.as_deref() == Some(folder)
                    || r.path
                        .strip_prefix(folder)
                        .is_some_and(|p| p.starts_with('/')))
        });
        let el = ui::list_row(("tree.row", i), on, focused, cx)
            .test_support()
            .role(Role::TreeItem)
            .aria_label(name.clone())
            .when_some(r.status, |d, s| {
                d.aria_description(format!("{s:?}").to_lowercase())
            })
            .when(r.status == Some(Status::Conflict), |d| {
                d.text_color(t.error)
            })
            .when(r.ignored, |d| {
                d.text_color(t.muted).aria_description("ignored")
            })
            .when(
                self.scope.is_local()
                    && !r.dir
                    && self.roots.get(&entry.repo).is_some_and(|l| l.rev.is_none()),
                |d| {
                    let file = DragFile(std::path::Path::new(&repo).join(&r.path));
                    d.on_drag(file, |file, _, _, cx| cx.new(|_| file.clone()))
                },
            )
            .on_aux_click(entry.context_menu())
            .aria_selected(on)
            .when(r.dir || r.kids, |d| d.aria_expanded(r.open))
            .relative()
            .w_full()
            .h(theme::files::tree_row())
            .gap(space::XS)
            .pl(space::MD + space::LG * r.depth)
            .pr(space::MD)
            .whitespace_nowrap()
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hint_click(cx.listener(move |this, e: &gpui_kit::ClickEvent, w, cx| {
                if e.modifiers().alt && expand.is_none() && !path.is_empty() {
                    let loc = Location {
                        repo: repo.clone(),
                        rev: this.roots.get(&repo).and_then(|r| r.rev.clone()),
                        path: path.clone(),
                        line: None,
                        doc: None,
                    };
                    kernel::nav::visit(cx, &loc);
                    crate::dock::open_beside(loc.into(), true, e.click_count() > 1, w, cx);
                } else {
                    this.activate(&repo, &path, expand, e.click_count() > 1, cx);
                }
            }))
            .children((0..r.depth).map(|d| {
                let guide = div().absolute().top_0().bottom_0().w(px(1.)).bg(t.line);
                guide.left(space::MD + theme::control::SMALL_ICON / 2. + space::LG * d)
            }))
            .child(chevron)
            .when(r.dir, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .text_color(t.muted)
                        .child(Icon::Folder.size(ICON)),
                )
            })
            .child(
                div()
                    .id("name")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(name),
            )
            .when_some(r.status.filter(|_| !r.ignored && !r.dir), |d, s| {
                d.child(
                    div()
                        .id(("tree.fileStatus", i))
                        .test_support()
                        .aria_label(letter(s))
                        .flex_none()
                        .font_family(ui::theme::mono(cx))
                        .text_size(text::letter())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.status(s))
                        .child(letter(s)),
                )
            })
            .when(r.ignored, |d| {
                d.child(
                    div()
                        .id("tree.not-indexed")
                        .test_support()
                        .aria_label("Not indexed")
                        .flex()
                        .flex_none()
                        .text_color(t.muted)
                        .tooltip(|window, cx| Tooltip::new(NOT_INDEXED).build(window, cx))
                        .child(Icon::EyeOff.size(SMALL_ICON)),
                )
            });
        match fresh {
            true => ui::appear(r.path.clone(), el, 2., ui::motion::FAST).into_any_element(),
            false => el.into_any_element(),
        }
    }
}

impl Render for Tree {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = explorer_mode(cx);
        let panel = div()
            .id("tree")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .pb(ui::GAP / 2.)
            .child(self.header(mode, window, cx));
        let rows = self.cached_rows(cx);
        let selected_reveal = rows
            .iter()
            .find(|r| self.selected(&r.repo, r.path()))
            .and_then(|r| r.reveal_path(cx));
        match selected_reveal {
            Some(path) => super::bind_reveal(&self.focus, super::RevealTarget::Path(path), cx),
            None => super::unbind_reveal(&self.focus, cx),
        }
        let mut children_changed = false;
        for (repo, listing) in &mut self.roots {
            let visible = rows.iter().filter_map(|entry| match &entry.kind {
                TreeRowKind::File(row) if entry.repo == *repo && row.lazy && row.open => {
                    Some(&row.path)
                }
                _ => None,
            });
            let paths: HashSet<_> = visible.collect();
            let before = listing.children.len();
            listing.children.retain(|path, _| paths.contains(path));
            children_changed |= listing.children.len() != before;
            if listing.rev.is_none() {
                for path in paths {
                    if !listing.children.contains_key(path) {
                        let child = children(cx, repo, path);
                        listing.children.insert(
                            path.clone(),
                            Interest::observe_view(child, true, |this, _| this.rows = None, cx),
                        );
                        children_changed = true;
                    }
                }
            }
        }
        if children_changed {
            self.rows = None;
        }
        let body = if rows.is_empty() {
            let message = "No repositories";
            div()
                .id("tree.empty")
                .test_support()
                .aria_label(message)
                .p(space::LG)
                .text_color(theme(cx).muted)
                .child(message)
                .into_any_element()
        } else {
            let focused = self.focus.contains_focused(window, cx);
            let list = uniform_list(
                "tree.list",
                rows.len(),
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .map(|i| this.row(&rows[i], focused, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .px(space::SM);
            div()
                .id("tree.rows")
                .test_support()
                .role(Role::Tree)
                .track_focus(&self.focus)
                .flex_1()
                .min_h_0()
                .on_key_down(cx.listener(Self::key_down))
                .child(list)
                .into_any_element()
        };
        let session_notice = {
            let w = Workspace::get(cx);
            w.sessions()
                .iter()
                .find(|s| s.id == w.session_id() && s.archived.is_none())
                .and_then(|set| {
                    let problem_repos: Vec<_> = set
                        .members
                        .iter()
                        .filter(|m| m.state != MemberState::Ready)
                        .map(|m| m.repo.clone())
                        .collect();
                    if problem_repos.is_empty() {
                        return None;
                    }
                    let gone = set.worktrees_gone();
                    let label = if gone {
                        "Worktree removed"
                    } else {
                        "Checkout problem"
                    };
                    let (archive_id, drop_id) = (set.id.clone(), set.id.clone());
                    let t = theme(cx);
                    Some(
                        ui::card(div(), cx)
                            .id("tree.session.state")
                            .test_support()
                            .aria_label(label)
                            .mx(space::SM)
                            .mt(space::SM)
                            .p(space::MD)
                            .flex()
                            .flex_col()
                            .gap(space::SM)
                            .child(
                                div()
                                    .text_size(text::small())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if gone { t.fg } else { t.wait })
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(space::XS)
                                    .child(
                                        ui::quiet_button(
                                            "tree.session.archive",
                                            "Archive session",
                                            cx,
                                        )
                                        .test_support()
                                        .on_hint_click(
                                            move |_, _, cx| {
                                                crate::sessions::provision::archive_now(
                                                    archive_id.clone(),
                                                    cx,
                                                );
                                            },
                                        ),
                                    )
                                    .child(
                                        ui::button("tree.session.drop", "Drop from session", cx)
                                            .test_support()
                                            .on_hint_click(move |_, _, cx| {
                                                crate::sessions::provision::drop_members_now(
                                                    drop_id.clone(),
                                                    problem_repos.clone(),
                                                    cx,
                                                );
                                            }),
                                    ),
                            ),
                    )
                })
        };
        panel.child(body).children(session_notice)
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

/// The defaults, then the settings' rules; one for a default's suffix replaces its kids in place.
fn rules(user: &BTreeMap<String, Vec<String>>) -> Vec<(&str, Vec<&str>)> {
    let mut rules: Vec<(&str, Vec<&str>)> = NESTING.iter().map(|&(m, k)| (m, k.to_vec())).collect();
    for (main, kids) in user {
        let kids = kids.iter().map(String::as_str).collect();
        match rules.iter_mut().find(|r| r.0 == *main) {
            Some(r) => r.1 = kids,
            None => rules.push((main, kids)),
        }
    }
    rules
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
    let on = if rev.is_some() {
        vec![On::Refs(repo.into()), On::Head(repo.into())]
    } else {
        vec![On::Status(repo.into())]
    };
    let scope = Workspace::get(cx).scope().clone();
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

fn directory<'a>(root: &'a Dir, path: &str) -> Option<&'a Dir> {
    if root.path == path {
        return Some(root);
    }
    root.dirs.iter().find_map(|d| directory(d, path))
}

fn build_tree(entries: Vec<FileEntry>) -> Dir {
    let mut root = Dir::default();
    for e in entries {
        let dirty = e.change.is_some();
        let mut d = &mut root;
        let folder = e.path.ends_with('/');
        let parent = if folder {
            e.path.trim_end_matches('/')
        } else {
            dir_name(&e.path)
        };
        for name in parent.split('/').filter(|n| !n.is_empty()) {
            d.dirty |= dirty;
            // Paths come sorted, so a directory's entries follow each other.
            let i = match d.dirs.iter().rposition(|s| base_name(&s.path) == name) {
                Some(i) => i,
                None => {
                    let path = match d.path.as_str() {
                        "" => name.to_string(),
                        p => format!("{p}/{name}"),
                    };
                    d.dirs.push(Dir {
                        path,
                        ..Dir::default()
                    });
                    d.dirs.len() - 1
                }
            };
            d = &mut d.dirs[i];
        }
        d.dirty |= dirty;
        if folder {
            d.ignored = e.ignored;
            d.lazy = e.lazy;
        } else {
            d.files.push(e);
        }
    }
    sort(&mut root);
    root
}

fn sort(d: &mut Dir) {
    d.dirs
        .sort_by(|a, b| natural(base_name(&a.path), base_name(&b.path)));
    d.files.sort_by(|a, b| natural(&a.path, &b.path));
    d.dirs.iter_mut().for_each(sort);
}

/// As localeCompare with base sensitivity and numeric: case ignored, digit runs by value.
fn natural(a: &str, b: &str) -> Ordering {
    fn number(s: &mut Peekable<Chars>) -> (usize, String) {
        let n: String = iter::from_fn(|| s.next_if(char::is_ascii_digit)).collect();
        let n = n.trim_start_matches('0');
        (n.len(), n.into())
    }
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let o = match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => Ordering::Less,
            (_, None) => Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                number(&mut a).cmp(&number(&mut b))
            }
            (Some(x), Some(y)) => {
                a.next();
                b.next();
                x.to_lowercase().cmp(y.to_lowercase())
            }
        };
        if o.is_ne() {
            return o;
        }
    }
}

/// Visible rows: directories first, then files; children of expanded rows only.
fn flatten(
    root: &Dir,
    expanded: &HashSet<String>,
    rules: &[(&str, Vec<&str>)],
    loaded: &HashMap<&str, Result<&Dir, &str>>,
    hidden: &(impl Fn(&str) -> bool + ?Sized),
) -> Vec<Row> {
    let mut out = vec![];
    walk(root, 0, expanded, rules, loaded, hidden, &mut out);
    out
}

fn walk(
    d: &Dir,
    depth: usize,
    expanded: &HashSet<String>,
    rules: &[(&str, Vec<&str>)],
    loaded: &HashMap<&str, Result<&Dir, &str>>,
    hidden: &(impl Fn(&str) -> bool + ?Sized),
    out: &mut Vec<Row>,
) {
    let row = |path: &str, status, parent: Option<&str>| Row {
        path: path.into(),
        depth: depth + parent.is_some() as usize,
        dir: false,
        ignored: false,
        lazy: false,
        status,
        open: expanded.contains(path),
        kids: false,
        parent: parent.map(String::from),
        error: None,
    };
    for sub in d.dirs.iter().filter(|d| !hidden(&d.path)) {
        out.push(Row {
            dir: true,
            ignored: sub.ignored,
            lazy: sub.lazy,
            ..row(&sub.path, sub.dirty.then_some(Status::Modified), None)
        });
        if !expanded.contains(&sub.path) {
            continue;
        }
        let dir = match loaded.get(sub.path.as_str()) {
            Some(&Ok(d)) if sub.lazy => d,
            Some(&Err(e)) if sub.lazy => {
                out.push(Row {
                    depth: depth + 1,
                    error: Some(e.to_string().into()),
                    ..row(&format!("{}/", sub.path), None, None)
                });
                continue;
            }
            _ => sub,
        };
        walk(dir, depth + 1, expanded, rules, loaded, hidden, out);
    }
    let files: Vec<_> = d.files.iter().filter(|f| !hidden(&f.path)).collect();
    let names: Vec<&str> = files.iter().map(|f| base_name(&f.path)).collect();
    let parent = nesting(&names, rules);
    let mut nested: HashMap<&str, Vec<&FileEntry>> = HashMap::new();
    for (f, name) in files.iter().zip(&names) {
        if let Some(&p) = parent.get(name) {
            nested.entry(p).or_default().push(f);
        }
    }
    let status = |f: &FileEntry, dirty: bool| {
        f.change
            .as_ref()
            .map(status_of)
            .or(dirty.then_some(Status::Modified))
    };
    for (f, name) in files.iter().zip(&names) {
        if parent.contains_key(name) {
            continue;
        }
        let kids = nested.get(name).map_or(&[][..], Vec::as_slice);
        let dirty = kids.iter().any(|k| k.change.is_some());
        let r = row(&f.path, status(f, dirty), None);
        let open = r.open;
        out.push(Row {
            kids: !kids.is_empty(),
            ignored: f.ignored,
            ..r
        });
        if open {
            out.extend(kids.iter().map(|k| Row {
                ignored: k.ignored,
                ..row(&k.path, status(k, false), Some(&f.path))
            }));
        }
    }
}

/// The name each nested file of one directory goes under.
fn nesting<'a>(names: &[&'a str], rules: &[(&str, Vec<&str>)]) -> HashMap<&'a str, &'a str> {
    let has: HashSet<&str> = names.iter().copied().collect();
    let mut parent = HashMap::new();
    for &name in names {
        for (main, kids) in rules {
            let Some(stem) = name.strip_suffix(main) else {
                continue;
            };
            for k in kids {
                if let Some(&kid) = has.get(format!("{stem}{k}").as_str())
                    && kid != name
                {
                    parent.entry(kid).or_insert(name);
                }
            }
        }
    }
    // One level: `a.js.map` under `a.js` under `a.ts` goes under `a.ts`.
    let top = |mut n: &'a str| {
        let mut seen = HashSet::new();
        while let Some(&p) = parent.get(n)
            && seen.insert(n)
        {
            n = p;
        }
        n
    };
    let top = parent.keys().map(|&n| (n, top(n)));
    top.filter(|(n, t)| n != t).collect()
}

#[cfg(test)]
mod tests {
    use detached_core::types::FileChange;

    use super::*;

    fn entry(path: &str, change: Option<char>) -> FileEntry {
        FileEntry {
            ignored: false,
            lazy: false,
            path: path.into(),
            change: change.map(|worktree| FileChange {
                path: path.into(),
                orig_path: None,
                index: '.',
                worktree,
                conflicted: false,
            }),
        }
    }

    fn open(paths: &[&str]) -> HashSet<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn copied_paths_keep_the_checkout_owners_separators() {
        use ui::menu::checkout_path;
        assert_eq!(checkout_path("/", "a/b.txt"), "/a/b.txt");
        assert_eq!(checkout_path(r"/work/a\b", "c/d"), r"/work/a\b/c/d");
        assert_eq!(checkout_path(r"C:\", "a/b.txt"), r"C:\a\b.txt");
        assert_eq!(
            checkout_path(r"\\host\share", "a/b.txt"),
            r"\\host\share\a\b.txt"
        );
        assert_eq!(checkout_path(r"C:\repo", ""), r"C:\repo");
    }

    #[test]
    fn lists_directories_first_and_only_expanded_children() {
        let entries = [
            ("README.md", None),
            ("src/b.ts", Some('M')),
            ("src/lib/a.ts", None),
            ("Cargo.toml", None),
        ];
        let tree = build_tree(entries.map(|(p, c)| entry(p, c)).into());
        let paths = |rows: &[Row]| rows.iter().map(|r| r.path.clone()).collect::<Vec<_>>();
        assert_eq!(
            paths(&flatten(&tree, &open(&[]), &[], &HashMap::new(), &|_| {
                false
            })),
            ["src", "Cargo.toml", "README.md"]
        );
        let rows = flatten(
            &tree,
            &open(&["src", "src/lib"]),
            &[],
            &HashMap::new(),
            &|_| false,
        );
        let depths: Vec<_> = rows.iter().map(|r| (r.path.as_str(), r.depth)).collect();
        assert_eq!(
            depths,
            [
                ("src", 0),
                ("src/lib", 1),
                ("src/lib/a.ts", 2),
                ("src/b.ts", 1),
                ("Cargo.toml", 0),
                ("README.md", 0)
            ]
        );
        let dirty: Vec<_> = rows
            .iter()
            .filter(|r| r.status.is_some())
            .cloned()
            .collect();
        assert_eq!(paths(&dirty), ["src", "src/b.ts"]);
    }

    #[test]
    fn nests_related_files_one_level_under_their_main_file() {
        let files = [
            "a.ts",
            "a.spec.ts",
            "a.js",
            "a.js.map",
            "b.spec.ts",
            "package.json",
            "bun.lock",
            "Cargo.lock",
        ];
        let tree = build_tree(
            files
                .map(|p| entry(p, (p == "a.js.map").then_some('M')))
                .into(),
        );
        let user = BTreeMap::from([(".ts".into(), vec![".spec.ts".into(), ".js".into()])]);
        let rules = rules(&user);
        let rows = |paths: &[&str]| {
            let rows = flatten(&tree, &open(paths), &rules, &HashMap::new(), &|_| false);
            rows.into_iter()
                .map(|r| (r.path, r.depth, r.kids, r.status.is_some()))
                .collect::<Vec<_>>()
        };
        let row = |p: &str, kids, dirty| (p.to_string(), 0, kids, dirty);
        assert_eq!(
            rows(&[]),
            [
                row("a.ts", true, true),
                row("b.spec.ts", false, false),
                row("Cargo.lock", false, false),
                row("package.json", true, false)
            ]
        );
        let names: Vec<_> = rows(&["a.ts"]).into_iter().take(4).map(|r| r.0).collect();
        assert_eq!(names, ["a.ts", "a.js", "a.js.map", "a.spec.ts"]);
        assert_eq!(
            flatten(&tree, &open(&[]), &[], &HashMap::new(), &|_| false).len(),
            files.len()
        );
    }

    #[test]
    fn hidden_names_filter_before_nesting() {
        let tree = build_tree(vec![
            entry("a.ts", None),
            entry("a.spec.ts", None),
            entry(".claude/a.ts", None),
        ]);
        let settings = TreeSettings {
            hidden: vec!["a.ts".into(), ".claude".into()],
            ..TreeSettings::default()
        };
        let rows = flatten(
            &tree,
            &open(&[".claude"]),
            &rules(&BTreeMap::new()),
            &HashMap::new(),
            &settings.matcher(),
        );
        assert_eq!(
            rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
            ["a.spec.ts"]
        );
    }

    #[test]
    fn a_failed_folder_load_stays_under_its_folder() {
        let mut folder = entry(".cache/", None);
        folder.lazy = true;
        let tree = build_tree(vec![folder, entry("README.md", None)]);
        let loaded = HashMap::from([(".cache", Err("Permission denied"))]);
        let rows = flatten(&tree, &open(&[".cache"]), &[], &loaded, &|_| false);
        let rows: Vec<_> = rows
            .iter()
            .map(|r| (r.path.as_str(), r.depth, r.error.as_deref()))
            .collect();
        assert_eq!(
            rows,
            [
                (".cache", 0, None),
                (".cache/", 1, Some("Permission denied")),
                ("README.md", 0, None)
            ]
        );
    }

    #[test]
    fn a_rule_from_settings_replaces_a_defaults_kids_in_place_or_comes_last() {
        let user = BTreeMap::from([
            (".ts".into(), vec![".js".into()]),
            ("a.txt".into(), vec!["b.txt".into()]),
        ]);
        let rules = rules(&user);
        assert_eq!(rules[0], (".ts", vec![".js"]));
        assert_eq!(rules.len(), NESTING.len() + 1);
        assert_eq!(rules.last().unwrap(), &("a.txt", vec!["b.txt"]));
    }

    #[test]
    fn orders_names_ignoring_case_with_numbers_by_value() {
        let mut names = [
            "b",
            "A",
            "file10",
            "file9",
            "File1",
            "a.ts",
            "a.spec.ts",
            "x01",
            "x1",
        ];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(
            names,
            [
                "A",
                "a.spec.ts",
                "a.ts",
                "b",
                "File1",
                "file9",
                "file10",
                "x01",
                "x1"
            ]
        );
    }
}
