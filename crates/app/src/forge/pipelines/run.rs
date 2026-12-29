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
use kit::basis::{Icon, column, row, small, spinner_in};
use kit::controls::{FieldEvent, FieldState, button, field, icon_button, select};
use kit::patterns::{said, sheet};
use kit::tokens::{ICON_SMALL, space};

use super::super::named;
use super::Pipelines;
use crate::repos::{Chosen, branch_button, branch_pick, short_names};

pub(super) enum RunSheet {
    Reading(String),
    Ready(RunForm),
}

pub(super) struct RunForm {
    repo: String,
    project: Project,
    github: bool,
    branch: Option<String>,
    workflows: Vec<Workflow>,
    workflow: Option<usize>,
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

fn workflow_key(project: &Project) -> String {
    format!("pipelines.workflow.{}:{}", project.host, project.path)
}

impl Pipelines {
    /// Asks for the branch over the form; what is typed may be a tag, which the list does not have.
    fn choose_run_branch(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(RunSheet::Ready(form)) = &self.run else {
            return;
        };
        let this = cx.entity();
        let on_pick = move |to: Chosen, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.set_run_branch(to.name(), cx));
        };
        branch_pick("Branch", &self.scope, Some(&form.repo), |b, _| {
            short_names(b)
        })
        .here(Chosen::Branch(self.run_branch(form, cx)))
        .other("Find a branch or type a tag")
        .open(on_pick, window, cx);
    }

    fn set_run_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        if let Some(RunSheet::Ready(form)) = &mut self.run {
            form.branch = Some(branch);
        }
        cx.notify();
    }

    /// The branch chosen, else the one the repository is on, which may be read after the form opens.
    fn run_branch(&self, form: &RunForm, cx: &App) -> String {
        let on = || Repo::get_in(cx, self.scope.id(), &form.repo)?.branch();
        form.branch.clone().or_else(on).unwrap_or_default()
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

    pub(super) fn cant_run(&self) -> Option<&'static str> {
        if self.read_only {
            Some("This view is read-only")
        } else if self.mr.is_some() {
            Some("Open Pipelines to run a pipeline")
        } else if self.busy {
            Some("Another action is running")
        } else {
            None
        }
    }

    pub(in super::super) fn open_run_for(
        &mut self,
        repo: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(why) = self.cant_run() {
            kernel::activity::say(why, false, cx);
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
        let Some(first) = candidates.first().cloned() else {
            kernel::activity::say("No repository", false, cx);
            return;
        };
        if matches!(&self.run, Some(RunSheet::Reading(cur)) if cur == &first) {
            return;
        }
        let scope = self.scope.id().clone();
        self.run_seq += 1;
        let seq = self.run_seq;
        self.note = None;
        self.run = Some(RunSheet::Reading(first));
        cx.notify();
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let mut outcome = None;
            for repo in candidates {
                let task = this
                    .update(cx, |this, cx| {
                        if this.scope.id() != &scope || this.run_seq != seq {
                            return None;
                        }
                        if !matches!(&this.run, Some(RunSheet::Reading(cur)) if cur == &repo) {
                            this.run = Some(RunSheet::Reading(repo.clone()));
                            cx.notify();
                        }
                        Some(this.read_run_options(&repo, cx))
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
                        let note = this
                            .hosts
                            .get(&repo)
                            .and_then(|h| h.read(cx).value.as_ref()?.setup.as_ref())
                            .map(ToString::to_string)
                            .filter(|text| !text.is_empty())
                            .unwrap_or_else(|| {
                                let name = Workspace::get(cx).name_of_in(this.scope.id(), &repo);
                                let why = "no account or remote was found";
                                format!("Pipelines of {name} cannot be run from here: {why}")
                            });
                        this.note = Some(note);
                    }
                    Ok(Some(form)) => {
                        let branch =
                            Repo::get_in(cx, this.scope.id(), &repo).and_then(Repo::branch);
                        this.note = None;
                        this.mount_run_form(repo, form, branch, window, cx);
                    }
                    Err(e) => {
                        this.run = None;
                        this.note = Some(e.to_string());
                    }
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
        branch: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(left) = self.left.take_if(|left| left.repo == repo) {
            self.run = Some(RunSheet::Ready(left));
            return;
        }
        let saved_keys: Vec<String> =
            ui_state::get(&var_keys_key(&form.project), cx).unwrap_or_default();
        let vars = saved_keys
            .into_iter()
            .filter(|k| !k.trim().is_empty())
            .map(|k| Self::make_var(Some(k), window, cx))
            .collect();
        // One that was started by hand before; another may not take it.
        let by_hand = || {
            let runs = self.lists.get(&repo)?.0.read(cx).value.as_ref()?;
            let run = runs.iter().find(|run| run.source == "workflow_dispatch")?;
            Some(run.workflow_id?.to_string())
        };
        let last = ui_state::get(&workflow_key(&form.project), cx).or_else(by_hand);
        let workflow = match &form.workflows[..] {
            [_] => Some(0),
            all => all.iter().position(|w| Some(&w.id) == last.as_ref()),
        };
        self.run = Some(RunSheet::Ready(RunForm {
            repo,
            project: form.project,
            github: form.github,
            branch,
            workflows: form.workflows,
            workflow,
            vars,
        }));
    }

    fn add_var(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let var = Self::make_var(None, window, cx);
        if let Some(RunSheet::Ready(f)) = &mut self.run {
            f.vars.push(var);
        }
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(RunSheet::Ready(f)) = &self.run else {
            return;
        };
        if let Some(var) = f.vars.iter().find(|var| var.missing_key(cx)) {
            var.key
                .clone()
                .update(cx, |field, cx| field.focus(window, cx));
            return;
        }
        let repo = f.repo.clone();
        let project = f.project.clone();
        let branch = self.run_branch(f, cx);
        let workflow = f
            .workflow
            .and_then(|ix| f.workflows.get(ix))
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
        if let Some(workflow) = &workflow {
            ui_state::set(&workflow_key(&project), workflow, cx);
        }
        let input = RunPipeline {
            project,
            branch,
            workflow,
            variables,
        };
        self.act(repo, ForgeEdit::Run(input), None, cx);
    }

    pub(super) fn run_sheet(&self, state: &RunSheet, cx: &mut Context<Self>) -> AnyElement {
        let close_this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            close_this
                .update(cx, |this, cx| {
                    if let Some(RunSheet::Ready(form)) = this.run.take() {
                        this.left = Some(form);
                    }
                    this.note = None;
                    this.run_seq += 1;
                    cx.notify();
                })
                .ok();
        };
        let cancel =
            button("run.cancel", "Cancel")
                .quiet()
                .on_click(cx.listener(|this, _, _, cx| {
                    (this.run, this.note) = (None, None);
                    this.run_seq += 1;
                    cx.notify();
                }));
        let modal = sheet("run.form", "Run pipeline", close);
        match state {
            RunSheet::Reading(repo) => modal
                .children(self.run_project_field(repo, cx))
                .child(
                    row()
                        .child(spinner_in(ICON_SMALL, Tone::Runs.color(cx)))
                        .child(small("Reading…").dim()),
                )
                .act(cancel)
                .act(button("run.start", "Run").main().grey(Some("Reading…")))
                .into_any_element(),
            RunSheet::Ready(f) => {
                let blank = self.run_branch(f, cx).is_empty();
                let why = if blank {
                    Some("Choose a branch")
                } else if f.github && f.workflows.is_empty() {
                    Some("This repository has no workflow")
                } else if f.github && f.workflow.is_none() {
                    Some("Choose a workflow first")
                } else {
                    None
                };
                let start = button("run.start", "Run")
                    .main()
                    .busy(self.busy)
                    .grey(why.filter(|_| !self.busy))
                    .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)));
                let error = self.note.clone().map(|e| said("run.error", e, Tone::Bad));
                modal
                    .children(self.run_project_field(&f.repo, cx))
                    .child(self.run_branch_field(f, cx))
                    .children(self.run_workflow_field(f, cx))
                    .child(self.run_vars_section(f, cx))
                    .children(error)
                    .act(cancel)
                    .act(start)
                    .into_any_element()
            }
        }
    }

    fn run_project_field(&self, repo: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let repos = Workspace::get(cx).repos_at_hand().to_vec();
        if self.fixed.is_some() || repos.len() < 2 {
            return None;
        }
        let picked = repos.iter().position(|r| r.path == repo);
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
        let pick = branch_button("run.branch", &self.run_branch(f, cx))
            .on_click(cx.listener(|this, _, window, cx| this.choose_run_branch(window, cx)));
        named("Branch", row().child(pick)).into_any_element()
    }

    fn run_workflow_field(&self, f: &RunForm, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !f.github {
            return None;
        }
        let names: Vec<SharedString> = f.workflows.iter().map(|w| w.name.clone().into()).collect();
        let this = cx.weak_entity();
        let picker = select("run.workflow", "Workflow", names)
            .picked(f.workflow)
            .disabled(f.workflows.is_empty())
            .on_pick(move |ix, _, cx| {
                this.update(cx, |this, cx| {
                    if let Some(RunSheet::Ready(f)) = &mut this.run {
                        f.workflow = Some(ix);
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
                    if let Some(RunSheet::Ready(f)) = &mut this.run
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
            .child(row().ml(-space::WORDS).child(add))
            .into_any_element()
    }
}
