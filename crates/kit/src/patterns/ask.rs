//! What waits for a person's word: what is asked, why, exactly what would be done, the answers.

use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};

use crate::basis::{
    Icon, code, column, fills, heading, raised, ring_inside, row, small, target, tiny, unfocused,
};
use crate::controls::{Button, tick};
use crate::theme::colors;
use crate::tokens::{radius, space, width};

#[derive(IntoElement)]
pub struct Ask {
    id: ElementId,
    title: SharedString,
    why: Option<SharedString>,
    exactly: Option<SharedString>,
    aside: Option<SharedString>,
    most: Option<Pixels>,
    parts: Vec<AnyElement>,
    choices: Vec<AnyElement>,
    answers: Vec<Button>,
}

pub fn ask(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Ask {
    Ask {
        id: id.into(),
        title: title.into(),
        why: None,
        exactly: None,
        aside: None,
        most: None,
        parts: Vec::new(),
        choices: Vec::new(),
        answers: Vec::new(),
    }
}

impl Ask {
    pub fn why(mut self, why: impl Into<SharedString>) -> Self {
        self.why = Some(why.into());
        self
    }

    /// The command or the change itself.
    pub fn exactly(mut self, exactly: impl Into<SharedString>) -> Self {
        self.exactly = Some(exactly.into());
        self
    }

    /// Its place among others that wait, at the end of the title.
    pub fn aside(mut self, aside: impl Into<SharedString>) -> Self {
        self.aside = Some(aside.into());
        self
    }

    /// Something of the caller's own before the choices.
    pub fn part(mut self, part: impl IntoElement) -> Self {
        self.parts.push(part.into_any_element());
        self
    }

    /// No higher than this: what is asked scrolls, the answers stay in sight.
    pub fn most(mut self, height: Pixels) -> Self {
        self.most = Some(height);
        self
    }

    /// The main answer comes first.
    pub fn answer(mut self, answer: Button) -> Self {
        self.answers.push(answer.once());
        self
    }
}

/// Choices of a question, or a field for one's own words.
impl ParentElement for Ask {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.choices.extend(elements);
    }
}

impl RenderOnce for Ask {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let title = row()
            .items_start()
            .justify_between()
            .child(heading(self.title.clone()).wraps())
            .children(self.aside.map(|a| div().flex_none().child(tiny(a).faint())));
        let words = column()
            .flex_none()
            .gap(space::XS / 2.)
            .child(title)
            .children(self.why.map(|why| small(why).dim().wraps()));
        let choices = (!self.choices.is_empty()).then(|| {
            column()
                .flex_none()
                .gap(space::XS / 2.)
                .mx(-space::SM)
                .children(self.choices)
        });
        let parts = self.parts.into_iter();
        let parts = parts.map(|part| div().flex_none().child(part));
        let body = column()
            .id("body")
            .flex_initial()
            .min_h_0()
            // Room for the choices, which reach out to the sides.
            .mx(-space::SM)
            .px(space::SM)
            .overflow_y_scroll()
            .gap(space::MD)
            .child(words)
            .children(self.exactly.map(|exactly| code(exactly).dim().wraps()))
            .children(parts)
            .children(choices);
        raised(cx)
            .id(self.id)
            .test_support()
            .role(Role::Group)
            .aria_label(self.title)
            .w_full()
            .gap(space::MD)
            .when_some(self.most, |d, most| d.max_h(most))
            .child(body)
            .when(!self.answers.is_empty(), |d| {
                let answers = self
                    .answers
                    .into_iter()
                    .map(|b| b.shrinks(width::menu_most()));
                d.child(row().flex_none().flex_wrap().children(answers))
            })
    }
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Choice {
    id: ElementId,
    label: SharedString,
    note: Option<SharedString>,
    digit: Option<usize>,
    many: bool,
    picked: bool,
    on_click: Option<Click>,
}

/// One of the answers a question offers.
pub fn choice(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Choice {
    Choice {
        id: id.into(),
        label: label.into(),
        note: None,
        digit: None,
        many: false,
        picked: false,
        on_click: None,
    }
}

impl Choice {
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// The key that picks it.
    pub fn digit(mut self, digit: usize) -> Self {
        self.digit = Some(digit);
        self
    }

    /// Others can be picked with it.
    pub fn many(mut self) -> Self {
        self.many = true;
        self
    }

    pub fn picked(mut self, picked: bool) -> Self {
        self.picked = picked;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Choice {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let (fill, over) = fills(self.picked, c);
        let mark = tick(self.picked.then_some(Icon::Check), c)
            .mt(space::XS / 2.)
            .map(|d| match self.many {
                true => d.rounded(radius::LETTER),
                false => d.rounded_full(),
            });
        let words = column()
            .flex_1()
            .gap_0()
            .child(small(self.label.clone()).strong().wraps())
            .children(self.note.clone().map(|note| small(note).dim().wraps()));
        unfocused(Base::new(self.id))
            .accessibility_label(self.label.clone())
            .role(if self.many {
                Role::CheckBox
            } else {
                Role::RadioButton
            })
            .selected(self.picked)
            .aria_toggled(self.picked.into())
            .when_some(self.note, |b, note| b.aria_description(note))
            .w_full()
            .items_start()
            .justify_start()
            .gap(space::SM)
            .px(space::SM)
            .py(space::XS)
            .rounded(radius::ROW)
            .text_left()
            .cursor_pointer()
            .when_some(fill, |b, fill| b.bg(fill))
            .hover(|s| s.bg(over))
            .focus_visible(|s| ring_inside(s, c))
            .child(target(None, Some(self.label.clone())))
            .child(mark)
            .child(words)
            .children(
                self.digit
                    .map(|n| div().flex_none().child(tiny(n.to_string()).faint())),
            )
            .when_some(self.on_click, |b, f| {
                let many = self.many;
                b.on_click(move |click, window, cx| {
                    if many || click.click_count() < 2 {
                        f(click, window, cx);
                    }
                })
            })
    }
}
