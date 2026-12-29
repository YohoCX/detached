//! A theme as a small picture of the window in its colors.

use gpui_kit::base::{Radio, RadioGroup};
use gpui_kit::{
    App, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window,
    div, prelude::FluentBuilder, px, relative,
};

use crate::basis::{column, focus_of, ring, target, tiny, walks_grid};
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

    fn draw(
        self,
        slot: Option<Slot>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let c = colors(cx);
        let focus = slot
            .as_ref()
            .map_or_else(|| focus_of(&self.id, window, cx), |slot| slot.focus.clone());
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
        let on_click = self.on_click;
        let tile = Radio::new(self.id)
            .accessibility_label(self.name.clone())
            .checked(self.picked)
            .when_some(
                slot.as_ref().map(|s| (s.at, s.total, s.stop)),
                |r, (at, total, stop)| r.set_position(at + 1, total).tab_stop(stop),
            )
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
            .child(tiny(self.name));
        match slot {
            Some(slot) => tile.on_click(move |e, window, cx| {
                slot.walk.update(cx, |w, cx| w.go(slot.at, window, cx));
                if let Some(f) = &on_click {
                    f(e, window, cx);
                }
            }),
            None => tile.when_some(on_click, |b, f| b.on_click(f)),
        }
    }
}

/// Theme tiles arranged in a grid, walked as one radio group with arrow keys.
#[derive(IntoElement)]
pub struct ThemeTiles {
    id: ElementId,
    group: RadioGroup,
    columns: usize,
    tiles: Vec<ThemeTile>,
}

pub fn theme_tiles(
    id: impl Into<ElementId>,
    group: RadioGroup,
    columns: usize,
    tiles: impl IntoIterator<Item = ThemeTile>,
) -> ThemeTiles {
    ThemeTiles {
        id: id.into(),
        group,
        columns,
        tiles: tiles.into_iter().collect(),
    }
}

struct Slot {
    at: usize,
    total: usize,
    stop: bool,
    focus: FocusHandle,
    walk: Entity<Walk>,
}

struct Walk {
    at: usize,
    focus: Vec<FocusHandle>,
}

impl Walk {
    fn go(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if to < self.focus.len() {
            self.at = to;
            self.focus[to].focus(window, cx);
            cx.notify();
        }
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
        self.draw(None, window, cx)
    }
}

impl RenderOnce for ThemeTiles {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let total = self.tiles.len();
        let last = total.saturating_sub(1);
        let picked = self.tiles.iter().position(|t| t.picked).unwrap_or(0);
        let walk = window.use_keyed_state((self.id.clone(), "walk"), cx, |_, _| Walk {
            at: picked,
            focus: Vec::new(),
        });
        let (at, focus) = walk.update(cx, |w, cx| {
            w.focus.resize_with(total, || cx.focus_handle());
            w.at = match w.focus.iter().any(|f| f.is_focused(window)) {
                true => w.at.min(last),
                false => picked.min(last),
            };
            (w.at, w.focus.clone())
        });
        let tiles: Vec<_> = self
            .tiles
            .into_iter()
            .enumerate()
            .map(|(at_ix, tile)| {
                tile.draw(
                    Some(Slot {
                        at: at_ix,
                        total,
                        stop: at_ix == at,
                        focus: focus[at_ix].clone(),
                        walk: walk.clone(),
                    }),
                    window,
                    cx,
                )
            })
            .collect();
        let cols = self.columns.max(1);
        let group = self
            .group
            .grid()
            .grid_cols(cols as u16)
            .gap(space::LG)
            .children(tiles);
        walks_grid(group, at, total, cols, move |to, window, cx| {
            walk.update(cx, |w, cx| w.go(to, window, cx));
        })
    }
}
