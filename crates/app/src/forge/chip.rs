mod form;

use std::collections::HashMap;

use detached_core::types::MergeRequest;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Global, InteractiveElement, IntoElement, ParentElement, Render, Role,
    StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, WindowId, div,
    prelude::FluentBuilder,
};

use self::form::{FORM, Form, MrSheet};
use super::action_notice;
use super::mr::show_mr;
use crate::actions::{self, Group, Registration};
use crate::{dock, window};
use kernel::activity::{Notice, ToastAction, ToastSignal};
use kernel::calls::{ForgeRead, ForgeView, JiraEdit, Scope};
use kernel::forge;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, Icon, text, theme};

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
            .is_some_and(|f| scope_changed || !w.repos_at_hand().iter().any(|r| r.path == f.repo));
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
            return kernel::activity::say(text, false, cx);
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
                kernel::activity::say(text, false, cx);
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
                            kernel::activity::say(hint, false, cx);
                        }
                    }
                    Err(e) => {
                        if switching && let Some(f) = &mut this.form {
                            f.error = Some(e.to_string());
                            cx.notify();
                        } else {
                            kernel::activity::say(e.to_string(), true, cx);
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn open_sheet(&self, window: &mut Window, cx: &mut Context<Self>) {
        if window::afloat(window, cx) == Some(FORM) {
            return;
        }
        let chip = cx.entity();
        window.defer(cx, move |window, cx| MrSheet::show(&chip, window, cx));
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

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else {
            return;
        };
        if f.pending.is_some() {
            return;
        }
        let repo = f.repo.clone();
        let Some(input) = f.input(cx) else {
            return;
        };
        let jira_transition = f.jira_move.as_ref().and_then(|jm| {
            if !jm.enabled {
                return None;
            }
            let tr = jm.transitions.get(jm.to)?;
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
                    kernel::activity::notify(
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
                    );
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
                        if window::afloat(window, cx) == Some(FORM) {
                            window::sink(window, cx);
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
}

impl Render for MrChip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(repo), Some(Some(mr))) = (self.repo.clone(), self.mr(cx)) else {
            return div().hidden().into_any_element();
        };
        let t = theme(cx);
        let w = Workspace::get(cx);
        let repo_name = (w.repos_at_hand().len() >= 2).then(|| w.name_of(&repo).to_string());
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
            .tooltip(ui::tooltip::for_text(tip))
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
