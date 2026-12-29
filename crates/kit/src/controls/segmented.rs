//! One of a few, all in sight.

use std::rc::Rc;

use gpui_kit::base::{Radio, RadioGroup};
use gpui_kit::{
    App, Axis, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::tip;
use crate::basis::{ring, small, target, walks};
use crate::theme::colors;
use crate::tokens::{RING, height, space};

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Segmented {
    id: ElementId,
    label: SharedString,
    options: Vec<SharedString>,
    picked: usize,
    disabled: bool,
    tip: Option<SharedString>,
    on_pick: Option<Pick>,
}

/// The label is read out. Its options are `("option", n)`.
pub fn segmented<S: Into<SharedString>>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    options: impl IntoIterator<Item = S>,
) -> Segmented {
    Segmented {
        id: id.into(),
        label: label.into(),
        options: options.into_iter().map(Into::into).collect(),
        picked: 0,
        disabled: false,
        tip: None,
        on_pick: None,
    }
}

impl Segmented {
    pub fn picked(mut self, n: usize) -> Self {
        self.picked = n;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Why it cannot be changed.
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    pub fn on_pick(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        // The picked option holds the keyboard, so the focus moves along with the pick.
        let focus = window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle());
        let focus = focus.read(cx).clone();
        let corner = height::control() / 2.;
        let (n, off) = (self.options.len(), self.disabled);
        let on_pick = self.on_pick.filter(|_| !off);
        let tip_why = self.tip.clone();
        let options = self.options.into_iter().enumerate().map(|(ix, option)| {
            let picked = ix == self.picked;
            let held = focus.clone();
            let reached = (!off).then(|| target(None, Some(option.clone())));
            Radio::new(("option", ix))
                .accessibility_label(option.clone())
                .checked(picked)
                .disabled(off)
                .set_position(ix + 1, n)
                .when_some(tip_why.clone(), |o, t| o.aria_description(t))
                .tab_stop(false)
                .flex()
                .items_center()
                .h_full()
                .px(space::WORDS)
                .rounded_full()
                .text_color(if picked { c.t1 } else { c.t2 })
                .when(picked, |o| o.bg(c.sel).tab_stop(true).track_focus(&held))
                // The picked one too, or its text stays bright once another is picked.
                .when(!off, |o| {
                    let ground = if picked { c.sel } else { c.hov };
                    o.hover(|s| s.bg(ground).text_color(c.t1))
                })
                .when(!picked && !off, |o| o.cursor_pointer())
                .children(picked.then(|| ring(&held, corner, window, cx)).flatten())
                .children(reached)
                .child(small(option).strong())
                .when_some(on_pick.clone(), |o, f| {
                    o.on_change(move |_, _, window, cx| {
                        held.focus(window, cx);
                        f(ix, window, cx);
                    })
                })
        });
        let options: Vec<_> = options.collect();
        let group = RadioGroup::new(self.id)
            .axis(Axis::Horizontal)
            .aria_label(self.label)
            .flex()
            .flex_none()
            .h(height::control())
            .gap(RING)
            .when(off, |g| g.opacity(0.5))
            .children(options)
            .when_some(self.tip, |g, t| {
                g.aria_description(t.clone()).tooltip(tip(t))
            })
            .when_some(on_pick, |g, f| {
                walks(
                    g,
                    Axis::Horizontal,
                    self.picked,
                    n,
                    move |to, window, cx| f(to, window, cx),
                )
            });
        // Not wider than its options in a column that stretches what is in it.
        div().flex().flex_none().child(group)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;

    use super::*;
    use crate::stage::{press, stage};

    #[gpui_kit::test]
    fn arrows_pick_and_the_keyboard_goes_along(cx: &mut TestAppContext) {
        let picked = Rc::new(Cell::new(0));
        let now = picked.clone();
        let mut cx = stage(cx, move |_, _| {
            let set = now.clone();
            let of = ["Day", "Week", "Month"];
            (div().child(segmented("off", "Off", of).disabled(true))).child(
                segmented("span", "Span", of)
                    .picked(now.get())
                    .on_pick(move |n, window, _| {
                        set.set(n);
                        window.refresh();
                    }),
            )
        });
        cx.update(|w, cx| w.focus_next(cx));
        press(&mut cx, &["right"]);
        assert_eq!(picked.get(), 1);
        press(&mut cx, &["end", "right"]);
        assert_eq!(picked.get(), 2);
        cx.update(|w, cx| {
            let mut span = w.within("span");
            assert_eq!(span.find(("option", 2_usize)).focused(), Some(true));
            span.click(("option", 0_usize), cx);
            w.within("off").click(("option", 1_usize), cx);
        });
        assert_eq!(picked.get(), 0);
    }

    #[gpui_kit::test]
    fn a_tip_is_read_out_as_the_description(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            segmented("off", "Off", ["Day", "Week"])
                .disabled(true)
                .tip("Cannot be changed")
        });
        cx.update(|w, _| {
            for ix in 0..2_usize {
                assert_eq!(
                    w.within("off").find(("option", ix)).description(),
                    Some("Cannot be changed")
                );
            }
        });
    }
}
