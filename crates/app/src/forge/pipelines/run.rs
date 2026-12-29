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
use kit::patterns::{said, sheet};
use kit::tokens::space;

use super::super::named;
use super::{ActNote, Pipelines, RetryAct};
use crate::repos::{Chosen, branch_button, branch_pick, short_names};

pub(super) struct RunForm {
    pub(super) repo: String,
    project: Project,
    github: bool,
    /// The one picked by hand.
    branch: Option<String>,
    workflows: Vec<Workflow>,
    workflow: Option<usize>,
    vars: Vec<RunVariable>,
}

struct RunVariable {
    key: Entity<FieldState>,
    value: Entity<FieldState>,
    /// Put back from the last run: while empty it is not sent.
    kept: bool,
    _changes: [Subscription; 2],
}

impl RunVariable {
    fn name(&self, cx: &App) -> String {
        self.key.read(cx).value().trim().to_owned()
    }

    fn missing_key(&self, cx: &App) -> bool {
        self.name(cx).is_empty() && !self.value.read(cx).value().is_empty()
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
        let Some(form) = &self.run else { return };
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
        if let Some(form) = &mut self.run {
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
        match () {
            _ if self.read_only => Some("This view is read-only"),
            _ if self.mr.is_some() => Some("Open Pipelines to run a pipeline"),
            _ if self.busy => Some("Another action is running"),
            _ => None,
        }
    }

    pub(in super::super) fn open_run_for(
        &mut self,
        repo: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(why) = self.cant_run() {
            return kernel::activity::say(why, false, cx);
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
        if self.note.take().is_some() {
            cx.notify();
        }
        let since = crate::window::Since::now(window, cx);
        self.asking = Some(crate::spawn_entity_in(window, cx, async move |this, cx| {
            let mut outcome = None;
            for repo in candidates {
                let Ok(form) = this.update(cx, |this, cx| this.read_run_options(&repo, cx)) else {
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
                this.asking = None;
                match form {
                    Ok(None) => {
                        this.run = None;
                        let hosts = this
                            .hosts
                            .get(&repo)
                            .and_then(|h| h.read(cx).value.as_ref());
                        let setup = hosts
                            .and_then(|h| h.setup.as_ref())
                            .map(ToString::to_string);
                        let error = setup.unwrap_or_else(|| {
                            let name = Workspace::get(cx).name_of_in(this.scope.id(), &repo);
                            format!("{name} has no account or no remote to run pipelines with")
                        });
                        this.note = Some(ActNote { error, retry: None });
                    }
                    Ok(Some(form)) => {
                        this.note = None;
                        if since.here(window, cx) {
                            this.mount_run_form(repo, form, window, cx);
                        }
                    }
                    Err(e) => {
                        let error = e.to_string();
                        super::super::note_login(this.scope.id(), &error, cx);
                        this.note = Some(ActNote {
                            error,
                            retry: Some(RetryAct::OpenRun(repo)),
                        });
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn make_var(
        default_key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> RunVariable {
        let kept = default_key.is_some();
        let hint = match kept {
            true => "Not sent while empty",
            false => "Value",
        };
        let key = cx.new(|cx| {
            let f = FieldState::new(window, cx).placeholder("Key");
            match default_key {
                Some(k) => f.default_value(k),
                None => f,
            }
        });
        let value = cx.new(|cx| FieldState::new(window, cx).placeholder(hint));
        let changes =
            [&key, &value].map(|input| cx.subscribe(input, |_, _, _: &FieldEvent, cx| cx.notify()));
        RunVariable {
            key,
            value,
            kept,
            _changes: changes,
        }
    }

    pub(super) fn leave_run(&mut self) {
        if let Some(form) = self.run.take() {
            let of = (self.scope.id().clone(), form.repo.clone());
            self.left.insert(of, form);
        }
    }

    fn mount_run_form(
        &mut self,
        repo: String,
        form: PipelineRunOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_run();
        let of = (self.scope.id().clone(), repo.clone());
        let left = self.left.remove(&of);
        let chosen = left.as_ref().and_then(|left| {
            let workflow = left.workflows.get(left.workflow?)?;
            Some(workflow.id.clone())
        });
        let saved_keys: Vec<String> =
            ui_state::get(&var_keys_key(&form.project), cx).unwrap_or_default();
        let (branch, vars) = match left {
            Some(left) => (left.branch, left.vars),
            None => {
                let keys = saved_keys.into_iter().filter(|k| !k.trim().is_empty());
                let vars = keys.map(|k| Self::make_var(Some(k), window, cx));
                (None, vars.collect())
            }
        };
        // One that was started by hand before; another may not take it.
        let by_hand = || {
            let runs = self.lists.get(&repo)?.0.read(cx).value.as_ref()?;
            let run = runs.iter().find(|run| run.source == "workflow_dispatch")?;
            Some(run.workflow_id?.to_string())
        };
        let last = chosen
            .or_else(|| ui_state::get(&workflow_key(&form.project), cx))
            .or_else(by_hand);
        let workflow = match &form.workflows[..] {
            [_] => Some(0),
            all => all.iter().position(|w| Some(&w.id) == last.as_ref()),
        };
        self.run = Some(RunForm {
            repo,
            project: form.project,
            github: form.github,
            branch,
            workflows: form.workflows,
            workflow,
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
        let branch = self.run_branch(f, cx);
        let workflow = f
            .workflow
            .and_then(|ix| f.workflows.get(ix))
            .filter(|_| f.github)
            .map(|w| w.id.clone());
        let named = || f.vars.iter().filter(|var| !var.name(cx).is_empty());
        let variables = named()
            .map(|var| (var, var.value.read(cx).value().to_string()))
            .filter(|(var, value)| !(var.kept && value.is_empty()))
            .map(|(var, value)| (var.name(cx), value))
            .collect();
        // Persist variable keys only; never persist values as they may be secrets.
        let keys: Vec<String> = named().map(|var| var.name(cx)).collect();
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

    pub(super) fn run_sheet(&self, f: &RunForm, cx: &mut Context<Self>) -> AnyElement {
        let blank = self.run_branch(f, cx).is_empty();
        let why = match f.workflow {
            _ if blank => Some("Choose a branch"),
            None if f.github && f.workflows.is_empty() => Some("This repository has no workflow"),
            None if f.github => Some("Choose a workflow first"),
            _ => None,
        };
        let close_this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            close_this
                .update(cx, |this, cx| {
                    this.leave_run();
                    (this.note, this.asking) = (None, None);
                    cx.notify();
                })
                .ok();
        };
        let cancel =
            button("run.cancel", "Cancel")
                .quiet()
                .on_click(cx.listener(|this, _, _, cx| {
                    (this.run, this.note, this.asking) = (None, None, None);
                    cx.notify();
                }));
        let start = button("run.start", "Run")
            .main()
            .busy(self.busy || self.asking.is_some())
            .grey(why)
            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)));
        let error = self
            .note
            .as_ref()
            .map(|n| said("run.error", n.error.clone(), Tone::Bad));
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
                    if let Some(f) = &mut this.run {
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
            .child(row().ml(-space::WORDS).child(add))
            .into_any_element()
    }
}
