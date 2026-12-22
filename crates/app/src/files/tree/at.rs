//! What the tree shows besides the working tree: a branch, a tag or a commit, by name.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window, prelude::FluentBuilder,
};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, list, row, small};
use kit::controls::{FieldEvent, FieldState, button, field};
use kit::patterns::{empty, list_row};
use kit::tokens::space;

use super::set_ref;

/// The choice is made or given up.
pub(super) struct Done;

pub(super) struct Browse {
    repo: String,
    field: Entity<FieldState>,
    _subs: [Subscription; 2],
}

impl EventEmitter<Done> for Browse {}

impl Browse {
    pub fn new(repo: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder("Branch, tag or commit")
                .clean_on_escape()
        });
        field.update(cx, |f, cx| f.focus(window, cx));
        Repo::update(cx, &repo, |r, cx| r.load_branch_names(cx));
        let typed = cx.subscribe(&field, |this, _, e: &FieldEvent, cx| match e {
            FieldEvent::PressEnter { .. } => {
                if let Some(first) = this.names(cx).into_iter().next() {
                    this.pick(&first, cx);
                }
            }
            FieldEvent::Change => cx.notify(),
            _ => {}
        });
        Self {
            _subs: [
                typed,
                Workspace::observe(cx, |_: &mut Self, cx| cx.notify()),
            ],
            repo,
            field,
        }
    }

    fn pick(&self, name: &str, cx: &mut Context<Self>) {
        set_ref(&self.repo, name, cx);
        cx.emit(Done);
    }

    /// The branches with the typed text in them, the exact one first. What is none of them may be a
    /// tag or a commit, so it is offered as it is.
    fn names(&self, cx: &Context<Self>) -> Vec<String> {
        let typed = self.field.read(cx).value().trim().to_owned();
        let find = typed.to_lowercase();
        let known = Repo::get(cx, &self.repo).and_then(|r| r.branch_names.as_ref());
        let known = known.into_iter().flatten();
        let mut names: Vec<_> = known
            .filter(|n| n.to_lowercase().contains(&find))
            .cloned()
            .collect();
        names.sort_by_key(|n| *n != typed);
        if !typed.is_empty() && !names.contains(&typed) {
            names.push(typed);
        }
        names
    }
}

impl Render for Browse {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names = self.names(cx);
        let of = Workspace::get(cx).name_of(&self.repo).to_owned();
        let rows = {
            let (names, this) = (names.clone(), cx.entity());
            list("tree.refs", names.len(), move |ix, _, _| {
                let (name, this) = (names[ix].clone(), this.clone());
                list_row(("ref", ix), name.clone())
                    .leading(Icon::Branch)
                    .on_click(move |_, _, cx| this.update(cx, |this, cx| this.pick(&name, cx)))
            })
        };
        let cancel = button("tree.browse.cancel", "Cancel").quiet();
        column()
            .id("tree.browse")
            .test_support()
            .size_full()
            .min_h_0()
            .child(
                row()
                    .flex_none()
                    .justify_between()
                    .pl(space::SM)
                    .child(small(SharedString::from(format!("Look at {of} as it is on"))).dim())
                    .child(cancel.on_click(cx.listener(|_, _, _, cx| cx.emit(Done)))),
            )
            .child(field("tree.ref.name", &self.field, "Branch, tag or commit"))
            .map(|d| match names.is_empty() {
                true => d.child(empty("Reading the branches…")),
                false => d.child(rows),
            })
    }
}
