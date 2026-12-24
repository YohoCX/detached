use detached_core::error::Result;
use detached_core::types::{Project, RunPipeline, Workflow};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, SharedString, Styled,
    Subscription, Task, Window, div,
};
use kernel::calls::{ForgeEdit, ForgeRead, ForgeView, PipelineRunOptions};
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, small};
use kit::controls::{FieldEvent, FieldState, button, field, icon_button, select};
use kit::patterns::{Chooser, group, level, line, said, sheet};
use kit::tokens::{space, width};

use super::super::named;
use super::Pipelines;
use crate::util::fuzzy;
use crate::window;

const BRANCHES: &str = "run.branches";

pub(super) struct RunForm {
    pub(super) repo: String,
    project: Project,
    github: bool,
    branch: String,
    workflows: Vec<Workflow>,
    workflow: usize,
    vars: Vec<RunVariable>,
}

struct RunVariable {
    key: Entity<FieldState>,
    value: Entity<FieldState>,
    _changes: [Subscription; 2],
}

impl RunVariable {
    fn missing_key(&self, cx: &App) -> bool {
        self.key.read(cx).value().trim().is_empty() && !self.value.read(cx).value().is_empty()
    }
}

fn var_keys_key(project: &Project) -> String {
    format!("pipelines.varKeys.{}:{}", project.host, project.path)
}

impl Pipelines {
    /// Asks for the branch over the form; what is typed may be a tag, which the list does not have.
    fn choose_run_branch(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        let of = this.clone();
        let lines = move |typed: &str, cx: &App| {
            let pick = |name: &str| {
                let (this, name) = (of.clone(), name.to_owned());
                move |_: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| this.set_run_branch(name.clone(), cx));
                }
            };
            let (typed, view) = (typed.trim(), of.read(cx));
            let Some(form) = &view.run else {
                return vec![];
            };
            let Some(names) = view.branches.get(&form.repo) else {
                return vec![group("Loading…")];
            };
            let found = fuzzy::filter(names, typed, String::as_str).into_iter();
            let mut lines: Vec<_> = found
                .map(|hit| {
                    line(hit.item.clone())
                        .icon(Icon::Branch)
                        .typed(hit.indices)
                        .here(*hit.item == form.branch)
                        .on_pick(pick(hit.item))
                })
                .collect();
            if !typed.is_empty() && names.iter().all(|name| name != typed) {
                lines.push(line(format!("Use “{typed}”")).on_pick(pick(typed)));
            }
            lines
        };
        let first = level("Branch", "Find a branch or type a tag", lines).none("No branches");
        let chooser = cx.new(|cx| {
            cx.observe(&this, |_, _, cx| cx.notify()).detach();
            Chooser::new(BRANCHES, first, "", |w, cx| window::sink(w, cx), window, cx)
        });
        window::float(BRANCHES, chooser, window, cx);
    }

    fn set_run_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.run {
            form.branch = branch;
        }
        cx.notify();
    }

    fn read_run_options(&self, repo: &str, cx: &App) -> Task<Result<Option<PipelineRunOptions>>> {
        let listed = self
            .lists
            .get(repo)
            .and_then(|(l, _)| Some(l.read(cx).value.as_ref()?.first()?.project.clone()));
        let req = ForgeRead::RunOptions(listed);
        self.scope.forge_read(cx, repo.into(), req, |v| match v {
            ForgeView::RunOptions(form) => Some(form),
            _ => None,
        })
    }

    pub(in super::super) fn open_run_for(
        &mut self,
        repo: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || self.busy || self.mr.is_some() {
            return;
        }
        let candidates = match repo.or_else(|| self.picked_repo(cx)) {
            Some(repo) => vec![repo],
            None => {
                let w = Workspace::get(cx);
                let cur = w.session_current();
                let mut r: Vec<String> = w.repos_at_hand().iter().map(|r| r.path.clone()).collect();
                r.sort_by_key(|p| (self.has_setup_problem(p, cx), cur != Some(p)));
                r
            }
        };
        if candidates.is_empty() {
            return;
        }
        let scope = self.scope.id().clone();
        self.run_seq += 1;
        let seq = self.run_seq;
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let mut outcome = None;
            for repo in candidates {
                let task = this
                    .update(cx, |this, cx| {
                        (this.scope.id() == &scope && this.run_seq == seq)
                            .then(|| this.read_run_options(&repo, cx))
                    })
                    .ok()
                    .flatten();
                let Some(form) = task else {
                    return;
                };
                match form.await {
                    Ok(None) => {
                        outcome.get_or_insert((repo, Ok(None)));
                    }
                    done => {
                        outcome = Some((repo, done));
                        break;
                    }
                }
            }
            let Some((repo, form)) = outcome else { return };
            _ = this.update_in(cx, |this, window, cx| {
                if this.scope.id() != &scope || this.run_seq != seq {
                    return;
                }
                match form {
                    Ok(None) => {
                        this.run = None;
                        this.note = Some(this.setup_note_text(&repo, cx));
                    }
                    Ok(Some(form)) => {
                        let branch = Repo::get_in(cx, this.scope.id(), &repo)
                            .and_then(Repo::status)
                            .and_then(|s| s.branch.clone())
                            .unwrap_or_default();
                        this.note = None;
                        this.ensure_branches(&repo, true, cx);
                        this.mount_run_form(repo, form, branch, window, cx);
                    }
                    Err(e) => this.note = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn make_var(
        default_key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> RunVariable {
        let key = cx.new(|cx| {
            let f = FieldState::new(window, cx).placeholder("Key");
            match default_key {
                Some(k) => f.default_value(k),
                None => f,
            }
        });
        let value = cx.new(|cx| FieldState::new(window, cx).placeholder("Value"));
        let changes =
            [&key, &value].map(|input| cx.subscribe(input, |_, _, _: &FieldEvent, cx| cx.notify()));
        RunVariable {
            key,
            value,
            _changes: changes,
        }
    }

    fn mount_run_form(
        &mut self,
        repo: String,
        form: PipelineRunOptions,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(left) = self.left.take().filter(|left| left.repo == repo) {
            self.run = Some(left);
            return;
        }
        let saved_keys: Vec<String> =
            ui_state::get(&var_keys_key(&form.project), cx).unwrap_or_default();
        let vars = saved_keys
            .into_iter()
            .filter(|k| !k.trim().is_empty())
            .map(|k| Self::make_var(Some(k), window, cx))
            .collect();
        self.run = Some(RunForm {
            repo,
            project: form.project,
            github: form.github,
            branch,
            workflows: form.workflows,
            workflow: 0,
            vars,
        });
    }

    fn add_var(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let var = Self::make_var(None, window, cx);
        if let Some(f) = &mut self.run {
            f.vars.push(var);
        }
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.run else { return };
        if let Some(var) = f.vars.iter().find(|var| var.missing_key(cx)) {
            var.key
                .clone()
                .update(cx, |field, cx| field.focus(window, cx));
            return;
        }
        let repo = f.repo.clone();
        let project = f.project.clone();
        let branch = f.branch.clone();
        let workflow = f
            .workflows
            .get(f.workflow)
            .filter(|_| f.github)
            .map(|w| w.id.clone());
        let variables: Vec<(String, String)> = f
            .vars
            .iter()
            .map(|var| {
                (
                    var.key.read(cx).value().to_string(),
                    var.value.read(cx).value().to_string(),
                )
            })
            .filter(|(k, _)| !k.trim().is_empty())
            .collect();
        // Persist variable keys only; never persist values as they may be secrets.
        let keys: Vec<String> = variables
            .iter()
            .map(|(k, _)| k.trim().to_string())
            .collect();
        ui_state::set(&var_keys_key(&project), keys, cx);
        let input = RunPipeline {
            project,
            branch,
            workflow,
            variables,
        };
        self.act(repo, ForgeEdit::Run(input), None, cx);
    }

    pub(super) fn run_sheet(&self, f: &RunForm, cx: &mut Context<Self>) -> AnyElement {
        let blank = f.branch.is_empty();
        let can_submit = !self.busy && !blank && (!f.github || !f.workflows.is_empty());
        let close_this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            close_this
                .update(cx, |this, cx| {
                    this.left = this.run.take();
                    this.note = None;
                    cx.notify();
                })
                .ok();
        };
        let cancel =
            button("run.cancel", "Cancel")
                .quiet()
                .on_click(cx.listener(|this, _, _, cx| {
                    (this.run, this.note) = (None, None);
                    cx.notify();
                }));
        let start = button("run.start", "Run")
            .main()
            .busy(self.busy)
            .disabled(!can_submit)
            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)));
        let error = self.note.clone().map(|e| said("run.error", e, Tone::Bad));
        sheet("run.form", "Run pipeline", close)
            .children(self.run_project_field(f, cx))
            .child(self.run_branch_field(f, cx))
            .children(self.run_workflow_field(f, cx))
            .child(self.run_vars_section(f, cx))
            .children(error)
            .act(cancel)
            .act(start)
            .into_any_element()
    }

    fn run_project_field(&self, f: &RunForm, cx: &mut Context<Self>) -> Option<AnyElement> {
        let repos = Workspace::get(cx).repos_at_hand().to_vec();
        if self.fixed.is_some() || repos.len() < 2 {
            return None;
        }
        let picked = repos.iter().position(|r| r.path == f.repo);
        let names: Vec<SharedString> = repos.iter().map(|r| r.name.clone().into()).collect();
        let paths: Vec<String> = repos.into_iter().map(|r| r.path).collect();
        let this = cx.weak_entity();
        let picker = select("run.project", "Repository", names)
            .picked(picked)
            .on_pick(move |ix, window, cx| {
                if let Some(path) = paths.get(ix).cloned() {
                    this.update(cx, |this, cx| this.open_run_for(Some(path), window, cx))
                        .ok();
                }
            });
        Some(named("Repository", picker).into_any_element())
    }

    fn run_branch_field(&self, f: &RunForm, cx: &mut Context<Self>) -> AnyElement {
        let label = match f.branch.as_str() {
            "" => "Choose a branch",
            branch => branch,
        };
        let pick = button("run.branch", label.to_owned())
            .icon(Icon::Branch)
            .shrinks(width::tag())
            .opens()
            .on_click(cx.listener(|this, _, window, cx| this.choose_run_branch(window, cx)));
        named("Branch", row().child(pick)).into_any_element()
    }

    fn run_workflow_field(&self, f: &RunForm, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !f.github {
            return None;
        }
        let names: Vec<SharedString> = f.workflows.iter().map(|w| w.name.clone().into()).collect();
        let picked = (!names.is_empty()).then_some(f.workflow);
        let this = cx.weak_entity();
        let picker = select("run.workflow", "Workflow", names)
            .picked(picked)
            .disabled(f.workflows.is_empty())
            .on_pick(move |ix, _, cx| {
                this.update(cx, |this, cx| {
                    if let Some(f) = &mut this.run {
                        f.workflow = ix;
                    }
                    cx.notify();
                })
                .ok();
            });
        Some(named("Workflow", picker).into_any_element())
    }

    fn run_vars_section(&self, f: &RunForm, cx: &mut Context<Self>) -> AnyElement {
        let (heading, add_label) = if f.github {
            ("Inputs", "Add input")
        } else {
            ("Variables", "Add variable")
        };
        let vars = f.vars.iter().enumerate().map(|(i, var)| {
            let missing = var.missing_key(cx);
            let remove = icon_button(("run.remove", i), Icon::Close, "Remove").on_click(
                cx.listener(move |this, _, _, cx| {
                    if let Some(f) = &mut this.run
                        && i < f.vars.len()
                    {
                        f.vars.remove(i);
                    }
                    cx.notify();
                }),
            );
            row()
                .w_full()
                .items_start()
                .gap(space::XS)
                .child(div().flex_1().min_w_0().child(
                    field(("run.key", i), &var.key, "Key").fault(missing.then_some("Key required")),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(field(("run.value", i), &var.value, "Value")),
                )
                .child(remove)
        });
        let add = button("run.add", add_label)
            .quiet()
            .icon(Icon::Plus)
            .on_click(cx.listener(|this, _, window, cx| this.add_var(window, cx)));
        column()
            .w_full()
            .gap(space::XS)
            .child(small(heading).dim())
            .children(vars)
            .child(row().child(add))
            .into_any_element()
    }
}
