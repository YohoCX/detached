use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use detached_core::backend::Question;
use gpui_kit::base::{SelectableText, TestSupportExt};
use gpui_kit::component::input::{Enter, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::session::Answer;
use kernel::waiting::{Entry, Kind as WaitingKind, Waiting};
use kernel::workspace::Workspace;

use super::{mission_peek::kbd_on_primary, waiting_hud};
use crate::shell::rails::section_label;
use crate::shell::{self, data};
use crate::{chat, waiting};
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer, size};
use ui::theme::{mono, scale, segment};
use ui::{self, Icon, Signal, space, text, theme};

use crate::sessions::attention;

pub(crate) const ID: &str = "popup.ask";

#[derive(Default)]
struct Response {
    options: BTreeSet<usize>,
    other: Option<(Entity<InputState>, Subscription)>,
}

enum SheetItem {
    Waiting(Entry),
    Attention(attention::MissionAttention),
}

impl SheetItem {
    fn key(&self, cx: &App) -> String {
        match self {
            Self::Waiting(entry) => waiting::key(entry),
            Self::Attention(attn) => attn.key(cx),
        }
    }
}

pub(super) struct AskSheet {
    native: bool,
    key: Option<String>,
    index: usize,
    active_question: Option<usize>,
    slide_gen: usize,
    picked: HashMap<String, BTreeMap<usize, Response>>,
    auto_close: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl AskSheet {
    pub(super) fn new(key: Option<String>, native: bool, cx: &mut Context<Self>) -> Self {
        let _subs = vec![
            crate::chat::observe_open(cx),
            cx.observe(&kernel::inbox::Messages::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify()),
        ];
        Self {
            native,
            key,
            index: 0,
            active_question: None,
            slide_gen: 0,
            picked: HashMap::new(),
            auto_close: None,
            _subs,
        }
    }

    fn items(&self, cx: &App) -> Vec<SheetItem> {
        let mut items: Vec<_> = Waiting::get(cx)
            .entries()
            .cloned()
            .map(SheetItem::Waiting)
            .collect();
        if !self.native {
            items.extend(attention::pending(cx).into_iter().map(SheetItem::Attention));
        }
        items
    }

    fn current(&self, items: &[SheetItem], cx: &App) -> Option<usize> {
        self.key
            .as_ref()
            .and_then(|key| items.iter().position(|item| item.key(cx) == *key))
            .or_else(|| (!items.is_empty()).then(|| self.index.min(items.len() - 1)))
    }

    fn selected(&self, cx: &App) -> Option<Entry> {
        let key = self.key.as_ref()?;
        Waiting::get(cx)
            .entries()
            .find(|entry| waiting::key(entry) == *key)
            .cloned()
    }

    fn answer_for(&self, id: &str, i: usize, q: &Question, cx: &App) -> Option<String> {
        let response = self.picked.get(id).and_then(|answers| answers.get(&i))?;
        let options = response
            .options
            .iter()
            .map(|&o| q.options[o].label.as_str());
        let typed = response
            .other
            .as_ref()
            .map(|(input, _)| input.read(cx).value());
        let parts = options
            .chain(typed.as_deref().map(str::trim).filter(|s| !s.is_empty()))
            .collect::<Vec<_>>();
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    fn answers(
        &self,
        id: &str,
        questions: &[Question],
        cx: &App,
    ) -> Option<BTreeMap<String, String>> {
        questions
            .iter()
            .enumerate()
            .map(|(i, q)| Some((q.question.clone(), self.answer_for(id, i, q, cx)?)))
            .collect()
    }

    fn current_question(&self, questions: &[Question]) -> Option<usize> {
        self.active_question
            .filter(|&i| questions.get(i).is_some_and(|q| !q.options.is_empty()))
            .or_else(|| questions.iter().position(|q| !q.options.is_empty()))
    }

    fn toggle_option(
        &mut self,
        id: String,
        i: usize,
        o: usize,
        multi: bool,
        cx: &mut Context<Self>,
    ) {
        self.active_question = Some(i);
        let picked = self.picked.entry(id).or_default().entry(i).or_default();
        if !multi {
            picked.options.clear();
            picked.other = None;
        }
        if !picked.options.remove(&o) {
            picked.options.insert(o);
        }
        cx.notify();
    }

    fn pick_option(&mut self, idx: usize, cx: &mut Context<Self>) -> bool {
        let Some(entry) = self.selected(cx) else {
            return false;
        };
        let WaitingKind::Ask {
            id,
            session,
            question: true,
            ..
        } = &entry.kind
        else {
            return false;
        };
        let Some((_, _, questions)) = session
            .upgrade()
            .and_then(|s| data::ask_item(s.read(cx), id))
        else {
            return false;
        };
        let Some(qi) = self.current_question(questions) else {
            return false;
        };
        let Some(q) = questions.get(qi).filter(|q| idx < q.options.len()) else {
            return false;
        };
        let multi = q.multi;
        let next = (!multi)
            .then(|| {
                (qi + 1..questions.len()).chain(0..qi).find(|&i| {
                    !questions[i].options.is_empty()
                        && self.answer_for(id, i, &questions[i], cx).is_none()
                })
            })
            .flatten();
        self.toggle_option(id.clone(), qi, idx, multi, cx);
        if let Some(next) = next {
            self.active_question = Some(next);
        }
        true
    }

    fn step_question(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(entry) = self.selected(cx) else {
            return false;
        };
        let WaitingKind::Ask {
            id,
            session,
            question: true,
            ..
        } = &entry.kind
        else {
            return false;
        };
        let Some((_, _, questions)) = session
            .upgrade()
            .and_then(|s| data::ask_item(s.read(cx), id))
        else {
            return false;
        };
        let candidates: Vec<usize> = questions
            .iter()
            .enumerate()
            .filter_map(|(i, q)| (!q.options.is_empty()).then_some(i))
            .collect();
        if candidates.len() <= 1 {
            return false;
        }
        let pos = self
            .current_question(questions)
            .and_then(|qi| candidates.iter().position(|&c| c == qi))
            .unwrap_or(0);
        let next = (pos as isize + delta).rem_euclid(candidates.len() as isize) as usize;
        self.active_question = Some(candidates[next]);
        cx.notify();
        true
    }

    fn question_fields(&self, id: &str, questions: &[Question], cx: &Context<Self>) -> AnyElement {
        let active_q = self.current_question(questions);
        div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .children(questions.iter().enumerate().map(|(i, q)| {
                let picked = self.picked.get(id).and_then(|answers| answers.get(&i));
                let multi = q.multi;
                let input = picked
                    .and_then(|r| r.other.as_ref())
                    .map(|(input, _)| input);
                let options = q.options.iter().enumerate().map(|(o, option)| {
                    let on = picked.is_some_and(|r| r.options.contains(&o));
                    let id = id.to_owned();
                    let key = (!self.native && active_q == Some(i) && o < 9)
                        .then(|| SharedString::from((o + 1).to_string()));
                    ui::option_chip(
                        SharedString::from(format!("ask.sheet.option.{i}.{o}")),
                        option,
                        on,
                        multi,
                        key,
                        cx,
                    )
                    .test_support()
                    .on_hint_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_option(id.clone(), i, o, multi, cx);
                    }))
                });
                let listed = q.options.iter().any(|o| !o.description.is_empty());
                let chips = div()
                    .flex()
                    .flex_wrap()
                    .gap(space::SM)
                    .children(options)
                    .when(!self.native && input.is_none(), |row| {
                        let id = id.to_owned();
                        row.child(
                            ui::quiet_button(("ask.sheet.other", i), "Other…", cx)
                                .test_support()
                                .map(|b| match listed {
                                    true => b.w_full().py(space::SM).rounded(ui::radius::ITEM),
                                    false => b.h(segment::height()).rounded(ui::radius::PILL),
                                })
                                .bg(theme(cx).card_inset)
                                .on_hint_click(cx.listener(move |this, _, window, cx| {
                                    let picked = this
                                        .picked
                                        .entry(id.clone())
                                        .or_default()
                                        .entry(i)
                                        .or_default();
                                    if !multi {
                                        picked.options.clear();
                                    }
                                    let input = cx.new(|cx| {
                                        InputState::new(window, cx).placeholder("Type your answer…")
                                    });
                                    let sub = cx
                                        .subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
                                    input.update(cx, |input, cx| input.focus(window, cx));
                                    picked.other = Some((input, sub));
                                    cx.notify();
                                })),
                        )
                    });
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .child(q.question.clone())
                    .child(chips)
                    .when_some(input, |row, input| {
                        row.child(
                            div()
                                .id(("ask.sheet.input", i))
                                .test_support()
                                .capture_action(cx.listener(|this, _: &Enter, w, cx| {
                                    cx.stop_propagation();
                                    if let Some(entry) = this.selected(cx) {
                                        this.act_allow(&entry, w, cx);
                                    }
                                }))
                                .child(ui::input(input, cx).aria_label("Your answer")),
                        )
                    })
            }))
            .into_any_element()
    }

    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_question = None;
        self.slide_gen += 1;
        if !self.native
            && Waiting::get(cx).entries().next().is_none()
            && attention::pending(cx).is_empty()
        {
            self.auto_close = Some(cx.spawn_in(window, async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(450))
                    .await;
                cx.update(|w, cx| {
                    if shell::overlay_active(w, cx).as_deref() == Some(ID)
                        && Waiting::get(cx).entries().next().is_none()
                        && attention::pending(cx).is_empty()
                    {
                        shell::close_overlay(w, cx);
                    }
                })
                .ok();
            }));
        }
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let items = self.items(cx);
        if let Some(i) = self.current(&items, cx).filter(|_| items.len() > 1) {
            self.index = (i as isize + delta).rem_euclid(items.len() as isize) as usize;
            self.key = Some(items[self.index].key(cx));
            self.active_question = None;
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
            WaitingKind::Ask { id, session, .. } => {
                let Some((_, _, questions)) = session
                    .upgrade()
                    .and_then(|s| data::ask_item(s.read(cx), id))
                else {
                    return;
                };
                if self.native && questions.iter().any(|q| q.options.is_empty()) {
                    waiting_hud::open_sheet(Some(waiting::key(entry)), cx);
                } else if let Some(answers) = self.answers(id, questions, cx)
                    && data::answer_questions(entry, answers, cx)
                {
                    self.picked.remove(id);
                    self.advance(window, cx);
                }
            }
            WaitingKind::Fix { .. } => data::act_on_fix(entry, true, cx),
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
        }
    }

    fn handle_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &e.keystroke.modifiers;
        let is_question =
            |entry: &Entry| matches!(entry.kind, WaitingKind::Ask { question: true, .. });
        let secondary_only =
            m.secondary(cx) && !m.alt && !m.shift && !m.function && (m.control ^ m.platform);
        if e.keystroke.key == "enter" && secondary_only {
            if let Some(entry) = self.selected(cx).filter(is_question) {
                self.act_allow(&entry, window, cx);
                return true;
            }
            return false;
        }
        let other_focused = self
            .picked
            .values()
            .flat_map(|answers| answers.values())
            .any(|r| {
                r.other
                    .as_ref()
                    .is_some_and(|(input, _)| input.read(cx).focus_handle(cx).is_focused(window))
            });
        if !other_focused && m.control && !m.alt && !m.platform && !m.shift {
            return match e.keystroke.key.as_str() {
                "p" => {
                    if !self.step_question(-1, cx) {
                        self.step(-1, cx);
                    }
                    true
                }
                "n" => {
                    if !self.step_question(1, cx) {
                        self.step(1, cx);
                    }
                    true
                }
                _ => false,
            };
        }
        if m.control || m.alt || m.platform || other_focused {
            return false;
        }
        match e.keystroke.key.as_str() {
            "a" => {
                if let Some(entry) = self.selected(cx).filter(|e| !is_question(e)) {
                    self.act_allow(&entry, window, cx);
                    true
                } else {
                    false
                }
            }
            "enter" if !m.shift => {
                if let Some(entry) = self.selected(cx).filter(is_question) {
                    self.act_allow(&entry, window, cx);
                    true
                } else {
                    false
                }
            }
            k if !m.shift && k.len() == 1 && matches!(k.as_bytes()[0], b'1'..=b'9') => {
                self.pick_option((k.as_bytes()[0] - b'1') as usize, cx)
            }
            "w" => {
                if let Some(entry) = self.selected(cx) {
                    self.act_always(&entry, window, cx);
                }
                true
            }
            "d" => {
                if let Some(entry) = self.selected(cx) {
                    self.act_deny(&entry, window, cx);
                }
                true
            }
            "up" | "k" => self.step_question(-1, cx),
            "down" | "j" => self.step_question(1, cx),
            "left" => {
                self.step(-1, cx);
                true
            }
            "right" => {
                self.step(1, cx);
                true
            }
            _ => false,
        }
    }

    fn render_header(&self, me: Entity<Self>, cx: &App) -> AnyElement {
        let t = theme(cx);
        let items = self.items(cx);
        let count = items.len();
        let (dot, kicker, tag) = match self.current(&items, cx) {
            Some(idx) => {
                let (label, signal) = match &items[idx] {
                    SheetItem::Waiting(entry) => {
                        let (label, _, signal) = waiting::label(entry, cx);
                        (label, signal)
                    }
                    SheetItem::Attention(attn) => attn.label(),
                };
                let kicker = if self.native {
                    format!("Needs you · {count}")
                } else {
                    format!("Needs you · {} of {count}", idx + 1)
                };
                (signal, kicker, label)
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
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(space::MD)
                    .child(ui::signal_dot(dot, cx))
                    .child(
                        div()
                            .id("ask.sheet.kicker")
                            .test_support()
                            .aria_label(kicker.clone())
                            .min_w_0()
                            .truncate()
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(kicker),
                    )
                    .when(!self.native, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(tag),
                        )
                    }),
            )
            .when(count > 1, |h| {
                h.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .child(
                            ui::quiet_button("ask.sheet.prev", "←", cx)
                                .test_support()
                                .h(segment::height())
                                .on_hint_click(move |_, _, cx| {
                                    prev_me.update(cx, |v, cx| v.step(-1, cx));
                                }),
                        )
                        .child(
                            ui::quiet_button("ask.sheet.next", "→", cx)
                                .test_support()
                                .h(segment::height())
                                .on_hint_click(move |_, _, cx| {
                                    next_me.update(cx, |v, cx| v.step(1, cx));
                                }),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_card(
        &self,
        entry: &Entry,
        padding: Pixels,
        cx: &Context<Self>,
    ) -> (AnyElement, AnyElement, Option<String>, bool) {
        let t = theme(cx);
        let (title, _, _) = waiting::label(entry, cx);
        let meta = waiting::detail(entry, cx);
        let mut scope = None;
        let mut always = false;
        let mut can_submit = true;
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
                    if let Some((tool, rule, questions)) = data::ask_item(s, id) {
                        if *question {
                            secondary = "Skip";
                            let handoff =
                                self.native && questions.iter().any(|q| q.options.is_empty());
                            primary = if handoff {
                                "Answer in Detached"
                            } else {
                                "Send answer"
                            };
                            can_submit = handoff || self.answers(id, questions, cx).is_some();
                            detail = detail.child(self.question_fields(id, questions, cx));
                        } else {
                            let rule = rule.or_else(|| s.ask_rule(id));
                            always = rule.is_some();
                            can_submit = !data::council_blocked(tool);
                            primary = "Allow once";
                            secondary = "Deny";
                            scope = rule.map(|rule| format!("Always allows {rule}."));
                            let diff = chat::ask_diff_in(tool, Some(&entry.repo));
                            let command = diff
                                .as_deref()
                                .map(chat::diff_text)
                                .or_else(|| chat::ask_input(tool).map(|(text, _)| text))
                                .or_else(|| chat::tool_title_in(tool, Some(&entry.repo), None))
                                .unwrap_or_default();
                            let body = match &diff {
                                Some(lines) => chat::render_diff(lines, cx).into_any_element(),
                                None => SelectableText::new("ask.sheet.cmdText", command.clone())
                                    .into_any_element(),
                            };
                            detail = detail
                                .child(section_label("Whole command / action", cx))
                                .child(
                                    ui::card_inset(div(), cx)
                                        .id("ask.sheet.command")
                                        .test_support()
                                        .aria_label(command)
                                        .max_h(space::PAGE * 6.)
                                        .overflow_y_scroll()
                                        .px(space::MD)
                                        .py(space::SM)
                                        .font_family(mono(cx))
                                        .text_size(text::small())
                                        .child(body),
                                );
                        }
                    }
                }
            }
            WaitingKind::Fix { review, .. } => {
                can_submit = review.mergeable;
                primary = "Merge fix";
                secondary = "Dismiss fix";
                detail = detail.child(format!("Fix branch · {}", review.branch));
            }
        }
        let online = entry
            .scope
            .as_ref()
            .is_none_or(|id| chat::route(id, cx).is_some_and(|scope| scope.is_connected()));
        can_submit &= online;
        always &= online;
        let merge_available =
            !matches!(&entry.kind, WaitingKind::Fix { review, .. } if !review.mergeable);
        let main_block = ui::card(div(), cx)
            .id("ask.sheet.card")
            .test_support()
            .aria_label(format!("{title} · {meta}"))
            .flex()
            .flex_col()
            .gap(space::SM)
            .p(padding)
            .child(
                div()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .when(waiting::has_remote(cx), |d| {
                        d.child(waiting::machine_pill("ask.sheet.machine", entry, cx))
                    }),
            )
            .child(
                div()
                    .text_size(text::label())
                    .font_family(mono(cx))
                    .text_color(t.muted)
                    .child(meta),
            )
            .child(detail);
        let (deny, allow, permit, open) =
            (entry.clone(), entry.clone(), entry.clone(), entry.clone());
        let foot_right = div()
            .flex()
            .flex_wrap()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_end()
            .gap(space::SM)
            .when(!self.native, |d| {
                let label = if matches!(&entry.kind, WaitingKind::Fix { .. }) {
                    "Diff"
                } else {
                    "Open"
                };
                d.child(
                    ui::quiet_button("ask.sheet.open", label, cx)
                        .test_support()
                        .h(segment::height())
                        .on_hint_click(move |_, w, cx| {
                            shell::close_overlay(w, cx);
                            waiting::open(&open, cx);
                        }),
                )
            })
            .child(
                ui::quiet_button("ask.sheet.deny", secondary, cx)
                    .test_support()
                    .aria_label(secondary)
                    .h(segment::height())
                    .gap(space::XS)
                    .when(online, |b| {
                        b.on_hint_click(
                            cx.listener(move |this, _, w, cx| this.act_deny(&deny, w, cx)),
                        )
                    })
                    .when(!self.native, |b| b.child(ui::kbd("D", cx))),
            )
            .when(always, |d| {
                d.child(
                    ui::quiet_button("ask.sheet.always", "Always allow", cx)
                        .test_support()
                        .aria_label("Always allow")
                        .h(segment::height())
                        .gap(space::XS)
                        .on_hint_click(
                            cx.listener(move |this, _, w, cx| this.act_always(&permit, w, cx)),
                        )
                        .when(!self.native, |b| b.child(ui::kbd("W", cx))),
                )
            })
            .when(merge_available, |d| {
                let primary_key = if matches!(entry.kind, WaitingKind::Ask { question: true, .. }) {
                    "↵"
                } else {
                    "A"
                };
                let button = ui::primary_button("ask.sheet.allow", primary, cx)
                    .aria_label(primary)
                    .h(segment::height())
                    .px(space::LG)
                    .gap(space::XS)
                    .when(can_submit, |b| {
                        b.on_hint_click(
                            cx.listener(move |this, _, w, cx| this.act_allow(&allow, w, cx)),
                        )
                    })
                    .when(!can_submit, |b| b.opacity(0.5).cursor_default())
                    .when(!self.native, |b| b.child(kbd_on_primary(primary_key, cx)));
                d.child(ui::disabled(button, !can_submit).test_support())
            });
        (
            main_block.into_any_element(),
            foot_right.into_any_element(),
            scope,
            always,
        )
    }
}

impl Render for AskSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let items = self.items(cx);
        let padding = if self.native { space::MD } else { space::XL };
        let Some(index) = self.current(&items, cx) else {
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
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child("Queue clear"),
                            )
                            .child(
                                div()
                                    .text_size(text::small())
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
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child("0 waiting"),
                        )
                        .child(
                            ui::primary_button("ask.sheet.done", "Done", cx)
                                .test_support()
                                .h(segment::height())
                                .px(space::LG)
                                .on_hint_click(|_, w, cx| crate::shell::close_overlay(w, cx)),
                        ),
                )
                .into_any_element();
        };

        self.index = index;
        let next_key = Some(items[index].key(cx));
        if self.key != next_key {
            self.active_question = None;
        }
        self.key = next_key;
        self.auto_close = None;

        let (body, foot_right, always) = match &items[index] {
            SheetItem::Attention(attn) => {
                let content = ui::appear(
                    ("ask.slide", self.slide_gen),
                    div()
                        .id("ask.sheet.scroll")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(padding)
                        .gap(space::SM)
                        .child(section_label(
                            attention::mission_name(&attn.scope, &attn.session, cx),
                            cx,
                        ))
                        .child(attn.row(cx)),
                    4.,
                    ui::motion::FAST,
                );
                (content, div().into_any_element(), false)
            }
            SheetItem::Waiting(entry) => {
                let (card, foot_right, scope, always) = self.render_card(entry, padding, cx);

                let owner = waiting::owner(entry, cx);
                let workspace = data::workspace_label_in(
                    entry.scope.as_ref(),
                    owner.as_ref().map(|(ws, _)| ws.as_str()),
                    cx,
                );
                let session = match &entry.kind {
                    WaitingKind::Ask { session, .. } => session.upgrade(),
                    _ => None,
                };
                let cwd = session
                    .as_ref()
                    .map_or(&entry.repo, |session| &session.read(cx).spec.repo)
                    .clone();
                let checkout = data::checkout_label_in(entry.scope.as_ref(), &cwd, cx);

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
                            .p(padding)
                            .child(section_label("Workspace", cx))
                            .child(
                                div()
                                    .truncate()
                                    .font_family(mono(cx))
                                    .text_size(text::label())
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
                            .p(padding)
                            .tooltip(move |window, cx| Tooltip::new(cwd.clone()).build(window, cx))
                            .child(section_label("Checkout", cx))
                            .child(
                                div()
                                    .truncate()
                                    .font_family(mono(cx))
                                    .text_size(text::label())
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
                        .p(padding)
                        .child(section_label("What \"Always\" allows", cx))
                        .child(div().text_size(text::small()).text_color(t.fg).child(scope))
                });

                let content = ui::appear(
                    ("ask.slide", self.slide_gen),
                    div()
                        .id("ask.sheet.scroll")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(padding)
                        .gap(space::MD)
                        .child(card)
                        .child(meta_grid)
                        .children(always_card),
                    4.,
                    ui::motion::FAST,
                );
                (content, foot_right, always)
            }
        };

        let sheet_w =
            size::SHEET.min((window.viewport_size().width - space::XL * 2.).max(space::PAGE * 8.));
        let show_esc = !self.native && !always && sheet_w >= scale(size::SHEET);

        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .when(!show_esc, |d| d.justify_end())
            .when(show_esc, |d| d.justify_between())
            .gap(space::MD)
            .px(padding)
            .py(space::MD)
            .border_t_1()
            .border_color(t.line)
            .bg(t.card)
            .when(show_esc, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(ui::kbd("Esc", cx))
                        .child("close"),
                )
            })
            .child(foot_right);

        div()
            .id("ask.sheet")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when(self.native, |d| {
                let key = self.key.clone();
                d.size_full()
                    .bg(t.panel_bg)
                    .text_color(t.fg)
                    .text_size(text::body())
                    .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.defer(waiting_hud::dismiss);
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        div()
                            .id("waiting.hud.header")
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(space::SM)
                            .p(space::MD)
                            .overflow_hidden()
                            .child(self.render_header(cx.entity(), cx))
                            .child(
                                ui::titled(
                                    ui::quiet_button("waiting.hud.open", "Open", cx),
                                    "Open Detached",
                                )
                                .test_support()
                                .on_hint_click(move |_, _, cx| {
                                    waiting_hud::open_sheet(key.clone(), cx);
                                }),
                            )
                            .child(
                                ui::icon_button("waiting.hud.close", Icon::Close, cx)
                                    .test_support()
                                    .aria_label("Hide Needs you")
                                    .on_hint_click(|_, _, cx| cx.defer(waiting_hud::dismiss)),
                            ),
                    )
            })
            .child(body)
            .child(footer)
            .into_any_element()
    }
}

pub(crate) fn open(key: Option<String>, window: &mut Window, cx: &mut App) {
    if let Some(key) = &key
        && !Waiting::get(cx).entries().any(|e| waiting::key(e) == *key)
        && !attention::pending(cx).iter().any(|a| a.key(cx) == *key)
    {
        return;
    }
    let view = cx.new(|cx| AskSheet::new(key, false, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let key_view = view.clone();
    let layer = Layer::new(ID, "Needs you", Kind::sheet(size::SHEET), move |_, _| {
        body_view.clone().into_any_element()
    })
    .fixed()
    .watch(&view)
    .header(move |_, cx| header_view.read(cx).render_header(header_view.clone(), cx))
    .on_key(move |e, w, cx| key_view.update(cx, |v, cx| v.handle_key(e, w, cx)));
    crate::shell::open_overlay(layer, window, cx);
}

pub(crate) fn toggle(window: &mut Window, cx: &mut App) {
    if crate::shell::overlay_active(window, cx).as_deref() == Some(ID) {
        crate::shell::close_overlay(window, cx);
        return;
    }
    if Waiting::get(cx).entries().next().is_none() && attention::pending(cx).is_empty() {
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
