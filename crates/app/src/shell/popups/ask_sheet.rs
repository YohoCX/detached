//! Centered Ask sheet (⌘J or a Needs-you card): full command, workspace, checkout, Always scope;
//! A allow once, W always, D deny slides the next waiting item in.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::base::{SelectableText, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::session::Answer;
use kernel::waiting::{Entry, Kind as WaitingKind, Waiting};
use kernel::workspace::Workspace;

use super::mission_peek::kbd_on_primary;
use crate::shell::rails::section_label;
use crate::shell::{self, data};
use crate::ui::overlay::{Kind, Layer, size};
use crate::ui::theme::{mono, segment};
use crate::ui::{self, Signal, space, text, theme};
use crate::{chat, waiting};

pub(crate) const ID: &str = "popup.ask";

struct AskSheet {
    key: Option<String>,
    index: usize,
    slide_gen: usize,
    picked: HashMap<String, String>,
    auto_close: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl AskSheet {
    fn new(key: Option<String>, cx: &mut Context<Self>) -> Self {
        let _subs = vec![
            cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify()),
        ];
        Self {
            key,
            index: 0,
            slide_gen: 0,
            picked: HashMap::new(),
            auto_close: None,
            _subs,
        }
    }

    fn current(&self, items: &[&Entry]) -> Option<usize> {
        self.key
            .as_ref()
            .and_then(|key| items.iter().position(|entry| waiting::key(entry) == *key))
            .or_else(|| (!items.is_empty()).then(|| self.index.min(items.len() - 1)))
    }

    fn selected(&self, window: &Window, cx: &App) -> Option<Entry> {
        let key = self.key.as_ref()?;
        shell::waiting_entries(window, cx)
            .find(|entry| waiting::key(entry) == *key)
            .cloned()
    }

    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.slide_gen += 1;
        if shell::waiting_entries(window, cx).next().is_none() {
            self.auto_close = Some(cx.spawn_in(window, async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(450))
                    .await;
                cx.update(|w, cx| {
                    if shell::overlay_active(w, cx).as_deref() == Some(ID)
                        && shell::waiting_entries(w, cx).next().is_none()
                    {
                        shell::close_overlay(w, cx);
                    }
                })
                .ok();
            }));
        }
        cx.notify();
    }

    fn step(&mut self, delta: isize, window: &Window, cx: &mut Context<Self>) {
        let items = shell::waiting_entries(window, cx).collect::<Vec<_>>();
        if let Some(i) = self.current(&items).filter(|_| items.len() > 1) {
            self.index = (i as isize + delta).rem_euclid(items.len() as isize) as usize;
            self.key = Some(waiting::key(items[self.index]));
            self.slide_gen += 1;
            cx.notify();
        }
    }

    fn act_allow(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        match &entry.kind {
            WaitingKind::Ask {
                question: false, ..
            } => {
                if data::answer(entry, Answer::Once, cx) {
                    self.advance(window, cx);
                }
            }
            WaitingKind::Ask { id, .. } => {
                if data::answer_question(entry, self.picked.get(id).map(String::as_str), cx) {
                    self.picked.remove(id);
                    self.advance(window, cx);
                } else {
                    shell::close_overlay(window, cx);
                    waiting::open(entry, cx);
                }
            }
            WaitingKind::Fix { .. } => data::act_on_fix(entry, true, cx),
            WaitingKind::Doc { .. } => {
                shell::close_overlay(window, cx);
                data::update_stale_doc(entry, cx);
            }
        }
    }

    fn act_always(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            entry.kind,
            WaitingKind::Ask {
                question: false,
                ..
            }
        ) && data::answer(entry, Answer::Always, cx)
        {
            self.advance(window, cx);
        }
    }

    fn act_deny(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        match &entry.kind {
            WaitingKind::Ask { id, .. } => {
                if data::answer(entry, Answer::Rejected, cx) {
                    self.picked.remove(id);
                    self.advance(window, cx);
                }
            }
            WaitingKind::Fix { .. } => data::act_on_fix(entry, false, cx),
            WaitingKind::Doc { path, .. } => {
                shell::ignore_stale_doc(entry.repo.clone(), path.clone(), window, cx);
                self.advance(window, cx);
            }
        }
    }

    fn handle_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return false;
        }
        match e.keystroke.key.as_str() {
            "a" => {
                if let Some(entry) = self.selected(window, cx) {
                    self.act_allow(&entry, window, cx);
                }
                true
            }
            "w" => {
                if let Some(entry) = self.selected(window, cx) {
                    self.act_always(&entry, window, cx);
                }
                true
            }
            "d" => {
                if let Some(entry) = self.selected(window, cx) {
                    self.act_deny(&entry, window, cx);
                }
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
        let items = shell::waiting_entries(window, cx).collect::<Vec<_>>();
        let (dot, kicker, tag) = match self.current(&items) {
            Some(idx) => {
                let entry = items[idx];
                let (label, _, signal) = waiting::label(entry, cx);
                (
                    signal,
                    format!("Needs you · {} of {}", idx + 1, items.len()),
                    label,
                )
            }
            None => (Signal::Ready, "Needs you · 0 remaining".into(), "Caught up"),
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
        let t = theme(cx);
        let items = shell::waiting_entries(window, cx).collect::<Vec<_>>();
        let Some(index) = self.current(&items) else {
            self.key = None;
            return div()
                .id("ask.sheet")
                .test_support()
                .flex()
                .flex_col()
                .child(
                    div().p(space::XL).child(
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

        self.index = index;
        let entry = items[index];
        self.key = Some(waiting::key(entry));
        self.auto_close = None;
        let (title, meta, _) = waiting::label(entry, cx);
        let owner = waiting::owner(entry, cx);
        let workspace = data::workspace_label(owner.as_ref().map(|(ws, _)| ws.as_str()), cx);
        let mut checkout = data::checkout_label(&entry.repo, cx);
        let mut scope = None;
        let mut always = false;
        let mut primary = "Open";
        let mut secondary = "Dismiss";
        let mut detail = div().flex().flex_col().gap(space::SM);
        match &entry.kind {
            WaitingKind::Ask {
                id,
                session,
                question,
                ..
            } => {
                if let Some(session) = session.upgrade() {
                    let s = session.read(cx);
                    checkout = data::checkout_label(&s.spec.repo, cx);
                    if let Some((tool, rule, questions)) = data::ask_item(s, id) {
                        if *question {
                            primary = "Open question";
                            if let Some(q) = data::single_choice(questions) {
                                primary = "Send answer";
                                let picked = self.picked.get(id).unwrap_or(&q.options[0].label);
                                let me = cx.entity();
                                let id = id.clone();
                                detail = detail.child(shell::overview::question_choices(
                                    q,
                                    picked,
                                    "ask.sheet.opt",
                                    move |label, cx| {
                                        me.update(cx, |this, cx| {
                                            this.picked.insert(id.clone(), label);
                                            cx.notify();
                                        });
                                    },
                                    cx,
                                ));
                            }
                        } else {
                            always = true;
                            primary = "Allow once";
                            secondary = "Deny";
                            scope = Some(rule.or_else(|| s.ask_rule(id)).map_or_else(
                                || "Applies to this request only.".into(),
                                |rule| format!("Always allows {rule}."),
                            ));
                            let command = chat::ask_input(tool)
                                .map(|(text, _)| text)
                                .or_else(|| tool.title.clone())
                                .unwrap_or_default();
                            detail = detail
                                .child(section_label("Whole command / action", cx))
                                .child(
                                    ui::card_inset(div(), cx)
                                        .id("ask.sheet.command")
                                        .test_support()
                                        .aria_label(command.clone())
                                        .max_h(space::PAGE * 6.)
                                        .overflow_y_scroll()
                                        .px(space::MD)
                                        .py(space::SM)
                                        .font_family(mono(cx))
                                        .text_size(text::SMALL)
                                        .child(SelectableText::new("ask.sheet.cmdText", command)),
                                );
                        }
                    }
                }
            }
            WaitingKind::Fix { .. } => {
                primary = "Merge fix";
                if let Some((_, branch, _)) = data::fix_details(entry, cx) {
                    detail = detail.child(format!("Fix branch · {branch}"));
                }
            }
            WaitingKind::Doc { .. } => {
                primary = "Update doc";
                secondary = "Ignore";
                if let Some(doc) = data::stale_doc(entry, cx) {
                    detail = detail.child(data::stale_detail(doc));
                    if !doc.covers.is_empty() {
                        detail = detail.child(doc.covers.join(" · "));
                    }
                }
            }
        }
        let main_block = ui::card(div(), cx)
            .flex()
            .flex_col()
            .gap(space::SM)
            .p(space::LG)
            .child(
                div()
                    .text_size(text::TITLE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .text_size(text::LABEL)
                    .font_family(mono(cx))
                    .text_color(t.muted)
                    .child(meta),
            )
            .child(detail);
        let (deny, allow, permit, open) =
            (entry.clone(), entry.clone(), entry.clone(), entry.clone());
        let foot_right = div()
            .flex()
            .items_center()
            .gap(space::SM)
            .child(
                ui::quiet_button("ask.sheet.open", "Open", cx)
                    .test_support()
                    .h(segment::HEIGHT)
                    .on_click(move |_, w, cx| {
                        shell::close_overlay(w, cx);
                        waiting::open(&open, cx);
                    }),
            )
            .child(
                ui::quiet_button("ask.sheet.deny", secondary, cx)
                    .test_support()
                    .h(segment::HEIGHT)
                    .gap(space::XS)
                    .on_click(cx.listener(move |this, _, w, cx| this.act_deny(&deny, w, cx)))
                    .child(ui::kbd("D", cx)),
            )
            .when(always, |d| {
                d.child(
                    ui::button("ask.sheet.always", "Always", cx)
                        .test_support()
                        .h(segment::HEIGHT)
                        .gap(space::XS)
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.act_always(&permit, w, cx)),
                        )
                        .child(ui::kbd("W", cx)),
                )
            })
            .child(
                ui::primary_button("ask.sheet.allow", primary, cx)
                    .test_support()
                    .h(segment::HEIGHT)
                    .px(space::LG)
                    .gap(space::XS)
                    .on_click(cx.listener(move |this, _, w, cx| this.act_allow(&allow, w, cx)))
                    .child(kbd_on_primary("A", cx)),
            );

        let meta_grid = div()
            .grid()
            .grid_cols(2)
            .gap(space::MD)
            .child(
                ui::card(div(), cx)
                    .id("ask.sheet.workspace")
                    .test_support()
                    .aria_label(workspace.clone())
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
                            .child(workspace),
                    ),
            )
            .child(
                ui::card(div(), cx)
                    .id("ask.sheet.checkout")
                    .test_support()
                    .aria_label(checkout.clone())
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
                            .child(checkout),
                    ),
            );

        let always_card = scope.map(|scope| {
            ui::card(div(), cx)
                .id("ask.sheet.alwaysScope")
                .test_support()
                .aria_label(scope.clone())
                .flex()
                .flex_col()
                .gap(space::XS)
                .p(space::LG)
                .child(section_label("What \"Always\" allows", cx))
                .child(div().text_size(text::SMALL).text_color(t.fg).child(scope))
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

pub(crate) fn open(key: Option<String>, window: &mut Window, cx: &mut App) {
    if let Some(key) = &key
        && !shell::waiting_entries(window, cx).any(|entry| waiting::key(entry) == *key)
    {
        return;
    }
    let view = cx.new(|cx| AskSheet::new(key, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let key_view = view.clone();
    let layer = Layer::new(ID, "Needs you", Kind::sheet(size::SHEET), move |_, _| {
        body_view.clone().into_any_element()
    })
    .watch(&view)
    .header(move |w, cx| {
        header_view
            .read(cx)
            .render_header(header_view.clone(), w, cx)
    })
    .on_key(move |e, w, cx| key_view.update(cx, |v, cx| v.handle_key(e, w, cx)));
    crate::shell::open_overlay(layer, window, cx);
}

pub(crate) fn toggle(window: &mut Window, cx: &mut App) {
    if crate::shell::overlay_active(window, cx).as_deref() == Some(ID) {
        crate::shell::close_overlay(window, cx);
        return;
    }
    if shell::waiting_entries(window, cx).next().is_none() {
        Activity::global(cx).update(cx, |a, cx| a.say("Nothing waiting for you", false, cx));
        return;
    }
    open(None, window, cx);
}

pub(crate) fn open_for_session(session_id: &str, window: &mut Window, cx: &mut App) {
    let key = data::session_asks(Workspace::get(cx).id(), session_id, cx)
        .next()
        .map(waiting::key);
    if let Some(key) = key {
        open(Some(key), window, cx);
    }
}
