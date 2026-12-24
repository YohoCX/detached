//! The sheet that asks what a new merge request is.

use detached_core::jira as core_jira;
use detached_core::tracker::{TrackerSource, Transition};
use detached_core::types::{CreateMr, NewMr};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div,
};
use kernel::repo::Repo;
use kernel::settings::Settings;
use kit::Tone;
use kit::basis::{code, row, small};
use kit::controls::{AreaState, FieldState, button, checkbox, field, select, tip};
use kit::input::Enter;
use kit::patterns::sheet;

use super::super::named;
use super::MrChip;
use crate::repos::{RepoScope, repo_menu};
use crate::window;

pub(super) const FORM: &str = "mr.form";

pub(super) struct JiraMove {
    pub key: String,
    pub project: String,
    pub source: Option<TrackerSource>,
    pub transitions: Vec<Transition>,
    pub enabled: bool,
    pub to: usize,
}

pub(super) struct Form {
    pub repo: String,
    pub new: NewMr,
    pub title: Entity<FieldState>,
    pub target: Entity<FieldState>,
    pub description: Entity<AreaState>,
    pub draft: bool,
    jira: crate::jira::JiraKeyCache,
    pub jira_move: Option<JiraMove>,
    pub pending: Option<CreateMr>,
    pub hidden: bool,
    pub error: Option<String>,
    _changes: [Subscription; 2],
}

impl Form {
    pub fn new(repo: String, new: NewMr, window: &mut Window, cx: &mut Context<MrChip>) -> Self {
        let mut line = |text: &str, cx: &mut Context<MrChip>| {
            let text = text.to_string();
            cx.new(|cx| FieldState::new(window, cx).default_value(text))
        };
        let (title, target) = (line(&new.title, cx), line(&new.target_branch, cx));
        let description = cx.new(|cx| AreaState::new(window, cx).auto_grow(4, 10));
        title.update(cx, |s, cx| s.focus(window, cx));
        Form {
            repo,
            _changes: [&title, &target].map(|s| cx.observe(s, |_, _, cx| cx.notify())),
            new,
            title,
            target,
            description,
            draft: false,
            jira: crate::jira::JiraKeyCache::default(),
            jira_move: None,
            pending: None,
            hidden: false,
            error: None,
        }
    }

    /// Whether the branch it was made for is still the one checked out.
    pub fn is_current(&self, cx: &App) -> bool {
        let status = Repo::get(cx, &self.repo).and_then(Repo::status);
        status.is_some_and(|s| s.branch.as_ref() == Some(&self.new.source_branch))
    }

    /// Whether something was typed or chosen that would be missed.
    pub fn is_touched(&self, cx: &App) -> bool {
        self.draft
            || self.title.read(cx).value() != self.new.title
            || self.target.read(cx).value() != self.new.target_branch
            || !self.description.read(cx).value().is_empty()
    }

    /// What it asks for; None until it has a title and a branch.
    pub fn input(&self, cx: &App) -> Option<CreateMr> {
        let line = |s: &Entity<FieldState>| s.read(cx).value().trim().to_string();
        let (title, target_branch) = (line(&self.title), line(&self.target));
        (!title.is_empty() && !target_branch.is_empty()).then(|| CreateMr {
            title,
            description: self.description.read(cx).value().to_string(),
            target_branch,
            draft: self.draft,
        })
    }

    /// Offers to move the issue the branch names, once its next states are known.
    fn sync_jira(&mut self, scope: &kernel::calls::Scope, cx: &mut Context<MrChip>) {
        if self.jira_move.is_some() {
            return;
        }
        let of = [self.new.source_branch.as_str(), self.new.title.as_str()];
        let Some((key, chip)) = self.jira.key_for(scope, of, cx) else {
            return;
        };
        let Some(detail) = chip.detail.filter(|d| !d.transitions.is_empty()) else {
            return;
        };
        let project = detail.issue.project.clone();
        let last = Settings::in_scope(cx, scope.id())
            .and_then(|s| core_jira::remembered_mr_transition(s, &project));
        let to = last.and_then(|name| detail.transitions.iter().position(|t| t.name == name));
        self.jira_move = Some(JiraMove {
            key,
            project,
            source: chip.source,
            transitions: detail.transitions,
            enabled: false,
            to: to.unwrap_or(0),
        });
    }
}

/// What stands over the window; the form itself outlives it while the request is being made.
pub(super) struct MrSheet {
    chip: Entity<MrChip>,
    _chip: [Subscription; 2],
}

impl MrSheet {
    pub fn show(chip: &Entity<MrChip>, window: &mut Window, cx: &mut App) {
        let view = cx.new(|cx| MrSheet {
            _chip: [
                cx.observe(chip, |_, _, cx| cx.notify()),
                cx.on_release(|this: &mut Self, cx| {
                    this.chip.update(cx, |chip, cx| chip.on_sheet_closed(cx));
                }),
            ],
            chip: chip.clone(),
        });
        window::float(FORM, view, window, cx);
    }
}

impl Render for MrSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = self.chip.update(cx, |chip, cx| chip.form_sheet(cx));
        if form.is_none() {
            window.defer(cx, |window, cx| {
                if window::afloat(window, cx) == Some(FORM) {
                    window::sink(window, cx);
                }
            });
        }
        div().children(form)
    }
}

impl MrChip {
    fn change_form(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Form)) {
        if let Some(form) = self.form.as_mut().filter(|f| f.pending.is_none()) {
            f(form);
        }
        cx.notify();
    }

    fn form_sheet(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let scope = self.scope.clone();
        self.form.as_mut()?.sync_jira(&scope, cx);
        let form = self.form.as_ref()?;
        let busy = form.pending.is_some();
        let from = format!(
            "{}:{}",
            form.new.source_project.path, form.new.source_branch
        );
        let into = form.new.target_project.path.clone();
        let end = |id: &'static str, path: &str| {
            let words = code(path.to_owned()).dim();
            div()
                .id(id)
                .min_w_0()
                .tooltip(tip(path.to_owned()))
                .child(words)
        };
        let route = row()
            .id("mr.from")
            .test_support()
            .aria_label(format!("{from} into {into}"))
            .child(end("mr.from.source", &from))
            .child(small("into").faint())
            .child(end("mr.from.target", &into));
        let draft = checkbox("mr.draft", "Draft")
            .checked(form.draft)
            .disabled(busy)
            .on_change(cx.processor(|this, on, _, cx| this.change_form(cx, |f| f.draft = on)));
        let error = form.error.clone().map(|e| {
            let words = small(e.clone()).tone(Tone::Bad).wraps();
            div()
                .id("mr.error")
                .test_support()
                .aria_label(e)
                .child(words)
        });
        let cancel = button("mr.cancel", if busy { "Hide" } else { "Cancel" }).on_click(
            cx.listener(|this, _, window, cx| {
                this.form.take_if(|form| form.pending.is_none());
                window::sink(window, cx);
                cx.notify();
            }),
        );
        let create = button("mr.submit", "Create")
            .main()
            .busy(busy)
            .disabled(form.input(cx).is_none())
            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx)));
        let face = sheet(FORM, "New merge request", |window, cx| {
            window::sink(window, cx);
        })
        .wide()
        .first(&form.title.focus_handle(cx))
        .children(self.form_repo(form, cx))
        .child(route)
        .child(named(
            "Title",
            field("mr.title", &form.title, "Title").disabled(busy),
        ))
        .child(named(
            "Target branch",
            field("mr.target", &form.target, "Target branch").disabled(busy),
        ))
        .child(named(
            "Description",
            field("mr.description", &form.description, "Description").disabled(busy),
        ))
        .child(draft)
        .children(
            form.jira_move
                .as_ref()
                .map(|to| self.jira_line(to, busy, cx)),
        )
        .children(error)
        .act(cancel)
        .act(create);
        let submit = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.create(window, cx);
            cx.stop_propagation();
        };
        let keys = div()
            .capture_action(cx.listener(move |this, enter: &Enter, window, cx| {
                if enter.secondary {
                    submit(this, window, cx);
                }
            }))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "enter" && e.keystroke.modifiers.secondary(cx) {
                    submit(this, window, cx);
                }
            }));
        Some(keys.child(face).into_any_element())
    }

    /// The repository it is for, when the mission has several.
    fn form_repo(&self, form: &Form, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let chip = cx.entity();
        let of = RepoScope::Pinned(form.repo.clone());
        let pick = move |to: RepoScope, window: &mut Window, cx: &mut App| {
            if let RepoScope::Pinned(repo) = to {
                chip.update(cx, |this, cx| this.switch_form_repo(repo, window, cx));
            }
        };
        let menu = repo_menu("mr.repo", &of, false, pick, cx)?;
        Some(row().child(menu))
    }

    fn jira_line(
        &self,
        to: &JiraMove,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let edit = |f: fn(&mut JiraMove, usize)| {
            cx.processor(move |this: &mut Self, n: usize, _, cx| {
                this.change_form(cx, |form| {
                    if let Some(to) = &mut form.jira_move {
                        f(to, n);
                    }
                });
            })
        };
        let (on, pick) = (edit(|to, n| to.enabled = n == 1), edit(|to, n| to.to = n));
        let moves = checkbox("mr.jiraMove", format!("Move {} to", to.key))
            .checked(to.enabled)
            .disabled(busy)
            .on_change(move |checked, window, cx| on(usize::from(checked), window, cx));
        let states = to.transitions.iter().map(|t| t.name.clone());
        row().id("mr.jira").test_support().child(moves).child(
            select("mr.jiraTransition", "Next state", states)
                .picked(to.to)
                .disabled(busy)
                .on_pick(pick),
        )
    }
}
