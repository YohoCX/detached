//! A quiet choice in the foot of the message box: who answers, how it works.

use std::rc::Rc;

use gpui_kit::base::Button as Base;
use gpui_kit::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use crate::basis::{Icon, focus_of, ring, small, target, unfocused};
use crate::controls::{Menu, tip, under};
use crate::theme::colors;
use crate::tokens::{CHEVRON, height, space};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Make = Rc<dyn Fn(&mut App) -> Menu>;

#[derive(IntoElement)]
pub struct Pick {
    id: ElementId,
    first: Option<SharedString>,
    words: SharedString,
    tip: Option<SharedString>,
    menu: Option<Make>,
    on_click: Option<Click>,
}

pub fn pick(id: impl Into<ElementId>, words: impl Into<SharedString>) -> Pick {
    Pick {
        id: id.into(),
        first: None,
        words: words.into(),
        tip: None,
        menu: None,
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
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    /// Made anew each time it opens.
    pub fn menu(mut self, make: impl Fn(&mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(make));
        self
    }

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
        let words = (!self.words.is_empty()).then(|| {
            let d = div().child(small(self.words));
            match self.first.is_some() {
                true => d.flex_none(),
                false => d.min_w_0(),
            }
        });
        let first = self
            .first
            .map(|f| div().min_w_0().text_color(c.t1).child(small(f).strong()));
        let tip_text = self.tip;
        let face = unfocused(Base::new(self.id.clone()))
            .accessibility_label(name.clone())
            .track_focus(&focus)
            .flex_initial()
            .min_w_0()
            .overflow_hidden()
            .h(height::control())
            .px(space::SM)
            .gap(space::ICON)
            .rounded_full()
            .cursor_pointer()
            .text_color(c.t2)
            .hover(|s| s.bg(c.hov).text_color(c.t1))
            .active(|s| s.bg(c.sel))
            .children(ring)
            .child(target(None, Some(name)))
            .children(first)
            .children(words)
            .child(div().flex_none().child(Icon::Down.size(CHEVRON)))
            .when_some(self.on_click, |b, f| b.on_click(f));
        match self.menu {
            Some(make) => under(self.id, make, window, cx, move |open, show, _| {
                face.aria_expanded(open)
                    .when(open, |b| b.bg(c.sel).text_color(c.t1))
                    .when_some(tip_text.filter(|_| !open), |b, t| b.tooltip(tip(t)))
                    .on_click(show)
            })
            .flex_initial()
            .min_w_0()
            .into_any_element(),
            None => face
                .when_some(tip_text, |b, t| b.tooltip(tip(t)))
                .into_any_element(),
        }
    }
}
