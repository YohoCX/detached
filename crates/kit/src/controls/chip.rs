//! A named value inside a line: what it is now, and a press that changes it.

use gpui_kit::base::{Button as Base, ElementExt};
use gpui_kit::{
    App, Bounds, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder,
    transparent_black,
};

use super::menu::Spot;
use super::tip;
use crate::basis::{Icon, code, edged, focus_of, ring, target, unfocused};
use crate::theme::{Tone, colors};
use crate::tokens::{CHEVRON, height, radius, space, width};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holds {
    Value,
    /// Only its name is shown.
    Secret,
    /// Something makes it later.
    Made,
    Nothing,
}

type Press = Box<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Chip {
    id: ElementId,
    word: SharedString,
    holds: Holds,
    tip: Option<SharedString>,
    on_press: Option<Press>,
}

pub fn chip(id: impl Into<ElementId>, word: impl Into<SharedString>, holds: Holds) -> Chip {
    Chip {
        id: id.into(),
        word: word.into(),
        holds,
        tip: None,
        on_press: None,
    }
}

impl Chip {
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    /// Gets where the chip is, to open something under it.
    pub fn on_press(mut self, f: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_press = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let (lead, says, tone, fill) = match self.holds {
            Holds::Value => (None, "", Tone::Ink, c.sel),
            Holds::Secret => (Some(Icon::Lock), ", secret", Tone::Ink, c.sel),
            Holds::Made => (Some(Icon::Right), ", made by a run", Tone::Runs, c.hov),
            Holds::Nothing => (None, ", no value", Tone::Waits, c.wait.opacity(0.12)),
        };
        let edge = match self.holds {
            Holds::Nothing => c.wait.opacity(0.7),
            _ => transparent_black(),
        };
        let name = SharedString::from(format!("{}{says}", self.word));
        let focus = focus_of(&self.id, window, cx);
        let ring = ring(&focus, radius::MENU_ROW, window, cx);
        let spot = window.use_keyed_state((self.id.clone(), "spot"), cx, |_, _| Spot::default());
        let (seen, spot) = (spot.read(cx).clone(), spot.read(cx).clone());
        unfocused(edged(Base::new(self.id), edge))
            .accessibility_label(name.clone())
            .track_focus(&focus)
            .when(self.holds == Holds::Nothing, |b| b.border_dashed())
            .min_w_0()
            .max_w(width::menu_most())
            .h(height::tag())
            .px(space::ICON)
            .gap(space::XS)
            .rounded(radius::MENU_ROW)
            .bg(fill)
            .text_color(tone.word(cx))
            .cursor_pointer()
            .hover(|s| s.bg(c.lift2))
            .children(ring)
            .child(target(None, Some(name)))
            .children(lead.map(|icon| icon.size(CHEVRON)))
            .child(code(self.word))
            .when_some(self.tip, |b, t| {
                b.aria_description(t.clone()).tooltip(tip(t))
            })
            .on_prepaint(move |bounds, _, _| seen.set(bounds))
            .when_some(self.on_press, |b, press| {
                b.on_click(move |_, window, cx| press(spot.get(), window, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;

    use super::*;
    use crate::stage::{press, settle, stage};

    #[gpui_kit::test]
    fn a_press_and_enter_say_where_it_is(cx: &mut TestAppContext) {
        let at = Rc::new(Cell::new(Vec::new()));
        let log = at.clone();
        let mut cx = stage(cx, move |_, _| {
            let log = log.clone();
            chip("host", "host", Holds::Nothing).on_press(move |bounds, _, _| {
                log.set([log.take(), vec![bounds]].concat());
            })
        });
        let bounds = cx.update(|w, cx| {
            assert_eq!(w.find("host").label(), Some("host, no value"));
            w.click("host", cx);
            w.focus_next(cx);
            w.find("host").bounds()
        });
        settle(&mut cx);
        press(&mut cx, &["enter"]);
        let at = at.take();
        assert_eq!(at.len(), 2);
        assert!(at.iter().all(|by| by.is_contained_within(&bounds)));
    }
}
