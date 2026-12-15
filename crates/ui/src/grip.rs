//! Panes resized by a grip on one edge, their size kept as `size.<key>` in ui.json.

use gpui_kit::{
    Along, App, AppContext, Axis, Div, DragMoveEvent, ElementId, Empty, Entity, EntityId,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, StyleRefinement, Styled, Window,
    accesskit::Orientation, div, prelude::FluentBuilder, px, relative,
};

use gpui_kit::base::TestSupportExt;
use kernel::ui_state;

use super::menu::ContextMenu;
use super::theme::{self, radius, theme};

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
    label: SharedString,
    edge: Edge,
    size: f32,
    min: f32,
    max: f32,
    gap: Option<Pixels>,
    state: Option<(Entity<Size>, Pixels, bool)>,
    base: Div,
}

/// The layout can constrain this pane without changing its saved size; a double click resets it.
pub fn pane(key: impl Into<SharedString>, edge: Edge, size: f32, min: f32, max: f32) -> Pane {
    Pane {
        key: key.into(),
        label: "Pane divider".into(),
        edge,
        size,
        min,
        max: max.max(min),
        gap: None,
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

pub struct Size {
    preferred: f32,
    pub fit_to_room: bool,
    grab: (Pixels, Option<Pixels>),
}

impl Size {
    pub fn load(key: &str, default: f32, cx: &App) -> Self {
        Self {
            preferred: ui_state::get::<f32>(&format!("size.{key}"), cx)
                .filter(|s| *s > 0.)
                .unwrap_or(default),
            fit_to_room: false,
            grab: (px(0.), None),
        }
    }

    pub fn pixels(&self, min: f32, max: f32) -> Pixels {
        px(self.preferred.clamp(min, max))
    }
}

impl Pane {
    pub fn named(mut self, label: &'static str) -> Self {
        self.label = label.into();
        self
    }

    /// Centers the grip in the `gap` beyond its edge instead of inside the pane.
    pub fn in_gap(mut self, gap: Pixels) -> Self {
        self.gap = Some(gap);
        self
    }

    pub fn with_size(mut self, state: Entity<Size>, width: Pixels, open: bool) -> Self {
        self.state = Some((state, width, open));
        self
    }
}

impl RenderOnce for Pane {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Pane {
            key,
            label,
            edge,
            size: default,
            min,
            max,
            gap,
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
        let (pressed, saved, reset, keyboard, menu) = (
            size.clone(),
            size.clone(),
            size.clone(),
            size.clone(),
            size.clone(),
        );
        let (saved_key, reset_key, keyboard_key, menu_key) =
            (key.clone(), key.clone(), key.clone(), key.clone());
        let grab = theme::scale(px(12.));
        let line = theme::scale(px(4.));
        let inset = gap.map_or(px(0.), |gap| -(gap + grab) / 2.);
        let mid = (grab - line) / 2.;
        let bar = div()
            .absolute()
            .group_hover("pane-divider", |s| s.bg(t.selected_ring))
            .map(|b| match (gap, edge) {
                (Some(_), Edge::Left | Edge::Right) => b
                    .top_0()
                    .bottom_0()
                    .left(mid)
                    .w(line)
                    .rounded(radius::BADGE),
                (Some(_), _) => b.left_0().right_0().top(mid).h(line).rounded(radius::BADGE),
                (None, Edge::Top) => b
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(line)
                    .rounded_b(radius::BADGE),
                (None, Edge::Bottom) => b
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(line)
                    .rounded_t(radius::BADGE),
                (None, Edge::Left) => b
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(line)
                    .rounded_r(radius::BADGE),
                (None, Edge::Right) => b
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(line)
                    .rounded_l(radius::BADGE),
            });
        let grip = div()
            .id(ElementId::Name(format!("grip.{key}").into()))
            .test_support()
            .group("pane-divider")
            .role(Role::Splitter)
            .aria_label(label)
            .aria_description("Use arrow keys to resize. Press Home to reset the size.")
            .aria_orientation(match axis {
                Axis::Horizontal => Orientation::Vertical,
                Axis::Vertical => Orientation::Horizontal,
            })
            .aria_numeric_value(f32::from(extent) as f64)
            .aria_min_numeric_value(min.into())
            .aria_max_numeric_value(max.into())
            .aria_numeric_value_step(8.)
            .tab_index(0)
            .absolute()
            .focus_visible(|s| s.border_1().border_color(t.selected_ring))
            .map(|g| match edge {
                Edge::Top | Edge::Bottom => {
                    g.left(px(14.)).right(px(14.)).h(grab).cursor_row_resize()
                }
                Edge::Left | Edge::Right => {
                    g.top(px(14.)).bottom(px(14.)).w(grab).cursor_col_resize()
                }
            })
            .map(|g| match edge {
                Edge::Top => g.top(inset),
                Edge::Bottom => g.bottom(inset),
                Edge::Left => g.left(inset),
                Edge::Right => g.right(inset),
            })
            .child(bar)
            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                pressed.update(cx, |s, _| s.grab = (e.position.along(axis), None));
            })
            .on_click(move |e, _, cx| {
                if e.click_count() > 1 {
                    set_size(&reset, &reset_key, default.clamp(min, max), cx);
                }
            })
            .on_key_down(move |e: &KeyDownEvent, _, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                let step = 8. * sign;
                let at = f32::from(extent);
                let width = match (axis, e.keystroke.key.as_str()) {
                    (Axis::Horizontal, "left") | (Axis::Vertical, "up") => at - step,
                    (Axis::Horizontal, "right") | (Axis::Vertical, "down") => at + step,
                    (_, "home" | "enter") => default,
                    _ => return,
                };
                cx.stop_propagation();
                set_size(&keyboard, &keyboard_key, width.clamp(min, max), cx);
            })
            .on_context_menu(move |_| {
                let (menu, key) = (menu.clone(), menu_key.clone());
                super::Menu::default().item("Reset pane size", move |_, cx| {
                    set_size(&menu, &key, default.clamp(min, max), cx)
                })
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
            .map(|mut p| match edge {
                Edge::Top | Edge::Bottom => {
                    if p.style().max_size.height.is_none() {
                        p = p.max_h(limit);
                    }
                    p.h(extent)
                }
                _ => {
                    if p.style().max_size.width.is_none() {
                        p = p.max_w(limit);
                    }
                    p.w(extent)
                }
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

fn set_size(size: &Entity<Size>, key: &str, preferred: f32, cx: &mut App) {
    size.update(cx, |size, cx| {
        size.preferred = preferred;
        size.fit_to_room = false;
        cx.notify();
    });
    ui_state::set(&format!("size.{key}"), preferred, cx);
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
