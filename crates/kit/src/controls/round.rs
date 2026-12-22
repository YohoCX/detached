//! Round buttons beside a message: quiet ones, and the one that sends it.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::{brighter, pressed, ring, tip};
use crate::basis::{Icon, glint, glossy, lit, orbit};
use crate::theme::colors;
use crate::tokens::{LONE, STOP, height, radius};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Where a message is on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Nothing is written.
    Empty,
    Ready,
    /// The agent works; the button stops it.
    Works,
}

#[derive(IntoElement)]
pub struct Send {
    id: ElementId,
    turn: Turn,
    on_click: Option<Click>,
}

pub fn send(id: impl Into<ElementId>, turn: Turn) -> Send {
    Send {
        id: id.into(),
        turn,
        on_click: None,
    }
}

impl Send {
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Send {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let size = height::send();
        let name = if self.turn == Turn::Works {
            "Stop"
        } else {
            "Send"
        };
        let (under, ink) = match self.turn {
            Turn::Ready => (c.main, c.on_main),
            Turn::Works => (c.fill, c.ink),
            Turn::Empty => (c.fill, c.dim.opacity(0.6)),
        };
        let at = move |up: f32| lit(brighter(under, up), 0.035);
        Base::new(self.id)
            .accessibility_label(name)
            .disabled(self.turn == Turn::Empty)
            .relative()
            .flex_none()
            .size(size)
            .rounded_full()
            .text_color(ink)
            .map(|b| match self.turn {
                Turn::Ready => glossy(b, c),
                _ => b.bg(at(0.)).shadow(vec![glint(0.08)]),
            })
            .when(self.turn != Turn::Empty, |b| {
                b.cursor_pointer()
                    .hover(move |s| s.bg(at(0.04)))
                    .active(move |s| s.bg(at(-0.05)).shadow(vec![pressed()]))
            })
            .focus_visible(|s| ring(s, c))
            .map(|b| match self.turn {
                Turn::Works => b
                    .child(div().size(STOP).rounded(radius::XS).bg(ink))
                    .child(div().absolute().inset_0().child(orbit(size, c.main))),
                _ => b.child(Icon::Send.size(LONE)),
            })
            .tooltip(tip(name))
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}

#[derive(IntoElement)]
pub struct Round {
    id: ElementId,
    icon: Icon,
    name: SharedString,
    on_click: Option<Click>,
}

/// A line drawing that gets a ground only under the pointer.
pub fn round_button(id: impl Into<ElementId>, icon: Icon, name: impl Into<SharedString>) -> Round {
    Round {
        id: id.into(),
        icon,
        name: name.into(),
        on_click: None,
    }
}

impl Round {
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Round {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        Base::new(self.id)
            .accessibility_label(self.name.clone())
            .flex_none()
            .size(height::round())
            .rounded_full()
            .text_color(c.dim)
            .cursor_pointer()
            .hover(|s| s.bg(c.fill).text_color(c.ink))
            .active(|s| s.opacity(0.7))
            .focus_visible(|s| ring(s, c))
            .child(self.icon.size(LONE))
            .tooltip(tip(self.name))
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
