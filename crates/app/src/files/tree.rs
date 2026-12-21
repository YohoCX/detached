//! The Project tool: the repo's files in the working tree or at a ref.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use detached_core::git::files::TreeSettings;
use detached_core::sessions::MemberState;
use detached_core::types::FileChange;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription, Task,
    UniformListScrollHandle, Window, div, uniform_list,
};
use serde::{Deserialize, Serialize};

use super::api::{DiffDoc, Location, Side, show_diff};
use crate::shell::{self, Side as Column};
use kernel::blocking;
use kernel::calls::ScopeId;
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy, Resource};
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::{Event, Workspace};
use ui::key_hints::HintClick;
use ui::suggest::{Commit, Focused};
use ui::{self, Suggest, space, text, theme};

mod header;
mod input;
mod model;
mod rows;
#[cfg(test)]
mod tests;

use model::{Dir, Row, build_tree, directory, flatten, rules};
use rows::{TreeRow, TreeRowKind};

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
                    Some(e) if r.value.is_none() || (connected && !r.loading()) => Err(e.as_str()),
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
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        w.focus(&self.focus, cx);
        self.sel = Some((repo.into(), path.into()));
        if let Some(open) = expand {
            if path.is_empty() || self.roots.contains_key(repo) {
                self.expand(repo, path, !open, cx);
            }
        } else if !path.is_empty()
            && let Some(listing) = self.roots.get(repo)
        {
            let loc = Location {
                repo: repo.into(),
                rev: listing.rev.clone(),
                path: path.into(),
                line: None,
                doc: None,
            };
            kernel::nav::visit(cx, &loc);
            Workspace::global(cx).update(cx, |w, cx| w.show_tab(loc.into(), keep, cx));
        }
        cx.notify();
    }

    fn open_change(&mut self, repo: &str, c: &FileChange, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.focus, cx);
        self.sel = Some((repo.into(), c.path.clone()));
        show_diff(
            cx,
            DiffDoc {
                repo: repo.into(),
                path: c.path.clone(),
                orig_path: c.orig_path.clone(),
                left: Side::Head,
                right: Side::Worktree,
            },
            false,
        );
        cx.notify();
    }

    fn selected(&self, repo: &str, path: &str) -> bool {
        self.sel
            .as_ref()
            .is_some_and(|(r, p)| r == repo && p == path)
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
        // Keep focus on empty frames so reconnect rebuilds do not drop keys.
        let body = div()
            .id(if rows.is_empty() {
                "tree.empty"
            } else {
                "tree.rows"
            })
            .test_support()
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .on_key_down(cx.listener(Self::key_down));
        let body = if rows.is_empty() {
            let message = "No repositories";
            body.aria_label(message)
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
            body.role(Role::Tree).child(list).into_any_element()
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
