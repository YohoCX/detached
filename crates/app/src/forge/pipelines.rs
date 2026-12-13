use std::collections::HashMap;

use detached_core::types::{
    Job, JobAction, Pipeline, PipelineAction, PipelineStatus, Project, RunPipeline, Stage, Workflow,
};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};

use super::{action_notice, color, glyph, name, note, now, setup_note, took};
use crate::settings;
use crate::ui::key_hints::HintClick;
use crate::ui::{self, Icon, Menu, radius, text, theme};
use crate::util;
use kernel::calls::{ForgeEdit, ForgeRead, ForgeView, PipelineHosts, Scope};
use kernel::doc::{DocRef, Location};
use kernel::forge;
use kernel::nav;
use kernel::repo::Repo;
use kernel::resource::{Interest, Resource};
use kernel::workspace::Workspace;

/// For the session: the branch scope, and a Run Pipeline… request for the panel.
#[derive(Default)]
pub(super) struct Session {
    all: bool,
    pub run: bool,
}

impl Global for Session {}

struct RunForm {
    project: Project,
    github: bool,
    branch: Entity<InputState>,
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

/// A repo's pipelines; with `mr`, that MR's, without the branch scope and Run Pipeline….
pub struct Pipelines {
    read_only: bool,
    /// The MR page's repo; None follows the current one.
    fixed: Option<(Scope, String)>,
    mr: Option<u64>,
    repo: Option<String>,
    scope: Scope,
    all_branches: bool,
    list: Option<Interest<Vec<Pipeline>>>,
    hosts: Option<Interest<PipelineHosts>>,
    /// The last action's error.
    note: Option<String>,
    busy: bool,
    run: Option<RunForm>,
    stages: HashMap<u64, (Project, Interest<Vec<Stage>>)>,
    _list: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl Pipelines {
    pub fn new(
        repo: Option<(Scope, String)>,
        mr: Option<u64>,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            Workspace::observe(cx, |this, cx| this.sync(cx)),
            cx.observe_global_in::<Session>(window, |this, window, cx| {
                this.sync(cx);
                this.take_run(window, cx);
            }),
        ];
        let mut this = Pipelines {
            read_only,
            fixed: repo,
            mr,
            repo: None,
            scope: Workspace::get(cx).scope().clone(),
            all_branches: false,
            list: None,
            hosts: None,
            note: None,
            busy: false,
            run: None,
            stages: HashMap::new(),
            _list: None,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this.take_run(window, cx);
        this
    }

    fn all(&self, cx: &Context<Self>) -> bool {
        self.mr.is_none() && cx.try_global::<Session>().is_some_and(|s| s.all)
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let (scope, repo) = match &self.fixed {
            Some((scope, repo)) => (scope.clone(), Some(repo.clone())),
            None => (w.scope().clone(), w.current().map(String::from)),
        };
        let changed = scope.id() != self.scope.id() || repo != self.repo;
        let all = self.all(cx);
        if !changed && all == self.all_branches {
            return;
        }
        (self.repo, self.scope, self.all_branches) = (repo, scope, all);
        self.stages.clear();
        if changed {
            (self.run, self.note) = (None, None);
            self.busy = false;
            self.hosts = self.repo.as_deref().map(|repo| {
                Interest::shared_view(forge::pipeline_hosts(cx, self.scope.clone(), repo), cx)
            });
        }
        self.watch(cx);
        cx.notify();
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.as_deref() else {
            (self.list, self._list) = (None, None);
            return;
        };
        let list = forge::pipelines(cx, self.scope.clone(), repo, self.mr, self.all_branches);
        self._list = Some(cx.observe(&list, |this, list, cx| this.landed(list, cx)));
        self.list = Some(Interest::shared_view(list, cx));
    }

    fn landed(&mut self, list: Entity<Resource<Vec<Pipeline>>>, cx: &mut Context<Self>) {
        let list = list.read(cx);
        if list.loading() || list.error.is_some() {
            return;
        }
        let Some(list) = list.value.as_ref() else {
            return;
        };
        self.stages
            .retain(|id, (project, _)| list.iter().any(|p| p.id == *id && &p.project == project));
        for (_, jobs) in self.stages.values() {
            jobs.refresh(cx);
        }
    }

    fn refresh(&self, cx: &mut App) {
        if let Some(list) = &self.list {
            list.refresh(cx);
        }
    }

    fn toggle(&mut self, p: &Pipeline, cx: &mut Context<Self>) {
        if self.stages.remove(&p.id).is_none()
            && let Some(repo) = self.repo.as_deref()
        {
            let jobs = forge::jobs(cx, self.scope.clone(), repo, &p.project, p.id);
            self.stages
                .insert(p.id, (p.project.clone(), Interest::view(jobs, cx)));
        }
        cx.notify();
    }

    fn act(&mut self, edit: ForgeEdit, cx: &mut Context<Self>) {
        if self.read_only || self.busy {
            return;
        }
        let Some(repo) = self.repo.clone() else {
            return;
        };
        (self.busy, self.note) = (true, None);
        cx.notify();
        let scope = self.scope.id().clone();
        let start = matches!(edit, ForgeEdit::Run(_));
        let (success, failure) = match &edit {
            ForgeEdit::Run(_) => ("Pipeline started", "Could not start pipeline"),
            ForgeEdit::Pipeline { .. } => ("Pipeline updated", "Could not update pipeline"),
            ForgeEdit::Job { .. } => ("Job updated", "Could not update job"),
            ForgeEdit::Review { .. } => unreachable!(),
        };
        let done = self.scope.edit_forge(cx, repo.clone(), edit);
        cx.spawn(async move |this, cx| {
            let r = done.await;
            cx.update(|cx| action_notice(&r, success, failure, cx));
            this.update(cx, |this, cx| {
                if this.scope.id() != &scope || this.repo.as_ref() != Some(&repo) {
                    return;
                }
                this.busy = false;
                match r {
                    Ok(()) if start => this.run = None,
                    Ok(()) => {}
                    Err(e) => this.note = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn take_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.read_only && self.mr.is_none() && cx.try_global::<Session>().is_some_and(|s| s.run)
        {
            cx.global_mut::<Session>().run = false;
            self.open_run(window, cx);
        }
    }

    fn open_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.busy {
            return;
        }
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let listed = self
            .list
            .as_ref()
            .and_then(|l| Some(l.read(cx).value.as_ref()?.first()?.project.clone()));
        let st = Repo::get_in(cx, self.scope.id(), &repo).and_then(Repo::status);
        let branch = st.and_then(|s| s.branch.clone()).unwrap_or_default();
        let scope = self.scope.id().clone();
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
        cx.spawn_in(window, async move |this, cx| {
            let form = form.await;
            cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    if this.scope.id() != &scope || this.repo.as_ref() != Some(&repo) {
                        return;
                    }
                    match form {
                        Ok(None) => {}
                        Ok(Some(form)) => {
                            let branch =
                                cx.new(|cx| InputState::new(window, cx).default_value(branch));
                            this.run = Some(RunForm {
                                _branch: cx
                                    .subscribe(&branch, |_, _, _: &InputEvent, cx| cx.notify()),
                                project: form.project,
                                github: form.github,
                                branch,
                                workflows: form.workflows,
                                workflow: 0,
                                vars: vec![],
                            });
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
        let value = |s: &Entity<InputState>| s.read(cx).value().to_string();
        let variables = f
            .vars
            .iter()
            .map(|var| (value(&var.key), value(&var.value)));
        let input = RunPipeline {
            project: f.project.clone(),
            branch: value(&f.branch).trim().into(),
            workflow: f
                .workflows
                .get(f.workflow)
                .filter(|_| f.github)
                .map(|w| w.id.clone()),
            variables: variables.filter(|(k, _)| !k.trim().is_empty()).collect(),
        };
        self.act(ForgeEdit::Run(input), cx);
    }

    fn pipeline_action(
        &mut self,
        project: Project,
        id: u64,
        a: PipelineAction,
        cx: &mut Context<Self>,
    ) {
        self.act(
            ForgeEdit::Pipeline {
                project,
                id,
                action: a,
            },
            cx,
        );
    }

    fn job_action(&mut self, project: Project, id: u64, a: JobAction, cx: &mut Context<Self>) {
        self.act(
            ForgeEdit::Job {
                project,
                id,
                action: a,
            },
            cx,
        );
    }

    /// A small pill; while busy it shows disabled and does nothing.
    fn act_button<F: Fn(&mut Self, &mut Context<Self>) + 'static>(
        &self,
        id: &'static str,
        label: &'static str,
        run: F,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<F> {
        let t = theme(cx);
        ui::pressable(id)
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .h(ui::theme::scale(px(22.)))
            .px(ui::space::MD)
            .border_1()
            .border_color(t.line)
            .rounded(radius::PILL)
            .bg(t.input)
            .text_size(text::label())
            .font_weight(FontWeight::SEMIBOLD)
            .when(self.busy, |b| b.opacity(0.5))
            .when(!self.busy, |b| {
                b.on_hint_click(cx.listener(move |this, _, _, cx| run(this, cx)))
            })
            .child(label)
    }

    fn bar(&self, note: Option<String>, off: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let scope = [(false, "Current branch"), (true, "All branches")];
        let note = note.unwrap_or_default();
        let tip = note.clone();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .border_b_1()
            .border_color(t.line)
            .text_size(text::small())
            .when(self.mr.is_none(), |d| {
                d.child(ui::segmented(
                    "pipelines.scope",
                    &scope,
                    self.all(cx),
                    |all, _, cx| cx.default_global::<Session>().all = all,
                    cx,
                ))
            })
            .child(
                div()
                    .id("pipelines.note")
                    .test_support()
                    .aria_label(note.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.error)
                    .when(!note.is_empty(), |d| {
                        d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .child(note),
            )
            .when(self.mr.is_none() && !self.read_only, |d| {
                let off = off || self.busy;
                let run = ui::button("pipelines.run", "Run Pipeline…", cx)
                    .when(off, |b| b.opacity(0.5))
                    .when(!off, |b| {
                        b.on_hint_click(
                            cx.listener(|this, _, window, cx| this.open_run(window, cx)),
                        )
                    });
                d.child(ui::disabled(run, off).test_support())
            })
            .child(
                ui::icon_button("pipelines.refresh", Icon::Refresh, cx)
                    .test_support()
                    .tooltip(|window, cx| Tooltip::new("Refresh").build(window, cx))
                    .on_hint_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
    }

    fn form(&self, f: &RunForm, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let blank = f.branch.read(cx).value().trim().is_empty();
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
                    .tooltip(|window, cx| Tooltip::new("Remove").build(window, cx))
                    .on_hint_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = &mut this.run {
                            f.vars.remove(i);
                        }
                        cx.notify();
                    })),
                )
        });
        div()
            .id("run.form")
            .test_support()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .border_b_1()
            .border_color(t.line)
            .text_size(text::small())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .min_w_0()
                    .gap(ui::space::SM)
                    .child(field(
                        "Branch",
                        Input::new(&f.branch)
                            .id("run.branch")
                            .small()
                            .w(theme::forge::run_branch())
                            .into_any_element(),
                    ))
                    .when(f.github, |d| {
                        let tip = workflow.clone();
                        let pick =
                            ui::pressable_shrink("run.workflow")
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
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                .on_hint_click(cx.listener(|this, e, window, cx| {
                                    this.pick_workflow(e, window, cx)
                                }))
                                .child(div().min_w_0().truncate().child(workflow))
                                .child(Icon::Down.size(theme::control::SMALL_ICON));
                        d.child(field("Workflow", pick.into_any_element()))
                    })
                    .children(vars)
                    .child(
                        ui::icon_button("run.add", Icon::Plus.size(theme::control::SMALL_ICON), cx)
                            .test_support()
                            .child(if f.github { "Input" } else { "Variable" })
                            .on_hint_click(
                                cx.listener(|this, _, window, cx| this.add_var(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .gap(ui::space::SM)
                    .child(
                        ui::primary_button("run.start", "Run", cx)
                            .test_support()
                            .when(!can_submit || has_invalid_key, |b| b.opacity(0.5))
                            .when(can_submit, |b| {
                                b.tab_index(0)
                                    .on_hint_click(cx.listener(|this, _, window, cx| {
                                        this.start(window, cx);
                                    }))
                            }),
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
    }

    fn row(&self, p: &Pipeline, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let sha = p.sha.get(..8).unwrap_or(&p.sha).to_string();
        let end = p.finished.unwrap_or_else(now);
        let took = p
            .started
            .map(|s| format!(" · {}", took(Some((end - s).max(0) as u64))));
        let meta = format!(
            "{} · {}{}",
            p.source,
            util::when(p.created),
            took.unwrap_or_default()
        );
        let failed = p.status == PipelineStatus::Failed;
        let github = self
            .hosts
            .as_ref()
            .and_then(|hosts| hosts.read(cx).value.as_ref())
            .is_some_and(|hosts| hosts.github.contains(&p.project.host));
        let retry_failed = github && p.retryable && failed;
        let button = |id, label, a: PipelineAction| {
            let (project, n) = (p.project.clone(), p.id);
            let run = move |this: &mut Self, cx: &mut Context<Self>| {
                this.pipeline_action(project.clone(), n, a.clone(), cx)
            };
            self.act_button(id, label, run, cx)
        };
        let p1 = p.clone();
        div()
            .id(("pipeline", p.id))
            .test_support()
            .role(Role::ListItem)
            .aria_label(format!(
                "{}#{} {} {sha} {meta}",
                glyph(&p.status),
                p.id,
                p.ref_
            ))
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .gap(ui::space::XXS)
            .h(ui::theme::control::height())
            .px(ui::space::MD)
            .hover(|s| s.bg(t.hover))
            .child(
                div()
                    .id("toggle")
                    .test_support()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .h_full()
                    .items_center()
                    .gap(ui::space::MD)
                    .px(ui::space::XS)
                    .on_hint_click(cx.listener(move |this, _, _, cx| this.toggle(&p1, cx)))
                    .child(match self.stages.contains_key(&p.id) {
                        true => Icon::Down.size(theme::control::SMALL_ICON),
                        false => Icon::Chevron.size(theme::control::SMALL_ICON),
                    })
                    .child(status(&p.status, cx))
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("#{}", p.id)),
                    )
                    .child(div().min_w_0().truncate().child(p.ref_.clone()))
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .font_family(theme::mono(cx))
                            .text_color(t.muted)
                            .child(sha),
                    )
                    .child(div().min_w_0().truncate().text_color(t.muted).child(meta)),
            )
            .when(!self.read_only && retry_failed, |d| {
                d.child(button(
                    "retry-failed",
                    "Retry Failed",
                    PipelineAction::RetryFailed,
                ))
            })
            .when(!self.read_only && p.retryable, |d| {
                d.child(button("retry", "Retry", PipelineAction::Retry))
            })
            .when(!self.read_only && p.cancellable, |d| {
                d.child(button("cancel", "Cancel", PipelineAction::Cancel))
            })
    }

    fn job(&self, p: &Pipeline, j: &Job, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let duration = took(j.duration);
        let repo = self.repo.clone().unwrap_or_default();
        let doc = DocRef::Job {
            repo: repo.clone(),
            project: p.project.clone(),
            pipeline: Some(p.id),
            id: j.id,
            name: j.name.clone(),
        };
        let loc = Location {
            repo,
            rev: None,
            path: String::new(),
            line: None,
            doc: Some(doc),
        };
        let scope = self.scope.id().clone();
        let button = |id, label, a: JobAction| {
            let (project, n) = (p.project.clone(), j.id);
            let run = move |this: &mut Self, cx: &mut Context<Self>| {
                this.job_action(project.clone(), n, a.clone(), cx)
            };
            self.act_button(id, label, run, cx)
        };
        div()
            .id(("job", j.id))
            .test_support()
            .role(Role::ListItem)
            .aria_label(format!("{}{} {duration}", glyph(&j.status), j.name))
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .gap(ui::space::XXS)
            .h(ui::theme::control::height())
            .pl(ui::space::XXL * 2.)
            .pr(ui::space::MD)
            .hover(|s| s.bg(t.hover))
            .child(
                div()
                    .id("open")
                    .test_support()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .h_full()
                    .items_center()
                    .gap(ui::space::MD)
                    .px(ui::space::XS)
                    .on_hint_click(move |_, w, cx| {
                        if Workspace::get(cx).scope().id() == &scope {
                            nav::visit(cx, &loc);
                            crate::dock::open_companion(loc.clone().into(), true, w, cx);
                        }
                    })
                    .child(status(&j.status, cx))
                    .child(div().min_w_0().truncate().child(j.name.clone()))
                    .when(j.allow_failure, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(ui::space::SM)
                                .border_1()
                                .border_color(t.line)
                                .rounded(radius::KBD)
                                .text_size(text::label())
                                .text_color(t.warning)
                                .whitespace_nowrap()
                                .child("allowed to fail"),
                        )
                    })
                    .child(ui::metric(duration, theme::forge::dur_min(), cx).text_color(t.muted)),
            )
            .when(!self.read_only && j.playable, |d| {
                d.child(button("play", "Play", JobAction::Play))
            })
            .when(!self.read_only && j.retryable, |d| {
                d.child(button("retry", "Retry", JobAction::Retry))
            })
            .when(!self.read_only && j.cancellable, |d| {
                d.child(button("cancel", "Cancel", JobAction::Cancel))
            })
    }

    fn expanded(
        &self,
        p: &Pipeline,
        jobs: &Resource<Vec<Stage>>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let sub = || {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .gap(ui::space::MD)
                .h(theme::forge::sub_row())
                .pl(ui::space::PAGE)
                .pr(ui::space::MD)
                .text_size(text::small())
        };
        let error = jobs
            .error
            .as_ref()
            .filter(|_| self.scope.is_connected() || jobs.value.is_none());
        let rows: Vec<AnyElement> = match (&jobs.value, error) {
            (_, Some(e)) => {
                let tip = e.clone();
                vec![
                    sub()
                        .text_color(t.error)
                        .child(
                            div()
                                .id(("jobs.error", p.id))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                .child(e.clone()),
                        )
                        .into_any_element(),
                ]
            }
            (None, None) => vec![
                sub()
                    .text_color(t.muted)
                    .child("Loading…")
                    .into_any_element(),
            ],
            (Some(stages), None) if stages.is_empty() => vec![
                sub()
                    .id(("jobs.empty", p.id))
                    .test_support()
                    .aria_label("No jobs yet")
                    .text_color(t.muted)
                    .child("No jobs yet")
                    .into_any_element(),
            ],
            (Some(stages), None) => stages
                .iter()
                .enumerate()
                .flat_map(|(i, g)| {
                    let tip = g.name.clone();
                    let stage = sub()
                        .id(("stage", i))
                        .test_support()
                        .aria_label(format!("{}{}", glyph(&g.status), g.name))
                        .text_color(t.muted)
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .child(
                            div()
                                .flex_none()
                                .text_color(color(&g.status, cx))
                                .child(glyph(&g.status)),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(g.name.clone()))
                        .when(g.jobs.is_empty(), |d| {
                            d.child(div().flex_none().whitespace_nowrap().child("0 jobs"))
                        });
                    let jobs = g.jobs.iter().map(|j| self.job(p, j, cx).into_any_element());
                    std::iter::once(stage.into_any_element()).chain(jobs)
                })
                .collect(),
        };
        div().id(("jobs", p.id)).children(rows)
    }
}

impl Render for Pipelines {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loaded = self.list.as_ref().map(|l| l.read(cx));
        let (list, error) = (
            loaded.and_then(|l| l.value.clone()),
            loaded.and_then(|l| l.error.clone()),
        );
        let t = theme(cx);
        if self.repo.is_none() {
            return note("pipelines.note", "No repository", t.muted);
        }
        let setup = self
            .hosts
            .as_ref()
            .filter(|_| list.is_none())
            .and_then(|hosts| hosts.read(cx).value.as_ref()?.setup.clone());
        let can_setup = !self.read_only && self.scope.id().is_local();
        let body = match (&list, error.clone(), setup.clone()) {
            (None, _, Some(s)) if !can_setup => note("pipelines.setup", &s, t.muted),
            (None, _, Some(s)) => setup_note("pipelines.setup", "pipelines.settings", s, cx),
            (None, Some(e), None) => {
                let settings = can_setup && e.ends_with("in Settings");
                div()
                    .id("pipelines.error")
                    .test_support()
                    .aria_label(e.clone())
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(ui::space::MD)
                    .px(ui::space::XL)
                    .py(ui::space::LG)
                    .text_color(t.error)
                    .child(e)
                    .when(settings, |d| {
                        d.child(
                            ui::button("pipelines.settings", "Open Settings", cx)
                                .test_support()
                                .text_color(t.fg)
                                .on_hint_click(|_, _, cx| settings::open(cx, "repository")),
                        )
                    })
                    .into_any_element()
            }
            (None, None, None) => note("pipelines.note", "Loading…", t.muted),
            (Some(l), ..) if l.is_empty() => note("pipelines.note", "No pipelines", t.muted),
            (Some(l), ..) => div()
                .children(l.iter().flat_map(|p| {
                    let row = self.row(p, cx).into_any_element();
                    let jobs = self
                        .stages
                        .get(&p.id)
                        .map(|(_, j)| self.expanded(p, j.read(cx), cx).into_any_element());
                    std::iter::once(row).chain(jobs)
                }))
                .into_any_element(),
        };
        let note = self.note.clone().or_else(|| list.and(error));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.bar(note, setup.is_some(), cx))
            .children(self.run.as_ref().map(|f| self.form(f, cx)))
            .child(
                div()
                    .id("pipelines.body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py(ui::space::XS)
                    .child(body),
            )
            .into_any_element()
    }
}

/// A status glyph in its color, the status as its tooltip.
pub(super) fn status(s: &PipelineStatus, cx: &App) -> impl IntoElement + use<> {
    let tip = name(s);
    div()
        .id("status")
        .flex_none()
        .text_color(color(s, cx))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(glyph(s))
}
