//! The worktrees of a repository, and a new one.

mod owner;
mod remove;

use std::time::Duration;

use detached_core::error::Error;
use detached_core::git::worktree::RECIPE;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::{Scope, WorktreeEdit, WorktreeRecipe, WriteOutcome};
use kernel::repo::Repo;
use kernel::resource::{self, Interest, Known, On, Policy};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, row};
use kit::controls::{FieldEvent, FieldState, button, field, tag};
use kit::patterns::{Setting, page_body, said, setting, settings};
use kit::tokens::space;

use crate::window;
use kit::controls::clear_if;

pub(crate) use owner::{Owner, worktree_owner};
pub(crate) use remove::{
    register_close_shells, remove_member, remove_worktrees, remove_worktrees_of, take_out,
};

pub fn tab(repo: &str, window: &mut Window, cx: &mut App) -> AnyView {
    let repo = repo.to_owned();
    let scope = Workspace::get(cx).scope().clone();
    let recipe = resource::named(
        cx,
        scope.clone(),
        format!("worktree recipe:{repo}"),
        Policy {
            fresh_for: Some(Duration::ZERO),
            poll: None,
        },
        vec![On::Status(repo.clone())],
        {
            let repo = repo.clone();
            move |scope, cx| scope.worktree_recipe(cx, repo.clone())
        },
    );
    cx.new(|cx| {
        let branch = cx.new(|cx| FieldState::new(window, cx).placeholder("Branch"));
        let typed = cx.subscribe(&branch, |this: &mut Page, _, e: &FieldEvent, cx| {
            if matches!(e, FieldEvent::PressEnter { .. }) {
                this.create(cx);
            } else {
                cx.notify();
            }
        });
        Page {
            recipe: Interest::view(recipe, cx),
            scope,
            repo,
            branch,
            busy: false,
            made: None,
            error: None,
            _subs: [Workspace::observe(cx, |_, cx| cx.notify()), typed],
        }
    })
    .into()
}

struct Page {
    scope: Scope,
    repo: String,
    recipe: Interest<Option<WorktreeRecipe>>,
    branch: Entity<FieldState>,
    busy: bool,
    /// The branch a worktree was made of; the next draw takes it out of the field.
    made: Option<String>,
    /// Why no worktree was made.
    error: Option<String>,
    _subs: [Subscription; 2],
}

impl Page {
    fn create(&mut self, cx: &mut Context<Self>) {
        let branch = self.branch.read(cx).value().trim().to_string();
        if self.busy || branch.is_empty() {
            return;
        }
        let edit = WorktreeEdit::Create {
            branch: branch.clone(),
        };
        let done = self.scope.edit_worktree(cx, self.repo.clone(), edit);
        (self.busy, self.error) = (true, None);
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.made = matches!(result, WriteOutcome::Confirmed(_)).then_some(branch);
                cx.notify();
            });
            let why = match result {
                WriteOutcome::Confirmed(said) => {
                    return cx.update(|cx| kernel::activity::say(said, false, cx));
                }
                WriteOutcome::Refused(Error::Cancelled) => return,
                WriteOutcome::Refused(e) => e.to_string(),
                WriteOutcome::Unknown => "The host did not confirm the outcome. \
                                          Verify this checkout before retrying."
                    .into(),
            };
            crate::tell(&this, cx, why, |this, why, cx| {
                this.error = Some(why.to_owned());
                cx.notify();
                window::in_sight(cx.entity_id(), cx)
            });
        })
        .detach();
        cx.notify();
    }

    /// What a new worktree is given, and a field for its branch.
    fn new_one(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (line, tone, share) = match self.recipe.read(cx).known() {
            Known::Reading => ("Reading the recipe…".into(), Tone::Dim, false),
            Known::Failed(why) | Known::Is(_, Some(why)) => (
                format!("Could not read {RECIPE}: {}", crate::util::first_line(why)),
                Tone::Bad,
                false,
            ),
            Known::Is(None, None) => (
                format!("No {RECIPE}: it gets no copied files, no install and no clean up"),
                Tone::Dim,
                false,
            ),
            Known::Is(Some(r), None) if r.trusted => {
                (format!("Recipe: {}", r.path), Tone::Dim, false)
            }
            Known::Is(Some(r), None) => (
                format!("{} runs once you accept it in Sharing", r.path),
                Tone::Waits,
                true,
            ),
        };
        let repo = self.repo.clone();
        let open = share.then(|| {
            button("worktrees.sharing", "Open Sharing").on_click(move |_, window, cx| {
                super::open_repository_tab(&repo, "sharing", window, cx);
            })
        });
        let blank = self.branch.read(cx).value().trim().is_empty();
        let branch = field("worktrees.branch", &self.branch, "Branch");
        let fault = self.error.clone();
        let fault = fault.map(|e| said("worktrees.error", e, Tone::Bad));
        settings()
            .child(
                row()
                    .w_full()
                    .py(space::XS)
                    .child(div().flex_1().min_w_0().child(branch))
                    .child(
                        button("worktrees.create", "New worktree")
                            .main()
                            .busy(self.busy)
                            .grey(blank.then_some("Enter a branch name"))
                            .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(said("worktrees.recipe", line, tone)),
                    )
                    .children(open),
            )
            .children(fault)
    }

    fn tree(&self, i: usize, path: &str, name: String, cx: &App) -> Setting {
        let id = |what| SharedString::from(format!("worktrees.{what}.{i}"));
        let of = vec![(self.repo.clone(), path.to_owned())];
        let branch = Repo::get(cx, path)
            .and_then(Repo::branch)
            .filter(|b| *b != name);
        setting(id("tree"), name)
            .says(id("path"), path.to_owned())
            .when_some(branch, |row, branch| row.control(tag(branch)))
            .control(
                button(id("remove"), "Remove…")
                    .quiet()
                    .on_click(move |_, window, cx| remove_worktrees(&of, window, cx)),
            )
    }
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(made) = self.made.take() {
            clear_if(&self.branch, &made, window, cx);
        }
        let w = Workspace::get(cx);
        let inner = if w.is_read_only_in(self.scope.id(), &self.repo) {
            let line = "A read-only repository has no worktrees";
            column().child(said("worktrees.readOnly", line, Tone::Dim))
        } else {
            let repos = w.repos();
            let main = (repos.iter().find(|r| r.path == self.repo))
                .map(|r| r.worktree_of.as_ref().unwrap_or(&r.path));
            let trees = (repos.iter()).filter(|r| main.is_some() && r.worktree_of.as_ref() == main);
            let rows: Vec<_> = (trees.enumerate())
                .map(|(i, r)| self.tree(i, &r.path, r.name.clone(), cx))
                .collect();
            column()
                .gap(space::MD)
                .child(self.new_one(cx))
                .child(settings().children(rows))
        };
        column()
            .id("settings.worktrees")
            .test_support()
            .aria_label("Worktrees")
            .size_full()
            .gap_0()
            .child(page_body("worktrees.body", inner))
    }
}
