use detached_core::backend::Question;
use gpui_kit::base::{Button, ObservedElement, TestSupportExt};
use gpui_kit::component::input::{Enter, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, ClickEvent, Div, Entity, InteractiveElement, ParentElement, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, transparent_black,
};
use kernel::session::Answer;
use ui::key_hints::HintClick;
use ui::theme::{chat as size, control};
use ui::{self, Icon, radius, space, text, theme};

use super::super::ChatView;
use super::Choice;

pub(super) struct QuestionState {
    pub(super) interactive: bool,
    pub(super) complete: bool,
    pub(super) paged: bool,
    pub(super) page: usize,
    pub(super) next: Option<usize>,
    pub(super) answered_count: usize,
}

fn is_answered(choices: Option<&[Choice]>, q: usize, cx: &App) -> bool {
    choices.and_then(|c| c.get(q)).is_some_and(|c| {
        let typed = c.other.as_ref().map(|(input, _)| input.read(cx).value());
        !c.options.is_empty() || typed.is_some_and(|t| !t.trim().is_empty())
    })
}

impl ChatView {
    pub(super) fn question_state(
        &self,
        id: &str,
        open: bool,
        questions: &[Question],
        cx: &App,
    ) -> QuestionState {
        let interactive = open && crate::chat::connected(self.session.read(cx), cx);
        let complete = interactive && self.answers(id, questions, cx).is_some();
        let last = questions.len().saturating_sub(1);
        let paged = open && last > 0;
        let page = self.pages.get(id).copied().unwrap_or(0).min(last);
        let choices = self.picked.get(id).map(Vec::as_slice);
        let next = (page + 1..=last)
            .chain(0..page)
            .find(|&q| !is_answered(choices, q, cx));
        let answered_count = (0..questions.len())
            .filter(|&q| is_answered(choices, q, cx))
            .count();
        QuestionState {
            interactive,
            complete,
            paged,
            page,
            next,
            answered_count,
        }
    }

    pub(super) fn ask_page_tabs(
        &self,
        (i, id): (usize, &str),
        questions: &[Question],
        qs: &QuestionState,
        cx: &App,
    ) -> Option<Div> {
        let t = theme(cx);
        let choices = self.picked.get(id).map(Vec::as_slice);
        let turn = |q: usize| {
            let (me, ask_id) = (self.me.clone(), id.to_string());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                me.update(cx, |v, cx| {
                    v.pages.insert(ask_id.clone(), q);
                    v.ask_needs_answer = None;
                    cx.notify();
                })
                .ok();
            }
        };
        qs.paged.then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(space::XS)
                .children(questions.iter().enumerate().map(|(q, question)| {
                    let label = match question.header.is_empty() {
                        true => format!("{}", q + 1),
                        false => question.header.clone(),
                    };
                    let tab_id = SharedString::from(format!("chat.page.{i}.{q}"));
                    ui::pill_capped(tab_id, label.clone(), size::page_tab_max())
                        .px(space::MD)
                        .rounded(radius::ITEM)
                        .border_color(transparent_black())
                        .text_color(t.muted)
                        .hover(|s| s.bg(t.hover).text_color(t.fg))
                        .role(Role::Tab)
                        .aria_label(SharedString::from(label))
                        .aria_toggled((q == qs.page).into())
                        .test_support()
                        .gap(space::XS)
                        .when(q == qs.page, |b| b.bg(t.active_bg).text_color(t.fg))
                        .when(is_answered(choices, q, cx), |b| {
                            b.child(ui::icon_slot(Icon::Check.size(control::SMALL_ICON)))
                        })
                        .on_hint_click(turn(q))
                }))
        })
    }

    pub(super) fn ask_question_rows(
        &self,
        ask: (usize, &str),
        answer: Answer,
        questions: &[Question],
        qs: &QuestionState,
        cx: &App,
    ) -> Vec<Div> {
        questions
            .iter()
            .enumerate()
            .filter(|&(q, _)| !qs.paged || q == qs.page)
            .map(|(q, question)| self.ask_question_row(ask, q, question, answer, qs, cx))
            .collect()
    }

    fn ask_question_row(
        &self,
        (i, id): (usize, &str),
        q: usize,
        question: &Question,
        answer: Answer,
        qs: &QuestionState,
        cx: &App,
    ) -> Div {
        let t = theme(cx);
        let open = answer == Answer::Waiting;
        let choice = self.picked.get(id).and_then(|choices| choices.get(q));
        let input = choice
            .and_then(|c| c.other.as_ref())
            .map(|(input, _)| input);
        let options = question.options.iter().enumerate().map(|(o, c)| {
            let on = choice.is_some_and(|c| c.options.contains(&o));
            let (me, multi, ask_id) = (self.me.clone(), question.multi, id.to_string());
            let next = qs.next;
            crate::util::option_chip(
                SharedString::from(format!("chat.option.{i}.{q}.{o}")),
                c,
                on,
                multi,
                None,
                cx,
            )
            .test_support()
            .when(qs.interactive, |b| {
                b.on_hint_click(move |_, _, cx| {
                    me.update(cx, |v, cx| {
                        v.pick(&ask_id, q, o, multi, cx);
                        if let Some(next) = next.filter(|_| !multi) {
                            v.pages.insert(ask_id.clone(), next);
                        }
                    })
                    .ok();
                })
            })
        });
        let listed = question.options.iter().any(|o| !o.description.is_empty());
        let other = qs.interactive.then(|| {
            self.ask_other_button((i, id), q, question.multi, listed, input.is_some(), cx)
        });
        let field = input
            .filter(|_| open)
            .map(|input| self.ask_other_field((i, id), q, input, qs.next, cx));
        let answered = input
            .filter(|_| answer == Answer::Once)
            .map(|input| input.read(cx).value())
            .filter(|value| !value.trim().is_empty())
            .map(|value| {
                div()
                    .text_color(t.muted)
                    .child(format!("Other: {}", value.trim()))
            });
        div()
            .flex()
            .flex_col()
            .gap(space::SM)
            .when(!qs.paged && !question.header.is_empty(), |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("chat.question.header.{i}.{q}")))
                        .test_support()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(question.header.clone()),
                )
            })
            .child(div().child(question.question.clone()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space::SM)
                    .children(options)
                    .children(other),
            )
            .children(field)
            .children(answered)
    }

    fn ask_other_button(
        &self,
        (i, id): (usize, &str),
        q: usize,
        multi: bool,
        listed: bool,
        has_input: bool,
        cx: &App,
    ) -> Button {
        let t = theme(cx);
        let (me, ask_id) = (self.me.clone(), id.to_string());
        let button = Button::new(SharedString::from(format!("chat.other.{i}.{q}")))
            .accessibility_label("Other…")
            .aria_expanded(has_input)
            .justify_start()
            .px(space::MD)
            .map(|b| match listed {
                true => b.w_full().py(space::SM).rounded(radius::ITEM),
                false => b.py(space::XS).rounded(radius::PILL),
            })
            .text_size(text::small())
            .bg(t.card_inset)
            .when(has_input, |d| {
                d.bg(t.active_bg).shadow(vec![ui::marker(cx)])
            })
            .hover(|s| s.bg(t.hover))
            .child("Other…");
        ui::key_hints::hint_button(button, "Other…", true, move |_, window, cx| {
            me.update(cx, |this, cx| {
                this.edit_other(&ask_id, q, multi, window, cx)
            })
            .ok();
        })
    }

    fn ask_other_field(
        &self,
        (i, id): (usize, &str),
        q: usize,
        input: &Entity<InputState>,
        next: Option<usize>,
        cx: &App,
    ) -> ObservedElement<Stateful<Div>> {
        let (me, input_state, ask_id) = (self.me.clone(), input.clone(), id.to_string());
        div()
            .id(SharedString::from(format!("chat.other.input.{i}.{q}")))
            .test_support()
            .capture_action(move |_: &Enter, window, cx| {
                cx.stop_propagation();
                if !input_state.read(cx).value().trim().is_empty() {
                    me.update(cx, |this, cx| match next {
                        Some(q) => {
                            this.pages.insert(ask_id.clone(), q);
                            cx.notify();
                        }
                        None => this.submit_questions(&ask_id, window, cx),
                    })
                    .ok();
                }
            })
            .child(ui::input(input, cx).aria_label("Your answer"))
    }

    pub(super) fn ask_hint(
        &self,
        (i, id): (usize, &str),
        qs: &QuestionState,
        cx: &App,
    ) -> Option<ObservedElement<Stateful<Div>>> {
        let t = theme(cx);
        let choices = self.picked.get(id).map(Vec::as_slice);
        (qs.paged && qs.interactive)
            .then(|| {
                if !is_answered(choices, qs.page, cx)
                    && self.ask_needs_answer.as_deref() == Some(id)
                {
                    Some((
                        t.warning,
                        SharedString::from("Choose an option or enter an answer to continue."),
                    ))
                } else if qs.answered_count > 0 {
                    let unit = if qs.answered_count == 1 {
                        "answer"
                    } else {
                        "answers"
                    };
                    Some((
                        t.muted,
                        SharedString::from(format!(
                            "Skip all discards {} entered {unit}.",
                            qs.answered_count
                        )),
                    ))
                } else {
                    None
                }
            })
            .flatten()
            .map(|(color, text)| {
                let tip = text.clone();
                div()
                    .id(("chat.ask.hint", i))
                    .test_support()
                    .aria_label(text.clone())
                    .h(size::ask_hint())
                    .flex()
                    .items_center()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(color)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(text)
            })
    }
}
