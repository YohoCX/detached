//! Questions with choices, and room for one's own words. Several come one after another.

use detached_core::backend::Question;
use gpui_kit::{
    AnyElement, App, AppContext, Context, IntoElement, ParentElement, SharedString, Styled, Window,
};
use kernel::calls::AskAnswer;
use kernel::session::Answer;
use kit::Tone;
use kit::basis::{Icon, column, row, small};
use kit::controls::{button, field};
use kit::input::{InputEvent, InputState};
use kit::patterns::{Ask, choice};
use kit::tokens::{space, width};

use super::super::ChatView;
use super::{Asked, Choice};

impl Choice {
    fn typed(&self, cx: &App) -> Option<String> {
        let (input, _) = self.other.as_ref()?;
        let text = input.read(cx).value().trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    fn is_empty(&self, cx: &App) -> bool {
        self.options.is_empty() && self.typed(cx).is_none()
    }
}

impl ChatView {
    fn has_answer(&self, id: &str, q: usize, question: &Question, cx: &App) -> bool {
        let choice = self.picked.get(id).and_then(|c| c.get(q));
        choice.is_some_and(|c| !c.is_empty(cx))
            && self.question_error(id, q, question, cx).is_none()
    }

    pub(super) fn page(&self, id: &str, count: usize) -> usize {
        let page = self.pages.get(id).copied().unwrap_or(0);
        page.min(count.saturating_sub(1))
    }

    /// The next question without an answer after `page`, around the end.
    pub(super) fn next_question(
        &self,
        id: &str,
        questions: &[Question],
        page: usize,
        cx: &App,
    ) -> Option<usize> {
        (page + 1..questions.len())
            .chain(0..page)
            .find(|&q| !self.has_answer(id, q, &questions[q], cx))
    }

    fn turn_to(&self, id: &str, page: usize) -> impl Fn(&mut Window, &mut App) + use<> {
        let (me, id) = (self.me.clone(), id.to_owned());
        move |window, cx| {
            me.update(cx, |this, cx| {
                this.pages.insert(id.clone(), page);
                this.focus(window, cx);
                cx.notify();
            })
            .ok();
        }
    }

    pub(super) fn questions(
        &self,
        card: Ask,
        i: usize,
        asked: Asked<'_>,
        online: bool,
        cx: &App,
    ) -> Ask {
        let (id, count) = (asked.id, asked.questions.len());
        let page = self.page(id, count);
        let Some(question) = asked.questions.get(page) else {
            return card;
        };
        let several = count > 1;
        let card = match several {
            true => card
                .part(self.question_tabs(i, asked, page, cx))
                .part(small(question.question.clone()).strong().wraps()),
            false => card,
        };
        let card = card.children(self.question_choices((i, page), asked, question, online, cx));
        let input = self.picked.get(id).and_then(|c| c.get(page));
        let input = input.filter(|_| online).and_then(|c| c.other.as_ref());
        let fault = self.question_error(id, page, question, cx);
        let card = match input {
            Some((input, _)) => card.child(
                column()
                    .gap(space::XS)
                    .px(space::SM)
                    .pt(space::XS)
                    .child(field(
                        SharedString::from(format!("chat.other.input.{i}.{page}")),
                        input,
                        "Your answer",
                    ))
                    .children(fault.map(|why| small(why).tone(Tone::Bad).wraps())),
            ),
            None => card,
        };
        if !online {
            return card;
        }
        let next = self.next_question(id, asked.questions, page, cx);
        let (me, ask) = (self.me.clone(), id.to_owned());
        let go = match next {
            Some(next) => {
                let turn = self.turn_to(id, next);
                button(("chat.next", i), "Next").on_click(move |_, window, cx| turn(window, cx))
            }
            None => button(("chat.allow", i), "Send answer").on_click(move |_, window, cx| {
                me.update(cx, |this, cx| this.submit_questions(&ask, window, cx))
                    .ok();
            }),
        };
        let (me, ask) = (self.me.clone(), id.to_owned());
        let skip = button(("chat.deny", i), if several { "Skip all" } else { "Skip" })
            .quiet()
            .on_click(move |_, window, cx| {
                me.update(cx, |this, cx| {
                    let no = AskAnswer::Permission(Answer::Rejected);
                    Self::reply(&this.session, &ask, no, cx);
                    this.focus(window, cx);
                })
                .ok();
            });
        let any_fault = asked
            .questions
            .iter()
            .enumerate()
            .find_map(|(q, qu)| self.question_error(id, q, qu, cx));
        let off = match next {
            Some(_) => fault,
            None => any_fault.or_else(|| {
                (!self.has_answer(id, page, question, cx)).then_some("Pick an answer first")
            }),
        };
        card.answer(go.main().grey(off)).answer(skip)
    }

    fn question_tabs(&self, i: usize, asked: Asked<'_>, page: usize, cx: &App) -> AnyElement {
        let tabs = asked.questions.iter().enumerate().map(|(q, question)| {
            let name = match question.header.is_empty() {
                true => format!("{}", q + 1),
                false => question.header.clone(),
            };
            let turn = self.turn_to(asked.id, q);
            let tab = button(SharedString::from(format!("chat.page.{i}.{q}")), name)
                .quiet()
                .shrinks(width::tag())
                .toggles(q == page)
                .on_click(move |_, window, cx| turn(window, cx));
            match self.has_answer(asked.id, q, question, cx) {
                true => tab.icon(Icon::Check),
                false => tab,
            }
        });
        row()
            .flex_wrap()
            .gap(space::XS)
            .ml(-space::WORDS)
            .children(tabs)
            .into_any_element()
    }

    fn question_choices(
        &self,
        (i, q): (usize, usize),
        asked: Asked<'_>,
        question: &Question,
        online: bool,
        cx: &App,
    ) -> Vec<AnyElement> {
        let id = asked.id;
        let picked = self.picked.get(id).and_then(|c| c.get(q));
        let multi = question.multi;
        let next = self.next_question(id, asked.questions, q, cx);
        let options = question.options.iter().enumerate().map(|(o, option)| {
            let id_ = SharedString::from(format!("chat.option.{i}.{q}.{o}"));
            let line = choice(id_, option.label.clone())
                .picked(picked.is_some_and(|c| c.options.contains(&o)));
            let line = match option.description.is_empty() {
                true => line,
                false => line.note(option.description.clone()),
            };
            let line = if multi { line.many() } else { line };
            let line = if online && self.waiting_picks.digits && o < 9 {
                line.digit(o + 1)
            } else {
                line
            };
            let (me, ask) = (self.me.clone(), id.to_owned());
            match online {
                true => line.on_click(move |_, window, cx| {
                    me.update(cx, |this, cx| {
                        this.pick(&ask, q, o, multi, cx);
                        // One pick is the whole answer: the next question comes by itself.
                        if let Some(next) = next.filter(|_| !multi) {
                            this.pages.insert(ask.clone(), next);
                            this.focus(window, cx);
                        }
                    })
                    .ok();
                }),
                false => line,
            }
        });
        let own = online.then(|| {
            let (me, ask) = (self.me.clone(), id.to_owned());
            let line = choice(
                SharedString::from(format!("chat.other.{i}.{q}")),
                "In my own words",
            )
            .picked(picked.is_some_and(|c| c.other.is_some()));
            let line = if multi { line.many() } else { line };
            line.on_click(move |_, window, cx| {
                me.update(cx, |this, cx| this.edit_other(&ask, q, multi, window, cx))
                    .ok();
            })
        });
        options
            .chain(own)
            .map(IntoElement::into_any_element)
            .collect()
    }

    /// The questions with what was picked, once they are answered.
    pub(super) fn answered_questions(&self, asked: Asked<'_>, cx: &App) -> Vec<AnyElement> {
        let picked = self.picked.get(asked.id);
        let rows = asked.questions.iter().enumerate().map(|(q, question)| {
            let answer = asked.answers.get(&question.question).cloned();
            let answer = answer.or_else(|| {
                let choice = picked.filter(|_| asked.answer == Answer::Once)?.get(q)?;
                let picked = choice
                    .options
                    .iter()
                    .map(|&o| question.options[o].label.clone());
                Some(
                    picked
                        .chain(choice.typed(cx))
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            });
            column()
                .gap_0()
                .child(small(question.question.clone()).dim().wraps())
                .children(answer.filter(|a| !a.is_empty()).map(|a| small(a).wraps()))
                .into_any_element()
        });
        rows.collect()
    }

    pub(super) fn pick(
        &mut self,
        key: &str,
        q: usize,
        o: usize,
        multi: bool,
        cx: &mut Context<Self>,
    ) {
        let choice = self.choice(key, q);
        match choice.options.iter().position(|x| *x == o) {
            Some(at) if multi => _ = choice.options.remove(at),
            _ if multi => choice.options.push(o),
            _ => {
                choice.options = vec![o];
                choice.other = None;
            }
        }
        cx.notify();
    }

    fn edit_other(
        &mut self,
        key: &str,
        q: usize,
        multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choice = self.choice(key, q);
        if multi && choice.other.is_some() {
            choice.other = None;
            self.focus(window, cx);
            cx.notify();
            return;
        }
        if !multi {
            choice.options.clear();
        }
        let ask = key.to_owned();
        let (input, _) = choice.other.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Your answer"));
            let changed = cx.subscribe_in(
                &input,
                window,
                move |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.entered(&ask, q, window, cx),
                    _ => {}
                },
            );
            (input, changed)
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Enter in one's own words goes to the next question, or sends the answers.
    fn entered(&mut self, id: &str, q: usize, window: &mut Window, cx: &mut Context<Self>) {
        let choice = self.picked.get(id).and_then(|c| c.get(q));
        if choice.is_none_or(|c| c.typed(cx).is_none()) {
            return;
        }
        let Some(questions) = self.asked_questions(id, cx).map(<[Question]>::to_vec) else {
            return;
        };
        if questions
            .get(q)
            .is_some_and(|question| self.question_error(id, q, question, cx).is_some())
        {
            return;
        }
        match self.next_question(id, &questions, q, cx) {
            Some(next) => {
                self.pages.insert(id.to_owned(), next);
                self.focus(window, cx);
                cx.notify();
            }
            None => self.submit_questions(id, window, cx),
        }
    }
}
