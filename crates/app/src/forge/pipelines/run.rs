use detached_core::error::Result;
use detached_core::types::{Project, RunPipeline, Workflow};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, InteractiveElement, IntoElement,
    MouseDownEvent, ParentElement, Pixels, Point, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, deferred, div,
    prelude::FluentBuilder, relative,
};

use super::Pipelines;
use kernel::calls::{ForgeEdit, ForgeRead, ForgeView, PipelineRunOptions};
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, DrawnMenu, Icon, Menu, radius, text, theme};

pub(super) struct RunForm {
    pub(super) repo: String,
    project: Project,
    github: bool,
    branch: Entity<InputState>,
    branch_text: String,
    branch_open: bool,
    branch_filtering: bool,
    branch_hi: Option<usize>,
    branch_dismissed_at: Option<Point<Pixels>>,
    branch_scroll: ScrollHandle,
    workflows: Vec<Workflow>,
    workflow: usize,
    vars: Vec<RunVariable>,
    _branch: Subscription,
}

struct RunVariable {
    key: Entity<InputState>,
    value: Entity<InputState>,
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
        f.branch_open = false;
        f.branch_filtering = false;
        f.branch_hi = None;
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

    fn mount_run_form(
        &mut self,
        repo: String,
        form: PipelineRunOptions,
        branch_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let branch = cx.new(|cx| InputState::new(window, cx).default_value(branch_name.clone()));
        let _branch = cx.subscribe_in(
            &branch,
            window,
            |this, input, e: &InputEvent, window, cx| match e {
                InputEvent::Focus => {
                    if let Some(f) = &mut this.run {
                        f.branch_open = true;
                        f.branch_filtering = false;
                        f.branch_hi = None;
                    }
                    cx.notify();
                }
                InputEvent::Change => {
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
                InputEvent::Blur => {
                    if let Some(f) = &mut this.run {
                        f.branch_open = false;
                        f.branch_filtering = false;
                        f.branch_hi = None;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let chosen = this.run.as_ref().and_then(|f| {
                        let i = f.branch_open.then_some(f.branch_hi).flatten()?;
                        this.branch_matches(f, cx).into_iter().nth(i)
                    });
                    if let Some(chosen) = chosen {
                        this.pick_run_branch(chosen, window, cx);
                    } else {
                        if let Some(f) = &mut this.run {
                            f.branch_open = false;
                            f.branch_filtering = false;
                            f.branch_hi = None;
                        }
                        cx.notify();
                    }
                }
            },
        );
        let saved_keys: Vec<String> =
            ui_state::get(&var_keys_key(&form.project), cx).unwrap_or_default();
        let vars = saved_keys
            .into_iter()
            .filter(|k| !k.trim().is_empty())
            .map(|k| {
                let key = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("Key")
                        .default_value(k)
                });
                let value = cx.new(|cx| InputState::new(window, cx).placeholder("Value"));
                let changes = [&key, &value]
                    .map(|input| cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()));
                RunVariable {
                    key,
                    value,
                    _changes: changes,
                }
            })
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
            _branch,
        });
    }

    pub(super) fn quick_run(
        &mut self,
        repo: String,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || self.busy || self.mr.is_some() {
            return;
        }
        let listed = self
            .lists
            .get(&repo)
            .and_then(|(l, _)| Some(l.read(cx).value.as_ref()?.first()?.project.clone()));
        let scope = self.scope.id().clone();
        self.run_seq += 1;
        let seq = self.run_seq;
        let form =
            self.scope.forge_read(
                cx,
                repo.clone(),
                ForgeRead::RunOptions(listed),
                |view| match view {
                    ForgeView::RunOptions(form) => Some(form),
                    _ => None,
                },
            );
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let form = form.await;
            cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    if this.scope.id() != &scope || this.run_seq != seq {
                        return;
                    }
                    match form {
                        Ok(None) => this.note = Some(this.setup_note_text(&repo, cx)),
                        Ok(Some(form)) if !form.github || form.workflows.len() == 1 => {
                            let workflow = form
                                .workflows
                                .first()
                                .filter(|_| form.github)
                                .map(|w| w.id.clone());
                            let input = RunPipeline {
                                project: form.project,
                                branch,
                                workflow,
                                variables: vec![],
                            };
                            this.act(repo, ForgeEdit::Run(input), None, cx);
                        }
                        Ok(Some(form)) => {
                            this.note = None;
                            this.ensure_branches(&repo, true, cx);
                            this.mount_run_form(repo, form, branch, window, cx);
                        }
                        Err(e) => this.note = Some(e.to_string()),
                    }
                    cx.notify();
                })
            })
            .ok();
        })
        .detach();
    }

    fn add_var(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = cx.new(|cx| InputState::new(window, cx).placeholder("Key"));
        let value = cx.new(|cx| InputState::new(window, cx).placeholder("Value"));
        if let Some(f) = &mut self.run {
            let changes = [&key, &value]
                .map(|input| cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()));
            f.vars.push(RunVariable {
                key,
                value,
                _changes: changes,
            });
        }
        cx.notify();
    }

    fn pick_workflow(&mut self, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.run else { return };
        let this = cx.weak_entity();
        let items = f.workflows.iter().enumerate();
        let menu = items.fold(Menu::default(), |menu, (i, w)| {
            let this = this.clone();
            menu.item(w.name.clone(), move |_, cx| {
                this.update(cx, |this, cx| {
                    if let Some(f) = &mut this.run {
                        f.workflow = i;
                    }
                    cx.notify();
                })
                .ok();
            })
        });
        menu.show(e.position(), window, cx);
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

    pub(super) fn form(
        &self,
        f: &RunForm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let branch_text = f.branch.read(cx).value().to_string();
        let blank = branch_text.trim().is_empty();
        let can_submit = !self.busy && !blank && (!f.github || !f.workflows.is_empty());
        let has_invalid_key = f.vars.iter().any(|var| var.missing_key(cx));
        let field = |label: &'static str, e: AnyElement| {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .max_w_full()
                .gap(ui::space::XS)
                .child(div().flex_none().child(label))
                .child(e)
        };
        let (session_repos, current_name) = {
            let w = Workspace::get(cx);
            (
                w.session_repos().to_vec(),
                SharedString::from(w.name_of(&f.repo).to_owned()),
            )
        };
        let project_picker = (self.fixed.is_none() && session_repos.len() >= 2).then(|| {
            let this = cx.weak_entity();
            let mut menu = DrawnMenu::default();
            for repo in &session_repos {
                let checked = repo.path == f.repo;
                let path = repo.path.clone();
                let this = this.clone();
                menu = menu
                    .item(repo.name.clone(), move |window, cx| {
                        this.update(cx, |this, cx| {
                            this.open_run_for(Some(path.clone()), window, cx);
                        })
                        .ok();
                    })
                    .checked(checked);
            }
            let tip = current_name.clone();
            let trigger = ui::pressable_shrink("run.project")
                .test_support()
                .role(Role::ComboBox)
                .aria_value(current_name.clone())
                .max_w(theme::forge::run_project_max())
                .gap(ui::space::XS)
                .h(theme::forge::sub_row())
                .px(ui::space::MD)
                .border_1()
                .border_color(t.line)
                .rounded(radius::ITEM)
                .bg(t.input)
                .tooltip(ui::tooltip::for_text(tip))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(current_name.clone().test_text(current_name)),
                )
                .child(Icon::Down.size(theme::control::SMALL_ICON));
            field(
                "Project",
                menu.button("run.project.menu", trigger, window, cx)
                    .into_any_element(),
            )
        });

        let matching_branches: Vec<String> = if f.branch_open {
            self.branch_matches(f, cx)
        } else {
            vec![]
        };
        let n_branches = matching_branches.len();
        let hi = f.branch_hi;
        let branch_field = div()
            .relative()
            .flex()
            .items_center()
            .gap(ui::space::XXS)
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if let Some(f) = &mut this.run
                    && f.branch_open
                {
                    f.branch_open = false;
                    f.branch_filtering = false;
                    f.branch_hi = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .when(n_branches > 0, |d| {
                d.capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                    this.step_run_branch(true, n_branches, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                    this.step_run_branch(false, n_branches, cx);
                    cx.stop_propagation();
                }))
            })
            .child(
                Input::new(&f.branch)
                    .id("run.branch")
                    .small()
                    .w(theme::forge::run_branch()),
            )
            .child(
                ui::icon_button(
                    "run.branch.toggle",
                    Icon::Down.size(theme::control::SMALL_ICON),
                    cx,
                )
                .test_support()
                .tooltip(ui::tooltip::for_text("Choose branch"))
                .on_hint_click(cx.listener(|this, e: &ClickEvent, window, cx| {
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
                })),
            )
            .when(n_branches > 0, |d| {
                let rows = matching_branches.into_iter().enumerate().map(|(i, name)| {
                    let chosen = name.clone();
                    ui::pressable(("run.branch.item", i))
                        .test_support()
                        .aria_label(name.clone())
                        .h(theme::forge::sub_row())
                        .px(ui::space::MD)
                        .rounded(radius::ITEM)
                        .map(|r| match hi == Some(i) {
                            true => r.bg(t.selected),
                            false => r.hover(|s| s.bg(t.hover)),
                        })
                        .child(div().min_w_0().truncate().child(name))
                        .on_hint_click(cx.listener(move |this, _, window, cx| {
                            this.pick_run_branch(chosen.clone(), window, cx);
                        }))
                });
                d.child(deferred(
                    ui::glass(div(), cx)
                        .bg(t.code)
                        .id("run.branch.list")
                        .test_support()
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            if let Some(f) = &mut this.run
                                && f.branch_open
                            {
                                f.branch_open = false;
                                f.branch_filtering = false;
                                f.branch_hi = None;
                                f.branch_dismissed_at = Some(e.position);
                                cx.notify();
                            }
                        }))
                        .absolute()
                        .top_full()
                        .left_0()
                        .w(theme::forge::run_branch())
                        .mt(ui::space::XS)
                        .p(ui::space::XS)
                        .max_h(theme::forge::branch_menu_max())
                        .overflow_y_scroll()
                        .track_scroll(&f.branch_scroll)
                        .text_size(text::small())
                        .children(rows),
                ))
            });

        let workflow: SharedString = f
            .workflows
            .get(f.workflow)
            .map_or("".into(), |w| w.name.clone().into());
        let vars = f.vars.iter().enumerate().map(|(i, var)| {
            let missing = var.missing_key(cx);
            div()
                .flex()
                .items_start()
                .gap(ui::space::XS)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(ui::space::XS)
                        .child(
                            Input::new(&var.key)
                                .id(("run.key", i))
                                .small()
                                .w(theme::forge::run_var()),
                        )
                        .when(missing, |d| {
                            d.child(
                                div()
                                    .id(("run.key.error", i))
                                    .test_support()
                                    .aria_label("Enter a key for this value")
                                    .text_color(t.error)
                                    .child("Key required"),
                            )
                        }),
                )
                .child(
                    Input::new(&var.value)
                        .id(("run.value", i))
                        .small()
                        .w(theme::forge::run_var()),
                )
                .child(
                    ui::icon_button(
                        ("run.remove", i),
                        Icon::Close.size(theme::control::SMALL_ICON),
                        cx,
                    )
                    .test_support()
                    .tooltip(ui::tooltip::for_text("Remove"))
                    .on_hint_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = &mut this.run {
                            f.vars.remove(i);
                        }
                        cx.notify();
                    })),
                )
        });
        let fields = div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .children(project_picker)
            .child(field("Branch", branch_field.into_any_element()))
            .when(f.github, |d| {
                let tip = workflow.clone();
                let pick = ui::pressable_shrink("run.workflow")
                    .test_support()
                    .role(Role::ComboBox)
                    .aria_value(workflow.clone())
                    .max_w(theme::forge::workflow_max())
                    .gap(ui::space::XS)
                    .h(theme::forge::sub_row())
                    .px(ui::space::MD)
                    .border_1()
                    .border_color(t.line)
                    .rounded(radius::ITEM)
                    .bg(t.input)
                    .tooltip(ui::tooltip::for_text(tip))
                    .on_hint_click(
                        cx.listener(|this, e, window, cx| this.pick_workflow(e, window, cx)),
                    )
                    .child(div().min_w_0().truncate().child(workflow))
                    .child(Icon::Down.size(theme::control::SMALL_ICON));
                d.child(field("Workflow", pick.into_any_element()))
            })
            .children(vars);
        let footer = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .child(
                ui::icon_button("run.add", Icon::Plus.size(theme::control::SMALL_ICON), cx)
                    .test_support()
                    .child(if f.github { "Input" } else { "Variable" })
                    .on_hint_click(cx.listener(|this, _, window, cx| this.add_var(window, cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(ui::space::SM)
                    .child(
                        ui::disabled(
                            ui::primary_button("run.start", "Run", cx)
                                .when(!can_submit || has_invalid_key, |b| b.opacity(0.5))
                                .when(can_submit, |b| {
                                    b.tab_index(0).on_hint_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.start(window, cx);
                                        },
                                    ))
                                }),
                            !can_submit,
                        )
                        .test_support(),
                    )
                    .child(
                        ui::button("run.cancel", "Cancel", cx)
                            .test_support()
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.run = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element();
        div()
            .id("run.form")
            .test_support()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .min_h_0()
            .max_h(relative(0.6))
            .overflow_hidden()
            .border_b_1()
            .border_color(t.line)
            .text_size(text::small())
            .child(ui::pinned(fields, footer, cx))
    }
}
