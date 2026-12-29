//! What asks before a branch is made or deleted.

use detached_core::error::Error;
use detached_core::types::{CommitSummary, RemoteBranch};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
    Render, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{BranchEdit, BranchResult};
use kernel::own::own;
use kernel::repo::Repo;
use kit::basis::{code, column, row, small, tiny};
use kit::controls::{FieldState, button, checkbox, field};
use kit::input::Enter;
use kit::patterns::sheet;
use kit::tokens::space;

use super::edits::{self, delete_local, run_edit};
use super::list;
use super::state::BranchState;
use crate::repos::api::finish_checkout;
use crate::window::{self, confirm};

const NEW: &str = "branches.new";

/// To the list the sheet came from.
fn back_to_list(state: &Entity<BranchState>, window: &mut Window, cx: &mut App) {
    match state.read(cx).listed {
        true => list::open(state.clone(), window, cx),
        false => window::sink(window, cx),
    }
}

struct NewBranch {
    state: Entity<BranchState>,
    /// The commit it starts at, and its name for the owner.
    from: (String, String),
    name: Entity<FieldState>,
    checkout: bool,
    fault: Option<String>,
    _seen: [Subscription; 2],
}

/// The name typed for a new branch that was not made.
#[derive(Default)]
struct Typed(String);

pub(super) fn new_branch(
    state: Entity<BranchState>,
    from: (String, String),
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let typed = match name {
        "" => own::<Typed>(cx).0.clone(),
        name => name.to_owned(),
    };
    let form = cx.new(|cx| {
        let name = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder("Branch name")
                .default_value(typed)
        });
        name.update(cx, |name, cx| name.select_all(window, cx));
        NewBranch {
            _seen: [
                cx.observe(&name, |this: &mut NewBranch, name, cx| {
                    let typed = name.read(cx).value().to_string();
                    own::<Typed>(cx).0 = typed;
                    this.fault = None;
                    cx.notify();
                }),
                cx.observe(&state, |_, _, cx| cx.notify()),
            ],
            state,
            from,
            name,
            checkout: true,
            fault: None,
        }
    });
    window::float(NEW, form, window, cx);
}

impl NewBranch {
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        let s = self.state.read(cx);
        let Some(repo) = s.repo.clone().filter(|_| !name.is_empty() && !s.busy) else {
            return;
        };
        let scope = s.scope.id().clone();
        let before = Repo::get_in(cx, &scope, &repo).and_then(Repo::branch);
        let edit = BranchEdit::Create {
            name: name.clone(),
            start: self.from.0.clone(),
            checkout: self.checkout,
        };
        let this = cx.weak_entity();
        let done = move |result, window: &mut Window, cx: &mut App| {
            match result {
                Err(e) => {
                    let e: Error = e;
                    let fault = detached_core::git::error_summary(&e.to_string());
                    let told = this.update(cx, |this, cx| {
                        this.fault = Some(fault.clone());
                        cx.notify();
                    });
                    if told.is_err() {
                        kernel::activity::say(fault, true, cx);
                    }
                    return;
                }
                Ok(BranchResult::Created(Some(result))) => {
                    let result = result.map_err(Error::Other);
                    finish_checkout(cx, &scope, &repo, &name, before, false, result);
                }
                Ok(_) => kernel::activity::say(format!("Created branch {name}"), false, cx),
            }
            let typed = &mut own::<Typed>(cx).0;
            if typed.trim() == name {
                typed.clear();
            }
            window::sink_it(this.entity_id(), window, cx);
        };
        run_edit(&self.state, edit, done, window, cx);
    }
}

impl Render for NewBranch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.state.read(cx).busy;
        let empty = self.name.read(cx).value().trim().is_empty();
        let face = sheet(NEW, format!("New branch from {}", self.from.1), |w, cx| {
            window::sink(w, cx)
        })
        .first(&self.name.focus_handle(cx))
        .child(
            field("branches.name", &self.name, "Branch name")
                .disabled(busy)
                .fault(self.fault.clone()),
        )
        .child(
            checkbox("branches.checkout", "Check it out")
                .checked(self.checkout)
                .on_change(cx.processor(|this, on, _, cx| {
                    this.checkout = on;
                    cx.notify();
                })),
        )
        .act({
            let state = self.state.clone();
            button("branches.cancel", "Cancel")
                .on_click(move |_, window, cx| back_to_list(&state, window, cx))
        })
        .act(
            button("branches.create", "Create")
                .main()
                .busy(busy)
                .disabled(empty)
                .when(empty, |b| b.tip("Give it a name first"))
                .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
        );
        div()
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                this.create(window, cx);
                cx.stop_propagation();
            }))
            .child(face)
    }
}

pub(super) fn not_merged(
    state: Entity<BranchState>,
    name: String,
    commits: Vec<CommitSummary>,
    window: &mut Window,
    cx: &mut App,
) {
    let (back, on) = (state.clone(), name.clone());
    let go = move |window: &mut Window, cx: &mut App| {
        delete_local(state.clone(), name.clone(), true, window, cx);
    };
    ask_to_lose(back, &on, commits, go, window, cx);
}

pub(super) fn remote_not_merged(
    state: Entity<BranchState>,
    b: RemoteBranch,
    commits: Vec<CommitSummary>,
    window: &mut Window,
    cx: &mut App,
) {
    let (back, on) = (state.clone(), format!("{}/{}", b.remote, b.name));
    let go = move |window: &mut Window, cx: &mut App| {
        edits::delete_remote(&state, b.clone(), false, window, cx);
    };
    ask_to_lose(back, &on, commits, go, window, cx);
}

fn ask_to_lose(
    back: Entity<BranchState>,
    name: &str,
    commits: Vec<CommitSummary>,
    go: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let title = format!("{name} is not fully merged");
    let says = format!("These commits are only on {name}; deleting it loses them:");
    confirm("branches.notMerged", title, says, ("Delete anyway", go))
        .below(move |_, _| {
            let rows = commits.iter().enumerate().map(lost);
            column().gap(space::SM).children(rows).into_any_element()
        })
        .on_cancel(move |window, cx| back_to_list(&back, window, cx))
        .show(window, cx);
}

/// A commit that would be lost.
fn lost((n, c): (usize, &CommitSummary)) -> impl IntoElement + use<> {
    let sha = kit::fmt::short_sha(&c.sha, 8);
    row()
        .id(("branches.commit", n))
        .test_support()
        .aria_label(format!("{sha} {} {}", c.subject, c.author))
        .child(code(sha.to_owned()).dim())
        .child(div().flex_1().min_w_0().child(small(c.subject.clone())))
        .child(div().max_w_1_3().child(tiny(c.author.clone()).faint()))
}

pub(super) fn delete_remote(
    state: Entity<BranchState>,
    b: RemoteBranch,
    full: String,
    window: &mut Window,
    cx: &mut App,
) {
    let title = format!("Delete {} on {}?", b.name, b.remote);
    let says = format!("This deletes {full} on the remote.");
    let back = state.clone();
    let go = move |window: &mut Window, cx: &mut App| {
        edits::delete_remote(&state, b.clone(), true, window, cx);
    };
    confirm(
        "branches.deleteRemote",
        title,
        says,
        ("Delete on remote", go),
    )
    .on_cancel(move |window, cx| back_to_list(&back, window, cx))
    .show(window, cx);
}
