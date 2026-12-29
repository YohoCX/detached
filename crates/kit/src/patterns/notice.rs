//! What happened elsewhere: a small card over the window's corner.

use std::rc::Rc;

use gpui_kit::base::{POPUP_PRIORITY, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Bounds, ElementId, FocusHandle, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, anchored, deferred, div, point, prelude::FluentBuilder, px,
};

use crate::Tone;
use crate::basis::{Icon, column, panel, row, small};
use crate::controls::{Button, button, icon_button, signal, tip};
use crate::theme::{theme, within};
use crate::tokens::{ICON_SMALL, height, space, width};

type Close = Rc<dyn Fn(&mut Window, &mut App)>;
type Hover = Box<dyn Fn(&bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Notice {
    id: ElementId,
    tone: Tone,
    title: SharedString,
    says: SharedString,
    body: Vec<AnyElement>,
    act: Option<Button>,
    focus: Option<FocusHandle>,
    on_hover: Option<Hover>,
    close: Close,
}

/// `says` is how long it stays, for the pointer and a screen reader.
pub fn notice(
    id: impl Into<ElementId>,
    tone: Tone,
    title: impl Into<SharedString>,
    says: impl Into<SharedString>,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Notice {
    Notice {
        id: id.into(),
        tone,
        title: title.into(),
        says: says.into(),
        body: Vec::new(),
        act: None,
        focus: None,
        on_hover: None,
        close: Rc::new(close),
    }
}

impl Notice {
    pub fn act(mut self, act: Option<Button>) -> Self {
        self.act = act;
        self
    }

    pub fn track(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    pub fn on_hover(mut self, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hover = Some(Box::new(f));
        self
    }
}

impl ParentElement for Notice {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Notice {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let close = self.close;
        // The words change under the pointer, and a tip comes up later than it was asked for.
        let of = (self.id.clone(), "says");
        let says = window.use_keyed_state(of, cx, |_, _| SharedString::default());
        says.update(cx, |says, _| *says = self.says.clone());
        let head = row()
            .items_start()
            .child(
                row()
                    .flex_none()
                    .h(height::control())
                    .child(signal(self.tone, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .py(space::XS)
                    .line_clamp(3)
                    .text_ellipsis()
                    .child(small(self.title.clone()).strong().wraps()),
            )
            .child(
                icon_button("close", Icon::Close, "Dismiss")
                    .on_click(move |_, window, cx| close(window, cx)),
            );
        let body = (!self.body.is_empty()).then(|| {
            div()
                .id("notice.body")
                .test_support()
                .flex()
                .flex_col()
                .gap(space::SM)
                .min_h_0()
                .max_h(height::menu() / 2.)
                .overflow_y_scroll()
                .pl(ICON_SMALL + space::SM)
                .pr(space::SM)
                .pb(space::XS)
                .children(self.body)
        });
        let foot = (self.act).map(|act| row().flex_none().justify_end().pt(space::XS).child(act));
        let face = panel(cx)
            .id(self.id)
            .test_support()
            .role(match self.tone {
                Tone::Bad => Role::Alert,
                _ => Role::Status,
            })
            .aria_label(self.title)
            .aria_description(self.says.clone())
            .occlude()
            .flex_none()
            .w_full()
            .p(space::SM)
            .pl(space::MD)
            .when_some(self.focus, |d, focus| d.track_focus(&focus))
            // Keep pointer clicks on the notice from stealing focus and pausing auto-dismiss.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .when_some(self.on_hover, |d, f| d.on_hover(f))
            .tooltip(move |window, cx| tip(says.read(cx).clone())(window, cx))
            .child(head)
            .children(body)
            .children(foot);
        within(theme(cx).colors.panel(), face)
    }
}

/// Stands over the cards when there are `n` more of them, with a press that takes all away.
pub fn more_notices(
    n: usize,
    dismiss: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let all = button("notices.dismiss", "Dismiss all").quiet();
    let line = panel(cx)
        .occlude()
        .flex_none()
        .p(space::XS)
        .pl(space::MD)
        .child(
            row()
                .child(div().flex_1().child(small(format!("{n} more")).dim()))
                .child(all.on_click(move |_, window, cx| dismiss(window, cx))),
        );
    within(theme(cx).colors.panel(), line)
}

/// Cards at the bottom right of the window, over what is open, and higher when they would cover one
/// of `spare`.
pub fn notices<E: IntoElement>(
    id: impl Into<ElementId>,
    cards: impl IntoIterator<Item = E>,
    spare: impl IntoIterator<Item = Bounds<Pixels>>,
    window: &Window,
) -> impl IntoElement {
    let whole = window.viewport_size();
    let edge = space::LG;
    let wide = width::notice().min(whole.width - edge * 2.);
    let left = whole.width - edge - wide;
    let below = spare
        .into_iter()
        .filter(|s| s.right() > left)
        .map(|s| whole.height - s.top() + space::SM)
        .fold(edge, Pixels::max);
    let stack = column()
        .id(id)
        .test_support()
        .absolute()
        .right_0()
        .bottom(below - edge)
        .w(wide + edge * 2.)
        .max_h(whole.height - below + edge)
        // Room for the shadows, which a scrolled place cuts.
        .p(edge)
        .overflow_y_scroll()
        .children(cards);
    let layer = div().relative().w(whole.width).h(whole.height).child(stack);
    deferred(anchored().position(point(px(0.), px(0.))).child(layer))
        .with_priority(POPUP_PRIORITY + 4)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, size};

    use super::*;
    use crate::stage::stage;

    #[gpui_kit::test]
    fn it_stands_in_the_corner_and_goes_over_what_it_would_cover(cx: &mut TestAppContext) {
        let spare = Rc::new(Cell::new(None));
        let shown = spare.clone();
        let mut cx = stage(cx, move |window, _| {
            let card = notice("card", Tone::Good, "Built", "4s", |_, _| {});
            div().child(notices("cards", [card], shown.get(), window))
        });
        let mut at = |place| {
            spare.set(place);
            cx.update(|w, cx| {
                w.refresh();
                w.render_frame(cx);
                (w.find("card").bounds(), w.viewport_size())
            })
        };
        let (card, whole) = at(None);
        assert_eq!(card.bottom(), whole.height - space::LG);
        let field = |right: Pixels| Bounds {
            origin: point(px(0.), whole.height - px(120.)),
            size: size(right, px(100.)),
        };
        assert_eq!(at(Some(field(card.left()))).0, card, "beside the field");
        let (over, _) = at(Some(field(whole.width)));
        assert_eq!(over.bottom(), whole.height - px(120.) - space::SM);
    }
}
