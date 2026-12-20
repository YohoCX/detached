//! The live panes and tab strips in our theme.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;

use super::{DocTab, DragDoc, Missing, missing, panes};
use crate::{actions, keymap};
use gpui_kit::base::dock::{
    DockArea, DockAreaRenderer, DropIndicator, NodeId, PanelId, PanelState, PanelView,
    TabGroupContext, TabGroupRenderer,
};
use gpui_kit::base::{ElementExt, ResizeHandleContext, ResizeHandleState, TestSupportExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, BoxShadow, Context, Div, Empty, Entity, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render,
    Role, SharedString, Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::FluentBuilder, px,
};
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::{self, DrawnMenu, Icon, TAB_TITLE, radius, space, text, theme, theme::control::CHEVRON};

pub struct Skin {
    area: WeakEntity<DockArea>,
    fit: Rc<Fit>,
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
    run.font = gpui_kit::font(ui::theme::sans(cx));
    run.font.weight = FontWeight::MEDIUM;
    let text = window
        .text_system()
        .shape_line(title, text::small(), &[run], None);
    text.width.min(TAB_TITLE).as_f32()
        + if inline_close { 34. } else { 20. }
        + if !inline_close && unsaved { 10. } else { 0. }
        + if has_icon { 18. } else { 0. }
        + if has_badge { 16. } else { 0. }
}

impl DockAreaRenderer for Skin {
    fn frame(&self, _: &mut Window, _: &mut App) -> Stateful<Div> {
        div().id("dock").size_full()
    }

    fn center_frame(&self, _: &mut Window, cx: &mut App) -> Stateful<Div> {
        div()
            .id("dock.center")
            .when_some(crate::sessions::provision::page(cx), |d, page| {
                d.child(
                    div()
                        .id("sessions.new.page")
                        .min_h_0()
                        .overflow_hidden()
                        .map(|mut d| {
                            d.style().flex_grow = Some(1e4);
                            d
                        })
                        .child(page),
                )
            })
    }

    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let t = theme(cx);
        let lit = handle.state() != ResizeHandleState::Idle;
        let color = if lit { t.selected_ring } else { t.line };
        let axis = handle.axis();
        let label = if axis == gpui_kit::Axis::Horizontal {
            "Workspace column divider"
        } else {
            "Workspace row divider"
        };
        let position = Rc::new(Cell::new(None));
        let measured = position.clone();
        let focus_color = t.accent;
        Some(
            div()
                .id("pane.splitter")
                .test_support()
                .role(Role::Splitter)
                .aria_label(label)
                .aria_description("Use arrow keys to resize. Press Home to reset the sizes.")
                .aria_orientation(if axis == gpui_kit::Axis::Horizontal {
                    gpui_kit::accesskit::Orientation::Vertical
                } else {
                    gpui_kit::accesskit::Orientation::Horizontal
                })
                .tab_index(0)
                .flex_none()
                .size_full()
                .bg(color)
                .focus_visible(move |style| style.bg(focus_color))
                .on_mouse_down(MouseButton::Left, move |e, w, cx| {
                    if e.click_count == 2 && panes::adjust_split(axis, e.position, None, w, cx) {
                        cx.stop_propagation();
                    }
                })
                .on_key_down(move |e: &KeyDownEvent, w, cx| {
                    if e.keystroke.modifiers.modified() {
                        return;
                    }
                    let Some(at) = position.get() else {
                        return;
                    };
                    let delta = match (axis, e.keystroke.key.as_str()) {
                        (gpui_kit::Axis::Horizontal, "left") | (gpui_kit::Axis::Vertical, "up") => {
                            Some(px(-8.))
                        }
                        (gpui_kit::Axis::Horizontal, "right")
                        | (gpui_kit::Axis::Vertical, "down") => Some(px(8.)),
                        (_, "home" | "enter") => None,
                        _ => return,
                    };
                    if panes::adjust_split(axis, at, delta, w, cx) {
                        cx.stop_propagation();
                    }
                })
                .on_prepaint(move |bounds, _, _| measured.set(Some(bounds.center())))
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
            .on_prepaint(move |b, w, cx| {
                if !zoomed {
                    panes::measure(node, b, w, cx);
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
        let t = theme(cx);
        if crate::sessions::provision::page(cx).is_some() {
            return Empty.into_any_element();
        }
        let active = group.active_ix();
        let count = group.panels().len();
        let ids: Vec<_> = group.panels().iter().map(|p| p.panel_id(cx)).collect();
        let can_close: Vec<bool> = (labels.iter().zip(&ids))
            .map(|(l, id)| match &l.doc {
                Some(doc) => gpui_kit::base::dock::Panel::closable(doc.read(cx), cx),
                None => group.is_panel_closable(*id, cx),
            })
            .collect();
        let node = group.node();
        let focused = self
            .0
            .upgrade()
            .is_none_or(|a| panes::is_focused(a.read(cx), node, cx));
        let shown = 0..count;
        let mut badges: Vec<Option<AnyElement>> = labels
            .iter()
            .map(|l| l.doc.as_ref().and_then(|d| d.read(cx).badge(cx)))
            .collect();
        let has_icon: Vec<bool> = labels
            .iter()
            .map(|l| {
                l.doc
                    .as_ref()
                    .is_some_and(|d| !matches!(d.read(cx).doc, kernel::doc::Doc::NewTab))
            })
            .collect();
        let widths: Vec<f32> = shown
            .clone()
            .map(|ix| {
                let inline_close = can_close[ix] && (active == ix || labels[ix].unsaved);
                let key = (
                    ids[ix],
                    labels[ix].title.clone(),
                    inline_close,
                    labels[ix].unsaved,
                );
                match self.1.tabs.borrow().get(&key) {
                    Some(w) => w.as_f32(),
                    None => estimate(
                        &labels[ix].title,
                        inline_close,
                        labels[ix].unsaved,
                        has_icon[ix],
                        badges[ix].is_some(),
                        window,
                        cx,
                    ),
                }
            })
            .collect();
        let at = (active < count).then_some(active);
        let room = self.1.room.borrow().get(&node).copied();
        let more_w = (ui::theme::segment::height() + space::XS).as_f32();
        let kept: Vec<usize> = match room {
            Some(room) => fit(&widths, at, room.as_f32(), more_w),
            None => (0..shown.len()).collect(),
        };
        let hidden: Vec<usize> = shown.filter(|ix| !kept.contains(ix)).collect();
        let sole = kept.len() == 1;
        let tabs: Vec<_> = kept
            .into_iter()
            .map(|ix| {
                let l = &labels[ix];
                let (on, id, closable) = (active == ix, ids[ix], can_close[ix]);
                let preview = l.doc.as_ref().is_some_and(|d| !d.read(cx).keep);
                let badge = badges[ix].take();
                let group_ = group.clone();
                let clicked = group.clone();
                let select = Rc::new(move |window: &mut Window, cx: &mut App| {
                    clicked.select_tab(ix, window, cx);
                    if let Some(a) = super::current_area(cx) {
                        a.update(cx, |a, cx| super::reveal(a, id, window, cx));
                    }
                });
                let pressed = select.clone();
                let doc = l.doc.clone();
                let closed = move |window: &mut Window, cx: &mut App| match &doc {
                    Some(d) => super::close_doc(d.clone(), window, cx),
                    None => group_.close(id, window, cx),
                };
                let closed = Rc::new(closed);
                let (title, kept) = (l.title.clone(), l.doc.clone());
                let inline_close = closable && (on || l.unsaved);
                let trailing = closable.then(|| {
                    let closed = closed.clone();
                    let icon = div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(l.unsaved, |d| {
                            d.invisible().group_hover("tab", |s| s.visible())
                        })
                        .child(Icon::Close.size(CHEVRON));
                    let btn = ui::icon_button("tab.close", icon, cx)
                        .test_support()
                        .relative()
                        .size(px(16.))
                        .min_w(px(16.))
                        .px_0()
                        .when(!inline_close, |b| b.tab_stop(false))
                        .when(l.unsaved, |b| {
                            b.child(
                                div()
                                    .id("tab.dirty")
                                    .test_support()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .group_hover("tab", |s| s.invisible())
                                    .child("•"),
                            )
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_hint_click(move |_, window, cx| {
                            cx.stop_propagation();
                            closed(window, cx)
                        });
                    if inline_close {
                        btn.into_any_element()
                    } else {
                        // Overlay on hover so inactive clean tabs do not reserve empty close width.
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right(space::XS)
                            .flex()
                            .items_center()
                            .pl(space::XXS)
                            .bg(t.tab_unfocused)
                            .rounded(radius::KBD)
                            .invisible()
                            .group_hover("tab", |s| s.visible())
                            .child(btn)
                            .into_any_element()
                    }
                });
                let fit = self.1.clone();
                let drag_fit = fit.clone();
                let drag_title = title.clone();
                let cache_key = (id, title.clone(), inline_close, l.unsaved);
                let ring = t.selected_ring;
                let others: Vec<_> = ids
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j != ix && can_close[j])
                    .map(|(_, &pid)| pid)
                    .collect();
                let to_right: Vec<_> = ids
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j > ix && can_close[j])
                    .map(|(_, &pid)| pid)
                    .collect();
                let all_closable: Vec<_> = ids
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| can_close[j])
                    .map(|(_, &pid)| pid)
                    .collect();
                let copy_path = l.doc.as_ref().and_then(|d| match &d.read(cx).doc {
                    kernel::doc::Doc::File(loc) => {
                        Some(ui::menu::checkout_path(&loc.repo, &loc.path))
                    }
                    kernel::doc::Doc::Diff(diff) => {
                        Some(ui::menu::checkout_path(&diff.repo, &diff.path))
                    }
                    kernel::doc::Doc::Loose(path) => Some(path.clone()),
                    _ => None,
                });
                let menu_closed = closed.clone();
                let menu_select = select.clone();
                let tab_focus = window
                    .use_keyed_state(
                        SharedString::from(format!("tab.focus.{id:?}")),
                        cx,
                        |_, cx| cx.focus_handle().tab_index(0).tab_stop(true),
                    )
                    .read(cx)
                    .clone();
                if let Some(path) = copy_path.as_deref()
                    && kernel::workspace::Workspace::get(cx)
                        .scope()
                        .id()
                        .is_local()
                {
                    crate::files::bind_reveal(
                        &tab_focus,
                        crate::files::RevealTarget::Path(std::path::PathBuf::from(path)),
                        cx,
                    );
                } else {
                    crate::files::unbind_reveal(&tab_focus, cx);
                }
                div()
                    .id(l.id.clone())
                    .test_support()
                    .track_focus(&tab_focus)
                    .role(Role::Tab)
                    .aria_toggled(on.into())
                    .aria_selected(on && focused)
                    .aria_label(l.marked())
                    .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                    .group("tab")
                    .flex()
                    .map(|d| match sole {
                        true => d
                            .flex_shrink(1.)
                            .min_w(ui::theme::control::tab_min())
                            .overflow_hidden(),
                        false => d.flex_none(),
                    })
                    .items_center()
                    .gap(space::XS)
                    .pl(ui::theme::segment::PAD)
                    .pr(if inline_close {
                        space::XS
                    } else {
                        ui::theme::segment::PAD
                    })
                    .h(ui::theme::segment::height())
                    .rounded(radius::KBD)
                    .text_size(text::small())
                    .when(preview, |d| d.italic())
                    .when_some(l.tip.clone(), |d, tip| {
                        d.aria_description(tip.clone())
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .relative()
                    .font_weight(FontWeight::MEDIUM)
                    .map(|d| match (on, focused) {
                        (true, true) => d
                            .bg(t.segment_bg)
                            .shadow(vec![
                                BoxShadow::new(px(0.), px(1.), t.scrim).blur_radius(px(2.)),
                            ])
                            .text_color(t.fg),
                        (true, false) => d
                            .bg(t.tab_unfocused)
                            .text_color(t.muted)
                            .hover(|s| s.text_color(t.fg)),
                        (false, _) => d
                            .text_color(t.muted)
                            .hover(|s| s.bg(t.tab_unfocused).text_color(t.fg))
                            .active(|s| s.bg(t.tab_active).text_color(t.fg)),
                    })
                    // On press: a click that slips past GPUI's 2px drag threshold is never a click.
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| pressed(window, cx))
                    .on_hint_click(move |e, window, cx| {
                        select(window, cx);
                        if let (2, Some(d)) = (e.click_count(), &kept) {
                            d.update(cx, |d, cx| d.keep(cx));
                        }
                    })
                    .on_context_menu(move |cx| {
                        let mut menu = ui::Menu::default()
                            .item_if(closable, "Close", {
                                let closed = menu_closed.clone();
                                move |w, cx| closed(w, cx)
                            })
                            .item_if(!others.is_empty(), "Close Others", {
                                let others = others.clone();
                                move |w, cx| panes::close_panels(others.clone(), w, cx)
                            })
                            .item_if(!to_right.is_empty(), "Close Tabs to the Right", {
                                let to_right = to_right.clone();
                                move |w, cx| panes::close_panels(to_right.clone(), w, cx)
                            })
                            .item_if(!all_closable.is_empty(), "Close All", {
                                let all_closable = all_closable.clone();
                                move |w, cx| panes::close_panels(all_closable.clone(), w, cx)
                            })
                            .separator()
                            .item("Split Right", {
                                let select = menu_select.clone();
                                move |w, cx| {
                                    select(w, cx);
                                    actions::dispatch(w, cx, "pane.splitRight");
                                }
                            })
                            .item("Split Down", {
                                let select = menu_select.clone();
                                move |w, cx| {
                                    select(w, cx);
                                    actions::dispatch(w, cx, "pane.splitDown");
                                }
                            });
                        if let Some(path) = copy_path.as_deref() {
                            menu = menu
                                .separator()
                                .item("Copy Path", ui::menu::copy_path(path));
                            if kernel::workspace::Workspace::get(cx)
                                .scope()
                                .id()
                                .is_local()
                            {
                                menu = menu.item(
                                    crate::files::REVEAL_LABEL,
                                    crate::files::reveal_menu_item(std::path::PathBuf::from(path)),
                                );
                            }
                        }
                        menu
                    })
                    .when(closable, |d| {
                        d.on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                            closed(window, cx)
                        })
                    })
                    .on_drag(panes::Drag { id, node }, move |_, _, _, cx| {
                        drag_fit.drop.set(None);
                        cx.new(|_| Preview(drag_title.clone()))
                    })
                    .drag_over::<panes::Drag>(move |d, _, _, _| d.border_l_1().border_color(ring))
                    .on_drop(move |drag: &panes::Drag, w, cx| {
                        panes::drop_tab(drag, node, Some(ix), None, w, cx)
                    })
                    .children(badge)
                    .when_some(l.doc.as_ref(), |d, tab| {
                        let icon = match &tab.read(cx).doc {
                            kernel::doc::Doc::Chat { .. } => Icon::Chat,
                            kernel::doc::Doc::File(_) | kernel::doc::Doc::Loose(_) => Icon::File,
                            kernel::doc::Doc::ExternalDoc { .. } => Icon::Book,
                            kernel::doc::Doc::Diff(_) => Icon::Changes,
                            kernel::doc::Doc::Mr { .. } => Icon::Mr,
                            kernel::doc::Doc::Log { .. } => Icon::Branch,
                            kernel::doc::Doc::Terminal { .. }
                            | kernel::doc::Doc::Process { .. } => Icon::Terminal,
                            kernel::doc::Doc::NewTab => return d,
                            _ => Icon::Repo,
                        };
                        d.child(icon.size(theme::control::ICON))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .max_w(TAB_TITLE)
                            .truncate()
                            .child(l.title.clone()),
                    )
                    .when(!closable && l.unsaved, |d| {
                        d.child(div().id("tab.dirty").test_support().flex_none().child("•"))
                    })
                    .children(trailing)
                    .when(!sole, |d| {
                        d.on_prepaint(move |b, window, _| {
                            measured(&fit.tabs, cache_key.clone(), b.size.width, window);
                        })
                    })
            })
            .collect();
        let more = (!hidden.is_empty()).then(|| {
            let menu = hidden.iter().fold(DrawnMenu::default(), |menu, &ix| {
                let id = ids[ix];
                let menu = menu.item(labels[ix].marked(), move |window, cx| {
                    if let Some(a) = super::current_area(cx) {
                        a.update(cx, |a, cx| super::reveal(a, id, window, cx));
                    }
                });
                match labels[ix]
                    .doc
                    .clone()
                    .filter(|d| gpui_kit::base::dock::Panel::closable(d.read(cx), cx))
                {
                    Some(d) => menu.hint(
                        ui::icon_button(("tabs.more.close", ix), Icon::Close.size(CHEVRON), cx)
                            .test_support()
                            .size(px(16.))
                            .min_w(px(16.))
                            .px_0()
                            .on_hint_click(move |_, window, cx| {
                                cx.stop_propagation();
                                super::close_doc(d.clone(), window, cx)
                            }),
                    ),
                    None => menu,
                }
            });
            let n = hidden.len();
            let trigger = ui::titled(
                ui::icon_button("tabs.more", Icon::More, cx)
                    .h(ui::theme::segment::height())
                    .min_w(ui::theme::segment::height())
                    .px(space::XS),
                format!("{n} more tab{}", if n == 1 { "" } else { "s" }),
            )
            .test_support();
            menu.button(("tabs.more", node.as_u64() as usize), trigger, window, cx)
        });
        let fit = self.1.clone();
        let area = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(space::XS)
            .overflow_hidden()
            .children(tabs)
            .child(
                div()
                    .id("tabs.end")
                    .flex_1()
                    .min_w_0()
                    .h(ui::theme::segment::height())
                    .on_drop(move |drag: &panes::Drag, w, cx| {
                        panes::drop_tab(drag, node, Some(count), None, w, cx)
                    }),
            );
        let strip = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(space::XS)
            .child(area)
            .children(more.map(|m| m.flex_none()))
            .on_prepaint(move |b, window, _| measured(&fit.room, node, b.size.width, window));
        let (sole_pane, first_pane) = self.0.upgrade().map_or((true, true), |a| {
            let area = a.read(cx);
            (panes::count(area) <= 1, panes::is_first(area, node))
        });
        div()
            .id(("tabs", node.as_u64() as usize))
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XS)
            .overflow_hidden()
            .h(ui::theme::control::height())
            .px(space::MD)
            .drag_over::<DragDoc>({
                let hover = t.hover;
                move |d, _, _, _| d.bg(hover)
            })
            .on_drop(move |d: &DragDoc, window, cx| {
                super::drop_doc(d.doc.clone(), Some(node), window, cx)
            })
            .child(strip)
            .when(group.is_zoomed(), |d| {
                let hidden = self
                    .0
                    .upgrade()
                    .map_or(0, |a| panes::count(a.read(cx)).saturating_sub(1));
                d.child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(format!("{hidden} panes hidden")),
                )
            })
            .child(panes::new_menu(node, window, cx))
            .when(!sole_pane, |d| d.child(panes::menu(node, window, cx)))
            .when(first_pane, |d| {
                let menu = crate::sessions::more_menu(cx);
                let menu = if sole_pane {
                    panes::menu_items(menu.separator(), node, cx)
                } else {
                    menu
                };
                d.child(crate::sessions::more_button(menu, window, cx))
            })
            .into_any_element()
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        _: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if crate::sessions::provision::page(cx).is_some() {
            return Empty.into_any_element();
        }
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
                let style = theme(cx);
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
                            .bg(style.selected.opacity(0.55))
                            .border_1()
                            .border_dashed()
                            .border_color(style.selected_ring);
                        let overlay = match side {
                            Some(Left) => overlay.left_0().top_0().bottom_0().w(band),
                            Some(Right) => overlay.right_0().top_0().bottom_0().w(band),
                            Some(Top) => overlay.top_0().left_0().right_0().h(band),
                            Some(Bottom) => overlay.bottom_0().left_0().right_0().h(band),
                            None => overlay.inset_0(),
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
        let (to, t) = (indicator.to(), theme(cx));
        Some(
            div()
                .absolute()
                .left(to.origin().x)
                .top(to.origin().y)
                .w(to.size().width)
                .h(to.size().height)
                .bg(t.selected)
                .border_1()
                .border_color(t.selected_ring)
                .rounded(radius::PANEL)
                .into_any_element(),
        )
    }
}

struct Preview(SharedString);

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        ui::glass(div(), cx)
            .px(ui::theme::segment::PAD)
            .py(space::XS)
            .child(self.0.clone())
    }
}

/// Rows that run their action, each with its chord.
pub(super) fn hints(cx: &App) -> Div {
    let t = theme(cx);
    let hints = [
        ("Go to file", "file.goto"),
        ("Search everywhere", "search.everywhere"),
        ("Find in files", "find.inFiles"),
    ];
    let row = |(i, (label, id)): (usize, (&'static str, &'static str))| {
        let chord = keymap::chord_for(id, cx);
        div()
            .id(("dock.hint", i))
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .aria_description(chord.clone())
            .flex()
            .items_center()
            .gap(space::XL)
            .w(px(260.))
            .h(ui::theme::control::height())
            .px(ui::theme::segment::PAD)
            .rounded(radius::ITEM)
            .hover(|s| s.bg(t.hover))
            .on_hint_click(move |_, window, cx| actions::dispatch(window, cx, id))
            .child(div().flex_1().child(label))
            .child(div().font_family(ui::theme::mono(cx)).child(chord))
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(space::XS)
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.muted)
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
