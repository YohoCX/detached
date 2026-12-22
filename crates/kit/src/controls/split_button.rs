//! What is done most, and beside it a menu of what else can be done.

use std::rc::Rc;

use gpui_kit::{App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window};

use super::button::Joint;
use super::menu::Make;
use super::{Button, Menu, icon_button, menu_button};
use crate::basis::{Icon, row};
use crate::tokens::HAIR;

#[derive(IntoElement)]
pub struct SplitButton {
    main: Button,
    more: SharedString,
    make: Make,
}

/// `more` is the name of the menu's half, whose id is `(<that of main>, "more")`.
pub fn split_button(
    main: Button,
    more: impl Into<SharedString>,
    make: impl Fn(&mut App) -> Menu + 'static,
) -> SplitButton {
    SplitButton {
        main,
        more: more.into(),
        make: Rc::new(make),
    }
}

impl RenderOnce for SplitButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let more = icon_button((self.main.id().clone(), "more"), Icon::Down, self.more)
            .like(&self.main)
            .joint(Joint::Left);
        let make = self.make;
        row()
            .flex_none()
            .gap(HAIR)
            .child(self.main.joint(Joint::Right))
            .child(menu_button(more, move |cx| make(cx)))
    }
}
