//! Centered Ask sheet (⌘J or a Needs-you card): full command, workspace, checkout, Always scope;
//! A allow once, W always, D deny slides the next waiting item in.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use detached_core::docs::Need;
use gpui_kit::base::{SelectableText, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EntityId, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::council::fixes;
use kernel::session::{self, Answer};
use kernel::workspace::Workspace;

use super::mission_peek::kbd_on_primary;
use crate::shell::data::{self, WaitingItem, WaitingKind};
use crate::shell::rails::section_label;
use crate::ui::overlay::{Kind, Layer, size};
use crate::ui::theme::{mono, segment};
use crate::ui::{self, Signal, radius, space, text, theme};
use crate::chat;

pub(crate) const ID: &str = "popup.ask";

pub(crate) struct AskSheet {
    index: usize,
    slide_gen: usize,
    picked: HashMap<(EntityId, usize), String>,
    observed: HashMap<EntityId, Subscription>,
    auto_close: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl AskSheet {
    fn new(index: usize, cx: &mut Context<Self>) -> Self {
        let _subs = vec![
            cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
        ];
        Self {
            index,
            slide_gen: 0,
            picked: HashMap::new(),
            observed: HashMap::new(),
            auto_close: None,
            _subs,
        }
    }

    fn sync_watchers(&mut self, cx: &mut Context<Self>) {
        let mut seen = HashSet::new();
        for s in session::all(cx) {
            let id = s.entity_id();
            seen.insert(id);
            self.observed
                .entry(id)
                .or_insert_with(|| cx.observe(&s, |_, _, cx| cx.notify()));
        }
        self.observed.retain(|id, _| seen.contains(id));
    }

    fn items(window: &Window, cx: &App) -> Vec<WaitingItem> {
        let (stale, fixes) = crate::shell::loaded_signals(window, cx);
        data::waiting_items(cx, &stale, &fixes)
    }

    fn current(&self, items: &[WaitingItem]) -> Option<(usize, &WaitingItem)> {
        if items.is_empty() {
            return None;
        }
        let idx = self.index.min(items.len() - 1);
        Some((idx, &items[idx]))
    }

    fn advance(&mut self, remaining: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.slide_gen += 1;
        if remaining == 0 {
            self.auto_close = Some(cx.spawn_in(window, async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(450))
                    .await;
                cx.update(|w, cx| {
                    if crate::shell::overlay_active(w, cx).as_deref() == Some(ID) {
                        crate::shell::close_overlay(w, cx);
                    }
                })
                .ok();
            }));
        } else {
            self.index %= remaining;
            self.auto_close = None;
        }
        cx.notify();
    }

    fn step(&mut self, delta: isize, window: &Window, cx: &mut Context<Self>) {
        let len = Self::items(window, cx).len();
        if len <= 1 {
            return;
        }
        let cur = self.index.min(len - 1) as isize;
        self.index = ((cur + delta) % len as isize + len as isize) as usize % len;
        self.slide_gen += 1;
        cx.notify();
    }

    fn act_allow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = Self::items(window, cx);
        let Some((_, item)) = self.current(&items) else {
            return;
        };
        let remaining = items.len().saturating_sub(1);
        match &item.kind {
            WaitingKind::Permission {
                session, item: ix, ..
            } => {
                let ix = *ix;
                session.update(cx, |s, cx| s.answer(ix, Answer::Once, cx));
                self.advance(remaining, window, cx);
            }
            WaitingKind::Question {
                session,
                item: ix,
                questions,
                ..
            } => {
                let ix = *ix;
                let key = (session.entity_id(), ix);
                let Some(q) = questions.first() else { return };
                let chosen = self
                    .picked
                    .get(&key)
                    .cloned()
                    .or_else(|| q.options.first().map(|o| o.label.clone()));
                let Some(val) = chosen else { return };
                let mut map = BTreeMap::new();
                map.insert(q.question.clone(), val);
                session.update(cx, |s, cx| s.answer_questions(ix, map, cx));
                self.advance(remaining, window, cx);
            }
            WaitingKind::CouncilFix(fix) => {
                let fix = fix.clone();
                let ids = [
                    fix.repo.as_str(),
                    fix.task.as_str(),
                    fix.round.as_str(),
                    fix.finding.as_str(),
                ];
                let task = fixes::merge(ids, fix.subject.clone(), fix.branch.clone(), false, cx);
                cx.spawn(async move |_, cx| {
                    let res = task.await;
                    cx.update(|cx| match res {
                        Ok(()) => Activity::global(cx)
                            .update(cx, |a, cx| a.say("Council fix merged", false, cx)),
                        Err(e) => Activity::global(cx)
                            .update(cx, |a, cx| a.say(e.to_string(), true, cx)),
                    });
                })
                .detach();
                self.advance(remaining, window, cx);
            }
            WaitingKind::StaleDoc(doc) => {
                let need = Need {
                    doc: doc.path.clone(),
                    section: "all sections",
                    files: doc.covers.clone(),
                };
                let prompt = kernel::docs::prompt(&doc.repo_name, &[need]);
                let repo = doc.repo.clone();
                crate::shell::close_overlay(window, cx);
                crate::shell::enter_session(window, cx);
                chat::ask(repo, prompt, cx);
            }
        }
    }

    fn act_always(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = Self::items(window, cx);
        let Some((_, item)) = self.current(&items) else {
            return;
        };
        let WaitingKind::Permission {
            session, item: ix, ..
        } = &item.kind
        else {
            return;
        };
        let ix = *ix;
        let remaining = items.len().saturating_sub(1);
        session.update(cx, |s, cx| s.answer(ix, Answer::Always, cx));
        self.advance(remaining, window, cx);
    }

    fn act_deny(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = Self::items(window, cx);
        let Some((_, item)) = self.current(&items) else {
            return;
        };
        let remaining = items.len().saturating_sub(1);
        match &item.kind {
            WaitingKind::Permission {
                session, item: ix, ..
            }
            | WaitingKind::Question {
                session, item: ix, ..
            } => {
                let ix = *ix;
                session.update(cx, |s, cx| s.answer(ix, Answer::Rejected, cx));
                self.advance(remaining, window, cx);
            }
            WaitingKind::CouncilFix(fix) => {
                let fix = fix.clone();
                let ids = [
                    fix.repo.as_str(),
                    fix.task.as_str(),
                    fix.round.as_str(),
                    fix.finding.as_str(),
                ];
                let task = fixes::discard(ids, PathBuf::from(&fix.tree), cx);
                cx.spawn(async move |_, cx| {
                    if let Err(e) = task.await {
                        cx.update(|cx| {
                            Activity::global(cx)
                                .update(cx, |a, cx| a.say(e.to_string(), true, cx));
                        });
                    }
                })
                .detach();
                self.advance(remaining, window, cx);
            }
            WaitingKind::StaleDoc(doc) => {
                crate::shell::ignore_stale_doc(doc.repo.clone(), doc.path.clone(), window, cx);
                self.advance(remaining, window, cx);
            }
        }
    }

    fn handle_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return false;
        }
        match e.keystroke.key.as_str() {
            "a" => {
                self.act_allow(window, cx);
                true
            }
            "w" => {
                self.act_always(window, cx);
                true
            }
            "d" => {
                self.act_deny(window, cx);
                true
            }
            "left" => {
                self.step(-1, window, cx);
                true
            }
            "right" => {
                self.step(1, window, cx);
                true
            }
            _ => false,
        }
    }

    fn render_header(&self, me: Entity<Self>, window: &Window, cx: &App) -> AnyElement {
        let t = theme(cx);
        let items = Self::items(window, cx);
        let (dot, kicker, tag) = match self.current(&items) {
            Some((idx, item)) => {
                let tag = match &item.kind {
                    WaitingKind::Permission { ask_id, .. }
                    | WaitingKind::Question { ask_id, .. } => ask_id.clone(),
                    WaitingKind::CouncilFix(f) => format!("fix #{}", f.finding),
                    WaitingKind::StaleDoc(_) => "stale doc".into(),
                };
                (
                    Signal::Wait,
                    format!("Needs you · {} of {}", idx + 1, items.len()),
                    tag,
                )
            }
            None => (Signal::Ready, "Needs you · 0 remaining".into(), "caught up".into()),
        };
        let prev_me = me.clone();
        let next_me = me;
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .min_w_0()
                    .child(ui::signal_dot(dot, cx))
                    .child(
                        div()
                            .id("ask.sheet.kicker")
                            .test_support()
                            .aria_label(kicker.clone())
                            .text_size(text::TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(kicker),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::LABEL)
                            .text_color(t.muted)
                            .child(tag),
                    ),
            )
            .when(items.len() > 1, |h| {
                h.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .child(
                            ui::quiet_button("ask.sheet.prev", "←", cx)
                                .test_support()
                                .h(segment::HEIGHT)
                                .on_click(move |_, w, cx| {
                                    prev_me.update(cx, |v, cx| v.step(-1, w, cx));
                                }),
                        )
                        .child(
                            ui::quiet_button("ask.sheet.next", "→", cx)
                                .test_support()
                                .h(segment::HEIGHT)
                                .on_click(move |_, w, cx| {
                                    next_me.update(cx, |v, cx| v.step(1, w, cx));
                                }),
                        ),
                )
            })
            .into_any_element()
    }
}

impl Render for AskSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_watchers(cx);
        let t = theme(cx);
        let items = Self::items(window, cx);
        let Some((_, item)) = self.current(&items) else {
            return div()
                .id("ask.sheet")
                .test_support()
                .flex()
                .flex_col()
                .child(
                    div()
                        .p(space::XL)
                        .child(
                            ui::card(div(), cx)
                                .id("ask.sheet.empty")
                                .test_support()
                                .aria_label("All caught up")
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(space::SM)
                                .p(space::XXL)
                                .child(ui::signal_dot(Signal::Ready, cx))
                                .child(
                                    div()
                                        .text_size(text::TITLE)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.fg)
                                        .child("Queue clear"),
                                )
                                .child(
                                    div()
                                        .text_size(text::SMALL)
                                        .text_color(t.muted)
                                        .child("All waiting items answered."),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(space::XL)
                        .py(space::MD)
                        .border_t_1()
                        .border_color(t.line)
                        .bg(t.card)
                        .child(
                            div()
                                .text_size(text::LABEL)
                                .text_color(t.muted)
                                .child("0 waiting"),
                        )
                        .child(
                            ui::primary_button("ask.sheet.done", "Done", cx)
                                .test_support()
                                .h(segment::HEIGHT)
                                .px(space::LG)
                                .on_click(|_, w, cx| crate::shell::close_overlay(w, cx)),
                        ),
                )
                .into_any_element();
        };

        let meta = format!("{} · {}", item.session_label, item.repo_name);
        let workspace_default = data::workspace_label(cx);
        let (main_block, ws_val, co_val, always_val, foot_right) = match &item.kind {
            WaitingKind::Permission {
                provider,
                tool,
                full_input,
                workspace,
                checkout,
                always_scope,
                ..
            } => {
                let cmd_text = if full_input.is_empty() {
                    tool.clone()
                } else {
                    full_input.clone()
                };
                let block = ui::card(div(), cx)
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .p(space::LG)
                    .child(
                        div()
                            .text_size(text::TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(format!("{provider} asks to run {tool}")),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::LABEL)
                            .text_color(t.muted)
                            .child(meta),
                    )
                    .child(div().pt(space::XS).child(section_label("Whole command / action", cx)))
                    .child(
                        ui::card_inset(div(), cx)
                            .id("ask.sheet.command")
                            .test_support()
                            .aria_label(cmd_text.clone())
                            .max_h(space::PAGE * 6.)
                            .overflow_y_scroll()
                            .px(space::MD)
                            .py(space::SM)
                            .font_family(mono(cx))
                            .text_size(text::SMALL)
                            .text_color(t.fg)
                            .child(SelectableText::new("ask.sheet.cmdText", cmd_text)),
                    )
                    .into_any_element();
                let acts = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        ui::quiet_button("ask.sheet.deny", "Deny", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .gap(space::XS)
                            .on_click(cx.listener(|this, _, w, cx| this.act_deny(w, cx)))
                            .child(ui::kbd("D", cx)),
                    )
                    .child(
                        ui::button("ask.sheet.always", "Always", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .gap(space::XS)
                            .on_click(cx.listener(|this, _, w, cx| this.act_always(w, cx)))
                            .child(ui::kbd("W", cx)),
                    )
                    .child(
                        ui::primary_button("ask.sheet.allow", "Allow once", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .px(space::LG)
                            .gap(space::XS)
                            .on_click(cx.listener(|this, _, w, cx| this.act_allow(w, cx)))
                            .child(kbd_on_primary("A", cx)),
                    )
                    .into_any_element();
                (
                    block,
                    workspace.clone(),
                    checkout.clone(),
                    Some(always_scope.clone()),
                    acts,
                )
            }
            WaitingKind::Question {
                session,
                item: ix,
                provider,
                questions,
                workspace,
                checkout,
                ..
            } => {
                let key = (session.entity_id(), *ix);
                let first_q = questions.first();
                let picked = self
                    .picked
                    .get(&key)
                    .cloned()
                    .or_else(|| first_q.and_then(|q| q.options.first().map(|o| o.label.clone())));
                let chips = first_q.map(|q| {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(space::SM)
                        .pt(space::XS)
                        .children(q.options.iter().enumerate().map(|(oi, opt)| {
                            let selected = picked.as_deref() == Some(opt.label.as_str());
                            let label = opt.label.clone();
                            ui::pressable(("ask.sheet.opt", oi))
                                .test_support()
                                .role(Role::RadioButton)
                                .aria_label(label.clone())
                                .aria_selected(selected)
                                .h(segment::HEIGHT)
                                .px(space::MD)
                                .rounded(radius::PILL)
                                .bg(if selected { t.active_bg } else { t.card_inset })
                                .when(selected, |c| {
                                    c.shadow(vec![ui::marker(cx)])
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(!selected, |c| c.hover(|s| s.bg(t.hover)))
                                .text_size(text::LABEL)
                                .text_color(t.fg)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.picked.insert(key, label.clone());
                                    cx.notify();
                                }))
                                .child(opt.label.clone())
                        }))
                });
                let block = ui::card(div(), cx)
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .p(space::LG)
                    .child(
                        div()
                            .text_size(text::TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(format!("{provider} has a question")),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::LABEL)
                            .text_color(t.muted)
                            .child(meta),
                    )
                    .when_some(first_q, |b, q| {
                        b.child(
                            div()
                                .text_size(text::BODY)
                                .text_color(t.fg)
                                .child(q.question.clone()),
                        )
                    })
                    .children(chips)
                    .into_any_element();
                let acts = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        ui::quiet_button("ask.sheet.deny", "Dismiss", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .gap(space::XS)
                            .on_click(cx.listener(|this, _, w, cx| this.act_deny(w, cx)))
                            .child(ui::kbd("D", cx)),
                    )
                    .child(
                        ui::primary_button("ask.sheet.allow", "Send answer", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .px(space::LG)
                            .gap(space::XS)
                            .on_click(cx.listener(|this, _, w, cx| this.act_allow(w, cx)))
                            .child(kbd_on_primary("A", cx)),
                    )
                    .into_any_element();
                (block, workspace.clone(), checkout.clone(), None, acts)
            }
            WaitingKind::CouncilFix(fix) => {
                let block = ui::card(div(), cx)
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .p(space::LG)
                    .child(
                        div()
                            .text_size(text::TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(format!("Council fix ready · {}", fix.finding)),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::LABEL)
                            .text_color(t.muted)
                            .child(format!("{} · {}", meta, fix.branch)),
                    )
                    .child(
                        ui::card_inset(div(), cx)
                            .px(space::MD)
                            .py(space::SM)
                            .text_size(text::SMALL)
                            .text_color(t.fg)
                            .child(fix.title.clone()),
                    )
                    .into_any_element();
                let acts = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        ui::quiet_button("ask.sheet.deny", "Dismiss", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .gap(space::XS)
                            .on_click(cx.listener(|this, _, w, cx| this.act_deny(w, cx)))
                            .child(ui::kbd("D", cx)),
                    )
                    .child(
                        ui::primary_button("ask.sheet.allow", "Merge fix", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .px(space::LG)
                            .gap(space::XS)
                            .on_click(cx.listener(|this, _, w, cx| this.act_allow(w, cx)))
                            .child(kbd_on_primary("A", cx)),
                    )
                    .into_any_element();
                (
                    block,
                    workspace_default,
                    format!("{} · branch {}", fix.repo_name, fix.branch),
                    Some("Merges only this verified Council fix into the session branch.".into()),
                    acts,
                )
            }
            WaitingKind::StaleDoc(doc) => {
                let s = if doc.newer_count == 1 { "" } else { "s" };
                let detail = if doc.latest_subject.is_empty() {
                    format!("{} newer commit{s} in covered files.", doc.newer_count)
                } else {
                    format!(
                        "{} newer commit{s} in covered files (latest: {}).",
                        doc.newer_count, doc.latest_subject
                    )
                };
                let block = ui::card(div(), cx)
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .p(space::LG)
                    .child(
                        div()
                            .text_size(text::TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(format!("Stale doc · {}", doc.path)),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::LABEL)
                            .text_color(t.muted)
                            .child(meta),
                    )
                    .child(
                        div()
                            .text_size(text::SMALL)
                            .text_color(t.fg)
                            .child(detail),
                    )
                    .when(!doc.covers.is_empty(), |b| {
                        b.child(
                            ui::card_inset(div(), cx)
                                .px(space::MD)
                                .py(space::SM)
                                .font_family(mono(cx))
                                .text_size(text::LABEL)
                                .text_color(t.muted)
                                .child(doc.covers.join(" · ")),
                        )
                    })
                    .into_any_element();
                let acts = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        ui::quiet_button("ask.sheet.deny", "Ignore", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .gap(space::XS)
                            .on_click(cx.listener(|this, _, w, cx| this.act_deny(w, cx)))
                            .child(ui::kbd("D", cx)),
                    )
                    .child(
                        ui::primary_button("ask.sheet.allow", "Update doc", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .px(space::LG)
                            .gap(space::XS)
                            .on_click(cx.listener(|this, _, w, cx| this.act_allow(w, cx)))
                            .child(kbd_on_primary("A", cx)),
                    )
                    .into_any_element();
                (
                    block,
                    workspace_default,
                    format!("{} ({})", doc.repo_name, doc.repo),
                    None,
                    acts,
                )
            }
        };

        let meta_grid = div()
            .grid()
            .grid_cols(2)
            .gap(space::MD)
            .child(
                ui::card(div(), cx)
                    .id("ask.sheet.workspace")
                    .test_support()
                    .aria_label(ws_val.clone())
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .p(space::LG)
                    .child(section_label("Workspace", cx))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::LABEL)
                            .text_color(t.fg)
                            .child(ws_val),
                    ),
            )
            .child(
                ui::card(div(), cx)
                    .id("ask.sheet.checkout")
                    .test_support()
                    .aria_label(co_val.clone())
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .p(space::LG)
                    .child(section_label("Checkout", cx))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::LABEL)
                            .text_color(t.fg)
                            .child(co_val),
                    ),
            );

        let always_card = always_val.map(|scope| {
            ui::card(div(), cx)
                .id("ask.sheet.alwaysScope")
                .test_support()
                .aria_label(scope.clone())
                .flex()
                .flex_col()
                .gap(space::XS)
                .p(space::LG)
                .child(section_label("What \"Always\" allows", cx))
                .child(
                    div()
                        .text_size(text::SMALL)
                        .text_color(t.fg)
                        .child(scope),
                )
        });

        let body = ui::appear(
            ("ask.slide", self.slide_gen),
            div()
                .id("ask.sheet.scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(space::XL)
                .gap(space::MD)
                .child(main_block)
                .child(meta_grid)
                .children(always_card),
            4.,
            ui::motion::FAST,
        );

        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::XL)
            .py(space::MD)
            .border_t_1()
            .border_color(t.line)
            .bg(t.card)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::XS)
                    .text_size(text::LABEL)
                    .text_color(t.muted)
                    .child(ui::kbd("Esc", cx))
                    .child("close"),
            )
            .child(foot_right);

        div()
            .id("ask.sheet")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(body)
            .child(footer)
            .into_any_element()
    }
}

pub(crate) fn open(index: usize, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| AskSheet::new(index, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let key_view = view.clone();
    let layer = Layer::new(ID, "Needs you", Kind::sheet(size::SHEET), move |_, _| {
        body_view.clone().into_any_element()
    })
    .trigger_key("secondary-j")
    .watch(&view)
    .header(move |w, cx| header_view.read(cx).render_header(header_view.clone(), w, cx))
    .on_key(move |e, w, cx| key_view.update(cx, |v, cx| v.handle_key(e, w, cx)));
    crate::shell::open_overlay(layer, window, cx);
}

pub(crate) fn toggle(window: &mut Window, cx: &mut App) {
    if crate::shell::overlay_active(window, cx).as_deref() == Some(ID) {
        crate::shell::close_overlay(window, cx);
        return;
    }
    let items = AskSheet::items(window, cx);
    if items.is_empty() {
        Activity::global(cx).update(cx, |a, cx| a.say("Nothing waiting for you", false, cx));
        return;
    }
    open(0, window, cx);
}

pub(crate) fn open_for_session(session_id: &str, window: &mut Window, cx: &mut App) {
    let items = AskSheet::items(window, cx);
    let idx = items
        .iter()
        .position(|i| i.session_id.as_deref() == Some(session_id))
        .unwrap_or(0);
    if items.is_empty() {
        Activity::global(cx).update(cx, |a, cx| a.say("Nothing waiting for you", false, cx));
        return;
    }
    open(idx, window, cx);
}
