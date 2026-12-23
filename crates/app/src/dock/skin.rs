//! The live panes and tab strips in our theme.

mod rename;
mod tab_bar;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;

use super::{DocTab, DragDoc, Missing, hooks, missing, panes};
use crate::{actions, keymap};
use gpui_kit::base::dock::{
    DockArea, DockAreaRenderer, DropIndicator, NodeId, PanelId, PanelState, PanelView,
    TabGroupContext, TabGroupRenderer,
};
use gpui_kit::base::{ElementExt, ResizeHandleContext, ResizeHandleState, TestSupportExt};
use gpui_kit::{
    AnyElement, AnyView, App, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Pixels, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, prelude::FluentBuilder,
};
use kit::basis::{column, panel, small};
use kit::colors;
use kit::patterns::list_row;
use kit::tokens::{DOT, ICON_SMALL, height, radius, space, text, width};

pub struct Skin {
    area: WeakEntity<DockArea>,
    fit: Rc<Fit>,
}

pub(super) fn register(cx: &mut App) -> actions::Registration {
    rename::register(cx)
}

impl Skin {
    pub fn new(cx: &mut Context<DockArea>) -> Rc<Self> {
        Rc::new(Skin {
            area: cx.weak_entity(),
            fit: Rc::default(),
        })
    }
}

/// What the strips measured when last painted: each one's room for tabs, each tab's width.
#[derive(Default)]
struct Fit {
    room: RefCell<HashMap<NodeId, Pixels>>,
    tabs: RefCell<HashMap<(PanelId, SharedString, bool, bool), Pixels>>,
    drop: Cell<Option<(NodeId, Option<gpui_kit::base::Placement>)>>,
}

/// Keeps `width` under `key`, and draws again when it moved.
fn measured<K: Eq + Hash>(
    widths: &RefCell<HashMap<K, Pixels>>,
    key: K,
    width: Pixels,
    window: &mut Window,
) {
    if widths.borrow_mut().insert(key, width) != Some(width) {
        window.refresh();
    }
}

const TAB_GAP: f32 = 4.;

/// The tabs of `widths` that fit in `room`, leaving `more` room for the overflow button when some
/// do not; the active one stays, in the last slot if need be.
fn fit(widths: &[f32], active: Option<usize>, room: f32, more: f32) -> Vec<usize> {
    let w = |i: usize| widths[i] + TAB_GAP;
    let all = 0..widths.len();
    if all.clone().map(w).sum::<f32>() <= room {
        return all.collect();
    }
    let room = room - more;
    let mut used = 0.;
    let mut kept: Vec<usize> = all
        .take_while(|&i| {
            used += w(i);
            used <= room
        })
        .collect();
    if let Some(a) = active.filter(|a| !kept.contains(a)) {
        let mut used = kept.iter().map(|&i| w(i)).sum::<f32>() + w(a);
        while used > room
            && let Some(i) = kept.pop()
        {
            used -= w(i);
        }
        kept.push(a);
    }
    kept
}

/// A tab's width before it was first painted.
fn estimate(
    title: &str,
    inline_close: bool,
    unsaved: bool,
    has_icon: bool,
    has_badge: bool,
    window: &Window,
    cx: &App,
) -> f32 {
    let title = SharedString::from(title.replace('\n', " "));
    let mut run = window.text_style().to_run(title.len());
    run.font = gpui_kit::font(kit::theme(cx).font.clone());
    run.font.weight = FontWeight::MEDIUM;
    let text = window
        .text_system()
        .shape_line(title, text::small(), &[run], None);
    let more = |on: bool, wide: Pixels| if on { wide + space::ICON } else { Pixels::ZERO };
    let end = match inline_close {
        true => space::ICON + height::letter() + space::XS,
        false => space::TAB,
    };
    (space::TAB
        + text.width.min(width::tag())
        + end
        + more(!inline_close && unsaved, DOT)
        + more(has_icon, ICON_SMALL)
        + more(has_badge, DOT))
    .as_f32()
}

impl DockAreaRenderer for Skin {
    fn frame(&self, _: &mut Window, _: &mut App) -> Stateful<Div> {
        div().id("dock").size_full()
    }

    fn center_frame(&self, _: &mut Window, _: &mut App) -> Stateful<Div> {
        div().id("dock.center")
    }

    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let c = colors(cx);
        let lit = handle.state() != ResizeHandleState::Idle;
        let color = if lit { c.ring } else { c.line };
        let focus_color = c.run;
        Some(
            div()
                .id("pane.splitter")
                .test_support()
                .role(Role::Splitter)
                .aria_label("Line between the halves")
                .aria_description("Use arrow keys to resize. Press Home to reset the sizes.")
                .aria_orientation(gpui_kit::accesskit::Orientation::Horizontal)
                .tab_index(0)
                .flex_none()
                .size_full()
                .bg(color)
                .focus_visible(move |style| style.bg(focus_color))
                .on_mouse_down(MouseButton::Left, move |e, w, cx| {
                    if e.click_count == 2 && panes::adjust_split(None, w, cx) {
                        cx.stop_propagation();
                    }
                })
                .on_key_down(move |e: &KeyDownEvent, w, cx| {
                    if e.keystroke.modifiers.modified() {
                        return;
                    }
                    let delta = match e.keystroke.key.as_str() {
                        "up" => Some(-8.),
                        "down" => Some(8.),
                        "home" | "enter" => None,
                        _ => return,
                    };
                    if panes::adjust_split(delta, w, cx) {
                        cx.stop_propagation();
                    }
                })
                .into_any_element(),
        )
    }

    fn build_placeholder(
        &self,
        state: &PanelState,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn PanelView>> {
        Some(missing(state, cx))
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(Group(self.area.clone(), self.fit.clone()))
    }
}

struct Group(WeakEntity<DockArea>, Rc<Fit>);

/// What a tab shows: an app, a document, or a saved panel this build lacks.
struct Label {
    id: SharedString,
    title: SharedString,
    /// The tooltip, with the chord that toggles the app.
    tip: Option<SharedString>,
    doc: Option<Entity<DocTab>>,
    unsaved: bool,
}

impl Label {
    fn marked(&self) -> SharedString {
        match self.unsaved {
            true => format!("{} •", self.title).into(),
            false => self.title.clone(),
        }
    }
}

fn labels(group: &TabGroupContext, cx: &App) -> Vec<Label> {
    let label = |(ix, p): (usize, &Arc<dyn PanelView>)| {
        let view = p.view();
        if let Ok(m) = view.clone().downcast::<Missing>() {
            return Label {
                id: format!("tab.missing.{ix}").into(),
                title: m.read(cx).title(),
                tip: None,
                doc: None,
                unsaved: false,
            };
        }
        match view.downcast::<DocTab>() {
            Ok(d) => {
                let tab = d.read(cx);
                Label {
                    id: tab.id(),
                    title: tab.title(cx),
                    tip: tab.tip(cx),
                    unsaved: tab.unsaved(cx),
                    doc: Some(d),
                }
            }
            Err(_) => Label {
                id: format!("tab.{ix}").into(),
                title: "Missing".into(),
                tip: None,
                doc: None,
                unsaved: false,
            },
        }
    };
    group.panels().iter().enumerate().map(label).collect()
}

impl TabGroupRenderer for Group {
    fn frame(&self, group: &TabGroupContext, _: &mut Window, _: &mut App) -> Stateful<Div> {
        let node = group.node();
        let id = ("group", node.as_u64() as usize);
        let zoomed = group.is_zoomed();
        div()
            .id(id)
            .overflow_hidden()
            .on_prepaint(move |b, _, cx| {
                if !zoomed {
                    panes::measure(node, b, cx);
                }
            })
            .capture_any_mouse_down(move |_, w, cx| panes::click(node, w, cx))
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let labels = labels(group, cx);
        let c = colors(cx);
        let active = group.active_ix();
        let count = group.panels().len();
        let mut meta = tab_bar::collect_meta(group, &labels, cx);
        let node = group.node();
        let focused = self
            .0
            .upgrade()
            .is_none_or(|a| panes::is_focused(a.read(cx), node, cx));
        let widths = self.tab_widths(&labels, &meta, active, window, cx);
        let at = (active < count).then_some(active);
        let room = self.1.room.borrow().get(&node).copied();
        let more_w = (height::control() + space::XS).as_f32();
        let kept: Vec<usize> = match room {
            Some(room) => fit(&widths, at, room.as_f32(), more_w),
            None => (0..count).collect(),
        };
        let hidden: Vec<usize> = (0..count).filter(|ix| !kept.contains(ix)).collect();
        let strip_ctx = tab_bar::TabStrip {
            group,
            labels: &labels,
            ids: &meta.ids,
            can_close: &meta.can_close,
            active,
            focused,
            sole: kept.len() == 1,
        };
        let tabs: Vec<_> = kept
            .into_iter()
            .map(|ix| {
                let marks = (meta.badges[ix].take(), meta.says[ix].take());
                self.tab_item(ix, &strip_ctx, marks, window, cx)
            })
            .collect();
        let more = (!hidden.is_empty())
            .then(|| tab_bar::overflow_menu(&hidden, &labels, &meta.ids, node, cx));
        let (sole_pane, first_pane) = self.0.upgrade().map_or((true, true), |a| {
            let area = a.read(cx);
            (panes::count(area) <= 1, panes::is_first(area, node))
        });
        let ends = hooks::strip_ends(cx).filter(|_| first_pane);
        let (top_left, top_right) = ends.map_or((false, false), |ends| (ends.corners)(window, cx));
        let lead = ends.and_then(|ends| (ends.lead)(window, cx));
        let trail = ends.and_then(|ends| (ends.trail)(cx));
        let lights = top_left
            .then(|| kit::frame::lights(("tabs.lights", node.as_u64() as usize), window, cx))
            .flatten();
        let has_lights = lights.is_some();
        let controls = top_right
            .then(|| kit::frame::window_buttons(window, cx))
            .flatten();
        let end = if top_left || top_right {
            kit::frame::grab(("tabs.grab", node.as_u64() as usize), window, cx)
                .test_support()
                .flex_1()
                .min_w_0()
                .h_full()
                .on_drop(move |drag: &panes::Drag, w, cx| {
                    panes::drop_tab(drag, node, Some(count), None, w, cx)
                })
                .into_any_element()
        } else {
            div()
                .id("tabs.end")
                .flex_1()
                .min_w_0()
                .h(height::control())
                .on_drop(move |drag: &panes::Drag, w, cx| {
                    panes::drop_tab(drag, node, Some(count), None, w, cx)
                })
                .into_any_element()
        };
        let strip = self.tab_strip(node, tabs, end, more);
        div()
            .id(("tabs", node.as_u64() as usize))
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XS)
            .overflow_hidden()
            .h(height::head())
            .when(!has_lights, |d| d.pl(space::MD))
            .pr(space::MD)
            .drag_over::<DragDoc>({
                let hover = c.hov;
                move |d, _, _, _| d.bg(hover)
            })
            .on_drop(move |d: &DragDoc, window, cx| {
                super::drop_doc(d.doc.clone(), Some(node), window, cx)
            })
            .children(lights)
            .children(lead)
            .child(strip)
            .when(group.is_zoomed(), |d| {
                let hidden = self
                    .0
                    .upgrade()
                    .map_or(0, |a| panes::count(a.read(cx)).saturating_sub(1));
                let words = small(format!("{hidden} panes hidden")).dim();
                d.child(div().flex_none().child(words))
            })
            .child(panes::new_menu(node))
            .children(trail)
            .when(!sole_pane, |d| d.child(panes::pane_menu(node)))
            .children(controls)
            .into_any_element()
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        _: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let node = group.node();
        let highlight = self
            .1
            .drop
            .get()
            .filter(|(n, _)| *n == node && cx.has_active_drag());
        let fit = self.1.clone();
        let drop_fit = self.1.clone();
        div()
            .id(("pane.body", node.as_u64() as usize))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(panel)
            .map(|d| {
                let c = colors(cx);
                d.relative()
                    .on_drag_move::<panes::Drag>(move |e, w, _| {
                        let inside = e.bounds.contains(&e.event.position);
                        let next = inside.then(|| (node, panes::zone(e.bounds, e.event.position)));
                        let clear = !inside && fit.drop.get().is_some_and(|(n, _)| n == node);
                        if (inside || clear) && fit.drop.replace(next) != next {
                            w.refresh();
                        }
                    })
                    .on_drop(move |drag: &panes::Drag, w, cx| {
                        let side = drop_fit
                            .drop
                            .take()
                            .filter(|(n, _)| *n == node)
                            .and_then(|(_, side)| side);
                        panes::drop_tab(drag, node, None, side, w, cx);
                    })
                    .when_some(highlight, |d, (_, side)| {
                        use gpui_kit::base::Placement::*;
                        let band = gpui_kit::relative(0.35);
                        let overlay = div()
                            .absolute()
                            .bg(c.sel)
                            .border_1()
                            .border_dashed()
                            .border_color(c.ring);
                        let overlay = match side {
                            Some(Top) => overlay.top_0().left_0().right_0().h(band),
                            Some(Bottom) => overlay.bottom_0().left_0().right_0().h(band),
                            _ => overlay.inset_0(),
                        };
                        d.child(overlay)
                    })
            })
            .test_support()
            .into_any_element()
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let (to, c) = (indicator.to(), colors(cx));
        Some(
            div()
                .absolute()
                .left(to.origin().x)
                .top(to.origin().y)
                .w(to.size().width)
                .h(to.size().height)
                .bg(c.sel)
                .border_1()
                .border_color(c.ring)
                .rounded(radius::PANE)
                .into_any_element(),
        )
    }
}

struct Preview(SharedString);

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dragged(self.0.clone(), cx)
    }
}

/// What follows the pointer while a tab or a document is dragged.
pub(super) fn dragged(title: SharedString, cx: &App) -> Div {
    panel(cx).px(space::TAB).py(space::XS).child(small(title))
}

/// Rows that run their action, each with its chord.
pub(super) fn hints(cx: &App) -> Div {
    let hints = [
        ("Go to file", "file.goto"),
        ("Search everywhere", "search.everywhere"),
        ("Find in files", "find.inFiles"),
    ];
    let row = |(i, (label, id)): (usize, (&'static str, &'static str))| {
        list_row(("dock.hint", i), label)
            .aside(keymap::chord_for(id, cx))
            .on_click(move |_, window, cx| actions::dispatch(window, cx, id))
    };
    column()
        .gap_0()
        .w(width::menu_most())
        .children(hints.into_iter().enumerate().map(row))
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn tabs_that_do_not_fit_leave_from_the_end_and_the_active_one_stays() {
        let w = [96.; 5];
        assert_eq!(fit(&w, Some(4), 500., 32.), [0, 1, 2, 3, 4], "all fit");
        assert_eq!(
            fit(&w, Some(0), 400., 32.),
            [0, 1, 2],
            "room for the button"
        );
        assert_eq!(
            fit(&w, Some(4), 400., 32.),
            [0, 1, 4],
            "the active one takes the last slot"
        );
        assert_eq!(fit(&w, Some(4), 50., 32.), [4]);
        assert_eq!(
            fit(&[180., 180., 180.], Some(0), 404., 40.4),
            [0],
            "scaled more button reserves its full width"
        );
    }
}
