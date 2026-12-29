//! How the sheet that removes worktrees looks.

use detached_core::git::worktree::Cleanup;
use gpui_kit::{
    AnyElement, App, Context, Div, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::basis::{code, column, row, small, spinner_in, tiny};
use kit::controls::{Button, button, checkbox, dot, tip};
use kit::fmt::count;
use kit::patterns::{Banner, banner, sheet};
use kit::tokens::{BOX, ICON_SMALL, space};
use kit::{TestSupportExt, Tone};

use super::super::owner::{Owner, worktree_owner};
use super::{Place, Removal, SHEET, Tree};
use crate::util::{names_in, shown_path};
use crate::window::confirm;

const OLD: &str = "Update Detached on that machine to see what is in it. With changes it stays.";

fn quiet(words: impl Into<SharedString>) -> impl IntoElement {
    small(words).dim().wraps()
}

fn warning(id: (&'static str, usize), words: impl Into<SharedString>) -> Banner {
    banner(id, words).tone(Tone::Waits)
}

impl Removal {
    fn name(&self, tree: &Tree, cx: &App) -> String {
        let scope = tree.scope.id();
        let trees = self.trees.iter().filter(|t| t.scope.id() == scope);
        let names = names_in(scope, trees.map(|t| t.repo.as_str()), cx);
        let main = &names[&tree.repo];
        match tree.member {
            Some(_) => main.clone(),
            None => format!(
                "{main} · {}",
                Workspace::get(cx).name_of_in(scope, &tree.path)
            ),
        }
    }

    fn owner(&self, tree: &Tree, cx: &App) -> Owner {
        if let Place::Mission { name, .. } = &tree.place {
            return Owner::Mission(name.clone());
        }
        let scope = tree.scope.id();
        let w = Workspace::get(cx);
        let status = Repo::get_in(cx, scope, &tree.path).and_then(Repo::status);
        let branch = status.and_then(|s| s.branch.as_deref());
        let tasks = self
            .tasks
            .get(scope)
            .and_then(|t| t.read(cx).value.as_ref());
        let same = |a: &str, b: &str| w.path_key_in(scope, a) == w.path_key_in(scope, b);
        worktree_owner(&tree.path, branch, &[], tasks, same)
    }

    fn tree(&self, at: usize, tree: &Tree, cx: &mut Context<Self>) -> Div {
        // One that cannot be read may be a mission's in another workspace.
        let unsure = tree.member.is_none() && matches!(tree.lost, Some(Err(_)));
        let owner = (!unsure).then(|| self.owner(tree, cx).label());
        let name = self.name(tree, cx);
        let what = match &tree.lost {
            _ if tree.gone => Some("Removed".to_owned()),
            Some(Ok(lost)) => Some(told(lost)),
            Some(Err(_)) => None,
            None => Some(OLD.into()),
        };
        let whose = owner.iter().map(|owner| format!(", {owner}"));
        let whose: String = whose.collect();
        let says = format!("{name}{whose}: {}", what.as_deref().unwrap_or_default());
        let head: AnyElement = match (tree.gone, self.trees.len()) {
            (true, _) => row()
                .child(dot(Tone::Good, "Removed"))
                .child(small(name))
                .into_any_element(),
            (_, 1) => small(name).strong().into_any_element(),
            _ => checkbox(("trees.pick", at), name)
                .checked(tree.ticked && tree.clean())
                .disabled(self.busy || !tree.clean())
                .when(!tree.clean(), |c| {
                    c.tip(
                        what.clone()
                            .unwrap_or_else(|| "It could not be read".into()),
                    )
                })
                .on_change(cx.processor(move |this: &mut Self, on, _, cx| {
                    this.trees[at].ticked = on;
                    cx.notify();
                }))
                .into_any_element(),
        };
        let force = tree.forced().then(|| {
            button(("trees.force", at), "Remove…")
                .bad()
                .disabled(self.busy)
                .grey(
                    self.reading
                        .is_some()
                        .then_some("Still looking for changes"),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.sure(at, window, cx)))
        });
        let top = row()
            .id(("trees.row", at))
            .test_support()
            .aria_label(says)
            .w_full()
            .child(div().flex_auto().min_w_0().child(head))
            .children(owner.map(|owner| {
                div()
                    .id(("trees.owner", at))
                    .min_w_0()
                    .flex_shrink(1e6)
                    .tooltip(tip(format!("{owner}\n{}", tree.path)))
                    .child(tiny(owner).dim())
            }))
            .children(force);
        let blocked = match &tree.lost {
            Some(Ok(lost)) if lost.locked => Some("Locked. git worktree unlock frees it."),
            Some(Ok(lost)) if lost.detached => {
                Some("Detached HEAD. Check out a branch before removing it.")
            }
            _ => None,
        };
        let unknown = tree.lost.as_ref().and_then(|lost| lost.as_ref().err());
        let unknown = unknown.filter(|_| !tree.gone && tree.error.is_none());
        let under = column()
            .gap(space::XS)
            .when(self.trees.len() > 1, |d| d.pl(BOX + space::SM))
            .children(what.filter(|_| !tree.gone).map(quiet))
            .children(blocked.map(|why| warning(("trees.blocked", at), why)))
            .children(unknown.map(|why| warning(("trees.unknown", at), why.clone())))
            .children((tree.error.clone()).map(|why| warning(("trees.error", at), why)));
        column().gap(space::XS).child(top).child(under)
    }

    fn sure(&self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tree = &self.trees[at];
        let what = tree.lost.as_ref().and_then(|lost| lost.as_ref().ok());
        let says = format!(
            "Discards {} in {} ({}). This cannot be undone.",
            what.map(cleanup_text).unwrap_or_default(),
            shown_path(&tree.path, tree.scope.id().is_local()),
            self.owner(tree, cx).label(),
        );
        let this = cx.weak_entity();
        let go = move |window: &mut Window, cx: &mut App| {
            _ = this.update(cx, |this, cx| this.go(Some(at), window, cx));
        };
        let go = ("Discard and remove", go);
        confirm("trees.sure", "Remove the worktree?", says, go).show_over(window, cx);
    }

    fn list(&self, d: Div, cx: &mut Context<Self>) -> Div {
        let reading = self.reading.is_some();
        let leaves = self.out.as_ref().map(|out| {
            let repo = Workspace::get(cx).name_of_in(out.scope.id(), &out.repo);
            quiet(format!("{repo} leaves {}. Its branch stays.", out.name))
        });
        let looks = reading.then(|| {
            row()
                .child(spinner_in(ICON_SMALL, Tone::Runs.color(cx)))
                .child(quiet("Looking for changes…"))
        });
        let none = self.trees.is_empty() && !reading && self.error.is_none() && self.out.is_none();
        let trees: Vec<_> = (self.trees.iter().enumerate())
            .map(|(at, tree)| self.tree(at, tree, cx))
            .collect();
        let there = !self.trees.iter().all(|tree| tree.gone);
        let keep = self.out.as_ref().filter(|_| !reading).map(|_| {
            let label = match there {
                true => "Keep the worktree, take it out of the mission",
                false => "Take out of the mission",
            };
            let keep = button("trees.keep", label).disabled(self.busy);
            row().child(keep.on_click(cx.listener(|this, _, window, cx| this.keep(window, cx))))
        });
        let stays = match self.trees.iter().any(Tree::forced) {
            true => "What is not committed is lost with its worktree. Branches stay.",
            false => "Branches stay.",
        };
        let skipped: Vec<_> = self.skipped.iter().cloned().map(quiet).collect();
        d.children(leaves)
            .children(looks)
            .children(none.then(|| quiet("There are no worktrees left.")))
            .children(trees)
            .children(skipped)
            .children(keep)
            .children((there && self.out.is_none()).then(|| quiet(stays)))
    }

    /// None while no worktree can go without a loss.
    fn main(&self, cx: &mut Context<Self>) -> Option<Button> {
        if !self.trees.iter().any(Tree::clean) {
            return None;
        }
        let picked = self.picked().len();
        let label = match self.trees.len() {
            1 => "Remove the worktree".into(),
            _ => format!("Remove {picked}"),
        };
        let why = match picked {
            _ if self.reading.is_some() => Some("Still looking for changes"),
            0 => Some("Nothing is picked"),
            _ => None,
        };
        let act = button("trees.go", label).bad().busy(self.busy).grey(why);
        Some(act.on_click(cx.listener(|this, _, window, cx| this.go(None, window, cx))))
    }
}

impl Render for Removal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let close = move |window: &mut Window, cx: &mut App| {
            _ = this.update(cx, |this, cx| this.close(window, cx));
        };
        let title = match (&self.out, self.trees.len()) {
            (Some(_), _) => "Take out of the mission",
            (None, 1) => "Remove the worktree",
            _ => "Remove worktrees",
        };
        let body = self.list(column().gap(space::MD), cx);
        let goes = self.op(cx).map(|op| {
            let lines = op.recent.iter().map(|line| code(line.clone()).dim());
            column()
                .id("trees.progress")
                .aria_label(op.line.clone())
                .gap_0()
                .children(lines)
                .test_support()
        });
        let error = self.error.clone();
        let error = error.map(|e| banner("trees.failed", e).tone(Tone::Bad));
        let label = if self.busy { "Stop" } else { "Cancel" };
        let cancel = button("trees.cancel", label)
            .quiet()
            .disabled(self.stop && self.busy)
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)));
        let sheet = sheet(SHEET, title, close)
            .child(body.children(error).children(goes))
            .act(cancel);
        match self.main(cx) {
            Some(main) => sheet.act(main),
            None => sheet,
        }
    }
}

/// What is lost with the worktree, and what runs before it goes.
fn told(lost: &Cleanup) -> String {
    let teardown = match &lost.teardown {
        Ok(Some(script)) => format!(", then runs {script}"),
        Ok(None) => String::new(),
        Err(e) => format!(", {e}"),
    };
    format!("{}{teardown}", cleanup_text(lost))
}

fn cleanup_text(p: &Cleanup) -> String {
    let mut parts = vec![];
    if p.changes > 0 {
        parts.push(count(p.changes, "changed file", "changed files"));
    }
    if p.untracked > 0 {
        parts.push(count(p.untracked, "untracked file", "untracked files"));
    }
    if p.submodules {
        parts.push("has submodules".into());
    }
    if !p.ignored_repos.is_empty() {
        parts.push(format!(
            "ignored repositories ({})",
            p.ignored_repos.join(", ")
        ));
    }
    if parts.is_empty() {
        parts.push("clean".into());
    }
    parts.extend(p.goes());
    parts.join(" · ")
}
