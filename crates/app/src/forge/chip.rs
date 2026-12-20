use std::collections::HashMap;

use detached_core::jira as core_jira;
use detached_core::tracker::{TrackerSource, Transition};
use detached_core::types::{CreateMr, MergeRequest, NewMr};
use gpui_kit::base::{Disableable, TestSupportExt};
use gpui_kit::component::IndexPath;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, Global, InteractiveElement,
    IntoElement, ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription,
    WeakEntity, Window, WindowId, div, prelude::FluentBuilder, px,
};

use super::action_notice;
use super::mr::show_mr;
use crate::actions::{self, Group, Registration};
use crate::dock;
use kernel::activity::{Activity, Notice, ToastAction, ToastSignal};
use kernel::calls::{ForgeRead, ForgeView, JiraEdit, Scope};
use kernel::forge;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::key_hints::{HintChange, HintClick};
use ui::page::{Opt, Pick, select};
use ui::{self, Icon, text, theme};

const CREATE_MR_ID: &str = "mr.create";

#[derive(Default)]
struct ActiveChips(HashMap<WindowId, WeakEntity<MrChip>>);

impl Global for ActiveChips {}

/// Opens the Create MR form for `repo` without changing `Workspace::current()`.
pub fn create_mr_for(repo: String, window: &mut Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    let chip = cx
        .try_global::<ActiveChips>()
        .and_then(|c| c.0.get(&id).cloned())
        .and_then(|w| w.upgrade());
    if let Some(chip) = chip {
        chip.update(cx, |this, cx| {
            this.sync(cx);
            this.open_form_for(Some(repo), window, cx);
        });
    }
}

fn branch_key(repo: &str, cx: &App) -> Option<String> {
    let st = Repo::get(cx, repo)?.status()?;
    let (branch, upstream) = (st.branch.as_ref()?, st.upstream.as_ref()?);
    Some(format!("{branch}\0{upstream}"))
}

struct JiraMove {
    key: String,
    project: String,
    source: Option<TrackerSource>,
    enabled: bool,
    transitions: Vec<Transition>,
    pick: Pick<String>,
    _pick: Subscription,
}

struct Form {
    repo: String,
    new: NewMr,
    title: Entity<InputState>,
    target: Entity<InputState>,
    description: Entity<TextareaState>,
    draft: bool,
    jira: crate::jira::JiraKeyCache,
    jira_move: Option<JiraMove>,
    pending: Option<CreateMr>,
    hidden: bool,
    error: Option<String>,
    _changes: [Subscription; 2],
}

/// The Create Merge Request form and its action.
pub struct MrChip {
    scope: Scope,
    repo: Option<String>,
    /// None without a branch with an upstream.
    key: Option<String>,
    mr: Option<Interest<Option<MergeRequest>>>,
    form: Option<Form>,
    form_seq: u64,
    _create: Registration,
    _subscriptions: Vec<Subscription>,
}

impl MrChip {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        cx.default_global::<ActiveChips>()
            .0
            .insert(window.window_handle().window_id(), this.clone());
        let create = actions::register(
            cx,
            "mr.create",
            "Create Merge Request…",
            Group::Vcs,
            move |window, cx| {
                if dock::repo_ambiguous(cx) {
                    crate::search::choose_checkout(
                        "Create Merge Request",
                        create_mr_for,
                        window,
                        cx,
                    );
                    return;
                }
                let target = dock::active_repo(cx);
                this.update(cx, |this, cx| {
                    this.sync(cx);
                    this.open_form_for(target, window, cx);
                })
                .ok();
            },
        );
        let subscriptions = vec![Workspace::observe(cx, |this, cx| {
            this.sync(cx);
            cx.notify();
        })];
        let mut this = MrChip {
            scope: Workspace::get(cx).scope().clone(),
            repo: None,
            key: None,
            mr: None,
            form: None,
            form_seq: 0,
            _create: create,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repo = w.session_current().map(String::from);
        let key = repo.as_deref().and_then(|r| branch_key(r, cx));
        let scope_changed = scope.id() != self.scope.id();
        let form_invalid = self
            .form
            .as_ref()
            .is_some_and(|f| scope_changed || !w.session_repos().iter().any(|r| r.path == f.repo));
        if scope_changed || (&repo, &key) != (&self.repo, &self.key) || form_invalid {
            self.scope = scope.clone();
            (self.repo, self.key) = (repo, key);
            if form_invalid {
                self.form = None;
                self.form_seq += 1;
            }
            self.mr = self
                .repo
                .as_ref()
                .zip(self.key.as_ref())
                .map(|(repo, key)| Interest::view(forge::current_mr(cx, scope, repo, key), cx));
            cx.notify();
        }
    }

    fn mr(&self, cx: &App) -> Option<Option<MergeRequest>> {
        let r = self.mr.as_ref()?.read(cx);
        r.value.clone().filter(|_| r.error.is_none())
    }

    fn open_form_for(
        &mut self,
        target: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repo = target.or_else(|| self.repo.clone());
        if let Some(form) = &mut self.form
            && (form.pending.is_some() || repo.as_deref() == Some(form.repo.as_str()))
        {
            form.hidden = false;
            self.open_sheet(window, cx);
            cx.notify();
            return;
        }
        let Some(repo) = repo else {
            let text = "Create Merge Request needs a branch with an upstream";
            return Activity::global(cx).update(cx, |a, cx| a.say(text, false, cx));
        };
        if self.form.is_none()
            && self.repo.as_deref() == Some(repo.as_str())
            && let Some(Some(mr)) = self.mr(cx)
        {
            return show_mr(cx, window, repo, mr.number);
        }
        self.load_form(repo, false, window, cx);
    }

    fn switch_form_repo(&mut self, repo: String, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .form
            .as_ref()
            .is_some_and(|f| f.repo == repo || f.pending.is_some())
        {
            return;
        }
        self.load_form(repo, true, window, cx);
    }

    fn load_form(
        &mut self,
        repo: String,
        switching: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if branch_key(&repo, cx).is_none() {
            let text = "Create Merge Request needs a branch with an upstream";
            if switching && let Some(f) = &mut self.form {
                f.error = Some(text.into());
                cx.notify();
            } else {
                Activity::global(cx).update(cx, |a, cx| a.say(text, false, cx));
            }
            return;
        }
        if let Some(f) = &mut self.form {
            f.error = None;
        }
        let scope = self.scope.id().clone();
        self.form_seq += 1;
        let seq = self.form_seq;
        let new = self
            .scope
            .forge_read(cx, repo.clone(), ForgeRead::NewMr, |view| match view {
                ForgeView::NewMr(new) => Some(new),
                _ => None,
            });
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let new = new.await;
            this.update_in(cx, |this, window, cx| {
                if this.scope.id() != &scope || this.form_seq != seq {
                    return;
                }
                match new {
                    Ok(Ok(new)) => {
                        this.form = Some(Form::new(repo, new, window, cx));
                        this.open_sheet(window, cx);
                        cx.notify();
                    }
                    Ok(Err(hint)) => {
                        if switching && let Some(f) = &mut this.form {
                            f.error = Some(hint);
                            cx.notify();
                        } else {
                            Activity::global(cx).update(cx, |a, cx| a.say(hint, false, cx));
                        }
                    }
                    Err(e) => {
                        if switching && let Some(f) = &mut this.form {
                            f.error = Some(e.to_string());
                            cx.notify();
                        } else {
                            Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx));
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn open_sheet(&self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::shell::overlay_active(window, cx).as_deref() != Some(CREATE_MR_ID) {
            let chip = cx.entity();
            let header_chip = chip.clone();
            let body_chip = chip.clone();
            let footer_chip = chip.clone();
            let primary_chip = chip.clone();
            let close_chip = chip.clone();
            let layer = ui::Layer::new(
                CREATE_MR_ID,
                "New merge request",
                ui::overlay::Kind::sheet(theme::forge::MR_FORM),
                move |w, cx| body_chip.update(cx, |this, cx| this.render_sheet_body(w, cx)),
            )
            .watch(&chip)
            .header(move |w, cx| header_chip.update(cx, |this, cx| this.render_sheet_header(w, cx)))
            .footer(move |w, cx| footer_chip.update(cx, |this, cx| this.render_sheet_footer(w, cx)))
            .primary(move |w, cx| primary_chip.update(cx, |this, cx| this.create(w, cx)))
            .on_close(move |_, cx| close_chip.update(cx, |this, cx| this.on_sheet_closed(cx)));
            crate::shell::open_overlay(layer, window, cx);
        }
        if let Some(f) = &self.form
            && f.pending.is_none()
        {
            f.title.update(cx, |title, cx| title.focus(window, cx));
        }
    }

    fn on_sheet_closed(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        self.form_seq += 1;
        if form.pending.is_some() {
            form.hidden = true;
        } else {
            self.form = None;
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_sheet_closed(cx);
        if crate::shell::overlay_active(window, cx).as_deref() == Some(CREATE_MR_ID) {
            crate::shell::close_overlay(window, cx);
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else {
            return;
        };
        if f.pending.is_some() {
            return;
        }
        let repo = f.repo.clone();
        let value = |s: &Entity<InputState>| s.read(cx).value().trim().to_string();
        let title = value(&f.title);
        let target_branch = value(&f.target);
        if title.is_empty() || target_branch.is_empty() {
            return;
        }
        let input = CreateMr {
            title,
            description: f.description.read(cx).value().to_string(),
            target_branch,
            draft: f.draft,
        };
        let jira_transition = f.jira_move.as_ref().and_then(|jm| {
            if !jm.enabled {
                return None;
            }
            let tid = jm.pick.read(cx).selected_value()?.clone();
            let tr = jm.transitions.iter().find(|t| t.id == tid)?;
            Some((
                jm.project.clone(),
                jm.source.clone(),
                jm.key.clone(),
                crate::jira::transition_target(jm.source.as_ref(), tr),
                tr.name.clone(),
            ))
        });
        let scope = self.scope.id().clone();
        let jira_scope = self.scope.clone();
        let form = f.title.clone();
        let done = self
            .scope
            .create_mr(cx, repo.clone(), input.clone(), f.new.clone());
        (f.pending, f.error) = (Some(input), None);
        cx.notify();
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = done.await;
            cx.update(|_, cx| match &done {
                Ok(mr) => {
                    if let Some((project, source, key, to, tname)) = jira_transition.clone() {
                        jira_scope
                            .edit_jira(
                                cx,
                                JiraEdit::RememberMrTransition {
                                    project,
                                    transition_name: Some(tname.clone()),
                                },
                            )
                            .detach();
                        crate::jira::apply_transition(
                            jira_scope.clone(),
                            source,
                            key,
                            to,
                            tname,
                            cx,
                        );
                    }
                    let number = super::mr::number(mr);
                    Activity::global(cx).update(cx, |a, cx| {
                        a.notify(
                            Notice {
                                title: format!("Merge request {number} created"),
                                body: Some(mr.title.clone()),
                                signal: Some(ToastSignal::Ready),
                                action: Some((
                                    format!("Open {number}"),
                                    ToastAction::Url(mr.web_url.clone()),
                                )),
                                ..Notice::default()
                            },
                            cx,
                        )
                    });
                }
                Err(_) => action_notice(
                    &done,
                    "Merge request created",
                    "Could not create merge request",
                    cx,
                ),
            })
            .ok();
            this.update_in(cx, |this, window, cx| {
                let Some(f) = &mut this.form else {
                    return;
                };
                if this.scope.id() != &scope || f.repo != repo || f.title != form {
                    return;
                }
                match done {
                    Ok(m) => {
                        let visible = !f.hidden;
                        this.form = None;
                        if crate::shell::overlay_active(window, cx).as_deref() == Some(CREATE_MR_ID)
                        {
                            crate::shell::close_overlay(window, cx);
                        }
                        if visible {
                            show_mr(cx, window, repo, m.number);
                        }
                    }
                    Err(e) => {
                        f.pending = None;
                        f.error = Some(e.to_string());
                        f.hidden = false;
                        this.open_sheet(window, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_sheet_header(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let repo_control: Option<AnyElement> = self.form.as_ref().and_then(|f| {
            if f.pending.is_none() {
                let chip = cx.entity();
                let repo_scope = crate::repos::RepoScope::Pinned(f.repo.clone());
                crate::repos::repo_picker(
                    "mr.repo",
                    &repo_scope,
                    false,
                    move |next, window, cx| {
                        if let crate::repos::RepoScope::Pinned(repo) = next {
                            chip.update(cx, |this, cx| this.switch_form_repo(repo, window, cx));
                        }
                    },
                    window,
                    cx,
                )
                .map(IntoElement::into_any_element)
            } else {
                let w = Workspace::get(cx);
                (w.session_repos().len() >= 2)
                    .then(|| ui::repo_chip(w.name_of(&f.repo).to_string(), cx).into_any_element())
            }
        });
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(ui::space::SM)
            .child(
                div()
                    .truncate()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child("New merge request"),
            )
            .children(repo_control)
            .into_any_element()
    }

    fn sync_form_jira(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.scope.clone();
        let Some(f) = &mut self.form else {
            return;
        };
        if f.jira_move.is_some() {
            return;
        }
        let branch = f.new.source_branch.clone();
        let title = f.new.title.clone();
        let Some((key, chip)) = f
            .jira
            .key_for(&scope, [branch.as_str(), title.as_str()], cx)
        else {
            return;
        };
        let Some(detail) = chip.detail else {
            return;
        };
        if detail.transitions.is_empty() {
            return;
        }
        let project = detail.issue.project.clone();
        let remembered = Settings::in_scope(cx, scope.id())
            .and_then(|s| core_jira::remembered_mr_transition(s, &project));
        let opts: Vec<Opt<String>> = detail
            .transitions
            .iter()
            .map(|t| Opt(t.id.clone(), t.name.clone().into()))
            .collect();
        let ix = remembered
            .as_deref()
            .and_then(|name| detail.transitions.iter().position(|t| t.name == name))
            .unwrap_or(0);
        let pick = cx.new(|cx| SelectState::new(opts, Some(IndexPath::new(ix)), window, cx));
        let _pick = cx.subscribe(&pick, |_, _, _: &SelectEvent<Vec<Opt<String>>>, cx| {
            cx.notify();
        });
        f.jira_move = Some(JiraMove {
            key,
            project,
            source: chip.source,
            enabled: false,
            transitions: detail.transitions,
            pick,
            _pick,
        });
    }

    fn render_sheet_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.sync_form_jira(window, cx);
        let Some(f) = &self.form else {
            window.defer(cx, |w, cx| {
                if crate::shell::overlay_active(w, cx).as_deref() == Some(CREATE_MR_ID) {
                    crate::shell::close_overlay(w, cx);
                }
            });
            return div().into_any_element();
        };
        let t = theme(cx);
        let pending = f.pending.as_ref();
        let n = &f.new;
        let from = format!("{}:{}", n.source_project.path, n.source_branch);
        let into = n.target_project.path.clone();
        let (from_tip, into_tip) = (from.clone(), into.clone());
        let field = |label: &'static str, input: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(ui::space::XS)
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.muted)
                .child(label)
                .child(div().text_color(t.fg).child(input))
        };
        div()
            .id("mr.form")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Create Merge Request")
            .flex()
            .flex_col()
            .gap(ui::space::MD)
            .px(ui::space::XL)
            .py(ui::space::LG)
            .child(
                div()
                    .id("mr.from")
                    .test_support()
                    .aria_label(format!("{from} into {into}"))
                    .flex()
                    .items_center()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(ui::space::XS)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(
                        div()
                            .id("mr.from.source")
                            .min_w_0()
                            .truncate()
                            .font_family(theme::mono(cx))
                            .tooltip(move |w, cx| Tooltip::new(from_tip.clone()).build(w, cx))
                            .child(from),
                    )
                    .child(div().flex_none().child("into"))
                    .child(
                        div()
                            .id("mr.from.target")
                            .min_w_0()
                            .truncate()
                            .font_family(theme::mono(cx))
                            .tooltip(move |w, cx| Tooltip::new(into_tip.clone()).build(w, cx))
                            .child(into),
                    ),
            )
            .map(|form| {
                if let Some(sent) = pending {
                    let description = if sent.description.is_empty() {
                        "No description".to_string()
                    } else {
                        sent.description.clone()
                    };
                    form.child(field(
                        "Title",
                        div().child(sent.title.clone()).into_any_element(),
                    ))
                    .child(field(
                        "Target branch",
                        div().child(sent.target_branch.clone()).into_any_element(),
                    ))
                    .child(field(
                        "Description",
                        div()
                            .id("mr.submittedDescription")
                            .max_h(px(140.))
                            .overflow_y_scroll()
                            .child(description)
                            .into_any_element(),
                    ))
                    .child(if sent.draft {
                        "Draft"
                    } else {
                        "Ready for review"
                    })
                } else {
                    form.child(field(
                        "Title",
                        Input::new(&f.title).id("mr.title").into_any_element(),
                    ))
                    .child(field(
                        "Target branch",
                        Input::new(&f.target).id("mr.target").into_any_element(),
                    ))
                    .child(field(
                        "Description",
                        div()
                            .id("mr.description")
                            .test_support()
                            .child(Textarea::new(&f.description))
                            .into_any_element(),
                    ))
                    .child(
                        Checkbox::new("mr.draft")
                            .label("Draft")
                            .checked(f.draft)
                            .disabled(pending.is_some())
                            .on_hint_change(
                                pending.is_none(),
                                cx.listener(|this, draft: &bool, _, cx| {
                                    if let Some(f) = &mut this.form
                                        && f.pending.is_none()
                                    {
                                        f.draft = *draft;
                                    }
                                    cx.notify();
                                }),
                            ),
                    )
                    .when_some(f.jira_move.as_ref(), |form, jm| {
                        form.child(
                            div()
                                .id("mr.jira")
                                .test_support()
                                .flex()
                                .items_center()
                                .gap(ui::space::SM)
                                .child(
                                    Checkbox::new("mr.jiraMove")
                                        .label(format!("Move {} to", jm.key))
                                        .checked(jm.enabled)
                                        .disabled(pending.is_some())
                                        .on_hint_change(
                                            pending.is_none(),
                                            cx.listener(|this, on: &bool, _, cx| {
                                                if let Some(f) = &mut this.form
                                                    && f.pending.is_none()
                                                    && let Some(jm) = &mut f.jira_move
                                                {
                                                    jm.enabled = *on;
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                )
                                .child(
                                    div().w(ui::theme::control::repo_picker_max()).child(select(
                                        &jm.pick,
                                        "mr.jiraTransition",
                                        cx,
                                    )),
                                ),
                        )
                    })
                }
            })
            .children(f.error.clone().map(|e| {
                div()
                    .id("mr.error")
                    .test_support()
                    .aria_label(e.clone())
                    .text_color(t.error)
                    .child(e)
            }))
            .into_any_element()
    }

    fn render_sheet_footer(&self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(f) = &self.form else {
            return div().into_any_element();
        };
        let blank = |s: &Entity<InputState>| s.read(cx).value().trim().is_empty();
        let pending = f.pending.is_some();
        let can = !pending && !blank(&f.title) && !blank(&f.target);
        div()
            .px(ui::space::XL)
            .py(ui::space::LG)
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(ui::space::MD)
            .child(
                ui::button("mr.cancel", if pending { "Hide" } else { "Cancel" }, cx)
                    .test_support()
                    .on_hint_click(cx.listener(|this, _, w, cx| this.close(w, cx))),
            )
            .child(
                ui::disabled(
                    ui::primary_button(
                        "mr.submit",
                        if pending {
                            "Creating merge request…"
                        } else {
                            "Create"
                        },
                        cx,
                    )
                    .when(!can, |b| b.opacity(0.5))
                    .when(can, |b| {
                        b.on_hint_click(cx.listener(|this, _, w, cx| this.create(w, cx)))
                    }),
                    !can,
                )
                .test_support(),
            )
            .into_any_element()
    }
}

impl Form {
    fn new(repo: String, new: NewMr, window: &mut Window, cx: &mut Context<MrChip>) -> Self {
        let mut input = |text: &str, cx: &mut Context<MrChip>| {
            let text = text.to_string();
            cx.new(|cx| InputState::new(window, cx).default_value(text))
        };
        let (title, target) = (input(&new.title, cx), input(&new.target_branch, cx));
        let description = cx.new(|cx| TextareaState::new(window, cx).rows(5));
        title.update(cx, |s, cx| s.focus(window, cx));
        let changed = |s: &Entity<InputState>, cx: &mut Context<MrChip>| {
            cx.subscribe(s, |_, _, _: &InputEvent, cx| cx.notify())
        };
        Form {
            repo,
            _changes: [changed(&title, cx), changed(&target, cx)],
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
}

impl Render for MrChip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(repo), Some(Some(mr))) = (self.repo.clone(), self.mr(cx)) else {
            return div().hidden().into_any_element();
        };
        let t = theme(cx);
        let w = Workspace::get(cx);
        let repo_name = (w.session_repos().len() >= 2).then(|| w.name_of(&repo).to_string());
        let num = super::mr::number(&mr);
        let title = super::mr::bare_title(&mr);
        let label = format!("{num} {title}");
        let base_tip = if mr.draft {
            format!("Draft {label}")
        } else {
            label.clone()
        };
        let tip = match &repo_name {
            Some(name) => format!("{base_tip} · {name}"),
            None => base_tip,
        };
        let number = mr.number;
        ui::pressable("mr.chip")
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .aria_description(tip.clone())
            .tab_index(0)
            .gap(ui::space::SM)
            .h(ui::theme::control::height())
            .px(ui::space::MD)
            .rounded(ui::radius::WIDGET)
            .whitespace_nowrap()
            .hover(|s| s.bg(t.hover))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hint_click(move |_, w, cx| show_mr(cx, w, repo.clone(), number))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .text_color(if mr.draft { t.muted } else { t.accent })
                    .child(Icon::Mr.size(theme::control::ICON))
                    .when(mr.draft, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .right_0()
                                .size(ui::space::XS)
                                .rounded_full()
                                .bg(t.muted),
                        )
                    }),
            )
            .when_some(repo_name, |d, name| {
                d.child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(name),
                )
            })
            .child(
                div()
                    .font_family(theme::mono(cx))
                    .text_size(text::small())
                    .text_color(if mr.draft { t.muted } else { t.fg })
                    .child(num),
            )
            .into_any_element()
    }
}
