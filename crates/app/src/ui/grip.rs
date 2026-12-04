//! Panes resized by a grip on one edge, their size kept as `size.<key>` in ui.json.

use gpui_kit::{
    Along, App, AppContext, Axis, Div, DragMoveEvent, ElementId, Empty, Entity, EntityId,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Render, RenderOnce,
    SharedString, StatefulInteractiveElement, StyleRefinement, Styled, Window, div,
    prelude::FluentBuilder, px, relative,
};

use gpui_kit::base::TestSupportExt;

use crate::ui::theme::{radius, theme};
use kernel::ui_state;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(IntoElement)]
pub struct Pane {
    key: SharedString,
    edge: Edge,
    size: f32,
    min: f32,
    max: f32,
    state: Option<(Entity<Size>, Pixels, bool)>,
    base: Div,
}

/// The layout can constrain this pane without changing its saved size; a double click resets it.
pub fn pane(key: impl Into<SharedString>, edge: Edge, size: f32, min: f32, max: f32) -> Pane {
    Pane {
        key: key.into(),
        edge,
        size,
        min,
        max: max.max(min),
        state: None,
        base: div().relative().flex_none(),
    }
}

struct Resize(EntityId);

struct Dragging;

impl Render for Dragging {
    fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub(crate) struct Size {
    preferred: f32,
    pub(crate) fit_to_room: bool,
    grab: (Pixels, Option<Pixels>),
}

impl Size {
    pub(crate) fn load(key: &str, default: f32, cx: &App) -> Self {
        Self {
            preferred: ui_state::get::<f32>(&format!("size.{key}"), cx)
                .filter(|s| *s > 0.)
                .unwrap_or(default),
            fit_to_room: false,
            grab: (px(0.), None),
        }
    }

    pub(crate) fn pixels(&self, min: f32, max: f32) -> Pixels {
        px(self.preferred.clamp(min, max))
    }
}

impl Pane {
    pub(crate) fn with_size(mut self, state: Entity<Size>, width: Pixels, open: bool) -> Self {
        self.state = Some((state, width, open));
        self
    }
}

impl RenderOnce for Pane {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Pane {
            key,
            edge,
            size: default,
            min,
            max,
            ..
        } = self;
        let (size, extent, show_grip) = self.state.unwrap_or_else(|| {
            let size =
                window.use_keyed_state(key.clone(), cx, |_, cx| Size::load(&key, default, cx));
            let extent = size.read(cx).pixels(min, max);
            (size, extent, true)
        });
        let id = size.entity_id();
        let axis = if matches!(edge, Edge::Top | Edge::Bottom) {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        let sign = if matches!(edge, Edge::Right | Edge::Bottom) {
            1.
        } else {
            -1.
        };
        let t = theme(cx);
        let (pressed, saved, reset) = (size.clone(), size.clone(), size.clone());
        let (saved_key, reset_key) = (key.clone(), key.clone());
        let grip = div()
            .id(ElementId::Name(format!("grip.{key}").into()))
            .test_support()
            .absolute()
            .hover(|s| s.bg(t.selected_ring))
            .map(|g| match edge {
                Edge::Top => g
                    .top_0()
                    .left(px(14.))
                    .right(px(14.))
                    .h(px(4.))
                    .rounded_b(radius::BADGE)
                    .cursor_row_resize(),
                Edge::Bottom => g
                    .bottom_0()
                    .left(px(14.))
                    .right(px(14.))
                    .h(px(4.))
                    .rounded_t(radius::BADGE)
                    .cursor_row_resize(),
                _ => g
                    .top(px(14.))
                    .bottom(px(14.))
                    .w(px(4.))
                    .cursor_col_resize()
                    .map(|g| match edge {
                        Edge::Left => g.left_0().rounded_r(radius::BADGE),
                        _ => g.right_0().rounded_l(radius::BADGE),
                    }),
            })
            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                pressed.update(cx, |s, _| s.grab = (e.position.along(axis), None));
            })
            .on_click(move |e, _, cx| {
                if e.click_count() > 1 {
                    reset.update(cx, |s, cx| {
                        s.preferred = default;
                        cx.notify();
                    });
                    ui_state::set(&format!("size.{reset_key}"), default, cx);
                }
            })
            .on_drag(Resize(id), move |_, _, _, cx| {
                let view = cx.new(|_| Dragging);
                let (size, key) = (saved.clone(), saved_key.clone());
                // The drag's view goes when the drag ends, wherever the mouse is released.
                cx.observe_release(&view, move |_, cx| {
                    ui_state::set(&format!("size.{key}"), size.read(cx).preferred, cx);
                })
                .detach();
                view
            });
        let limit = relative(0.8);
        self.base
            .map(|p| match edge {
                Edge::Top | Edge::Bottom => p.h(extent).max_h(limit),
                _ => p.w(extent).max_w(limit),
            })
            .on_drag_move(move |e: &DragMoveEvent<Resize>, _, cx| {
                if e.drag(cx).0 != id {
                    return;
                }
                size.update(cx, |s, cx| {
                    let (at, from) = &mut s.grab;
                    let from = *from.get_or_insert(e.bounds.size.along(axis));
                    let delta = e.event.position.along(axis) - *at;
                    s.preferred = f32::from(from + delta * sign).round().clamp(min, max);
                    s.fit_to_room = false;
                    cx.notify();
                });
            })
            .children(show_grip.then_some(grip))
    }
}

impl Styled for Pane {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Pane {
    fn extend(&mut self, elements: impl IntoIterator<Item = gpui_kit::AnyElement>) {
        self.base.extend(elements)
    }
}
