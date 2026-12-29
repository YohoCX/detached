//! The live panes and tab strips in our theme.

mod rename;
mod tab_bar;

pub(crate) use rename::{
    active_input as rename_input, commit as commit_rename, render_input as render_rename_input,
    start as start_rename,
};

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

#[derive(Debug, PartialEq)]
struct Fitted {
    kept: Vec<usize>,
    /// Unpicked tools show as icons with a tip.
    icons: bool,
    /// Opened tabs shrink to at most this width.
    open_max: Option<f32>,
}

/// Largest uniform width cap `>= floor` so `indices` fit in `room`.
fn cap_for(widths: &[f32], indices: &[usize], room: f32, floor: f32) -> f32 {
    if indices.is_empty() {
        return floor;
    }
    let mut sorted: Vec<f32> = indices.iter().map(|&i| widths[i]).collect();
    sorted.sort_by(f32::total_cmp);
    let mut rem = room;
    let mut left = sorted.len();
    for w in sorted {
        let share = rem / left as f32 - TAB_GAP;
        if w <= share {
            rem -= w + TAB_GAP;
            left -= 1;
        } else {
            return share.max(floor);
        }
    }
    floor
}

/// Fits tabs in `room`: standing tabs never leave the strip; the unpicked `tools`, which they are
/// among, become icons first, then opened tabs shrink to `min_open`, then opened tabs go to `…`
/// (keeping the active one).
fn fit(
    widths: &[f32],
    (standing, tools): (&[bool], &[bool]),
    active: Option<usize>,
    room: f32,
    icon_w: f32,
    min_open: f32,
    more: f32,
) -> Fitted {
    let slot = |w: f32| w + TAB_GAP;
    let all: Vec<usize> = (0..widths.len()).collect();
    if all.iter().map(|&i| slot(widths[i])).sum::<f32>() <= room {
        return Fitted {
            kept: all,
            icons: false,
            open_max: None,
        };
    }
    let narrowed = |i: usize| match tools[i] && active != Some(i) {
        true => icon_w.min(widths[i]),
        false => widths[i],
    };
    let widths: Vec<f32> = all.iter().map(|&i| narrowed(i)).collect();
    if widths.iter().map(|&w| slot(w)).sum::<f32>() <= room {
        return Fitted {
            kept: all,
            icons: true,
            open_max: None,
        };
    }
    let standing_used: f32 = all
        .iter()
        .filter(|&&i| standing[i])
        .map(|&i| slot(widths[i]))
        .sum();
    let opened: Vec<usize> = all.iter().copied().filter(|&i| !standing[i]).collect();
    if opened.is_empty() {
        return Fitted {
            kept: all,
            icons: true,
            open_max: None,
        };
    }
    let open_min = |i: usize| slot(widths[i].min(min_open));
    let opened_min: f32 = opened.iter().map(|&i| open_min(i)).sum();
    if standing_used + opened_min <= room {
        let cap = cap_for(&widths, &opened, room - standing_used, min_open);
        return Fitted {
            kept: all,
            icons: true,
            open_max: Some(cap),
        };
    }
    let avail = (room - more - standing_used).max(0.);
    let mut used = 0.;
    let mut kept_open: Vec<usize> = opened
        .iter()
        .copied()
        .take_while(|&i| {
            let w = open_min(i);
            if used + w <= avail {
                used += w;
                true
            } else {
                false
            }
        })
        .collect();
    if let Some(a) = active.filter(|&a| !standing[a] && !kept_open.contains(&a)) {
        let mut used: f32 = kept_open.iter().map(|&i| open_min(i)).sum::<f32>() + open_min(a);
        while used > avail
            && let Some(i) = kept_open.pop()
        {
            used -= open_min(i);
        }
        kept_open.push(a);
    }
    let cap = (!kept_open.is_empty()).then(|| cap_for(&widths, &kept_open, avail, min_open));
    let mut kept: Vec<usize> = all
        .into_iter()
        .filter(|&i| standing[i] || kept_open.contains(&i))
        .collect();
    kept.sort_unstable();
    Fitted {
        kept,
        icons: true,
        open_max: cap,
    }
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

/// The empty end of a strip of tabs: takes a dropped tab, and moves the window when it is its top.
fn strip_end(node: NodeId, count: usize) -> AnyElement {
    div()
        .id("tabs.end")
        .test_support()
        .h(height::control())
        .flex_1()
        .min_w_0()
        .on_drop(move |drag: &panes::Drag, w, cx| {
            panes::drop_tab(drag, node, Some(count), None, w, cx)
        })
        .into_any_element()
}

impl TabGroupRenderer for Group {
    fn frame(&self, group: &TabGroupContext, _: &mut Window, _: &mut App) -> Stateful<Div> {
        let node = group.node();
        let id = ("group", node.as_u64() as usize);
        div()
            .id(id)
            .overflow_hidden()
            .on_prepaint(move |b, _, cx| panes::measure(node, b, cx))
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
        let standing: Vec<bool> = meta.can_close.iter().map(|c| !c).collect();
        let at = (active < count).then_some(active);
        let room = self.1.room.borrow().get(&node).copied();
        let icon_w = height::control().as_f32();
        let min_open = width::letters(12).as_f32();
        let more_w = (height::control() + space::XS).as_f32();
        let fitted = match room {
            Some(room) => fit(
                &widths,
                (&standing, &meta.tools),
                at,
                room.as_f32(),
                icon_w,
                min_open,
                more_w,
            ),
            None => Fitted {
                kept: (0..count).collect(),
                icons: false,
                open_max: None,
            },
        };
        let kept = fitted.kept;
        let hidden: Vec<usize> = (0..count).filter(|ix| !kept.contains(ix)).collect();
        let strip_ctx = tab_bar::TabStrip {
            group,
            labels: &labels,
            ids: &meta.ids,
            can_close: &meta.can_close,
            tools: &meta.tools,
            active,
            focused,
            sole: kept.len() == 1,
            icons: fitted.icons,
            open_max: fitted.open_max,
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
        let lead = ends.and_then(|ends| (ends.lead)(window, cx));
        let trail = ends.and_then(|ends| (ends.trail)(cx));
        let end = strip_end(node, count);
        let strip = self.tab_strip(node, tabs, end, more);
        div()
            .id(("tabs", node.as_u64() as usize))
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XS)
            .overflow_hidden()
            .h(height::head())
            .px(space::MD)
            .drag_over::<DragDoc>({
                let hover = c.hov;
                move |d, _, _, _| d.bg(hover)
            })
            .on_drop(move |d: &DragDoc, window, cx| {
                super::drop_doc(d.doc.clone(), Some(node), window, cx)
            })
            .children(lead)
            .child(strip)
            .child(panes::new_menu(node))
            .children(trail)
            .when(!sole_pane, |d| d.child(panes::pane_menu(node)))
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
        let area = self.0.clone();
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
                    .on_drag_move::<panes::Drag>(move |e, w, cx| {
                        let inside = e.bounds.contains(&e.event.position);
                        let next = inside.then(|| {
                            let split = area
                                .upgrade()
                                .is_some_and(|a| panes::can_split(a.read(cx), node, cx));
                            let side = split
                                .then(|| panes::zone(e.bounds, e.event.position))
                                .flatten();
                            (node, side)
                        });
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
    use detached_core::git::testutil::Sandbox;
    use gpui_kit::base::dock::{DockPlacement, InsertTarget, Panel, PanelEvent};
    use gpui_kit::base::{Placement, Root};
    use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{
        AppContext, EventEmitter, FocusHandle, Focusable, TestAppContext, VisualTestContext, point,
        px, size,
    };

    use super::*;

    #[test]
    fn tabs_that_do_not_fit_leave_from_the_end_and_the_active_one_stays() {
        let w = [96.; 5];
        let open = [false; 5];
        assert_eq!(
            fit(&w, (&open, &open), Some(4), 500., 28., 96., 32.).kept,
            [0, 1, 2, 3, 4],
            "all fit"
        );
        assert_eq!(
            fit(&w, (&open, &open), Some(0), 400., 28., 96., 32.).kept,
            [0, 1, 2],
            "room for the button"
        );
        assert_eq!(
            fit(&w, (&open, &open), Some(4), 400., 28., 96., 32.).kept,
            [0, 1, 4],
            "the active one takes the last slot"
        );
        assert_eq!(
            fit(&w, (&open, &open), Some(4), 50., 28., 96., 32.).kept,
            [4]
        );
        assert_eq!(
            fit(
                &[180., 180., 180.],
                (&[false; 3], &[false; 3]),
                Some(0),
                404.,
                28.,
                180.,
                40.4
            )
            .kept,
            [0],
            "scaled more button reserves its full width"
        );
    }

    #[test]
    fn an_opened_tool_becomes_an_icon_before_a_document_shrinks() {
        let w = [80., 110., 110.];
        let (standing, tools) = ([true, false, false], [true, true, false]);
        let fit = |active, room| fit(&w, (&standing, &tools), Some(active), room, 28., 64., 32.);
        let icons = fit(0, 240.);
        assert_eq!((&icons.kept[..], icons.open_max), (&[0, 1, 2][..], None));
        let picked = fit(1, 240.);
        assert!(picked.open_max.is_some(), "the picked tool keeps its name");
    }

    #[test]
    fn standing_tabs_iconify_then_opened_tabs_shrink_then_overflow() {
        // 3 standing (Mission, Changes, Files) + 4 opened tabs.
        let w = [80., 80., 70., 110., 110., 110., 110.];
        let s = [true, true, true, false, false, false, false];
        // Plenty of room: everything full.
        let full = fit(&w, (&s, &s), Some(0), 800., 28., 64., 32.);
        assert_eq!(
            (&full.kept[..], full.icons, full.open_max),
            (&[0, 1, 2, 3, 4, 5, 6][..], false, None)
        );
        // Short of room: unpicked standing tabs become icons, opened tabs still full.
        let icons = fit(&w, (&s, &s), Some(0), 620., 28., 64., 32.);
        assert_eq!(
            (&icons.kept[..], icons.icons, icons.open_max),
            (&[0, 1, 2, 3, 4, 5, 6][..], true, None)
        );
        // Tighter: opened tabs shrink, none overflow yet.
        let shrunk = fit(&w, (&s, &s), Some(0), 440., 28., 64., 32.);
        assert_eq!(&shrunk.kept[..], &[0, 1, 2, 3, 4, 5, 6]);
        assert!(shrunk.icons);
        assert!(shrunk.open_max.is_some_and(|c| (64.0..110.0).contains(&c)));
        // Narrowest panel width: standing tabs still stay, opened tabs overflow to `…`.
        let narrow = fit(&w, (&s, &s), Some(6), 280., 28., 64., 32.);
        assert!(narrow.icons);
        assert!(narrow.kept.contains(&0) && narrow.kept.contains(&1) && narrow.kept.contains(&2));
        assert!(narrow.kept.contains(&6), "active opened tab stays");
        assert!(narrow.kept.len() < 7, "some opened tabs go to overflow");
    }

    struct Stub(FocusHandle);
    impl EventEmitter<PanelEvent> for Stub {}
    impl Focusable for Stub {
        fn focus_handle(&self, _: &App) -> FocusHandle {
            self.0.clone()
        }
    }
    impl Render for Stub {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }
    impl Panel for Stub {
        fn panel_name(&self) -> &'static str {
            "stub"
        }
        fn dump(&self, _: &App) -> PanelState {
            PanelState::new("stub")
        }
    }

    #[gpui_kit::test]
    fn split_preview_is_suppressed_when_already_split_or_too_short(cx: &mut TestAppContext) {
        let Sandbox { dir: _dir, state } = Sandbox::new();
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            kit::init(cx);
            kernel::init(Arc::new(state), cx);
        });
        cx.run_until_parked();

        let (mut area, mut skin, mut b_id) = (None, None, None);
        let (_, cx) = cx.add_window_view(|w, cx| {
            let dock = cx.new(|cx| {
                let s = Skin::new(cx);
                skin = Some(s.clone());
                let mut d = DockArea::new("dock", Some(2), w, cx).with_renderer(s);
                let a = cx.new(|cx| Stub(cx.focus_handle()));
                let b = cx.new(|cx| Stub(cx.focus_handle()));
                b_id = Some(b.panel_id(cx));
                d.add_panel(a, DockPlacement::Center, None, w, cx);
                d.add_panel(b, DockPlacement::Center, None, w, cx);
                d
            });
            area = Some(dock.clone());
            Root::new(dock, w, cx)
        });
        let (area, skin, b_id) = (area.unwrap(), skin.unwrap(), b_id.unwrap());

        let drag_bottom = |cx: &mut VisualTestContext, target: NodeId| {
            let (from, to) = cx.update(|w, cx| {
                w.activate_window();
                w.render_frame(cx);
                let tabs = w
                    .elements()
                    .into_iter()
                    .filter(|e| e.role() == Some(Role::Tab));
                let tab = tabs.min_by_key(|e| e.bounds().top()).unwrap();
                let b = w.find(("pane.body", target.as_u64() as usize)).bounds();
                let dst = point(b.center().x, b.bottom() - b.size.height * 0.15);
                (tab.bounds().center(), dst)
            });
            cx.update(|w, cx| {
                w.pointer_down(from, MouseButton::Left, cx);
                w.pointer_move(from + point(px(10.), px(0.)), Some(MouseButton::Left), cx);
                w.pointer_move(to, Some(MouseButton::Left), cx);
                w.render_frame(cx);
            });
            let got = skin.fit.drop.get();
            cx.update(|w, cx| {
                w.pointer_up(from, MouseButton::Left, cx);
                w.render_frame(cx);
            });
            got
        };

        cx.simulate_resize(size(px(800.), px(800.)));
        let node1 = cx.read(|cx| panes::groups(area.read(cx))[0].0);
        assert_eq!(
            drag_bottom(cx, node1),
            Some((node1, Some(Placement::Bottom)))
        );
        cx.simulate_resize(size(px(800.), px(180.)));
        assert_eq!(drag_bottom(cx, node1), Some((node1, None)));
        cx.simulate_resize(size(px(800.), px(800.)));
        cx.update(|w, cx| {
            let target = InsertTarget::Split {
                node: node1,
                placement: Placement::Bottom,
                size: None,
            };
            area.update(cx, |a, cx| a.move_panel(b_id, target, w, cx));
            w.render_frame(cx);
        });
        let node2 = cx.read(|cx| panes::groups(area.read(cx))[1].0);
        assert_eq!(drag_bottom(cx, node2), Some((node2, None)));
        cx.update(|_, cx| kernel::end(cx));
    }
}
