//! A theme as a small picture of the window in its colors.

use gpui_kit::base::Radio;
use gpui_kit::{
    App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, relative,
};

use crate::basis::{column, focus_of, ring, target, tiny};
use crate::theme::{Colors, colors};
use crate::tokens::{HAIR, METER, RING, radius, space, theme_tile as size};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ThemeTile {
    id: ElementId,
    name: SharedString,
    of: Option<Colors>,
    picked: bool,
    on_click: Option<Click>,
}

/// `of` are the theme's own colors, or none while they are read.
pub fn theme_tile(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    of: Option<Colors>,
) -> ThemeTile {
    ThemeTile {
        id: id.into(),
        name: name.into(),
        of,
        picked: false,
        on_click: None,
    }
}

impl ThemeTile {
    pub fn picked(mut self, picked: bool) -> Self {
        self.picked = picked;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

fn picture(of: Colors) -> Div {
    let line = |w: f32| div().w(relative(w)).h(METER).rounded_full();
    let menu = column()
        .w(size::MENU)
        .flex_none()
        .gap(space::ICON)
        .p(space::SM)
        .child(line(0.9).bg(of.t1))
        .child(line(0.7).bg(of.t2))
        .child(line(0.8).bg(of.t2));
    let chat = column()
        .flex_1()
        .m(space::XS)
        .ml_0()
        .p(space::SM)
        .gap(space::ICON)
        .rounded(radius::LETTER)
        .bg(of.pane)
        .child(line(0.5).bg(of.t1))
        .child(line(0.8).bg(of.t2))
        .child(div().flex_1())
        .child(
            div()
                .self_end()
                .w(size::MENU / 2.)
                .h(space::SM)
                .rounded_full()
                .bg(of.pri),
        );
    div()
        .flex()
        .size_full()
        .rounded(radius::TILE)
        .overflow_hidden()
        .bg(of.bg)
        .child(menu)
        .child(chat)
}

impl RenderOnce for ThemeTile {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let focus = focus_of(&self.id, window, cx);
        let ring = ring(&focus, radius::TILE, window, cx);
        let around = |out: Pixels, line: Pixels| {
            div()
                .absolute()
                .inset(-out)
                .rounded(radius::TILE + out)
                .border(line)
        };
        let drawn = div()
            .relative()
            .w_full()
            .h(size::HIGH)
            .children(self.of.map(picture))
            .child(around(px(0.), HAIR).border_color(c.ring))
            .when(self.picked, |d| {
                d.child(around(2. * RING, RING).border_color(c.pri))
            });
        Radio::new(self.id)
            .accessibility_label(self.name.clone())
            .checked(self.picked)
            .track_focus(&focus)
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .min_w_0()
            .gap(space::ICON)
            .rounded(radius::TILE)
            .cursor_pointer()
            .text_color(if self.picked { c.t1 } else { c.t2 })
            .hover(|s| s.text_color(c.t1))
            .children(ring)
            .child(target(None, Some(self.name.clone())))
            .child(drawn)
            .child(tiny(self.name))
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
