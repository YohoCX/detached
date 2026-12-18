use std::time::Duration;

use detached_core::error::Error;
use detached_core::git::worktree::RECIPE;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::calls::{ScopeId, WorktreeEdit, WorktreeRecipe, WriteOutcome};
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy};
use kernel::workspace::Workspace;

use ui::{
    self,
    page::{
        Tone, button, card, danger, error, item, item_actions, layout, muted, path, primary, state,
        tag,
    },
};

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let mut page = Page {
            target: None,
            recipe: None,
            branch: cx.new(|cx| InputState::new(window, cx).placeholder("Branch")),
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
    branch: Entity<InputState>,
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
                        Activity::global(cx).update(cx, |a, cx| a.say(said, false, cx));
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

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let about = "Extra checkouts of this repository, each on its own branch.";
        let title = match &self.target {
            Some((scope, r)) => format!("Worktrees · {}", Workspace::get(cx).name_of_in(scope, r)),
            None => "Worktrees".into(),
        };
        let mut page = layout("settings.worktrees", &title, about, None, cx);
        let Some((scope, repo)) = &self.target else {
            return page.child(
                muted("Select a repository to manage its worktrees.", cx)
                    .id("worktrees.empty")
                    .test_support(),
            );
        };
        if Workspace::get(cx).is_read_only_in(scope, repo) {
            return page.child(
                muted(
                    "Read only knowledge base repository — worktrees are disabled.",
                    cx,
                )
                .id("worktrees.readOnly")
                .test_support(),
            );
        }
        let recipe = self
            .recipe
            .as_ref()
            .and_then(|s| s.read(cx).value.as_ref()?.as_ref());
        let recipe_row = recipe.map(|i| {
            let said = if !i.trusted {
                format!(
                    "{} needs acceptance on the Sharing page before it runs.",
                    i.path
                )
            } else {
                format!("Recipe: {}", i.path)
            };
            item("Recipe", None, cx)
                .id("worktrees.recipe")
                .test_support()
                .aria_label(said)
                .child(path("worktrees.recipe.path", i.path.clone(), cx))
                .when(!i.trusted, |r| {
                    r.child(state("needs acceptance", Tone::Warn, cx))
                        .when(scope.is_local(), |r| {
                            r.child(button(
                                "worktrees.sharing",
                                "Open Sharing",
                                true,
                                cx,
                                |_, _, cx| super::switch_page(cx, "sharing"),
                            ))
                        })
                })
                .into_any_element()
        });
        let branch_field = div()
            .flex()
            .flex_col()
            .gap(ui::space::XS)
            .child(
                div()
                    .w_full()
                    .max_w(ui::theme::settings::worktree_branch_input())
                    .child(ui::input(&self.branch, cx).id("worktrees.branch")),
            )
            .when(recipe.is_none(), |d| {
                let note = format!("No {RECIPE}: worktrees get no copies, install or teardown.");
                d.child(
                    div()
                        .id("worktrees.recipe")
                        .test_support()
                        .aria_label(note.clone())
                        .text_size(ui::text::small())
                        .text_color(ui::theme(cx).muted)
                        .child(note),
                )
            });
        let create = item(branch_field, None, cx).child(primary(
            "worktrees.create",
            "Create",
            !self.busy,
            cx,
            |this, _, cx| this.create(cx),
        ));
        let failed = |at: &str| {
            let e = self.error.as_ref().filter(|e| e.0 == at);
            e.map(|(_, e)| error("worktrees.error", e.clone(), cx))
        };
        let rows = recipe_row
            .into_iter()
            .chain([create.into_any_element()])
            .chain(failed(CREATE));
        page = page.child(card(Some("New worktree"), None, rows, cx));
        let repos = Workspace::get(cx).repos();
        let main = repos
            .iter()
            .find(|r| &r.path == repo)
            .map(|r| r.worktree_of.as_ref().unwrap_or(&r.path));
        let trees = repos
            .iter()
            .filter(|r| main.is_some() && r.worktree_of.as_ref() == main);
        let trees: Vec<_> = trees.map(|r| (r.path.clone(), r.name.clone())).collect();
        if let (Some(path), Some((REMOVE, detail))) = (&self.error_path, &self.error)
            && !trees.iter().any(|(listed, _)| listed == path)
        {
            page = page.child(error("worktrees.error", format!("{path}: {detail}"), cx));
        }
        let rows: Vec<_> = trees
            .into_iter()
            .enumerate()
            .map(|(i, (path_, name))| {
                let status = Repo::get(cx, &path_).and_then(|r| r.status());
                let branch = status.and_then(|s| s.branch.clone()).unwrap_or_default();
                let id = |what| SharedString::from(format!("worktrees.{what}.{i}"));
                let failed_here = self.error_path.as_ref() == Some(&path_);
                let detail: Option<SharedString> = self
                    .error
                    .as_ref()
                    .filter(|_| failed_here)
                    .map(|(_, e)| e.clone().into());
                let label = div()
                    .id(id("tree"))
                    .test_support()
                    .aria_label(format!("{name} · {branch}"))
                    .when_some(detail.clone(), |label, detail| {
                        label.aria_description(detail)
                    })
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(ui::space::SM)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .when(!branch.is_empty(), |d| {
                        d.child(tag(id("branch"), branch, cx))
                    });
                let line = item(label, detail, cx).child(path(id("path"), path_.clone(), cx));
                if self.confirm.as_ref() == Some(&path_) {
                    let p = path_.clone();
                    item_actions(
                        line,
                        [
                            button(id("cancel"), "Cancel", true, cx, |this, _, cx| {
                                this.confirm = None;
                                cx.notify();
                            })
                            .into_any_element(),
                            danger(
                                id("confirm"),
                                "Discard changes and remove",
                                cx,
                                move |this, _, cx| this.remove(p.clone(), true, cx),
                            )
                            .into_any_element(),
                        ],
                    )
                    .into_any_element()
                } else {
                    let mut actions = Vec::new();
                    if self.refused.as_ref() == Some(&path_) {
                        let p = path_.clone();
                        actions.push(
                            button(
                                id("force"),
                                "Remove anyway",
                                !self.busy,
                                cx,
                                move |this, _, cx| {
                                    this.confirm = Some(p.clone());
                                    cx.notify();
                                },
                            )
                            .into_any_element(),
                        );
                    }
                    if !failed_here || self.remove_retry {
                        let p = path_.clone();
                        actions.push(
                            button(
                                id("remove"),
                                if failed_here && self.refused.as_ref() != Some(&path_) {
                                    "Retry"
                                } else {
                                    "Remove"
                                },
                                !self.busy,
                                cx,
                                move |this, _, cx| this.remove(p.clone(), false, cx),
                            )
                            .into_any_element(),
                        );
                    }
                    if actions.is_empty() {
                        line.into_any_element()
                    } else {
                        item_actions(line, actions).into_any_element()
                    }
                }
            })
            .collect();
        if !rows.is_empty() {
            page = page.child(card(Some("Worktrees"), None, rows, cx));
        }
        page
    }
}
