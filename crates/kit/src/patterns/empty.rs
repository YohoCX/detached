//! A place with nothing in it yet: why, and the button that helps.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window,
};

use crate::basis::{column, small};
use crate::controls::Button;
use crate::tokens::space;

#[derive(IntoElement)]
pub struct Empty {
    id: Option<ElementId>,
    text: SharedString,
    button: Option<Button>,
}

pub fn empty(text: impl Into<SharedString>) -> Empty {
    Empty {
        id: None,
        text: text.into(),
        button: None,
    }
}

impl Empty {
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn button(mut self, button: Button) -> Self {
        self.button = Some(button);
        self
    }
}

impl RenderOnce for Empty {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let words = small(self.text.clone()).dim().wraps();
        let place = column()
            .w_full()
            .items_center()
            .text_center()
            .p(space::XL)
            .gap(space::MD)
            .child(words)
            .children(self.button);
        match self.id {
            Some(id) => (place.id(id).test_support())
                .aria_label(self.text)
                .into_any_element(),
            None => place.into_any_element(),
        }
    }
}
