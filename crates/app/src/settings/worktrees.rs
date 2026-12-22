use std::time::Duration;

use detached_core::error::Error;
use detached_core::git::worktree::RECIPE;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder,
};
use kernel::calls::{ScopeId, WorktreeEdit, WorktreeRecipe, WriteOutcome};
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, row};
use kit::controls::{Button, FieldState, button, field, tag};
use kit::patterns::{Setting, said, setting, settings};
use kit::tokens::space;

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let mut page = Page {
            target: None,
            recipe: None,
            branch: cx.new(|cx| FieldState::new(window, cx).placeholder("Branch")),
            busy: false,
            error: None,
            error_path: None,
            remove_retry: true,
            refused: None,
            confirm: None,
            _workspace: super::observe_repo(cx, |this: &mut Page, cx| this.follow(cx)),
        };
        page.follow(cx);
        page
    })
    .into()
}

struct Page {
    target: Option<(ScopeId, String)>,
    recipe: Option<Interest<Option<WorktreeRecipe>>>,
    branch: Entity<FieldState>,
    busy: bool,
    /// What failed, by the op's label, and why.
    error: Option<(&'static str, String)>,
    error_path: Option<String>,
    /// A known partial removal leaves an unregistered checkout and cannot be retried.
    remove_retry: bool,
    /// The worktree a plain Remove refused because it has local changes.
    refused: Option<String>,
    /// The worktree whose Remove anyway waits for its confirm.
    confirm: Option<String>,
    _workspace: Subscription,
}

const CREATE: &str = "New worktree";
const REMOVE: &str = "Remove worktree";

impl Page {
    fn follow(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let target = super::target_repo(cx).map(|repo| (scope.id().clone(), repo));
        if self.target != target {
            self.recipe = target.as_ref().map(|(_, repo)| {
                let repo = repo.clone();
                let resource = resource::named(
                    cx,
                    scope,
                    format!("worktree recipe:{repo}"),
                    Policy {
                        fresh_for: Some(Duration::ZERO),
                        poll: None,
                    },
                    vec![On::Status(repo.clone())],
                    move |scope, cx| scope.worktree_recipe(cx, repo.clone()),
                );
                Interest::view(resource, cx)
            });
            self.target = target;
            self.error = None;
            self.error_path = None;
            (self.refused, self.confirm) = (None, None);
        }
        cx.notify();
    }

    fn run(&mut self, label: &'static str, edit: WorktreeEdit, cx: &mut Context<Self>) {
        let Some((id, repo)) = self.target.clone() else {
            return;
        };
        let scope = Workspace::get(cx).scope();
        if self.busy || scope.id() != &id {
            return;
        }
        let (path, allow_force) = match &edit {
            WorktreeEdit::Remove { path, force } => (Some(path.clone()), !force),
            _ => (None, false),
        };
        let done = scope.edit_worktree(cx, repo.clone(), edit);
        self.busy = true;
        self.error = None;
        self.error_path = None;
        self.remove_retry = true;
        (self.refused, self.confirm) = (None, None);
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                let same = this.target == Some((id, repo));
                match result {
                    WriteOutcome::Confirmed(said) => {
                        kernel::activity::say(said, false, cx);
                    }
                    WriteOutcome::Refused(e) if same && !matches!(e, Error::Cancelled) => {
                        this.error = Some((label, e.to_string()));
                        this.error_path = path.clone();
                        this.remove_retry = !matches!(e, Error::PartialWorktreeRemoval(_));
                        if allow_force && matches!(e, Error::DirtyWorktree(_)) {
                            this.refused = path;
                        }
                    }
                    WriteOutcome::Unknown if same => {
                        this.error = Some((label, "The host did not confirm the outcome. Verify this checkout before retrying.".into()));
                        this.error_path = path;
                    }
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let branch = self.branch.read(cx).value().trim().to_string();
        if !branch.is_empty() {
            self.run(CREATE, WorktreeEdit::Create { branch }, cx);
        }
    }

    fn remove(&mut self, path: String, force: bool, cx: &mut Context<Self>) {
        if force && self.confirm.as_ref() != Some(&path) {
            return;
        }
        self.run(REMOVE, WorktreeEdit::Remove { path, force }, cx);
    }
}

impl Page {
    fn button(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        f: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Button {
        button(id, label)
            .disabled(self.busy)
            .on_click(cx.listener(move |this, _, _, cx| f(this, cx)))
    }

    fn fault(&self, at: &str) -> Option<impl IntoElement + use<>> {
        let (_, e) = self.error.as_ref().filter(|e| e.0 == at)?;
        Some(said("worktrees.error", e.clone(), Tone::Bad))
    }

    /// What a new worktree is given, and a field for its branch.
    fn new_one(&self, scope: &ScopeId, cx: &Context<Self>) -> impl IntoElement + use<> {
        let recipe = (self.recipe.as_ref()).and_then(|s| s.read(cx).value.as_ref()?.as_ref());
        let trusted = recipe.is_none_or(|r| r.trusted);
        let line = match recipe {
            None => format!("No {RECIPE}: it gets no copied files, no install and no clean up"),
            Some(r) if r.trusted => format!("Recipe: {}", r.path),
            Some(r) => format!("{} runs once you accept it in Sharing", r.path),
        };
        let tone = if trusted { Tone::Dim } else { Tone::Waits };
        let open = (!trusted && scope.is_local()).then(|| {
            button("worktrees.sharing", "Open Sharing")
                .on_click(|_, _, cx| super::switch_page(cx, "sharing"))
        });
        let branch = field("worktrees.branch", &self.branch, "Branch");
        settings()
            .child(
                row()
                    .w_full()
                    .py(space::XS)
                    .child(div().flex_1().min_w_0().child(branch))
                    .child(
                        self.button("worktrees.create", "New worktree", Self::create, cx)
                            .main(),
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
            .children(self.fault(CREATE))
    }

    fn tree(&self, i: usize, path: &str, name: String, cx: &Context<Self>) -> Setting {
        let id = |what| SharedString::from(format!("worktrees.{what}.{i}"));
        let of = path.to_owned();
        let branch = Repo::get(cx, path)
            .and_then(|r| r.status())
            .and_then(|s| s.branch.clone())
            .filter(|b| *b != name);
        let failed = self.error_path.as_deref() == Some(path);
        let row = setting(id("tree"), name)
            .says(id("path"), of.clone())
            .when_some(branch, |row, branch| row.control(tag(branch)))
            .when(failed, |row| {
                let line = self
                    .error
                    .as_ref()
                    .map(|(_, e)| e.clone())
                    .unwrap_or_default();
                row.under(said("worktrees.error", line, Tone::Bad))
            });
        if self.confirm.as_deref() == Some(path) {
            let keep = |this: &mut Self, cx: &mut Context<Self>| {
                this.confirm = None;
                cx.notify();
            };
            return row
                .control(self.button(id("cancel"), "Keep it", keep, cx))
                .control(
                    self.button(
                        id("confirm"),
                        "Lose its changes",
                        move |this, cx| this.remove(of.clone(), true, cx),
                        cx,
                    )
                    .bad(),
                );
        }
        let refused = self.refused.as_deref() == Some(path);
        let (force, again) = (
            of.clone(),
            if failed && !refused {
                "Retry"
            } else {
                "Remove"
            },
        );
        row.when(refused, |row| {
            row.control(self.button(
                id("force"),
                "Remove anyway",
                move |this, cx| {
                    this.confirm = Some(force.clone());
                    cx.notify();
                },
                cx,
            ))
        })
        .when(!failed || self.remove_retry, |row| {
            row.control(
                self.button(
                    id("remove"),
                    again,
                    move |this, cx| this.remove(of.clone(), false, cx),
                    cx,
                )
                .quiet(),
            )
        })
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = column()
            .id("settings.worktrees")
            .test_support()
            .aria_label("New worktrees")
            .w_full()
            .gap(space::MD);
        let Some((scope, repo)) = &self.target else {
            let line = "Pick a repository to see its worktrees";
            return page.child(said("worktrees.empty", line, Tone::Dim));
        };
        if Workspace::get(cx).is_read_only_in(scope, repo) {
            let line = "A knowledge base has no worktrees: nothing writes to it";
            return page.child(said("worktrees.readOnly", line, Tone::Dim));
        }
        let repos = Workspace::get(cx).repos();
        let main = (repos.iter().find(|r| &r.path == repo))
            .map(|r| r.worktree_of.as_ref().unwrap_or(&r.path));
        let trees: Vec<_> = (repos.iter())
            .filter(|r| main.is_some() && r.worktree_of.as_ref() == main)
            .collect();
        let gone = match (&self.error_path, &self.error) {
            (Some(path), Some((REMOVE, e))) if !trees.iter().any(|r| r.path == *path) => {
                Some(said("worktrees.error", format!("{path}: {e}"), Tone::Bad))
            }
            _ => None,
        };
        let rows: Vec<_> = (trees.iter().enumerate())
            .map(|(i, r)| self.tree(i, &r.path, r.name.clone(), cx))
            .collect();
        page.child(self.new_one(scope, cx))
            .children(gone)
            .child(settings().children(rows))
    }
}
