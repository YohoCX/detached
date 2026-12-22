//! A switch that is on or off and acts at once.

use gpui_kit::base::{Switch, SwitchThumb, SwitchTrack};
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder,
};

use super::{ring, tip};
use crate::basis::{glossy, lifted, sunk};
use crate::theme::colors;
use crate::tokens::{KNOB, RING, SWITCH, radius};

type Change = Box<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Toggle {
    id: ElementId,
    label: SharedString,
    on: bool,
    disabled: bool,
    tip: Option<SharedString>,
    on_change: Option<Change>,
}

/// The label is read out; on the screen it stands in the row the switch is in.
pub fn toggle(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Toggle {
    Toggle {
        id: id.into(),
        label: label.into(),
        on: false,
        disabled: false,
        tip: None,
        on_change: None,
    }
}

impl Toggle {
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Why it cannot be switched.
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Toggle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let knob = match self.on || !c.dark() {
            true => gpui_kit::white(),
            false => c.dim,
        };
        let (width, height) = SWITCH;
        Switch::new(self.id)
            .accessibility_label(self.label)
            .checked(self.on)
            .disabled(self.disabled)
            .flex_none()
            .rounded(radius::MD)
            .when(self.disabled, |s| s.opacity(0.5))
            .when(!self.disabled, |s| s.cursor_pointer())
            .focus_visible(|s| ring(s, c))
            .child(
                SwitchTrack::new("track")
                    .map(|t| match self.on {
                        true => glossy(t, c.accent, c),
                        false => sunk(t, c).bg(c.ground),
                    })
                    .flex()
                    .items_center()
                    .w(width)
                    .h(height)
                    .px(RING)
                    .rounded_full()
                    .when(self.on, |t| t.justify_end())
                    .child(
                        lifted(SwitchThumb::new(self.on), knob, 1., c)
                            .size(KNOB)
                            .rounded_full(),
                    ),
            )
            .when_some(self.tip, |s, t| s.tooltip(tip(t)))
            .when_some(self.on_change, |s, f| {
                s.on_change(move |on, _, window, cx| f(on, window, cx))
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
    use crate::basis::row;
    use crate::controls::checkbox;
    use crate::stage::{press, settle, stage};

    #[gpui_kit::test]
    fn space_and_enter_turn_what_is_not_off(cx: &mut TestAppContext) {
        let turned = Rc::new(Cell::new((false, false)));
        let now = turned.clone();
        let mut cx = stage(cx, move |_, _| {
            let (first, second) = (now.clone(), now.clone());
            let (sound, all) = now.get();
            row()
                .child(
                    toggle("off", "Off")
                        .disabled(true)
                        .on_change(|_, _, _| panic!()),
                )
                .child(
                    checkbox("none", "None")
                        .disabled(true)
                        .on_change(|_, _, _| panic!()),
                )
                .child(
                    toggle("sound", "Sound")
                        .on(sound)
                        .on_change(move |on, window, _| {
                            first.set((on, first.get().1));
                            window.refresh();
                        }),
                )
                .child(
                    checkbox("all", "All")
                        .checked(all)
                        .on_change(move |on, window, _| {
                            second.set((second.get().0, on));
                            window.refresh();
                        }),
                )
        });
        cx.update(|w, cx| w.focus_next(cx));
        settle(&mut cx);
        cx.update(|w, _| assert_eq!(w.find("sound").focused(), Some(true)));
        press(&mut cx, &["space", "tab", "space"]);
        assert_eq!(turned.get(), (true, true));
        cx.update(|w, cx| {
            assert_eq!(w.find("all").checked(), Some(true));
            for id in ["off", "none", "sound"] {
                w.click(id, cx);
            }
        });
        assert_eq!(turned.get(), (false, true));
    }
}
