//! What waits for a person's word: what is asked, why, exactly what would be done, the answers.

use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};

use crate::basis::{Icon, body, code, column, raised, row, small};
use crate::controls::{Button, ring};
use crate::theme::colors;
use crate::tokens::{ICON, radius, space};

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
        let c = colors(cx);
        let words = column()
            .gap(space::XS)
            .child(body(self.title.clone()).strong().wraps())
            .children(self.why.map(|why| small(why).dim().wraps()));
        let exactly = self.exactly.map(|exactly| {
            div()
                .px(space::MD)
                .py(space::SM)
                .bg(c.sheet)
                .rounded(radius::SM)
                .child(code(exactly).wraps())
        });
        raised(cx)
            .id(self.id)
            .test_support()
            .role(Role::Group)
            .aria_label(self.title)
            .w_full()
            .gap(space::MD)
            .child(words)
            .children(exactly)
            .when(!self.choices.is_empty(), |d| {
                d.child(column().gap(space::XS).children(self.choices))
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
        let mark = div()
            .flex()
            .flex_none()
            .size(ICON)
            .mt(space::XS / 2.)
            .border_1()
            .map(|d| match self.many {
                true => d.rounded(radius::SM / 2.),
                false => d.rounded_full(),
            })
            .map(|d| match self.picked {
                true => d
                    .border_color(c.main)
                    .bg(c.main)
                    .text_color(c.on_main)
                    .child(Icon::Check),
                false => d.border_color(c.dim),
            });
        let words = column()
            .flex_1()
            .gap_0()
            .child(body(self.label.clone()).strong().wraps())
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
            .p(space::SM)
            .rounded(radius::SM)
            .text_left()
            .cursor_pointer()
            .when(self.picked, |b| b.bg(c.fill))
            .hover(|s| s.bg(c.fill))
            .focus_visible(|s| ring(s, c))
            .child(mark)
            .child(words)
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
