//! The sheet that reviews merged and clean worktrees and removes only the picked ones.

use std::collections::BTreeSet;

use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, WeakEntity, Window, div,
};
use kernel::calls::{Scope, WorktreeEdit, WriteOutcome};
use kit::Tone;
use kit::basis::{column, row, small, tiny};
use kit::controls::{button, checkbox, tip};
use kit::patterns::sheet;
use kit::tokens::space;

use super::Repositories;

#[derive(Clone, Debug)]
pub(super) struct CleanWorktree {
    pub path: String,
    pub repo: String,
    pub repo_name: String,
    pub name: String,
    pub owner: String,
}

pub(super) struct Cleanup {
    page: WeakEntity<Repositories>,
    scope: Scope,
    items: Vec<CleanWorktree>,
    left: BTreeSet<String>,
    busy: bool,
    fault: Option<String>,
}

impl Cleanup {
    pub fn new(page: WeakEntity<Repositories>, scope: Scope, items: Vec<CleanWorktree>) -> Self {
        Self {
            page,
            scope,
            items,
            left: BTreeSet::new(),
            busy: false,
            fault: None,
        }
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let picked: Vec<CleanWorktree> = self
            .items
            .iter()
            .filter(|item| !self.left.contains(&item.path))
            .cloned()
            .collect();
        if picked.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.fault = None;
        let scope = self.scope.clone();
        kernel::spawn_entity(cx, async move |this, cx| {
            let mut removed = Vec::new();
            let mut error: Option<String> = None;
            for item in picked {
                let done = cx.update(|cx| {
                    scope.edit_worktree(
                        cx,
                        item.repo.clone(),
                        WorktreeEdit::Remove {
                            path: item.path.clone(),
                            force: false,
                        },
                    )
                });
                match done.await {
                    WriteOutcome::Confirmed(_) => removed.push(item.path),
                    WriteOutcome::Refused(e) => {
                        error.get_or_insert_with(|| e.to_string());
                    }
                    WriteOutcome::Unknown => {
                        error.get_or_insert_with(|| {
                            "The host did not confirm the outcome. Check the worktree before retrying."
                                .into()
                        });
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.items.retain(|i| !removed.contains(&i.path));
                this.left.retain(|p| this.items.iter().any(|i| &i.path == p));
                if !removed.is_empty() {
                    let msg = format!(
                        "Removed {}",
                        kit::fmt::count(removed.len(), "worktree", "worktrees")
                    );
                    kernel::activity::say(msg, false, cx);
                }
                if let Some(err) = error {
                    this.fault = Some(err);
                } else {
                    let _ = this.page.update(cx, |page, cx| page.close_cleanup(cx));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Cleanup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.clone();
        let cancel_page = self.page.clone();
        let selected = self
            .items
            .iter()
            .filter(|i| !self.left.contains(&i.path))
            .count();
        let label = match selected {
            0 => "Remove".into(),
            n => format!("Remove {n}"),
        };
        let rows = self.items.iter().enumerate().map(|(i, item)| {
            let path = item.path.clone();
            let check = checkbox(("cleanup.item", i), item.name.clone())
                .checked(!self.left.contains(&item.path))
                .disabled(self.busy)
                .on_change(cx.processor(move |this, on, _, cx| {
                    match on {
                        true => this.left.remove(&path),
                        false => this.left.insert(path.clone()),
                    };
                    cx.notify();
                }));
            let meta = div()
                .id(("cleanup.meta", i))
                .flex_none()
                .tooltip(tip(item.path.clone()))
                .child(tiny(format!("{} · {}", item.repo_name, item.owner)).dim());
            row()
                .w_full()
                .gap(space::SM)
                .child(div().flex_1().min_w_0().child(check))
                .child(meta)
        });
        sheet(
            "cleanup.sheet",
            "Merged and clean worktrees",
            move |_, cx| {
                let _ = page.update(cx, |page, cx| page.close_cleanup(cx));
            },
        )
        .child(small("Their branches stay. Pick the worktrees to remove.").dim())
        .child(column().gap(space::XS).children(rows))
        .children(self.fault.clone().map(|f| small(f).tone(Tone::Bad).wraps()))
        .act(
            button("cleanup.cancel", "Cancel")
                .disabled(self.busy)
                .on_click(move |_, _, cx| {
                    let _ = cancel_page.update(cx, |page, cx| page.close_cleanup(cx));
                }),
        )
        .act(
            button("cleanup.go", label)
                .bad()
                .busy(self.busy)
                .disabled(selected == 0 || self.busy)
                .on_click(cx.listener(|this, _, _, cx| this.remove(cx))),
        )
    }
}
