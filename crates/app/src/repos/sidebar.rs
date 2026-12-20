//! The Repositories pane: the current workspace's folders over a tree of its repos and worktrees.

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::rc::Rc;

use detached_core::api;
use detached_core::settings;
use detached_core::types::{InProgress, RepoInfo};
use gpui_kit::base::{ObservedElement, TestSupportExt, TestTextExt};
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClickEvent, Context, Div, Entity, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, div,
    prelude::FluentBuilder, relative, uniform_list,
};

use super::branches::{self, Intent};
use super::sync::{Kind, preview_batch, prune_in, sync_one_in};
use super::{State, add_folder_menu, say, workspace_then};
use crate::util::{folder_name, in_folder};
use kernel::blocking;
use kernel::calls::{Scope, ScopeId, WorkspaceEdit};
use kernel::repo::Repo;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::menu::{ContextMenu, copy_path};
use ui::tree::{chevron, nest, slot};
use ui::{self, Icon, Menu, radius, text, theme, theme::Theme, theme::control::SMALL_ICON as SM};

const COLLAPSED: &str = "sidebar.collapsed";
const KNOWLEDGE_GROUP: &str = "__knowledge__";

const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(windows) {
    "Explorer"
} else {
    "File Manager"
};

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Folder {
        workspace: String,
        folder: String,
    },
    /// A folder inside an added one; `name` may span a chain of them, `a/b`.
    Dir {
        path: String,
        name: String,
        depth: usize,
    },
    Knowledge {
        workspace: String,
        count: usize,
    },
    Repo(RepoRow),
}

#[derive(Clone, Debug, PartialEq)]
struct RepoRow {
    workspace: String,
    repo: RepoInfo,
    /// The folder is this repo; removing the repo removes the folder.
    solo: bool,
    worktree: bool,
    worktrees: usize,
    depth: usize,
    /// Under a folder row, so drawn a level deeper than `depth`.
    nested: bool,
}

/// The rows of workspace `w`. `collapsed` holds folder paths and repo paths (their worktrees
/// hidden). A `filter` keeps the repos whose path from their added folder's name holds it,
/// ignoring case, all unfolded.
fn rows(
    repos: &[RepoInfo],
    w: Option<&settings::Workspace>,
    collapsed: &BTreeSet<String>,
    filter: &str,
) -> Vec<Row> {
    let filter = filter.to_lowercase();
    let unfolded = BTreeSet::new();
    let collapsed = if filter.is_empty() {
        collapsed
    } else {
        &unfolded
    };
    let listed: HashSet<&str> = repos.iter().map(|r| r.path.as_str()).collect();
    let mut out = vec![];
    if let Some(w) = w {
        let mut tree = Tree {
            repos,
            collapsed,
            workspace: &w.id,
            out: &mut out,
        };
        let mut seen = HashSet::new();
        let folders = w.folders.iter().map(|f| f.trim_end_matches(['/', '\\']));
        for folder in folders.filter(|f| seen.insert(*f)) {
            // Worktrees sit under their main repo when it is listed, wherever they were found.
            let main_listed =
                |r: &RepoInfo| r.worktree_of.as_deref().is_some_and(|m| listed.contains(m));
            let inside: Vec<_> = repos
                .iter()
                .filter(|r| !r.read_only && in_folder(&r.path, folder) && !main_listed(r))
                .map(|r| (r.path[folder.len()..].get(1..).unwrap_or(""), r))
                .filter(|(rel, _)| {
                    let shown = format!("{}/{rel}", folder_name(folder));
                    shown.to_lowercase().contains(&filter)
                })
                .collect();
            let has_knowledge = repos
                .iter()
                .any(|r| r.read_only && in_folder(&r.path, folder) && !main_listed(r));
            if inside.is_empty() && (!filter.is_empty() || has_knowledge) {
                continue;
            }
            let solo = matches!(inside[..], [(_, r)] if r.path == folder);
            if !solo {
                tree.out.push(Row::Folder {
                    workspace: w.id.clone(),
                    folder: folder.into(),
                });
                if collapsed.contains(folder) {
                    continue;
                }
            }
            tree.level(folder, group(inside), 0, solo);
        }
        let main_listed =
            |r: &RepoInfo| r.worktree_of.as_deref().is_some_and(|m| listed.contains(m));
        let knowledge: Vec<_> = repos
            .iter()
            .filter(|r| r.read_only && !main_listed(r))
            .filter(|r| {
                if filter.is_empty() {
                    return true;
                }
                let folder = r.folder.trim_end_matches(['/', '\\']);
                let rel = r
                    .path
                    .get(folder.len()..)
                    .and_then(|s| s.get(1..))
                    .unwrap_or("");
                let shown = format!("{}/{rel}", folder_name(folder));
                shown.to_lowercase().contains(&filter) || r.name.to_lowercase().contains(&filter)
            })
            .collect();
        if !knowledge.is_empty() {
            out.push(Row::Knowledge {
                workspace: w.id.clone(),
                count: knowledge.len(),
            });
            if !collapsed.contains(KNOWLEDGE_GROUP) {
                for repo in knowledge {
                    let folder = repo.folder.trim_end_matches(['/', '\\']);
                    out.push(Row::Repo(RepoRow {
                        workspace: w.id.clone(),
                        repo: repo.clone(),
                        solo: repo.path == folder,
                        worktree: false,
                        worktrees: 0,
                        depth: 0,
                        nested: true,
                    }));
                }
            }
        }
    }
    out
}

/// Repos with their path below a folder.
type Entries<'a> = Vec<(&'a str, &'a RepoInfo)>;
/// The repos right in a folder, and its subfolders by name with theirs.
type Group<'a> = (Vec<&'a RepoInfo>, Vec<(&'a str, Entries<'a>)>);

fn group(inside: Entries) -> Group {
    let (mut here, mut dirs) = (vec![], Vec::<(&str, Entries)>::new());
    for (rel, r) in inside {
        let Some((first, rest)) = rel.split_once(['/', '\\']) else {
            here.push(r);
            continue;
        };
        match dirs.iter_mut().find(|d| d.0 == first) {
            Some(d) => d.1.push((rest, r)),
            None => dirs.push((first, vec![(rest, r)])),
        }
    }
    (here, dirs)
}

struct Tree<'a> {
    repos: &'a [RepoInfo],
    collapsed: &'a BTreeSet<String>,
    workspace: &'a str,
    out: &'a mut Vec<Row>,
}

impl<'a> Tree<'a> {
    /// The subfolders of `dir`, each over its own rows unless collapsed, then its repos.
    fn level(&mut self, dir: &str, (here, dirs): Group<'a>, depth: usize, solo: bool) {
        for (first, inside) in dirs {
            let any = inside[0].1;
            let (mut name, mut g) = (first.to_string(), group(inside));
            while g.0.is_empty() && g.1.len() == 1 {
                let (next, inside) = g.1.remove(0);
                name = format!("{name}/{next}");
                g = group(inside);
            }
            // A `\` in the repo's path takes the byte of the name's `/`.
            let path = any.path[..dir.len() + 1 + name.len()].to_string();
            let open = !self.collapsed.contains(&path);
            self.out.push(Row::Dir {
                path: path.clone(),
                name,
                depth,
            });
            if open {
                self.level(&path, g, depth + 1, false);
            }
        }
        for repo in here {
            let of_repo = |wt: &&RepoInfo| wt.worktree_of.as_ref() == Some(&repo.path);
            let wts: Vec<_> = self.repos.iter().filter(of_repo).collect();
            let row = |repo: &RepoInfo, worktree: bool, worktrees, depth| {
                Row::Repo(RepoRow {
                    workspace: self.workspace.into(),
                    repo: repo.clone(),
                    solo: solo && !worktree,
                    worktree,
                    worktrees,
                    depth,
                    nested: !solo,
                })
            };
            self.out.push(row(repo, false, wts.len(), depth));
            if !self.collapsed.contains(&repo.path) {
                let wts = wts.into_iter().map(|wt| row(wt, true, 0, depth + 1));
                self.out.extend(wts);
            }
        }
    }
}

fn badge_text(p: InProgress) -> &'static str {
    match p {
        InProgress::Merge => "MERGING",
        InProgress::Rebase => "REBASING",
        InProgress::CherryPick => "CHERRY-PICKING",
        InProgress::Revert => "REVERTING",
        InProgress::Bisect => "BISECTING",
    }
}

pub fn sidebar(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Sidebar::new(window, cx)).into()
}

struct Sidebar {
    scope: ScopeId,
    collapsed: BTreeSet<String>,
    /// The rows shown before the last unfold, by `key`; the ones it added fade in until `fade`
    /// ends.
    before: Option<HashSet<String>>,
    fade: Option<Task<()>>,
    filter: Entity<InputState>,
    _subs: [Subscription; 3],
}

impl Sidebar {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let scope = Workspace::get(cx).scope().id().clone();
        Sidebar {
            collapsed: ui_state::get(&collapse_key(&scope), cx).unwrap_or_default(),
            scope,
            before: None,
            fade: None,
            _subs: [
                Workspace::observe(cx, |this: &mut Sidebar, cx| {
                    let id = Workspace::get(cx).scope().id();
                    if &this.scope != id {
                        this.collapsed = ui_state::get(&collapse_key(id), cx).unwrap_or_default();
                        this.scope = id.clone();
                        this.before = None;
                    }
                    cx.notify();
                }),
                cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
                cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify()),
            ],
            filter,
        }
    }

    fn shown(&self, cx: &App) -> Vec<Row> {
        let filter = self.filter.read(cx).value();
        let w = Workspace::get(cx);
        let ws = Settings::in_scope(cx, w.scope().id())
            .and_then(|s| s.workspaces.iter().find(|x| Some(x.id.as_str()) == w.id()));
        rows(w.repos(), ws, &self.collapsed, &filter)
    }

    fn toggle(&mut self, key: String, cx: &mut Context<Self>) {
        let shown = self.shown(cx).iter().map(self::key).collect();
        if self.collapsed.remove(&key) {
            self.before = Some(shown);
            self.fade = Some(cx.spawn(async |this, cx| {
                cx.background_executor().timer(ui::motion::FAST).await;
                _ = this.update(cx, |s, _| s.before = None);
            }));
        } else {
            self.collapsed.insert(key);
        }
        ui_state::set(&collapse_key(&self.scope), &self.collapsed, cx);
        cx.notify();
    }

    /// A list item is laid out on its own, so it takes the width itself.
    fn row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let item = div().w_full();
        let item = match row {
            Row::Folder { folder, .. } => item.child(self.folder(ix, folder, cx)),
            // Folders only exist under a folder row.
            Row::Dir { path, name, depth } => item.child(self.dir(ix, path, name, depth + 1, cx)),
            Row::Knowledge { count, .. } => item.child(self.knowledge_header(ix, *count, cx)),
            Row::Repo(r) => item.child(self.repo(ix, r, cx)),
        };
        let key = key(row);
        match &self.before {
            Some(before) if !before.contains(&key) => {
                ui::appear(key, item, 2., ui::motion::FAST).into_any_element()
            }
            _ => item.into_any_element(),
        }
    }

    fn folder(&self, ix: usize, folder: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let open = !self.collapsed.contains(folder);
        let this = cx.weak_entity();
        let scope = Workspace::get(cx).scope().clone();
        let path = folder.to_string();
        let remove = edit(scope, WorkspaceEdit::RemoveFolder(path.clone()));
        let menu_remove = remove.clone();
        let (key, tip) = (path.clone(), SharedString::from(path.clone()));
        let menu = move |cx: &mut App| {
            folder_menu(this.clone(), &path, open, cx)
                .separator()
                .item("Remove Folder", menu_remove.clone())
        };
        let t = theme(cx);
        let inside: Vec<_> = Workspace::get(cx)
            .repos()
            .iter()
            .filter(|r| in_folder(&r.path, folder))
            .collect();
        let read_only = !inside.is_empty() && inside.iter().all(|r| r.read_only);
        let chat = folder.to_string();
        let actions = div()
            .flex()
            .gap(ui::space::XXS)
            .children((!read_only).then(|| {
                ui::hover_button("newChat", Icon::Chat.size(SM), "New chat here", cx)
                    .test_support()
                    .on_hint_click(move |_, _, cx| crate::chat::new_chat(chat.clone(), cx))
            }))
            .child(
                ui::hover_button("remove", Icon::Minus.size(SM), "Remove folder", cx)
                    .test_support()
                    .on_hint_click(click(remove)),
            );
        line(ix, 0)
            .group(ui::HOVER)
            .hover(|s| s.bg(t.hover))
            .focus_visible(|s| s.bg(t.hover).shadow(vec![ui::marker(cx)]))
            .role(Role::Button)
            .aria_expanded(open)
            .aria_label(folder_name(folder).to_string())
            .aria_description(tip.clone())
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hint_click(cx.listener(move |this, _, _, cx| this.toggle(key.clone(), cx)))
            .on_context_menu(menu)
            .child(slot().text_color(t.muted).child(chevron(open)))
            .child(
                name_of(format!("{}/", folder_name(folder)))
                    .text_size(text::small())
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(ui::hover_slot(div(), actions, ground(false, cx)))
    }

    /// A folder in the tree; folded, it sums its repos' changes and marks a failed status.
    fn dir(
        &self,
        ix: usize,
        path: &str,
        name: &str,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let open = !self.collapsed.contains(path);
        let inside = Workspace::get(cx).repos().iter();
        let inside = inside.filter(|r| !open && in_folder(&r.path, path));
        let mut seen = HashSet::new();
        let statuses: Vec<_> = inside
            .filter_map(|r| Repo::get(cx, &r.path))
            .filter(|r| seen.insert(r.path.as_str()))
            .filter_map(|r| r.status.as_ref())
            .collect();
        let changes: usize = statuses
            .iter()
            .filter_map(|s| s.as_ref().ok())
            .map(|s| s.changes.len())
            .sum();
        let failed = statuses.iter().find_map(|s| s.as_ref().err().cloned());
        let this = cx.weak_entity();
        let (key, menu, tip) = (path.to_string(), path.to_string(), SharedString::from(path));
        line(ix, depth)
            .hover(|s| s.bg(t.hover))
            .focus_visible(|s| s.bg(t.hover).shadow(vec![ui::marker(cx)]))
            .role(Role::Button)
            .aria_expanded(open)
            .aria_label(name.to_string())
            .aria_description(tip.clone())
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hint_click(cx.listener(move |this, _, _, cx| this.toggle(key.clone(), cx)))
            .on_context_menu(move |cx| folder_menu(this.clone(), &menu, open, cx))
            .child(slot().text_color(t.muted).child(chevron(open)))
            .child(name_of(name.to_string()))
            .children((changes > 0).then(|| changed(changes, &t)))
            .children(failed.map(|e| failure(e, &t)))
    }

    fn knowledge_header(
        &self,
        ix: usize,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let open = !self.collapsed.contains(KNOWLEDGE_GROUP);
        line(ix, 0)
            .hover(|s| s.bg(t.hover))
            .focus_visible(|s| s.bg(t.hover).shadow(vec![ui::marker(cx)]))
            .role(Role::Button)
            .aria_expanded(open)
            .aria_label("Knowledge base")
            .on_hint_click(cx.listener(|this, _, _, cx| this.toggle(KNOWLEDGE_GROUP.into(), cx)))
            .child(slot().text_color(t.muted).child(chevron(open)))
            .child(
                div()
                    .flex_none()
                    .text_color(t.muted)
                    .child(Icon::Book.size(SM)),
            )
            .child(
                div()
                    .id("sidebar.knowledge")
                    .test_support()
                    .aria_label("Knowledge base")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.muted)
                    .child("Knowledge base"),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(count.to_string()),
            )
    }

    fn repo(&self, ix: usize, r: &RepoRow, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let path = r.repo.path.clone();
        let repo = Repo::get(cx, &path);
        let status = repo.and_then(|r| r.status.as_ref());
        let st = status.and_then(|s| s.as_ref().ok());
        let selected = Workspace::get(cx).current() == Some(path.as_str());
        let name = folder_name(&path).to_string();
        let mut tip = path.clone();
        if r.repo.read_only {
            tip.push_str("\nRead-only knowledge base");
        }
        if let Some(c) = st.and_then(|s| s.last_commit.as_ref()) {
            tip.push('\n');
            tip.push_str(&c.subject);
        }
        let tip: SharedString = tip.into();

        let open = !self.collapsed.contains(&path);
        let toggle = (r.worktrees > 0).then(|| {
            let n = r.worktrees;
            let verb = if open { "Hide" } else { "Show" };
            let title = format!("{verb} {n} worktree{}", if n > 1 { "s" } else { "" });
            let key = path.clone();
            ui::titled(ui::pressable("worktrees"), title)
                .test_support()
                .aria_expanded(open)
                .justify_center()
                .size_full()
                .rounded(radius::BADGE)
                .text_color(t.muted)
                .hover(|s| s.bg(t.hover))
                .on_hint_click(cx.listener(move |this, _, _, cx| this.toggle(key.clone(), cx)))
                .child(chevron(open))
        });

        let outcome = repo.and_then(|r| r.outcome.as_ref());
        let fetch_error = repo.and_then(|r| r.auto_fetch_error.as_ref());
        let (mut said, mut ab) = (vec![], vec![]);
        let branch = match status {
            Some(Err(e)) => {
                said.push(e.clone());
                Some(failure(e.clone(), &t).into_any_element())
            }
            Some(Ok(st)) => {
                let head = st.head.as_deref().map_or("?", |h| &h[..h.len().min(8)]);
                let branch = st.branch.clone().unwrap_or(format!("{head} (detached)"));
                ab = [("↑", st.ahead), ("↓", st.behind)]
                    .into_iter()
                    .filter(|(_, n)| *n > 0)
                    .map(|(arrow, n)| format!("{arrow}{n}"))
                    .collect();
                said.push(branch.clone());
                said.extend(ab.clone());
                said.extend(outcome.map(|o| o.text.clone()));
                said.extend(fetch_error.cloned());
                let (text, color) = match (outcome, fetch_error) {
                    (Some(o), _) if !o.ok => (o.text.clone(), t.error),
                    (_, Some(error)) => (error.clone(), t.error),
                    (Some(o), _) => (o.text.clone(), t.muted),
                    _ => (branch, t.muted),
                };
                let label = div().min_w_0().truncate().text_color(color);
                Some(label.child(text).into_any_element())
            }
            None => None,
        };
        let said = SharedString::from(said.join(" "));
        let marks = div()
            .id("status")
            .test_support()
            .role(Role::Label)
            .aria_label(said.clone())
            .flex()
            .min_w_0()
            .max_w_full()
            .items_center()
            .gap(ui::space::SM)
            .text_size(text::small())
            .text_color(t.muted)
            .when(!said.is_empty(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
            })
            .children(branch)
            .children(
                st.filter(|s| !s.changes.is_empty())
                    .map(|s| changed(s.changes.len(), &t)),
            )
            .children((!ab.is_empty()).then(|| div().flex_none().child(ab.join(" "))));
        let scope = Workspace::get(cx).scope().clone();
        let one = |kind| {
            let r = path.clone();
            let scope = scope.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                sync_one_in(scope.clone(), kind, r.clone(), cx)
            }
        };
        let pull_label = if r.repo.read_only { "Update" } else { "Pull" };
        let actions = div().flex().gap(ui::space::XXS).children([
            ui::hover_button("fetch", Icon::Fetch.size(SM), "Fetch", cx)
                .test_support()
                .on_hint_click(one(Kind::Fetch)),
            ui::hover_button("pull", Icon::Pull.size(SM), pull_label, cx)
                .test_support()
                .on_hint_click(one(Kind::Pull)),
            ui::hover_button("remove", Icon::Close.size(SM), "Remove from list", cx)
                .test_support()
                .on_hint_click(click(remove_repo(scope.clone(), &r.repo.path, r.solo))),
        ]);

        let (solo, read_only, select) = (r.solo, r.repo.read_only, path.clone());
        let name = match (selected, r.worktree) {
            (true, _) => name_of(name.clone()).font_weight(FontWeight::SEMIBOLD),
            (false, true) => name_of(name.clone()).text_color(t.muted),
            _ => name_of(name.clone()),
        };
        let lead = match (toggle, read_only) {
            (Some(toggle), _) => slot().child(toggle),
            (None, true) => slot().text_color(t.muted).child(Icon::Book.size(SM)),
            (None, false) => slot(),
        };
        line(ix, r.depth + r.nested as usize)
            .group(ui::HOVER)
            .map(|d| match selected {
                true => d.bg(t.active_bg).shadow(vec![ui::marker(cx)]),
                false => d.hover(|s| s.bg(t.hover)),
            })
            .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
            .role(Role::ListItem)
            .aria_label(folder_name(&path).to_string())
            .aria_description(tip.clone())
            .aria_selected(selected)
            .tooltip(move |window, cx| {
                let tip = tip.clone();
                Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
            })
            .on_hint_click(move |_, _, cx| select_repo(&select, cx))
            .on_context_menu(move |_| repo_menu(scope.clone(), &path, solo, read_only))
            .child(lead)
            .child(name)
            .children(
                st.and_then(|s| s.in_progress.clone())
                    .map(|p| ui::badge(badge_text(p), t.warning, cx)),
            )
            .child(
                ui::hover_slot(marks, actions, ground(selected, cx))
                    .flex_initial()
                    .min_w_0()
                    .max_w(relative(ui::theme::repos::STATUS_MAX_FRAC)),
            )
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter.read(cx).value();
        let rows = Rc::new(self.shown(cx));
        let refresh = |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let scope = Workspace::get(cx).scope().clone();
            workspace_then(&scope, WorkspaceEdit::Refresh, cx, |_, _| {}).detach();
        };
        let t = theme(cx);
        let toolbar = ui::band(div(), cx)
            .id("sidebar.toolbar")
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .gap(ui::space::XS)
            .h(ui::theme::repos::toolbar())
            .px(ui::space::LG)
            .child(
                div()
                    .id("sidebar.filter")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                        if !this.filter.read(cx).value().is_empty() {
                            this.filter.update(cx, |f, cx| f.set_value("", window, cx));
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        Input::new(&self.filter)
                            .small()
                            .bg(t.input)
                            .rounded(radius::ITEM),
                    ),
            )
            .child(
                add_folder_menu()
                    .button(
                        "sidebar.add.menu",
                        ui::titled(ui::icon_button("sidebar.add", Icon::Plus, cx), "Add folder")
                            .test_support(),
                        window,
                        cx,
                    )
                    .flex_none(),
            )
            .child(
                ui::titled(
                    ui::icon_button("sidebar.refresh", Icon::Refresh, cx),
                    "Refresh",
                )
                .test_support()
                .on_hint_click(refresh),
            );
        let body = if !rows.is_empty() {
            let n = rows.len();
            let render = cx.processor(move |this, range: Range<usize>, _, cx| {
                range.map(|i| this.row(i, &rows[i], cx)).collect::<Vec<_>>()
            });
            uniform_list("sidebar.rows", n, render)
                .flex_1()
                .into_any_element()
        } else if !filter.is_empty() {
            empty("No repository matches.", cx).into_any_element()
        } else {
            empty("No repositories yet.", cx)
                .child(
                    add_folder_menu()
                        .button(
                            "sidebar.addFolder.menu",
                            ui::primary_button("sidebar.addFolder", "Add folder", cx)
                                .gap(ui::space::XS)
                                .child(Icon::Down.size(ui::theme::control::CHEVRON))
                                .test_support(),
                            window,
                            cx,
                        )
                        .flex_none(),
                )
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .pb(ui::space::SM)
            .child(toolbar)
            .child(body)
    }
}

/// A tree row at `depth`.
fn line(ix: usize, depth: usize) -> ObservedElement<Stateful<Div>> {
    let row = div()
        .id(("sidebar.row", ix))
        .test_support()
        .tab_index(0)
        .flex()
        .items_center()
        .gap(ui::space::XS)
        .h(ui::theme::repos::row())
        .mx(ui::space::SM)
        .pr(ui::space::MD)
        .rounded(radius::WIDGET);
    nest(row, depth)
}

fn name_of(name: String) -> ObservedElement<Stateful<Div>> {
    div()
        .id("name")
        .test_support()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(text::body())
        .child(name)
}

/// A pencil and the count of changed files.
fn changed(n: usize, t: &Theme) -> impl IntoElement {
    let tip = format!("{n} changed file{}", if n == 1 { "" } else { "s" });
    div()
        .id("dirty")
        .test_support()
        .aria_label(n.to_string())
        .flex()
        .flex_none()
        .items_center()
        .gap(ui::space::XXS)
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.warning)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(Icon::Edit.size(theme::control::CHEVRON))
        .child(n.to_string())
}

/// A row's identity across renders.
fn key(row: &Row) -> String {
    match row {
        Row::Folder { workspace, folder } => format!("{workspace}:{folder}"),
        Row::Dir { path, .. } => path.clone(),
        Row::Knowledge { workspace, .. } => format!("{workspace}:{KNOWLEDGE_GROUP}"),
        Row::Repo(r) => format!("{}:{}", r.workspace, r.repo.path),
    }
}

/// An error icon in place of a branch, the message in its tooltip.
fn failure(message: String, t: &Theme) -> impl IntoElement {
    div()
        .id("failed")
        .test_support()
        .aria_label(SharedString::from(message.clone()))
        .flex_none()
        .text_color(t.error)
        .tooltip(move |window, cx| Tooltip::new(message.clone()).build(window, cx))
        .child(Icon::Error.size(theme::control::ICON))
}

/// A hovered or selected row's opaque fill, for the hover actions to cover its marks with.
fn ground(selected: bool, cx: &App) -> Hsla {
    let t = theme(cx);
    match selected {
        true => t.active_bg,
        false => t.panel_bg.blend(t.hover),
    }
}

fn empty(text: &'static str, cx: &App) -> ObservedElement<Stateful<Div>> {
    div()
        .id("sidebar.empty")
        .test_support()
        .aria_label(text)
        .flex()
        .flex_col()
        .items_center()
        .gap(ui::space::LG)
        .px(ui::space::LG)
        .py(ui::space::XXL)
        .text_color(theme(cx).muted)
        .child(text)
}

/// The menu of an added folder or one in the tree.
fn folder_menu(this: WeakEntity<Sidebar>, path: &str, open: bool, cx: &mut App) -> Menu {
    let scope = Workspace::get(cx).scope().clone();
    let local = scope.id().is_local();
    let idle = !State::global(cx).read(cx).sync.contains_key(scope.id());
    let inside: Vec<_> = Workspace::get(cx)
        .repos()
        .iter()
        .filter(|r| in_folder(&r.path, path))
        .collect();
    let read_only = !inside.is_empty() && inside.iter().all(|r| r.read_only);
    let repos: Vec<_> = inside.into_iter().map(|r| r.path.clone()).collect();
    let all = |kind| {
        let repos = repos.clone();
        let scope = scope.clone();
        let path = path.to_string();
        move |window: &mut Window, cx: &mut App| {
            preview_batch(scope.clone(), kind, repos.clone(), path.clone(), window, cx)
        }
    };
    let toggle_ro = edit(
        scope.clone(),
        WorkspaceEdit::SetReadOnly {
            path: path.to_string(),
            read_only: !read_only,
        },
    );
    let (chat, key) = (path.to_string(), path.to_string());
    let menu = if read_only {
        Menu::default()
    } else {
        Menu::default()
            .item("New chat here", move |_, cx| {
                crate::chat::new_chat(chat.clone(), cx)
            })
            .separator()
    };
    menu.item_if(idle, "Fetch All in Folder", all(Kind::Fetch))
        .item_if(
            idle,
            if read_only {
                "Update All in Folder"
            } else {
                "Pull All in Folder"
            },
            all(Kind::Pull),
        )
        .separator()
        .item(
            if read_only {
                "Make writable"
            } else {
                "Use as knowledge base"
            },
            toggle_ro,
        )
        .separator()
        .item(if open { "Collapse" } else { "Expand" }, move |_, cx| {
            this.update(cx, |this, cx| this.toggle(key.clone(), cx))
                .ok();
        })
        .item_if(local, format!("Open in {FILE_MANAGER}"), open_folder(path))
        .item("Copy Path", copy_path(path))
}

fn select_repo(path: &str, cx: &mut App) {
    let path = path.to_string();
    Workspace::global(cx).update(cx, |w, cx| w.set_current(Some(path), cx));
}

fn click(f: impl Fn(&mut Window, &mut App)) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    move |_, window, cx| f(window, cx)
}

fn open_folder(path: &str) -> impl Fn(&mut Window, &mut App) + 'static {
    let path = path.to_string();
    move |_, cx| {
        let path = path.clone();
        let done = blocking::run(cx, move || api::open_folder(&path));
        kernel::spawn(cx, async move |cx| {
            if let Err(error) = done.await {
                cx.update(|cx| say(error.to_string(), true, cx));
            }
        })
        .detach();
    }
}

fn edit(scope: Scope, edit: WorkspaceEdit) -> impl Fn(&mut Window, &mut App) + Clone + 'static {
    move |_, cx| {
        workspace_then(&scope, edit.clone(), cx, |_, _| {}).detach();
    }
}

fn collapse_key(id: &ScopeId) -> String {
    if id.is_local() {
        COLLAPSED.into()
    } else {
        id.ui_key(COLLAPSED, &[])
    }
}

fn remove_repo(scope: Scope, repo: &str, solo: bool) -> impl Fn(&mut Window, &mut App) + 'static {
    let action = if solo {
        WorkspaceEdit::RemoveFolder(repo.into())
    } else {
        WorkspaceEdit::ExcludeRepo(repo.into())
    };
    edit(scope, action)
}

fn repo_menu(scope: Scope, repo: &str, solo: bool, read_only: bool) -> Menu {
    let r = repo.to_string();
    let compare = move |window: &mut Window, cx: &mut App| {
        crate::files::open_compare_for(r.clone(), window, cx);
    };
    let one = |kind| {
        let r = repo.to_string();
        let scope = scope.clone();
        move |_: &mut Window, cx: &mut App| sync_one_in(scope.clone(), kind, r.clone(), cx)
    };
    let branches = |intent| {
        let r = repo.to_string();
        let scope = scope.id().clone();
        move |window: &mut Window, cx: &mut App| {
            if Workspace::get(cx).scope().id() == &scope {
                branches::open_for(intent, Some(r.clone()), window, cx);
            }
        }
    };
    let toggle_ro = edit(
        scope.clone(),
        WorkspaceEdit::SetReadOnly {
            path: repo.to_string(),
            read_only: !read_only,
        },
    );
    let project_settings = {
        let r = repo.to_string();
        move |_: &mut Window, cx: &mut App| {
            crate::settings::open_project(cx, r.clone());
        }
    };
    let chat = repo.to_string();
    if read_only {
        return Menu::default()
            .item("Fetch", one(Kind::Fetch))
            .item("Update", one(Kind::Pull))
            .separator()
            .item("Compare with Base Branch", compare)
            .separator()
            .item("Project settings…", project_settings)
            .item("Make writable", toggle_ro)
            .separator()
            .item_if(
                scope.id().is_local(),
                format!("Open in {FILE_MANAGER}"),
                open_folder(repo),
            )
            .item("Copy Path", copy_path(repo))
            .separator()
            .item("Remove from List", remove_repo(scope, repo, solo));
    }
    Menu::default()
        .item("New chat here", move |_, cx| {
            crate::chat::new_chat(chat.clone(), cx)
        })
        .separator()
        .item("Fetch", one(Kind::Fetch))
        .item("Pull", one(Kind::Pull))
        .item("Prune Remote Branches", {
            let r = repo.to_string();
            let scope = scope.clone();
            move |_: &mut Window, cx: &mut App| prune_in(scope.clone(), r.clone(), cx)
        })
        .separator()
        .item("Compare with Base Branch", compare)
        .item("Branches…", branches(Intent::Checkout))
        .item("New Branch…", branches(Intent::New))
        .item("Worktrees…", {
            let r = repo.to_string();
            move |_: &mut Window, cx: &mut App| {
                crate::settings::open_repo(cx, "worktrees", r.clone());
            }
        })
        .separator()
        .item("Project settings…", project_settings)
        .item("Use as knowledge base", toggle_ro)
        .separator()
        .item_if(
            scope.id().is_local(),
            format!("Open in {FILE_MANAGER}"),
            open_folder(repo),
        )
        .item("Copy Path", copy_path(repo))
        .separator()
        .item("Remove from List", remove_repo(scope, repo, solo))
}

#[cfg(test)]
mod tests {

    use super::*;

    fn repo(path: &str, worktree_of: Option<&str>) -> RepoInfo {
        RepoInfo {
            path: path.into(),
            name: folder_name(path).into(),
            folder: String::new(),
            worktree_of: worktree_of.map(Into::into),
            read_only: false,
        }
    }

    fn ws(folders: &[&str]) -> settings::Workspace {
        settings::Workspace {
            id: "a1b2c3d4".into(),
            folders: folders.iter().map(|f| f.to_string()).collect(),
            ..Default::default()
        }
    }

    /// `dir:<folder>`, then the tree indented two spaces a level: folders as `<name>/`,
    /// repos as their path, `+` marking a solo one and `>` a worktree.
    fn show(repos: &[RepoInfo], w: &settings::Workspace, collapsed: &[&str]) -> Vec<String> {
        filtered(repos, w, collapsed, "")
    }

    fn filtered(
        repos: &[RepoInfo],
        w: &settings::Workspace,
        collapsed: &[&str],
        filter: &str,
    ) -> Vec<String> {
        let collapsed = collapsed.iter().map(|c| c.to_string()).collect();
        let pad = |depth| "  ".repeat(depth);
        rows(repos, Some(w), &collapsed, filter)
            .into_iter()
            .map(|r| match r {
                Row::Folder { folder, .. } => format!("dir:{folder}"),
                Row::Dir { name, depth, .. } => format!("{}{name}/", pad(depth)),
                Row::Knowledge { count, .. } => format!("kb:{count}"),
                Row::Repo(r) => {
                    let mark = if r.solo {
                        "+"
                    } else if r.worktree {
                        ">"
                    } else {
                        ""
                    };
                    format!("{}{mark}{}", pad(r.depth), r.repo.path)
                }
            })
            .collect()
    }

    #[test]
    fn groups_repos_in_folders_first_and_a_folder_of_one_folder_shares_its_row() {
        let paths = [
            "/w/top",
            "/w/c/api",
            "/w/c/web",
            "/w/a/b/x",
            "/w/a/b/y/z",
            "/w/p/q",
        ];
        let repos = paths.map(|p| repo(p, None));
        let w = ws(&["/w"]);
        let tree = [
            "dir:/w",
            "c/",
            "  /w/c/api",
            "  /w/c/web",
            "a/b/",
            "  y/",
            "    /w/a/b/y/z",
            "  /w/a/b/x",
            "p/",
            "  /w/p/q",
            "/w/top",
        ];
        assert_eq!(show(&repos, &w, &[]), tree);
        let folded = ["dir:/w", "c/", "a/b/", "p/", "  /w/p/q", "/w/top"];
        assert_eq!(show(&repos, &w, &["/w/c", "/w/a/b"]), folded);
    }

    #[test]
    fn a_filter_keeps_matching_repos_in_their_folders_unfolded() {
        let paths = ["/w/c/api", "/w/c/web", "/w/top", "/s"];
        let repos = paths.map(|p| repo(p, None));
        let w = ws(&["/w", "/s"]);
        let f = |q| filtered(&repos, &w, &["/w/c"], q);
        assert_eq!(f("API"), ["dir:/w", "c/", "  /w/c/api"]);
        assert_eq!(f("c/"), ["dir:/w", "c/", "  /w/c/api", "  /w/c/web"]);
        assert_eq!(
            f("w/"),
            ["dir:/w", "c/", "  /w/c/api", "  /w/c/web", "/w/top"]
        );
        assert_eq!(f("s"), ["+/s"]);
        assert!(f("nope").is_empty());
    }

    #[test]
    fn shows_one_workspace_without_a_header_and_none_without_one() {
        let repos = [repo("/a/x", None)];
        assert_eq!(show(&repos, &ws(&["/a"]), &[]), ["dir:/a", "/a/x"]);
        assert!(rows(&repos, None, &BTreeSet::new(), "").is_empty());
    }

    #[test]
    fn dedupes_folders_after_stripping_trailing_separators() {
        let repos = [repo("/a/x", None), repo(r"C:\w\y", None)];
        let w = ws(&["/a/", "/a", r"C:\w\", r"C:\w"]);
        assert_eq!(
            show(&repos, &w, &[]),
            ["dir:/a", "/a/x", r"dir:C:\w", r"C:\w\y"]
        );
        assert_eq!(
            show(&repos, &w, &["/a"]),
            ["dir:/a", r"dir:C:\w", r"C:\w\y"]
        );
    }

    #[test]
    fn a_folder_that_is_its_only_repo_has_no_header() {
        let repos = [repo("/s", None), repo("/a/x", None)];
        let w = ws(&["/s", "/a"]);
        assert_eq!(show(&repos, &w, &["/s"]), ["+/s", "dir:/a", "/a/x"]);
    }

    #[test]
    fn worktrees_follow_their_listed_main_repo() {
        let repos = [
            repo("/a/app", None),
            repo("/a/app-wt", Some("/a/app")),
            repo("/b/far-wt", Some("/a/app")),
            repo("/b/lone-wt", Some("/gone")),
        ];
        let w = ws(&["/a", "/b"]);
        assert_eq!(
            show(&repos, &w, &[]),
            [
                "dir:/a",
                "/a/app",
                "  >/a/app-wt",
                "  >/b/far-wt",
                "dir:/b",
                "/b/lone-wt"
            ]
        );
        assert_eq!(
            show(&repos, &w, &["/a/app"]),
            ["dir:/a", "/a/app", "dir:/b", "/b/lone-wt"]
        );
        let Row::Repo(app) = &rows(&repos, Some(&w), &BTreeSet::new(), "")[1] else {
            panic!("not a repo row")
        };
        assert_eq!(app.worktrees, 2);
    }
}
