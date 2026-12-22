use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    RenderOnce, Role, StatefulInteractiveElement, Styled, Window, black, div,
    prelude::FluentBuilder,
};

use super::bar::{grab, ours, top};
use crate::basis::{column, hold, row, scroll};
use crate::theme::{colors, theme};
use crate::tokens::{height, space, text, window as width};

/// The menu on the left: its top and foot stay, the middle scrolls.
#[derive(IntoElement, Default)]
pub struct Rail {
    top: Vec<AnyElement>,
    middle: Vec<AnyElement>,
    foot: Vec<AnyElement>,
}

pub fn rail() -> Rail {
    Rail::default()
}

impl Rail {
    pub fn top(mut self, part: impl IntoElement) -> Self {
        self.top.push(part.into_any_element());
        self
    }

    pub fn foot(mut self, part: impl IntoElement) -> Self {
        self.foot.push(part.into_any_element());
        self
    }
}

impl ParentElement for Rail {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.middle.extend(elements);
    }
}

impl RenderOnce for Rail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let middle = column().gap(space::MD).children(self.middle);
        column()
            .id("rail")
            .test_support()
            .role(Role::Navigation)
            .aria_label("Menu")
            .flex_none()
            .w(width::rail())
            .h_full()
            .gap(space::MD)
            .px(space::SM)
            .pb(space::SM)
            .bg(colors(cx).ground)
            .map(|d| match cfg!(target_os = "macos") && ours(window) {
                // Under the system's window buttons.
                true => d.child(
                    grab("grab", window, cx)
                        .flex_none()
                        .h(height::bar())
                        .mb(-space::MD),
                ),
                false => d.pt(space::SM),
            })
            .children(self.top)
            .child(scroll("middle", middle))
            .children(self.foot)
    }
}

type Hide = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Frame {
    page: AnyElement,
    rail: Option<(Rail, Hide)>,
}

pub fn frame(page: impl IntoElement) -> Frame {
    Frame {
        page: page.into_any_element(),
        rail: None,
    }
}

/// Whether the menu slides over the page rather than standing beside it.
pub fn narrow(window: &Window) -> bool {
    window.viewport_size().width < width::narrow()
}

impl Frame {
    /// `hide` is for a click beside the menu, or Esc, while it is over the page.
    pub fn rail(mut self, rail: Rail, hide: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.rail = Some((rail, Rc::new(hide)));
        self
    }
}

impl RenderOnce for Frame {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let over = narrow(window);
        let (beside, above) = match self.rail {
            Some((rail, _)) if !over => (Some(rail), None),
            above => (None, above),
        };
        let lights = cfg!(target_os = "macos") && ours(window) && beside.is_none();
        let page = column()
            .gap_0()
            .flex_1()
            .min_h_0()
            .p(space::SM)
            .when(beside.is_some(), |d| d.pl_0())
            .when(lights, |d| {
                d.pt_0()
                    .child(grab("grab", window, cx).flex_none().h(height::bar()))
            })
            .child(self.page);
        let above = above.map(|(rail, hide)| {
            let away = hide.clone();
            let focus = hold("menu", None, window, cx);
            div()
                .absolute()
                .inset_0()
                .flex()
                .occlude()
                .track_focus(&focus)
                .on_key_down(move |e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        away(window, cx);
                    }
                })
                .child(rail)
                .child(
                    div()
                        .flex_1()
                        .bg(black().opacity(0.4))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| hide(window, cx)),
                )
        });
        column()
            .relative()
            .gap_0()
            .size_full()
            .bg(c.ground)
            .text_color(c.ink)
            .text_size(text::body())
            .font_family(theme(cx).font.clone())
            .children(top(window, cx))
            .child(
                row()
                    .items_stretch()
                    .gap_0()
                    .flex_1()
                    .min_h_0()
                    .children(beside)
                    .child(page),
            )
            .children(above)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, VisualTestContext, point, px, size};

    use super::*;
    use crate::stage::stage;

    fn shown(cx: &mut TestAppContext, width: f32) -> (VisualTestContext, Rc<Cell<bool>>) {
        let hidden = Rc::new(Cell::new(false));
        let hide = hidden.clone();
        let mut cx = stage(cx, move |_, _| {
            let hide = hide.clone();
            let page = div().id("page").test_support().size_full();
            frame(page).rail(rail(), move |_, _| hide.set(true))
        });
        cx.simulate_resize(size(px(width), px(700.)));
        cx.update(|w, cx| w.render_frame(cx));
        (cx, hidden)
    }

    #[gpui_kit::test]
    fn the_menu_stands_beside_a_wide_page_and_over_a_narrow_one(cx: &mut TestAppContext) {
        for (width, beside) in [(1200., true), (800., false)] {
            let (mut cx, _) = shown(cx, width);
            cx.update(|w, _| {
                let (menu, page) = (w.find("rail").bounds(), w.find("page").bounds());
                assert_eq!(menu.right() <= page.left(), beside, "{width}");
                assert!(page.right() <= px(width));
            });
        }
    }

    #[gpui_kit::test]
    fn escape_or_a_click_beside_hides_the_menu_over_the_page(cx: &mut TestAppContext) {
        let (mut cx, hidden) = shown(cx, 800.);
        cx.update(|w, cx| w.press("escape", cx));
        assert!(hidden.take());
        cx.simulate_click(point(px(600.), px(300.)), Default::default());
        assert!(hidden.take());
    }
}
