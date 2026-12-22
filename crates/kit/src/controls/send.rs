//! The button of a message: a word, and the key that does the same.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, black, div, prelude::FluentBuilder,
};

use super::keys::chord;
use super::{brighter, pressed, ring};
use crate::basis::{body, glossy, lifted, lit, spinner, tiny};
use crate::theme::colors;
use crate::tokens::{HAIR, height, radius, space};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Send {
    id: ElementId,
    word: SharedString,
    chord: &'static str,
    plain: bool,
    busy: bool,
    disabled: bool,
    on_click: Option<Click>,
}

pub fn send(id: impl Into<ElementId>, word: impl Into<SharedString>, chord: &'static str) -> Send {
    Send {
        id: id.into(),
        word: word.into(),
        chord,
        plain: false,
        busy: false,
        disabled: false,
        on_click: None,
    }
}

impl Send {
    /// Beside the one that Enter presses.
    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }

    /// Something runs until this is pressed.
    pub fn busy(mut self) -> Self {
        self.busy = true;
        self.plain()
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Send {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let plain = self.plain || self.disabled;
        let (under, ink, by) = match plain {
            true => (c.face(), c.ink, 0.012),
            false => (c.accent, c.on_accent, 0.035),
        };
        let at = move |up: f32| lit(brighter(under, up), by);
        let key = div()
            .flex()
            .flex_none()
            .items_center()
            .h_full()
            .px(space::SM)
            .rounded_r(radius::MD)
            .border_l(HAIR)
            .border_color(black().opacity(0.25))
            .bg(black().opacity(if c.dark() || !plain { 0.16 } else { 0.04 }))
            .text_color(ink.opacity(0.85))
            .child(tiny(chord(self.chord, cx)));
        Base::new(self.id)
            .accessibility_label(self.word.clone())
            .disabled(self.disabled)
            .flex_none()
            .h(height::send())
            .pl(space::MD)
            .gap(space::SM)
            .rounded(radius::MD)
            .text_color(ink)
            .map(|b| match plain {
                true => lifted(b, under, 1., c),
                false => glossy(b, under, c),
            })
            .when(self.disabled, |b| b.opacity(0.45))
            .when(!self.disabled, |b| {
                b.cursor_pointer()
                    .hover(move |s| s.bg(at(0.03)))
                    .active(move |s| s.bg(at(-0.04)).shadow(vec![pressed()]))
            })
            .focus_visible(|s| ring(s, c))
            .children(self.busy.then(|| spinner(c.runs)))
            .child(body(self.word).strong())
            .child(key)
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
