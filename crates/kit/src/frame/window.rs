use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Div, Empty, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Pixels, RenderOnce, Role, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};

use super::bar::{Chrome, chrome, grab};
use super::split::split;
use crate::basis::{column, hold, row, scroll};
use crate::theme::{Colors, colors, theme, within};
use crate::tokens::{HAIR, height, radius, space, text, window as width};

/// The menu on the left: its top and foot stay, the middle scrolls.
#[derive(IntoElement, Default)]
pub struct Rail {
    corner: Option<AnyElement>,
    top: Vec<AnyElement>,
    middle: Vec<AnyElement>,
    foot: Vec<AnyElement>,
}

pub fn rail() -> Rail {
    Rail::default()
}

impl Rail {
    /// At the end of the line where the window's buttons are.
    pub fn corner(mut self, part: impl IntoElement) -> Self {
        self.corner = Some(part.into_any_element());
        self
    }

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
        let mac = chrome(window, cx) == Chrome::Mac;
        let top_pad = space::SM + HAIR;
        let bar = (mac || self.corner.is_some()).then(|| {
            row()
                .flex_none()
                .pt(top_pad)
                .h(top_pad + height::head())
                .child(grab("rail.grab", window, cx).flex_1().h_full())
                .children(self.corner)
        });
        let middle = column().pt(space::LG).gap(space::LG).children(self.middle);
        let menu = column()
            .id("rail")
            .test_support()
            .role(Role::Navigation)
            .aria_label("Menu")
            .flex_none()
            .w(width::rail())
            .h_full()
            .gap_0()
            .px(space::SM)
            .pb(space::SM)
            .when(bar.is_none(), |d| d.pt(space::SM))
            .children(bar)
            .children(self.top)
            .child(scroll("middle", middle))
            .children(self.foot);
        within(colors(cx).menu(), menu)
    }
}

type Hide = Rc<dyn Fn(&mut Window, &mut App)>;
type Resize = Box<dyn Fn(Pixels, &mut Window, &mut App)>;

struct Side {
    view: AnyElement,
    size: Pixels,
    resize: Resize,
}

#[derive(IntoElement)]
pub struct Frame {
    page: AnyElement,
    rail: Option<(Rail, Hide)>,
    panel: Option<Side>,
    page_most: Option<Pixels>,
    /// Behind the whole window.
    ground: Option<AnyElement>,
    /// On it, under the page and under the panel.
    dims: Option<(AnyElement, AnyElement)>,
    /// The page and the panel on it are solid, in these colors.
    solid: Option<Colors>,
}

pub fn frame(page: impl IntoElement) -> Frame {
    Frame {
        page: page.into_any_element(),
        rail: None,
        panel: None,
        page_most: None,
        ground: None,
        dims: None,
        solid: None,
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

    /// `view` at the right of the page, `size` wide. The one who shows it keeps the size that
    /// `resize` gets while the line between them is dragged.
    pub fn panel(
        mut self,
        view: impl IntoElement,
        size: Pixels,
        resize: impl Fn(Pixels, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.panel = Some(Side {
            view: view.into_any_element(),
            size,
            resize: Box::new(resize),
        });
        self
    }

    /// The most the page takes beside a panel before the panel gets the empty sides.
    pub fn page_most(mut self, most: Pixels) -> Self {
        self.page_most = Some(most);
        self
    }

    /// `all` behind the whole window, and what dims it behind the page and behind the panel. Each
    /// fills its place. `all` is empty where the one who shows the frame draws the ground under it.
    pub fn ground(
        mut self,
        all: impl IntoElement,
        page: impl IntoElement,
        panel: impl IntoElement,
    ) -> Self {
        self.ground = Some(all.into_any_element());
        self.dims = Some((page.into_any_element(), panel.into_any_element()));
        self
    }

    /// `all` behind the whole window, while the page and the panel stay as `plain` has them.
    pub fn ground_beside(mut self, all: impl IntoElement, plain: Colors) -> Self {
        self.ground = Some(all.into_any_element());
        self.solid = Some(plain);
        self
    }
}

/// `view` over `under`, or over the plain color of a page. `place` has its corners.
fn pane(place: Div, under: Option<AnyElement>, view: AnyElement, c: Colors) -> Div {
    let place = place.relative().size_full();
    let place = match under {
        Some(under) => place.child(div().absolute().inset_0().child(under)),
        None => place.bg(c.pane),
    };
    place.child(column().relative().size_full().gap_0().child(view))
}

impl RenderOnce for Frame {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let over = narrow(window);
        let (beside, above) = match self.rail {
            Some((rail, _)) if !over => (Some(rail), None),
            above => (None, above),
        };
        let on_page = self.solid.unwrap_or(c);
        let (under_page, under_panel) = self.dims.unzip();
        let view = within(on_page.panel(), self.page).into_any_element();
        let corner = radius::PANE - HAIR;
        let panes = match self.panel {
            Some(side) => {
                let page = pane(div().rounded_l(corner), under_page, view, on_page);
                let tools = within(on_page.panel(), side.view).into_any_element();
                let panel = pane(div().rounded_r(corner), under_panel, tools, on_page);
                split("frame", side.size, page, panel, side.resize)
                    .least(width::page_least(), width::panel_least())
                    .when_some(self.page_most, |s, most| s.main_most(most))
            }
            None => {
                let page = pane(div().rounded(corner), under_page, view, on_page);
                split("frame", Pixels::ZERO, page, Empty, |_, _, _| ()).closed(true)
            }
        };
        // Its edge is on the ground, not on the panes.
        let panes = div()
            .size_full()
            .border(HAIR)
            .border_color(c.line)
            .rounded(radius::PANE)
            .child(panes);
        let page = column()
            .gap_0()
            .flex_1()
            .min_h_0()
            .p(space::SM)
            .when(beside.is_some(), |d| d.pl_0())
            .child(div().flex_1().min_h_0().child(panes));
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
                .child(div().h_full().bg(c.popover).child(rail))
                .child(
                    div()
                        .flex_1()
                        .bg(c.veil())
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| hide(window, cx)),
                )
        });
        column()
            .relative()
            .gap_0()
            .size_full()
            .when(self.ground.is_none(), |d| d.bg(c.bg))
            .text_color(c.t1)
            .text_size(text::small())
            .line_height(height::words())
            .font_family(theme(cx).font.clone())
            .children(self.ground.map(|g| div().absolute().inset_0().child(g)))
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
    use std::cell::{Cell, RefCell};

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, VisualTestContext, point, px, size};

    use super::*;
    use crate::frame::{set_chrome, top_bar, top_line_center};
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
    fn the_panel_ends_the_page_and_what_dims_the_ground_fills_both(cx: &mut TestAppContext) {
        let whole = |id: &'static str| div().id(id).test_support().size_full();
        let mut cx = stage(cx, move |_, _| {
            frame(whole("page"))
                .panel(whole("panel"), px(420.), |_, _, _| {})
                .ground(whole("all"), whole("under page"), whole("under panel"))
        });
        cx.simulate_resize(size(px(1200.), px(700.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let at = |id: &'static str| w.find(id).bounds();
            assert_eq!(at("all").size, size(px(1200.), px(700.)));
            assert_eq!(at("page").right(), at("panel").left() - HAIR);
            assert_eq!(at("panel").right(), px(1200.) - space::SM - HAIR);
            assert_eq!(at("under page"), at("page"));
            assert_eq!(at("under panel").right(), at("panel").right());
        });
    }

    #[derive(IntoElement)]
    struct Probe(&'static str, Rc<RefCell<Vec<(&'static str, bool)>>>);

    impl RenderOnce for Probe {
        fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
            self.1.borrow_mut().push((self.0, colors(cx).grounded));
            div()
        }
    }

    #[gpui_kit::test]
    fn beside_a_ground_the_page_and_the_panel_keep_their_plain_colors(cx: &mut TestAppContext) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = seen.clone();
        stage(cx, move |_, cx| {
            log.borrow_mut().clear();
            let plain = colors(cx);
            let page = frame(Probe("page", log.clone()))
                .panel(Probe("panel", log.clone()), px(420.), |_, _, _| {})
                .ground_beside(div(), plain);
            within(plain.over_ground(), page)
        });
        let mut seen = seen.take();
        seen.sort();
        assert_eq!(seen, [("page", false), ("panel", false)]);
    }

    #[gpui_kit::test]
    fn menu_buttons_and_page_top_share_one_center_line_across_widths_and_systems(
        cx: &mut TestAppContext,
    ) {
        let mut cx = stage(cx, |window, cx| {
            let over = narrow(window);
            let hide = div().id("hide").test_support().size(height::control());
            let show = div().id("show").test_support().size(height::control());
            let head = top_bar(
                "head",
                Some(show.into_any_element()),
                over,
                true,
                window,
                cx,
            );
            let body = div().id("body").test_support().flex_1();
            let page = column().size_full().gap_0().child(head).child(body);
            frame(page).rail(rail().corner(hide), |_, _| {})
        });
        for kind in [Chrome::Mac, Chrome::Controls, Chrome::None] {
            cx.update(|_, cx| set_chrome(Some(kind), cx));
            cx.simulate_resize(size(px(1200.), px(700.)));
            let wide_body_top = cx.update(|w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find("hide").bounds().center().y, top_line_center());
                assert!(w.try_find("show").is_none());
                w.find("body").bounds().top()
            });
            cx.simulate_resize(size(px(800.), px(700.)));
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find("show").bounds().center().y, top_line_center());
                assert_eq!(w.find("body").bounds().top(), wide_body_top);
            });
        }
        cx.update(|_, cx| set_chrome(None, cx));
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
