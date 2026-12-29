//! A theme as a small picture of the window in its colors.

use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::base::{Radio, RadioGroup};
use gpui_kit::{
    App, ClickEvent, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, relative,
};

use crate::basis::{KEYS, column, focus_of, ring, target, tiny};
use crate::theme::{Colors, colors};
use crate::tokens::{HAIR, METER, RING, radius, space, theme_tile as size};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ThemeTile {
    id: ElementId,
    name: SharedString,
    of: Option<Colors>,
    picked: bool,
    on_click: Option<Click>,
    /// In a group: whether Tab stops here, and its focus.
    focus: Option<(bool, FocusHandle)>,
}

/// `of` are the theme's own colors, or none while they are read.
pub fn theme_tile(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    of: Option<Colors>,
) -> ThemeTile {
    ThemeTile {
        id: id.into(),
        name: name.into(),
        of,
        picked: false,
        on_click: None,
        focus: None,
    }
}

impl ThemeTile {
    pub fn picked(mut self, picked: bool) -> Self {
        self.picked = picked;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

/// Tiles by `columns` to a row; the arrows go over them, and Tab stops once.
#[derive(IntoElement)]
pub struct ThemeTiles {
    columns: usize,
    tiles: Vec<ThemeTile>,
}

pub fn theme_tiles(columns: usize, tiles: impl IntoIterator<Item = ThemeTile>) -> ThemeTiles {
    let tiles = tiles.into_iter().collect();
    ThemeTiles { columns, tiles }
}

impl RenderOnce for ThemeTiles {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (n, columns) = (self.tiles.len(), self.columns);
        let focus = window.use_keyed_state("themes.focus", cx, |_, _| Vec::new());
        let focus = focus.update(cx, |all, cx| {
            all.resize_with(n, || cx.focus_handle());
            all.clone()
        });
        let focused = focus.iter().position(|f| f.is_focused(window));
        let picked = self.tiles.iter().position(|tile| tile.picked);
        let at = focused.or(picked).unwrap_or(0);
        let go = |to: Option<usize>| {
            let to = to
                .and_then(|to| focus.get(to.min(n.saturating_sub(1))))
                .cloned();
            move |window: &mut Window, cx: &mut App| {
                if let Some(to) = &to {
                    to.focus(window, cx);
                }
            }
        };
        let (left, right) = (go(at.checked_sub(1)), go(Some(at + 1)));
        let (up, down) = (go(at.checked_sub(columns)), go(Some(at + columns)));
        let tiles = self.tiles.into_iter().zip(&focus).enumerate();
        let tiles = tiles.map(|(ix, (tile, focus))| ThemeTile {
            focus: Some((ix == at, focus.clone())),
            ..tile
        });
        RadioGroup::new("settings.theme")
            .aria_label("Theme")
            .key_context(KEYS)
            .on_action(move |_: &SelectLeft, window, cx| left(window, cx))
            .on_action(move |_: &SelectRight, window, cx| right(window, cx))
            .on_action(move |_: &SelectUp, window, cx| up(window, cx))
            .on_action(move |_: &SelectDown, window, cx| down(window, cx))
            .grid()
            .grid_cols(columns as u16)
            .gap(space::LG)
            .children(tiles)
    }
}

fn picture(of: Colors) -> Div {
    let line = |w: f32| div().w(relative(w)).h(METER).rounded_full();
    let menu = column()
        .w(size::MENU)
        .flex_none()
        .gap(space::ICON)
        .p(space::SM)
        .child(line(0.9).bg(of.t1))
        .child(line(0.7).bg(of.t2))
        .child(line(0.8).bg(of.t2));
    let chat = column()
        .flex_1()
        .m(space::XS)
        .ml_0()
        .p(space::SM)
        .gap(space::ICON)
        .rounded(radius::LETTER)
        .bg(of.pane)
        .child(line(0.5).bg(of.t1))
        .child(line(0.8).bg(of.t2))
        .child(div().flex_1())
        .child(
            div()
                .self_end()
                .w(size::MENU / 2.)
                .h(space::SM)
                .rounded_full()
                .bg(of.pri),
        );
    div()
        .flex()
        .size_full()
        .rounded(radius::TILE)
        .overflow_hidden()
        .bg(of.bg)
        .child(menu)
        .child(chat)
}

impl RenderOnce for ThemeTile {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let (stop, focus) = match self.focus {
            Some(focus) => focus,
            None => (true, focus_of(&self.id, window, cx)),
        };
        let ring = ring(&focus, radius::TILE, window, cx);
        let around = |out: Pixels, line: Pixels| {
            div()
                .absolute()
                .inset(-out)
                .rounded(radius::TILE + out)
                .border(line)
        };
        let drawn = div()
            .relative()
            .w_full()
            .h(size::HIGH)
            .children(self.of.map(picture))
            .child(around(px(0.), HAIR).border_color(c.ring))
            .when(self.picked, |d| {
                d.child(around(2. * RING, RING).border_color(c.pri))
            });
        Radio::new(self.id)
            .accessibility_label(self.name.clone())
            .checked(self.picked)
            .tab_stop(stop)
            .track_focus(&focus)
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .min_w_0()
            .gap(space::ICON)
            .rounded(radius::TILE)
            .cursor_pointer()
            .text_color(if self.picked { c.t1 } else { c.t2 })
            .hover(|s| s.text_color(c.t1))
            .children(ring)
            .child(target(None, Some(self.name.clone())))
            .child(drawn)
            .child(tiny(self.name))
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
