//! A place with nothing in it yet: why, and the button that helps.

use gpui_kit::{App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window};

use crate::basis::{column, small};
use crate::controls::Button;
use crate::tokens::space;

#[derive(IntoElement)]
pub struct Empty {
    text: SharedString,
    button: Option<Button>,
}

pub fn empty(text: impl Into<SharedString>) -> Empty {
    Empty {
        text: text.into(),
        button: None,
    }
}

impl Empty {
    pub fn button(mut self, button: Button) -> Self {
        self.button = Some(button);
        self
    }
}

impl RenderOnce for Empty {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        column()
            .w_full()
            .items_center()
            .text_center()
            .p(space::XL)
            .gap(space::MD)
            .child(small(self.text).dim().wraps())
            .children(self.button)
    }
}
