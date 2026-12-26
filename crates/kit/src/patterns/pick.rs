//! A quiet choice in the foot of the message box: who answers, how it works, how full it is.

use std::rc::Rc;

use gpui_kit::base::Button as Base;
use gpui_kit::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, svg,
};

use crate::Tone;
use crate::basis::{Icon, focus_of, ring, small, target, unfocused};
use crate::controls::{Menu, tip, under};
use crate::theme::colors;
use crate::tokens::{CHEVRON, ICON_SMALL, height, space, width};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Make = Rc<dyn Fn(&mut App) -> Menu>;

#[derive(IntoElement)]
pub struct Pick {
    id: ElementId,
    first: Option<SharedString>,
    words: SharedString,
    full: Option<(u64, Tone)>,
    firm: bool,
    says: Option<SharedString>,
    tip: Option<SharedString>,
    menu: Option<Make>,
    on_click: Option<Click>,
}

pub fn pick(id: impl Into<ElementId>, words: impl Into<SharedString>) -> Pick {
    Pick {
        id: id.into(),
        first: None,
        words: words.into(),
        full: None,
        firm: false,
        says: None,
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

/// How full something is, as a small ring with its percent; an empty ring until that is known.
pub fn gauge(id: impl Into<ElementId>, percent: Option<u64>, tone: Tone) -> Pick {
    let words = percent.map_or_else(String::new, |p| format!("{p}%"));
    Pick {
        full: Some((percent.unwrap_or(0).min(100), tone)),
        firm: true,
        ..pick(id, words)
    }
}

/// A ring filled from its top, over its faint whole.
fn filled(percent: u64, tone: Tone, cx: &App) -> impl IntoElement {
    const AROUND: f32 = std::f32::consts::TAU * 6.;
    let layer = |dash: String, color| {
        let data = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16' fill='none' stroke='#000' \
             stroke-width='2.4'><circle cx='8' cy='8' r='6' transform='rotate(-90 8 8)'{dash}/></svg>"
        );
        (svg().data(data.as_bytes()).absolute().inset_0())
            .size(ICON_SMALL)
            .text_color(color)
    };
    let part = AROUND * percent as f32 / 100.;
    let part = (percent > 0).then(|| {
        layer(
            format!(" stroke-dasharray='{part} {AROUND}'"),
            tone.color(cx),
        )
    });
    div()
        .relative()
        .flex_none()
        .size(ICON_SMALL)
        .child(layer(String::new(), colors(cx).t3.opacity(0.35)))
        .children(part)
}

impl Pick {
    /// Its words stay whole; what stands beside it gives way.
    pub fn firm(mut self) -> Self {
        self.firm = true;
        self
    }

    /// What is read out in place of its words.
    pub fn says(mut self, words: impl Into<SharedString>) -> Self {
        self.says = Some(words.into());
        self
    }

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
        let name = match (self.says, &self.first) {
            (Some(says), _) => says,
            (None, Some(first)) => format!("{first} {}", self.words).trim().to_string().into(),
            (None, None) => self.words.clone(),
        };
        let tone = self.full.map(|(_, tone)| tone).filter(|t| *t != Tone::Dim);
        let words = (!self.words.is_empty()).then(|| {
            let words = small(self.words);
            let d = div().child(match tone {
                Some(tone) => words.tone(tone),
                None => words,
            });
            match self.first.is_some() {
                true => d.flex_none(),
                false => d.min_w_0(),
            }
        });
        let letters = self.first.as_ref().map(|f| f.chars().count().min(10));
        let first = self
            .first
            .map(|f| div().min_w_0().text_color(c.t1).child(small(f).strong()));
        let ring_of = self.full.map(|(part, tone)| filled(part, tone, cx));
        let opens = self.full.is_none();
        let tip_text = self.tip;
        // The name of a model is the longest here, and gives way before the rest.
        let (gives, least) = match letters {
            Some(n) => (1e6, width::letters(n)),
            None => (1., px(0.)),
        };
        let face = unfocused(Base::new(self.id.clone()))
            .accessibility_label(name.clone())
            .track_focus(&focus)
            .when(!self.firm, |b| {
                b.flex_initial().flex_shrink(gives).min_w(least)
            })
            .when(self.firm, Styled::flex_none)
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
            .children(ring_of)
            .children(first)
            .children(words)
            .children(opens.then(|| div().flex_none().child(Icon::Down.size(CHEVRON))))
            .when_some(self.on_click, |b, f| b.on_click(f));
        match self.menu {
            Some(make) => under(self.id, make, window, cx, move |open, show, _| {
                face.aria_expanded(open)
                    .when(open, |b| b.bg(c.sel).text_color(c.t1))
                    .when_some(tip_text.filter(|_| !open), |b, t| b.tooltip(tip(t)))
                    .on_click(show)
            })
            .when(!self.firm, |d| {
                d.flex_initial().flex_shrink(gives).min_w(least)
            })
            .when(self.firm, Styled::flex_none)
            .into_any_element(),
            None => face
                .when_some(tip_text, |b, t| b.tooltip(tip(t)))
                .into_any_element(),
        }
    }
}
