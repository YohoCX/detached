use std::rc::Rc;

use gpui_kit::{Context, KeyDownEvent, ScrollStrategy, Window};

use super::super::api::{DiffDoc, Side};
use super::Tree;
use super::rows::{TreeRow, TreeRowKind};
use crate::shell::popups::{OnSelect, QuickLookItem, open_quick_look};
use crate::util::{dir_name, status_of};
use kernel::workspace::Workspace;
use ui::theme;

impl Tree {
    fn go(&mut self, rows: &[(usize, &TreeRow)], i: isize, cx: &mut Context<Self>) {
        let Some(last) = rows.len().checked_sub(1) else {
            return;
        };
        let (index, row) = rows[i.clamp(0, last as isize) as usize];
        self.sel = Some((row.repo.clone(), row.path().into()));
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub(super) fn key_down(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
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
                    self.activate(&r.repo, r.path(), row.dir.then_some(row.open), true, w, cx)
                }
                TreeRowKind::Change(change) => self.open_change(&r.repo, change, w, cx),
                _ => self.activate(&r.repo, r.path(), r.expandable(), true, w, cx),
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
        let on_select: OnSelect = Rc::new(move |next, _, cx| {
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
}
