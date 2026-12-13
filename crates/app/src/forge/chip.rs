use detached_core::types::{CreateMr, MergeRequest, NewMr};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription,
    Window, anchored, deferred, div, point, prelude::FluentBuilder, px,
};

use super::action_notice;
use super::mr::show_mr;
use crate::actions::{self, Group, Registration};
use crate::ui::key_hints::{HintChange, HintClick};
use crate::ui::{self, Icon, text, theme};
use kernel::activity::{Activity, Notice, ToastAction, ToastSignal};
use kernel::calls::{ForgeRead, ForgeView, Scope};
use kernel::forge;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::workspace::Workspace;

struct Form {
    new: NewMr,
    title: Entity<InputState>,
    target: Entity<InputState>,
    description: Entity<TextareaState>,
    draft: bool,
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
    _create: Registration,
    _subscriptions: Vec<Subscription>,
}

impl MrChip {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let create = actions::register(
            cx,
            "mr.create",
            "Create Merge Request…",
            Group::Vcs,
            move |window, cx| {
                this.update(cx, |this, cx| {
                    this.sync(cx);
                    this.open_form(window, cx);
                })
                .ok();
            },
        );
        let subscriptions = vec![Workspace::observe(cx, |this, cx| this.sync(cx))];
        let mut this = MrChip {
            scope: Workspace::get(cx).scope().clone(),
            repo: None,
            key: None,
            mr: None,
            form: None,
            _create: create,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    /// A new key reloads and drops the form.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let repo = Workspace::get(cx).current().map(String::from);
        let key = repo.as_deref().and_then(|r| {
            let st = Repo::get(cx, r)?.status()?;
            let (branch, upstream) = (st.branch.as_ref()?, st.upstream.as_ref()?);
            Some(format!("{branch}\0{upstream}"))
        });
        if scope.id() != self.scope.id() || (&repo, &key) != (&self.repo, &self.key) {
            self.scope = scope.clone();
            (self.repo, self.key, self.form) = (repo, key, None);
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

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.form {
            form.hidden = false;
            cx.notify();
            return;
        }
        if let (Some(repo), Some(Some(mr))) = (self.repo.clone(), self.mr(cx)) {
            return show_mr(cx, window, repo, mr.number);
        }
        let (Some(repo), Some(key)) = (self.repo.clone(), self.key.clone()) else {
            let text = "Create Merge Request needs a branch with an upstream";
            return Activity::global(cx).update(cx, |a, cx| a.say(text, false, cx));
        };
        let scope = self.scope.id().clone();
        let new = self
            .scope
            .forge_read(cx, repo.clone(), ForgeRead::NewMr, |view| match view {
                ForgeView::NewMr(new) => Some(new),
                _ => None,
            });
        cx.spawn_in(window, async move |this, cx| {
            let new = new.await;
            this.update_in(cx, |this, window, cx| {
                if this.scope.id() != &scope
                    || this.repo.as_ref() != Some(&repo)
                    || this.key.as_ref() != Some(&key)
                    || this.form.is_some()
                {
                    return;
                }
                match new {
                    Ok(Ok(new)) => {
                        this.form = Some(Form::new(new, window, cx));
                        cx.notify();
                    }
                    Ok(Err(hint)) => {
                        Activity::global(cx).update(cx, |a, cx| a.say(hint, false, cx))
                    }
                    Err(e) => {
                        Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx))
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.form
            && form.pending.is_some()
        {
            form.hidden = true;
        } else {
            self.form = None;
        }
        cx.notify();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(repo), Some(f)) = (self.repo.clone(), self.form.as_mut()) else {
            return;
        };
        if f.pending.is_some() {
            return;
        }
        let value = |s: &Entity<InputState>| s.read(cx).value().trim().to_string();
        let input = CreateMr {
            title: value(&f.title),
            description: f.description.read(cx).value().to_string(),
            target_branch: value(&f.target),
            draft: f.draft,
        };
        let scope = self.scope.id().clone();
        let form = f.title.clone();
        let done = self
            .scope
            .create_mr(cx, repo.clone(), input.clone(), f.new.clone());
        (f.pending, f.error) = (Some(input), None);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            cx.update(|_, cx| match &done {
                Ok(mr) => {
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
                if this.scope.id() != &scope || this.repo.as_ref() != Some(&repo) || f.title != form
                {
                    return;
                }
                match done {
                    Ok(m) => {
                        let visible = !f.hidden;
                        this.form = None;
                        if visible {
                            show_mr(cx, window, repo, m.number);
                        }
                    }
                    Err(e) => {
                        f.pending = None;
                        f.error = Some(e.to_string());
                        f.hidden = false;
                        f.title.update(cx, |title, cx| title.focus(window, cx));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn popup(&self, f: &Form, window: &Window, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let t = theme(cx);
        let blank = |s: &Entity<InputState>| s.read(cx).value().trim().is_empty();
        let pending = f.pending.as_ref();
        let can = pending.is_none() && !blank(&f.title) && !blank(&f.target);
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
        let form = div()
            .id("mr.form")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Create Merge Request")
            .occlude()
            .flex()
            .flex_col()
            .gap(ui::space::MD)
            .w(theme::forge::MR_FORM)
            .overflow_hidden()
            .px(ui::space::XL)
            .py(ui::space::LG)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    this.close(cx);
                }
            }))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child("New merge request"),
            )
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
                            .on_hint_change(
                                true,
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
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(ui::space::MD)
                    .child(
                        ui::button(
                            "mr.cancel",
                            if pending.is_some() { "Hide" } else { "Cancel" },
                            cx,
                        )
                        .test_support()
                        .on_hint_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        ui::button(
                            "mr.submit",
                            if pending.is_some() {
                                "Creating merge request…"
                            } else {
                                "Create"
                            },
                            cx,
                        )
                        .test_support()
                        .bg(t.primary)
                        .text_color(t.primary_fg)
                        .when(!can, |b| b.opacity(0.5))
                        .when(can, |b| {
                            b.on_hint_click(cx.listener(|this, _, w, cx| this.create(w, cx)))
                        }),
                    ),
            );
        let size = window.viewport_size();
        let backdrop = div()
            .id("mr.backdrop")
            .test_support()
            .occlude()
            .w(size.width)
            .h(size.height)
            .on_hint_click(cx.listener(|this, _, _, cx| this.close(cx)));
        [
            deferred(anchored().position(point(px(0.), px(0.))).child(backdrop)).into_any_element(),
            // Our overlay rather than the kit's Dialog, which restores focus to a dead element:
            // https://github.com/longbridge/gpui-kit/issues/3760
            deferred(
                anchored()
                    .offset(point(px(0.), px(8.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(ui::glass(form, cx)),
            )
            .with_priority(1)
            .into_any_element(),
        ]
    }
}

impl Form {
    fn new(new: NewMr, window: &mut Window, cx: &mut Context<MrChip>) -> Self {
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
            _changes: [changed(&title, cx), changed(&target, cx)],
            new,
            title,
            target,
            description,
            draft: false,
            pending: None,
            hidden: false,
            error: None,
        }
    }
}

impl Render for MrChip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(form) = self.form.as_ref().filter(|f| !f.hidden) {
            return div()
                .relative()
                .min_w_0()
                .child(
                    ui::icon_button("mr.new", Icon::Mr.size(theme::control::ICON), cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Create Merge Request")
                        .tooltip(|window, cx| {
                            Tooltip::new("Create Merge Request").build(window, cx)
                        })
                        .child(Icon::Plus.size(theme::control::SMALL_ICON)),
                )
                .children(self.popup(form, window, cx))
                .into_any_element();
        }
        let (Some(repo), Some(Some(mr))) = (self.repo.clone(), self.mr(cx)) else {
            return div().hidden().into_any_element();
        };
        let t = theme(cx);
        let num = super::mr::number(&mr);
        let title = super::mr::bare_title(&mr);
        let label = format!("{num} {title}");
        let tip = if mr.draft {
            format!("Draft {label}")
        } else {
            label.clone()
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
