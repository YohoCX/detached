//! A quiet choice in the foot of the message box: who answers, how it works.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use crate::basis::{Icon, focus_of, ring, small};
use crate::theme::colors;
use crate::tokens::{CHEVRON, height, space};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Pick {
    id: ElementId,
    first: Option<SharedString>,
    words: SharedString,
    on_click: Option<Click>,
}

pub fn pick(id: impl Into<ElementId>, words: impl Into<SharedString>) -> Pick {
    Pick {
        id: id.into(),
        first: None,
        words: words.into(),
        on_click: None,
    }
}

/// Who answers: the model, then its effort.
pub fn agent(
    id: impl Into<ElementId>,
    model: impl Into<SharedString>,
    effort: impl Into<SharedString>,
) -> Pick {
    Pick {
        first: Some(model.into()),
        ..pick(id, effort)
    }
}

impl Pick {
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Pick {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let focus = focus_of(&self.id, window, cx);
        let ring = ring(&focus, height::control() / 2., window, cx);
        let name = match &self.first {
            Some(first) => format!("{first} {}", self.words).trim().to_string().into(),
            None => self.words.clone(),
        };
        let words = (!self.words.is_empty()).then(|| small(self.words));
        let first = self
            .first
            .map(|f| div().flex_none().text_color(c.t1).child(small(f).strong()));
        Base::new(self.id)
            .accessibility_label(name)
            .track_focus(&focus)
            .min_w_0()
            .h(height::control())
            .px(space::SM)
            .gap(space::ICON)
            .rounded_full()
            .cursor_pointer()
            .text_color(c.t2)
            .hover(|s| s.bg(c.hov).text_color(c.t1))
            .active(|s| s.bg(c.sel))
            .children(ring)
            .children(first)
            .children(words)
            .child(Icon::Down.size(CHEVRON))
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
