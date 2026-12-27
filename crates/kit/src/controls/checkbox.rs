//! A box with a word beside it: ticked, not, or some of what it stands for.

use gpui_kit::base::{Checkbox as Base, CheckboxState};
use gpui_kit::{
    App, Div, ElementId, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::tip;
use crate::basis::{Icon, edged, focus_of, ring, small, target};
use crate::theme::{Colors, colors};
use crate::tokens::{BOX, CHECK, height, radius, space};

type Change = Box<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    label: SharedString,
    state: CheckboxState,
    disabled: bool,
    tip: Option<SharedString>,
    on_change: Option<Change>,
}

pub fn checkbox(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Checkbox {
    Checkbox {
        id: id.into(),
        label: label.into(),
        state: CheckboxState::Unchecked,
        disabled: false,
        tip: None,
        on_change: None,
    }
}

impl Checkbox {
    pub fn checked(mut self, checked: bool) -> Self {
        self.state = if checked {
            CheckboxState::Checked
        } else {
            CheckboxState::Unchecked
        };
        self
    }

    /// Some of what it stands for is ticked; a press ticks all.
    pub fn partly(mut self) -> Self {
        self.state = CheckboxState::Indeterminate;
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

    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(f));
        self
    }
}

/// The square or the circle before what can be picked, with `mark` when it is.
pub(crate) fn tick(mark: Option<Icon>, c: Colors) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(BOX)
        .map(|d| match mark {
            Some(_) => d.bg(c.pri).text_color(c.onpri),
            None => edged(d, c.t3),
        })
        .children(mark.map(|m| m.size(CHECK)))
}

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let mark = match self.state {
            CheckboxState::Unchecked => None,
            CheckboxState::Checked => Some(Icon::Check),
            CheckboxState::Indeterminate => Some(Icon::Minus),
        };
        let focus = focus_of(&self.id, window, cx);
        let ring = ring(&focus, radius::LETTER, window, cx);
        let reached = (!self.disabled).then(|| target(None, Some(self.label.clone())));
        Base::new(self.id)
            .accessibility_label(self.label.clone())
            .state(self.state)
            .disabled(self.disabled)
            .flex()
            .items_center()
            .relative()
            .min_w_0()
            .h(height::control())
            .gap(space::SM)
            .track_focus(&focus)
            .when(self.disabled, |b| b.opacity(0.45))
            .when(!self.disabled, |b| b.cursor_pointer())
            .children(reached)
            .child(tick(mark, c).rounded(radius::LETTER).children(ring))
            .child(small(self.label))
            .when_some(self.tip, |b, t| {
                b.aria_description(t.clone()).tooltip(tip(t))
            })
            .when_some(self.on_change, |b, f| {
                b.on_change(move |to, _, window, cx| f(to == CheckboxState::Checked, window, cx))
            })
    }
}
