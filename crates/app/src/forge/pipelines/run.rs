use detached_core::error::Result;
use detached_core::types::{Project, RunPipeline, Workflow};
use gpui_kit::base::input::{Escape, MoveDown, MoveUp};
use gpui_kit::base::{POPUP_PRIORITY, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, Focusable, InteractiveElement,
    IntoElement, MouseDownEvent, ParentElement, Pixels, Point, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, deferred, div,
    prelude::FluentBuilder,
};
use kernel::calls::{ForgeEdit, ForgeRead, ForgeView, PipelineRunOptions};
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, panel, row, small};
use kit::colors;
use kit::controls::{FieldEvent, FieldState, button, field, icon_button, select};
use kit::patterns::sheet;
use kit::tokens::{height, radius, space, width};

use super::Pipelines;

pub(super) struct RunForm {
    pub(super) repo: String,
    project: Project,
    github: bool,
    branch: Entity<FieldState>,
    branch_text: String,
    branch_open: bool,
    branch_filtering: bool,
    branch_hi: Option<usize>,
    branch_dismissed_at: Option<Point<Pixels>>,
    branch_scroll: ScrollHandle,
    workflows: Vec<Workflow>,
    workflow: usize,
    vars: Vec<RunVariable>,
    _branch: [Subscription; 3],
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

fn close_branch_menu(f: &mut RunForm) {
    f.branch_open = false;
    f.branch_filtering = false;
    f.branch_hi = None;
}

impl Pipelines {
    fn branch_matches(&self, f: &RunForm, cx: &App) -> Vec<String> {
        let query = if f.branch_filtering {
            f.branch.read(cx).value().trim().to_lowercase()
        } else {
            String::new()
        };
        self.branches
            .get(&f.repo)
            .into_iter()
            .flatten()
            .filter(|b| query.is_empty() || b.to_lowercase().contains(&query))
            .cloned()
            .collect()
    }

    fn pick_run_branch(&mut self, chosen: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &mut self.run else { return };
        f.branch_text = chosen.clone();
        close_branch_menu(f);
        let branch = f.branch.clone();
        branch.update(cx, |input, cx| input.set_value(chosen, window, cx));
        cx.notify();
    }

    fn step_run_branch(&mut self, down: bool, n: usize, cx: &mut Context<Self>) {
        let Some(f) = &mut self.run else { return };
        let last = n.saturating_sub(1);
        let hi = match (f.branch_hi, down) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(last),
            (Some(i), false) => i.saturating_sub(1),
        };
        f.branch_hi = Some(hi);
        f.branch_scroll.scroll_to_item(hi);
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
                let mut r: Vec<String> = w.session_repos().iter().map(|r| r.path.clone()).collect();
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
        branch_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let branch = cx.new(|cx| FieldState::new(window, cx).default_value(branch_name.clone()));
        let focus = branch.focus_handle(cx);
        let on_focus = cx.on_focus(&focus, window, |this, _, cx| {
            if let Some(f) = &mut this.run {
                f.branch_open = true;
                f.branch_filtering = false;
                f.branch_hi = None;
                cx.notify();
            }
        });
        let on_blur = cx.on_blur(&focus, window, |this, _, cx| {
            if let Some(f) = &mut this.run {
                close_branch_menu(f);
                cx.notify();
            }
        });
        let on_event = cx.subscribe_in(
            &branch,
            window,
            |this, input, e: &FieldEvent, window, cx| match e {
                FieldEvent::Change => {
                    if let Some(f) = &mut this.run {
                        let val = input.read(cx).value().to_string();
                        if val != f.branch_text {
                            f.branch_text = val;
                            f.branch_open = true;
                            f.branch_filtering = true;
                            f.branch_hi = None;
                        }
                    }
                    cx.notify();
                }
                FieldEvent::PressEnter { .. } => {
                    let chosen = this.run.as_ref().and_then(|f| {
                        let i = f.branch_open.then_some(f.branch_hi).flatten()?;
                        this.branch_matches(f, cx).into_iter().nth(i)
                    });
                    if let Some(chosen) = chosen {
                        this.pick_run_branch(chosen, window, cx);
                    } else {
                        if let Some(f) = &mut this.run {
                            close_branch_menu(f);
                        }
                        cx.notify();
                    }
                }
                _ => {}
            },
        );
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
            branch_text: branch_name,
            branch_open: false,
            branch_filtering: false,
            branch_hi: None,
            branch_dismissed_at: None,
            branch_scroll: ScrollHandle::new(),
            workflows: form.workflows,
            workflow: 0,
            vars,
            _branch: [on_focus, on_blur, on_event],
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
        let branch: String = f.branch.read(cx).value().trim().into();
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
        let blank = f.branch.read(cx).value().trim().is_empty();
        let can_submit = !self.busy && !blank && (!f.github || !f.workflows.is_empty());
        let close_this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            close_this
                .update(cx, |this, cx| {
                    this.run = None;
                    cx.notify();
                })
                .ok();
        };
        let cancel =
            button("run.cancel", "Cancel")
                .quiet()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.run = None;
                    cx.notify();
                }));
        let start = button("run.start", "Run")
            .main()
            .busy(self.busy)
            .disabled(!can_submit)
            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)));
        sheet("run.form", "Run pipeline", close)
            .children(self.run_project_field(f, cx))
            .child(self.run_branch_field(f, cx))
            .children(self.run_workflow_field(f, cx))
            .child(self.run_vars_section(f, cx))
            .act(cancel)
            .act(start)
            .into_any_element()
    }

    fn run_project_field(&self, f: &RunForm, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session_repos = Workspace::get(cx).session_repos().to_vec();
        if self.fixed.is_some() || session_repos.len() < 2 {
            return None;
        }
        let picked = session_repos.iter().position(|r| r.path == f.repo);
        let names: Vec<SharedString> = session_repos
            .iter()
            .map(|r| r.name.clone().into())
            .collect();
        let paths: Vec<String> = session_repos.into_iter().map(|r| r.path).collect();
        let this = cx.weak_entity();
        let picker = select("run.project", "Repository", names)
            .picked(picked)
            .on_pick(move |ix, window, cx| {
                if let Some(path) = paths.get(ix).cloned() {
                    this.update(cx, |this, cx| this.open_run_for(Some(path), window, cx))
                        .ok();
                }
            });
        Some(
            column()
                .w_full()
                .gap(space::XS)
                .child(small("Repository").dim())
                .child(picker)
                .into_any_element(),
        )
    }

    fn run_branch_field(&self, f: &RunForm, cx: &mut Context<Self>) -> AnyElement {
        let matches = if f.branch_open {
            self.branch_matches(f, cx)
        } else {
            vec![]
        };
        let n = matches.len();
        let toggle = icon_button("run.branch.toggle", Icon::Down, "Choose branch").on_click(
            cx.listener(|this, e: &ClickEvent, window, cx| {
                if let Some(f) = &mut this.run {
                    let down = match e {
                        ClickEvent::Mouse(m) => Some(m.down.position),
                        _ => None,
                    };
                    if down.is_some() && f.branch_dismissed_at.take() == down {
                        return;
                    }
                    f.branch_open = !f.branch_open;
                    f.branch_filtering = false;
                    f.branch_hi = None;
                    if f.branch_open {
                        f.branch.update(cx, |input, cx| input.focus(window, cx));
                    }
                }
                cx.notify();
            }),
        );
        let input_row = row()
            .relative()
            .w_full()
            .gap(space::XS)
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if let Some(f) = &mut this.run
                    && f.branch_open
                {
                    close_branch_menu(f);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .when(n > 0, |d| {
                d.capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                    this.step_run_branch(true, n, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                    this.step_run_branch(false, n, cx);
                    cx.stop_propagation();
                }))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(field("run.branch", &f.branch, "Branch")),
            )
            .child(toggle)
            .when(n > 0, |d| d.child(self.run_branch_dropdown(f, matches, cx)));
        column()
            .w_full()
            .gap(space::XS)
            .child(
                div()
                    .id("run.branch.label")
                    .test_support()
                    .child(small("Branch").dim()),
            )
            .child(input_row)
            .into_any_element()
    }

    fn run_branch_dropdown(
        &self,
        f: &RunForm,
        matches: Vec<String>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let hi = f.branch_hi;
        let rows = matches.into_iter().enumerate().map(|(i, name)| {
            let chosen = name.clone();
            let lit = hi == Some(i);
            div()
                .id(("run.branch.item", i))
                .test_support()
                .role(Role::MenuItem)
                .aria_label(name.clone())
                .aria_selected(lit)
                .flex()
                .items_center()
                .w_full()
                .h(height::row())
                .px(space::SM)
                .rounded(radius::ROW)
                .cursor_pointer()
                .when(lit, |r| r.bg(c.sel))
                .when(!lit, |r| r.hover(|s| s.bg(c.hov)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_run_branch(chosen.clone(), window, cx);
                }))
                .child(small(name))
        });
        deferred(
            panel(cx)
                .id("run.branch.list")
                .test_support()
                .occlude()
                .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    if let Some(f) = &mut this.run
                        && f.branch_open
                    {
                        close_branch_menu(f);
                        f.branch_dismissed_at = Some(e.position);
                        cx.notify();
                    }
                }))
                .absolute()
                .top_full()
                .left_0()
                .w_full()
                .mt(space::XS)
                .p(space::XS)
                .max_h(width::menu())
                .overflow_y_scroll()
                .track_scroll(&f.branch_scroll)
                .children(rows),
        )
        .with_priority(POPUP_PRIORITY)
        .into_any_element()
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
        Some(
            column()
                .w_full()
                .gap(space::XS)
                .child(small("Workflow").dim())
                .child(picker)
                .into_any_element(),
        )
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
