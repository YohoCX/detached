//! One of several: a button with the chosen one on it, which opens a menu of all.

use std::rc::Rc;

use gpui_kit::base::Button as Base;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder,
};

use super::menu::{item, menu, under};
use super::tip;
use crate::basis::{Icon, edged, focus_of, ring, small, target};
use crate::theme::colors;
use crate::tokens::{CHEVRON, HAIR, height, space, width};

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Select {
    id: ElementId,
    label: SharedString,
    options: Vec<SharedString>,
    picked: Option<usize>,
    disabled: bool,
    tip: Option<SharedString>,
    shrinks: bool,
    on_pick: Pick,
}

/// The label is read out, and shown while nothing is chosen. Its options are `("option", n)`.
pub fn select<S: Into<SharedString>>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    options: impl IntoIterator<Item = S>,
) -> Select {
    Select {
        id: id.into(),
        label: label.into(),
        options: options.into_iter().map(Into::into).collect(),
        picked: None,
        disabled: false,
        tip: None,
        shrinks: false,
        on_pick: Rc::new(|_, _, _| {}),
    }
}

impl Select {
    pub fn picked(mut self, n: impl Into<Option<usize>>) -> Self {
        self.picked = n.into();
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

    /// Its words are cut where they have no room, for a name someone gave.
    pub fn shrinks(mut self) -> Self {
        self.shrinks = true;
        self
    }

    pub fn on_pick(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Rc::new(f);
        self
    }
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (id, off) = (self.id.clone(), self.disabled);
        let chosen = self.picked.and_then(|n| self.options.get(n).cloned());
        let (options, picked, on_pick) = (self.options, self.picked, self.on_pick);
        let make = Rc::new(move |_: &mut App| {
            options.iter().enumerate().fold(menu(), |m, (n, option)| {
                let on_pick = on_pick.clone();
                m.item(
                    item(("option", n), option.clone())
                        .checked(picked == Some(n))
                        .on_click(move |window, cx| on_pick(n, window, cx)),
                )
            })
        });
        let focus = focus_of(&id, window, cx);
        let ring = ring(&focus, height::control() / 2., window, cx);
        let (shrinks, own_tip) = (self.shrinks, self.tip.is_some());
        let field = under(id, make, window, cx, move |open, show, cx| {
            let c = colors(cx);
            let words = chosen.clone().unwrap_or_else(|| self.label.clone());
            let words = small(words).strong();
            let reached = (!off).then(|| target(None, Some(self.label.clone())));
            edged(Base::new(self.id), c.ring)
                .role(Role::ComboBox)
                .accessibility_label(self.label)
                .when_some(chosen, |b, v| b.aria_value(v))
                .aria_expanded(open)
                .disabled(off)
                .track_focus(&focus)
                .min_w_0()
                .h(height::control())
                .max_w(width::menu_most())
                .px(space::WORDS - HAIR)
                .gap(space::ICON)
                .rounded_full()
                .bg(if open { c.sel } else { c.lift })
                .text_color(c.t1)
                .when(off, |b| b.opacity(0.45))
                .when(!off, |b| b.cursor_pointer().hover(|s| s.bg(c.lift2)))
                .children(ring)
                .children(reached)
                .child(if own_tip { words } else { words.whole() })
                .child(Icon::Down.size(CHEVRON))
                .when_some(self.tip, |b, t| {
                    b.aria_description(t.clone()).tooltip(tip(t))
                })
                .on_click(show)
        });
        field.when(shrinks, |f| f.flex_initial().min_w_0())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, div, px};

    use super::*;
    use crate::stage::{press, settle, stage};

    #[gpui_kit::test]
    fn a_long_name_is_cut_where_it_has_no_room(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            let names = ["The build machine of the platform and payments teams"];
            let field = select("machine", "Machine", names).picked(0).shrinks();
            div().flex().w(px(200.)).child(field)
        });
        let field = cx.update(|w, _| w.find("machine").bounds());
        assert_eq!(field.size.width, px(200.));
    }

    #[gpui_kit::test]
    fn it_marks_the_chosen_one_and_takes_another(cx: &mut TestAppContext) {
        let picked = Rc::new(Cell::new(1));
        let now = picked.clone();
        let mut cx = stage(cx, move |_, _| {
            let set = now.clone();
            let of = ["Low", "High", "Max"];
            (div().child(select("off", "Off", of).disabled(true))).child(
                select("effort", "Effort", of)
                    .picked(Some(now.get()))
                    .on_pick(move |n, window, _| {
                        set.set(n);
                        window.refresh();
                    }),
            )
        });
        cx.update(|w, cx| {
            w.click("off", cx);
            assert!(w.try_find(("menu", 0_usize)).is_none());
            w.focus_next(cx);
        });
        press(&mut cx, &["down"]);
        cx.update(|w, _| {
            assert_eq!(w.find("effort").value(), Some("High"));
            assert_eq!(w.find(("option", 1_usize)).checked(), Some(true));
            assert_eq!(w.find(("option", 0_usize)).checked(), Some(false));
        });
        press(&mut cx, &["end", "enter"]);
        settle(&mut cx);
        assert_eq!(picked.get(), 2);
        cx.update(|w, _| {
            assert_eq!(w.find("effort").value(), Some("Max"));
            assert_eq!(w.find("effort").focused(), Some(true));
        });
    }
}
