//! The lines of the tree: what each one is and what can be done with it.

use std::collections::HashSet;
use std::path::PathBuf;

use detached_core::sessions::MemberState;
use detached_core::store::{PrivateItem, Scope as StoreScope};
use gpui_kit::{App, Context, SharedString, WeakEntity, Window};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, tiny};
use kit::controls::{Item, Menu, item, menu};
use kit::patterns::{Node, node};

use super::model::Row;
use super::{DragFile, Tree, root_open, set_ref, tree_state};
use crate::util::checkout_path;
use crate::util::{Status, base_name, folder_name, letter};

const NOT_INDEXED: &str = "Ignored by git: search does not look in it";

#[derive(Clone)]
pub(super) struct Line {
    pub repo: String,
    pub kind: Kind,
}

#[derive(Clone)]
pub(super) enum Kind {
    Root(Root),
    File(Row),
    PrivateGroup {
        key: String,
        kind: String,
        default_ext: Option<String>,
        depth: usize,
        open: bool,
    },
    PrivateFile {
        item: PrivateItem,
        depth: usize,
    },
    PrivateNew {
        kind: String,
        default_ext: Option<String>,
        depth: usize,
    },
}

/// A repository over its files.
#[derive(Clone)]
pub(super) struct Root {
    name: SharedString,
    /// Its branch when it is not that of the others, or what is wrong with its checkout.
    detail: Option<String>,
    at_ref: bool,
    open: bool,
    usable: bool,
}

fn status_word(status: Status) -> &'static str {
    match status {
        Status::Conflict => "Conflict",
        Status::Untracked => "Not in git yet",
        Status::Added => "Added",
        Status::Deleted => "Deleted",
        Status::Renamed => "Renamed",
        Status::Modified => "Changed",
    }
}

fn status_tone(status: Status) -> Tone {
    match status {
        Status::Conflict | Status::Deleted => Tone::Bad,
        Status::Untracked | Status::Added => Tone::Good,
        Status::Renamed | Status::Modified => Tone::Runs,
    }
}

impl Line {
    /// Empty for a repository.
    pub fn path(&self) -> &str {
        match &self.kind {
            Kind::Root(_) | Kind::PrivateNew { .. } => "",
            Kind::File(row) => &row.path,
            Kind::PrivateGroup { key, .. } => key,
            Kind::PrivateFile { item, .. } => &item.name,
        }
    }

    pub fn is_file(&self) -> bool {
        matches!(&self.kind, Kind::File(row) if !row.dir && row.error.is_none())
    }

    pub fn node(&self, local: bool) -> Node {
        let row = match &self.kind {
            Kind::Root(root) => {
                let tone = if root.usable { Tone::Dim } else { Tone::Bad };
                let detail = root.detail.clone();
                return node(root.name.clone())
                    .icon(Icon::Repo)
                    .open(root.open)
                    .tip(match &detail {
                        Some(detail) => format!("{} · {detail}", self.repo),
                        None => self.repo.clone(),
                    })
                    .trailing(tiny(detail.unwrap_or_default()).tone(if root.at_ref {
                        Tone::Runs
                    } else {
                        tone
                    }));
            }
            Kind::PrivateGroup {
                kind, depth, open, ..
            } => {
                return node(kind.clone())
                    .depth(*depth)
                    .icon(Icon::Folder)
                    .open(*open);
            }
            Kind::PrivateFile { item, depth } => {
                let n = node(item.name.clone()).depth(*depth);
                return match item.scope {
                    StoreScope::Shared => n.trailing(tiny("shared").faint()),
                    _ => n,
                };
            }
            Kind::PrivateNew { depth, .. } => {
                return node("New…").depth(*depth).icon(Icon::Plus).tone(Tone::Dim);
            }
            Kind::File(row) => row,
        };
        if let Some(error) = &row.error {
            return node(error.clone()).depth(row.depth).tone(Tone::Bad);
        }
        let node = node(base_name(&row.path).to_owned()).depth(row.depth);
        let node = match (row.dir, row.kids) {
            (true, _) => node.icon(Icon::Folder).open(row.open),
            (_, true) => node.open(row.open).picks(),
            _ => node,
        };
        let node = match row.status {
            _ if row.ignored => node.tone(Tone::Faint).tip(NOT_INDEXED),
            Some(status) if row.dir => node.tip(status_word(status)),
            Some(status) => node
                .tone(status_tone(status))
                .tip(status_word(status))
                .trailing(tiny(letter(status)).tone(status_tone(status))),
            None => node,
        };
        match local && !row.dir {
            true => node.drag(DragFile(PathBuf::from(checkout_path(
                &self.repo, &row.path,
            )))),
            false => node,
        }
    }

    pub fn menu(&self, tree: &WeakEntity<Tree>, cx: &App) -> Menu {
        let (repo, path) = (self.repo.clone(), self.path().to_owned());
        match &self.kind {
            Kind::PrivateGroup {
                kind, default_ext, ..
            } => {
                let (repo, kind, default_ext, tree) =
                    (repo, kind.clone(), default_ext.clone(), tree.clone());
                return menu().item(item("private.new", "New…").on_click(move |w, cx| {
                    tree.update(cx, |t, cx| {
                        t.start_new_private(repo.clone(), kind.clone(), default_ext.clone(), w, cx);
                    })
                    .ok();
                }));
            }
            Kind::PrivateFile { item: entry, .. } => {
                let share = entry.scope == StoreScope::Local;
                let (id, label) = if share {
                    ("private.share", "Share")
                } else {
                    ("private.local", "Make local")
                };
                let (repo_m, kind_m, name_m, tree_m) = (
                    repo.clone(),
                    entry.kind.clone(),
                    entry.name.clone(),
                    tree.clone(),
                );
                let move_item = item(id, label).on_click(move |_, cx| {
                    tree_m
                        .update(cx, |t, cx| {
                            t.move_private(
                                repo_m.clone(),
                                kind_m.clone(),
                                name_m.clone(),
                                share,
                                cx,
                            );
                        })
                        .ok();
                });
                let full = entry.path.to_string_lossy().into_owned();
                let all = menu().item(move_item).line();
                return crate::files::path_items(all, None, &full, cx);
            }
            Kind::PrivateNew { .. } => return menu(),
            _ => {}
        }
        let full = checkout_path(&repo, &path);
        let w = Workspace::get(cx);
        let mut all = menu();
        match &self.kind {
            Kind::Root(root) if root.usable => all = all.item(browse(&repo, tree)),
            Kind::File(row) if row.error.is_some() => return all,
            _ => {}
        }
        if let Kind::Root(Root { at_ref: true, .. }) = &self.kind {
            let repo = repo.clone();
            let back = item("back", "Back to the working tree");
            all = all.item(back.on_click(move |_, cx| set_ref(&repo, "", cx)));
        }
        if self.is_file() {
            all = all.item(crate::files::history_item(&repo, &path)).line();
        }
        all = crate::files::path_items(all, Some(&path).filter(|p| !p.is_empty()), &full, cx);
        let name = base_name(&path).to_owned();
        if name.starts_with('.') {
            let scope = w.scope().clone();
            let hide = item("hide", format!("Hide {name} in every repository"));
            all = all.line().item(hide.on_click(move |_, cx| {
                crate::files::settings::hide(&scope, name.clone(), cx);
            }));
        }
        all
    }
}

/// Opens the choice of a branch, a tag or a commit to look at in `repo`.
pub(super) fn browse(repo: &str, tree: &WeakEntity<Tree>) -> Item {
    item("browse", "Browse a branch or tag…").on_click(browses(repo, tree))
}

pub(super) fn browses(
    repo: &str,
    tree: &WeakEntity<Tree>,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let (repo, tree) = (repo.to_owned(), tree.clone());
    move |window, cx| {
        let choose = |tree: &mut Tree, cx: &mut Context<Tree>| {
            tree.choose_ref(repo.clone(), window, cx);
        };
        tree.update(cx, choose).ok();
    }
}

impl Tree {
    /// The repositories with their files under them; the files alone when there is one repository.
    pub(super) fn build_lines(
        &self,
        nest: bool,
        hidden: &dyn Fn(&str) -> bool,
        cx: &App,
    ) -> Vec<Line> {
        let roots = self.build_roots(cx);
        if let [(repo, root)] = &roots[..]
            && root.usable
        {
            return self.files_of(repo, nest, hidden, 0, cx);
        }
        let mut lines = vec![];
        for (repo, root) in roots {
            let open = root.open;
            lines.push(Line {
                repo: repo.clone(),
                kind: Kind::Root(root),
            });
            if open {
                lines.extend(self.files_of(&repo, nest, hidden, 1, cx));
            }
        }
        lines
    }

    fn files_of(
        &self,
        repo: &str,
        nest: bool,
        hidden: &dyn Fn(&str) -> bool,
        depth: usize,
        cx: &App,
    ) -> Vec<Line> {
        let Some(listing) = self.roots.get(repo) else {
            return vec![];
        };
        let rows = self.file_rows(repo, listing, nest, hidden, cx).into_iter();
        let mut out: Vec<Line> = rows
            .map(|mut row| {
                row.depth += depth;
                Line {
                    repo: repo.into(),
                    kind: Kind::File(row),
                }
            })
            .collect();
        if listing.rev.is_none()
            && let Some(groups) = listing.private.loaded(cx).and_then(|r| r.value.as_ref())
        {
            let expanded: HashSet<String> =
                tree_state("tree.expanded", repo, cx).unwrap_or_default();
            for group in groups {
                let key = format!("__private__/{}", group.kind);
                let open = expanded.contains(&key);
                out.push(Line {
                    repo: repo.into(),
                    kind: Kind::PrivateGroup {
                        key,
                        kind: group.kind.clone(),
                        default_ext: group.default_ext.clone(),
                        depth,
                        open,
                    },
                });
                if open {
                    let mut entries: Vec<_> =
                        group.items.iter().filter(|i| !i.overridden).collect();
                    entries.sort_by(|a, b| kit::fmt::natural(&a.name, &b.name));
                    for entry in entries {
                        out.push(Line {
                            repo: repo.into(),
                            kind: Kind::PrivateFile {
                                item: entry.clone(),
                                depth: depth + 1,
                            },
                        });
                    }
                    out.push(Line {
                        repo: repo.into(),
                        kind: Kind::PrivateNew {
                            kind: group.kind.clone(),
                            default_ext: group.default_ext.clone(),
                            depth: depth + 1,
                        },
                    });
                }
            }
        }
        out
    }

    fn build_roots(&self, cx: &App) -> Vec<(String, Root)> {
        let w = Workspace::get(cx);
        let current = w.session_current();
        let shown = self.repos(cx);
        let branch = |path: &str| {
            let repo = Repo::get(cx, path)?;
            let at = repo.tree_ref.clone();
            at.or_else(|| repo.status()?.branch.clone())
        };
        let first = shown.first().and_then(|r| branch(r));
        let shared = shown.iter().all(|r| branch(r) == first);
        let mut roots: Vec<_> = shown
            .iter()
            .map(|path| {
                let at_ref = Repo::get(cx, path).is_some_and(|r| r.tree_ref.is_some());
                let root = Root {
                    name: w.name_of(path).to_owned().into(),
                    detail: branch(path).filter(|_| at_ref || !shared),
                    at_ref,
                    open: root_open(path, current, cx),
                    usable: true,
                };
                (path.clone(), root)
            })
            .collect();
        let set = w.sessions().iter().find(|s| s.id == w.session_id());
        let broken = set.filter(|_| self.only.is_none()).into_iter();
        let broken = broken.flat_map(|set| &set.members);
        roots.extend(broken.filter(|m| m.state != MemberState::Ready).map(|m| {
            let name = match w.name_of(&m.repo) {
                name if name == m.repo => folder_name(&m.repo),
                name => name,
            };
            let detail = match m.state.is_gone() {
                true => "Worktree removed",
                false => m.state.label(),
            };
            let root = Root {
                name: name.to_owned().into(),
                detail: Some(detail.into()),
                at_ref: false,
                open: false,
                usable: false,
            };
            (m.path.clone(), root)
        }));
        roots
    }
}
