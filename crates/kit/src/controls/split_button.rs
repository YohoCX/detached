//! What is done most, and beside it a menu of what else can be done.

use std::rc::Rc;

use gpui_kit::{
    App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window,
    prelude::FluentBuilder,
};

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
    wide: bool,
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
        wide: false,
    }
}

impl SplitButton {
    /// Stretches the main half to fill the available width.
    pub fn wide(mut self) -> Self {
        self.wide = true;
        self
    }
}

impl RenderOnce for SplitButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let more = icon_button((self.main.id().clone(), "more"), Icon::Down, self.more)
            .like(&self.main)
            .joint(Joint::Left);
        let main = if self.wide {
            self.main.wide()
        } else {
            self.main
        };
        let make = self.make;
        row()
            .when(self.wide, |r| r.w_full())
            .when(!self.wide, |r| r.flex_none())
            .gap(HAIR)
            .child(main.joint(Joint::Right))
            .child(menu_button(more, move |cx| make(cx)))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{ElementId, TestAppContext};

    use super::*;
    use crate::controls::{button, item, menu};
    use crate::stage::{settle, stage};

    #[gpui_kit::test]
    fn one_half_acts_and_the_other_opens_what_else_there_is(cx: &mut TestAppContext) {
        let ran = Rc::new(RefCell::new(Vec::new()));
        let log = ran.clone();
        let mut cx = stage(cx, move |_, _| {
            let (merge, squash) = (log.clone(), log.clone());
            let main =
                button("merge", "Merge").on_click(move |_, _, _| merge.borrow_mut().push("merge"));
            split_button(main, "How to merge", move |_| {
                let squash = squash.clone();
                let act = move |_: &mut Window, _: &mut App| squash.borrow_mut().push("squash");
                menu().item(item("squash", "Squash and merge").on_click(act))
            })
        });
        let more: ElementId = (ElementId::from("merge"), "more").into();
        for id in ["merge".into(), more, "squash".into()] {
            cx.update(|w, cx| w.click(id, cx));
            settle(&mut cx);
        }
        assert_eq!(*ran.borrow(), ["merge", "squash"]);
    }
}
