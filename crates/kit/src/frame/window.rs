use std::rc::Rc;

use gpui_kit::base::{FocusTrapElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, DefiniteLength, Div, Empty, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, RenderOnce, Role, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder,
};

use super::bar::Bar;
use super::split::split;
use crate::basis::{column, hold, row, scroll};
use crate::theme::{Colors, colors, theme, within};
use crate::tokens::{HAIR, height, radius, space, text, window as width};

/// The menu on the left: its top and foot stay, the middle scrolls. In a low window the top scrolls
/// too, so that the middle has some room.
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
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let top = column().gap_0().children(self.top);
        let middle = column().pt(space::LG).gap(space::LG).children(self.middle);
        let menu = column()
            .id("rail")
            .test_support()
            .role(Role::Navigation)
            .aria_label("Menu")
            .size_full()
            .gap_0()
            .px(space::SM)
            .pb(space::SM)
            .child(column().gap_0().min_h_0().child(scroll("top", top)))
            .child(
                column()
                    .gap_0()
                    .flex_1()
                    .min_h(height::row() * 5.)
                    .child(scroll("middle", middle)),
            )
            .children(self.foot);
        within(colors(cx).menu(), menu)
    }
}

type Hide = Rc<dyn Fn(&mut Window, &mut App)>;
type Resize = Box<dyn Fn(Option<f32>, &mut Window, &mut App)>;

struct Side {
    view: AnyElement,
    size: DefiniteLength,
    resize: Resize,
    hide: Hide,
}

struct Menu {
    rail: Rail,
    hide: Hide,
    size: DefiniteLength,
    resize: Resize,
}

#[derive(IntoElement)]
pub struct Frame {
    bar: Bar,
    page: AnyElement,
    rail: Option<Menu>,
    panel: Option<Side>,
    /// Behind the whole window.
    ground: Option<AnyElement>,
    /// On it, under the page and under the panel.
    dims: Option<(AnyElement, AnyElement)>,
    /// The page and the panel on it are solid, in these colors.
    solid: Option<Colors>,
}

/// `bar` over the whole window, `page` under it.
pub fn frame(bar: Bar, page: impl IntoElement) -> Frame {
    Frame {
        bar,
        page: page.into_any_element(),
        rail: None,
        panel: None,
        ground: None,
        dims: None,
        solid: None,
    }
}

/// Whether the menu slides over the page rather than standing beside it.
pub fn narrow(window: &Window) -> bool {
    super::edge::inner_width(window) < width::narrow()
}

impl Frame {
    /// `rail` at the left of the page, `size` wide. `hide` is for its edge dragged past its least,
    /// and for a click beside it, or Esc, while it is over the page.
    pub fn rail(
        mut self,
        rail: Rail,
        size: impl Into<DefiniteLength>,
        resize: impl Fn(Option<f32>, &mut Window, &mut App) + 'static,
        hide: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.rail = Some(Menu {
            rail,
            hide: Rc::new(hide),
            size: size.into(),
            resize: Box::new(resize),
        });
        self
    }

    /// `view` at the right of the page, `size` wide. The one who shows it keeps the size that
    /// `resize` gets while the line between them is dragged, and puts it away on `hide`.
    pub fn panel(
        mut self,
        view: impl IntoElement,
        size: impl Into<DefiniteLength>,
        resize: impl Fn(Option<f32>, &mut Window, &mut App) + 'static,
        hide: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.panel = Some(Side {
            view: view.into_any_element(),
            size: size.into(),
            resize: Box::new(resize),
            hide: Rc::new(hide),
        });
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
            Some(menu) if !over => (Some(menu), None),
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
                let hide = side.hide;
                split("frame", side.size, page, panel, side.resize)
                    .folds(move |window, cx| hide(window, cx))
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
            .pt_0()
            .when(beside.is_some(), |d| d.pl_0())
            .child(div().flex_1().min_h_0().child(panes));
        let page = match beside {
            Some(menu) => {
                let hide = menu.hide;
                split("menu.edge", menu.size, page, menu.rail, menu.resize)
                    .first()
                    .bare()
                    .folds(move |window, cx| hide(window, cx))
            }
            None => split("menu.edge", Pixels::ZERO, page, Empty, |_, _, _| ()).closed(true),
        };
        let above = above.map(|Menu { rail, hide, .. }| {
            let away = hide.clone();
            let focus = hold("menu", None, window, cx);
            div()
                .absolute()
                .inset_0()
                .flex()
                .occlude()
                .on_key_down(move |e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        away(window, cx);
                    }
                })
                .child(
                    div()
                        .h_full()
                        .w(width::rail())
                        .pt(space::SM)
                        .bg(c.popover)
                        .child(rail),
                )
                .child(
                    div()
                        .flex_1()
                        .bg(c.veil())
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| hide(window, cx)),
                )
                .focus_trap("menu.trap", &focus)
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
            .child(self.bar)
            .child(
                row()
                    .relative()
                    .items_stretch()
                    .gap_0()
                    .flex_1()
                    .min_h_0()
                    .child(page)
                    .children(above),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, VisualTestContext, point, px, size};

    use super::*;
    use crate::controls::button;
    use crate::frame::{Chrome, bar, set_chrome, top_line_center};
    use crate::stage::{press, stage};

    fn shown(cx: &mut TestAppContext, width: f32) -> (VisualTestContext, Rc<Cell<bool>>) {
        let hidden = Rc::new(Cell::new(false));
        let hide = hidden.clone();
        let mut cx = stage(cx, move |_, _| {
            let hide = hide.clone();
            let page = div().id("page").test_support().size_full();
            frame(bar(), page).rail(rail(), px(250.), |_, _, _| {}, move |_, _| hide.set(true))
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
    fn a_long_top_of_the_menu_leaves_room_for_the_middle_and_the_foot(cx: &mut TestAppContext) {
        let part = |id: &'static str, high| div().id(id).test_support().flex_none().h(px(high));
        let mut cx = stage(cx, move |_, _| {
            let menu = rail().top(part("pages", 300.)).child(part("rows", 900.));
            frame(bar(), div()).rail(
                menu.foot(part("foot", 40.)),
                px(250.),
                |_, _, _| {},
                |_, _| {},
            )
        });
        for (high, scrolls) in [(800., false), (400., true)] {
            cx.simulate_resize(size(px(1200.), px(high)));
            cx.update(|w, cx| {
                w.render_frame(cx);
                let at = |id: &'static str| w.find(id).bounds();
                assert_eq!(at("top").size.height < px(300.), scrolls, "{high}");
                assert!(at("middle").size.height >= height::row() * 5., "{high}");
                assert!(at("top").bottom() <= at("middle").top(), "{high}");
                assert_eq!(at("foot").bottom(), px(high) - space::SM, "{high}");
            });
        }
    }

    #[gpui_kit::test]
    fn the_panel_ends_the_page_and_what_dims_the_ground_fills_both(cx: &mut TestAppContext) {
        let whole = |id: &'static str| div().id(id).test_support().size_full();
        let mut cx = stage(cx, move |_, _| {
            frame(bar(), whole("page"))
                .panel(whole("panel"), px(420.), |_, _, _| {}, |_, _| {})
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
            let page = frame(bar(), Probe("page", log.clone()))
                .panel(
                    Probe("panel", log.clone()),
                    px(420.),
                    |_, _, _| {},
                    |_, _| {},
                )
                .ground_beside(div(), plain);
            within(plain.over_ground(), page)
        });
        let mut seen = seen.take();
        seen.sort();
        assert_eq!(seen, [("page", false), ("panel", false)]);
    }

    #[gpui_kit::test]
    fn the_line_over_the_window_is_the_same_on_every_system(cx: &mut TestAppContext) {
        let part = |id: &'static str| div().id(id).test_support().size(height::control());
        let mut cx = stage(cx, move |_, _| {
            let line = bar().lead(part("lead")).trail(part("trail"));
            frame(line.middle(part("search")), part("page")).rail(
                rail(),
                px(250.),
                |_, _, _| {},
                |_, _| {},
            )
        });
        cx.simulate_resize(size(px(1200.), px(700.)));
        for kind in [Chrome::Mac, Chrome::Controls, Chrome::None] {
            cx.update(|w, cx| {
                set_chrome(Some(kind), cx);
                w.render_frame(cx);
                let at = |id: &'static str| w.find(id).bounds();
                for id in ["lead", "search", "trail"] {
                    assert_eq!(at(id).center().y, top_line_center(), "{kind:?} {id}");
                }
                assert_eq!(at("search").center().x, px(600.), "{kind:?}");
                let room = if kind == Chrome::Mac {
                    width::LIGHTS
                } else {
                    px(0.)
                };
                assert!(at("lead").left() > room, "{kind:?}");
                let close = w.try_find("close").map(|b| b.bounds());
                assert_eq!(close.is_some(), kind == Chrome::Controls);
                assert!(close.is_none_or(|b| b.left() > at("trail").right()));
                assert_eq!(at("rail").top(), at("bar").bottom());
                assert_eq!(at("page").top(), at("bar").bottom() + HAIR);
            });
        }
        cx.update(|_, cx| set_chrome(None, cx));
    }

    #[gpui_kit::test]
    fn tab_stays_in_the_menu_over_the_page(cx: &mut TestAppContext) {
        let hidden = Rc::new(Cell::new(0));
        let hide = hidden.clone();
        let mut cx = stage(cx, move |_, _| {
            let hide = hide.clone();
            let menu = rail().foot(button("in", "In the menu"));
            frame(bar(), button("under", "Under it")).rail(
                menu,
                px(250.),
                |_, _, _| {},
                move |_, _| hide.set(hide.get() + 1),
            )
        });
        cx.simulate_resize(size(px(800.), px(700.)));
        for times in 1..4 {
            press(&mut cx, &["tab"]);
            assert!(cx.update(|w, _| w.find("under").focused() != Some(true)));
            press(&mut cx, &["escape"]);
            assert_eq!(hidden.get(), times);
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
