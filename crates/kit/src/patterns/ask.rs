//! What waits for a person's word: what is asked, why, exactly what would be done, the answers.

use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window,
    prelude::FluentBuilder,
};

use crate::basis::{Icon, code, column, fills, heading, raised, ring_inside, row, small};
use crate::controls::{Button, tick};
use crate::theme::colors;
use crate::tokens::{radius, space};

#[derive(IntoElement)]
pub struct Ask {
    id: ElementId,
    title: SharedString,
    why: Option<SharedString>,
    exactly: Option<SharedString>,
    choices: Vec<AnyElement>,
    answers: Vec<Button>,
}

pub fn ask(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Ask {
    Ask {
        id: id.into(),
        title: title.into(),
        why: None,
        exactly: None,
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

    /// The main answer comes first.
    pub fn answer(mut self, answer: Button) -> Self {
        self.answers.push(answer);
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
        let words = column()
            .gap(space::XS / 2.)
            .child(heading(self.title.clone()).wraps())
            .children(self.why.map(|why| small(why).dim().wraps()));
        raised(cx)
            .id(self.id)
            .test_support()
            .role(Role::Group)
            .aria_label(self.title)
            .w_full()
            .gap(space::MD)
            .child(words)
            .children(self.exactly.map(|exactly| code(exactly).dim().wraps()))
            .when(!self.choices.is_empty(), |d| {
                d.child(
                    column()
                        .gap(space::XS / 2.)
                        .mx(-space::SM)
                        .children(self.choices),
                )
            })
            .when(!self.answers.is_empty(), |d| {
                d.child(row().flex_wrap().children(self.answers))
            })
    }
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Choice {
    id: ElementId,
    label: SharedString,
    note: Option<SharedString>,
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
            .children(self.note.map(|note| small(note).dim().wraps()));
        Base::new(self.id)
            .accessibility_label(self.label)
            .role(if self.many {
                Role::CheckBox
            } else {
                Role::RadioButton
            })
            .selected(self.picked)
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
            .child(mark)
            .child(words)
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
