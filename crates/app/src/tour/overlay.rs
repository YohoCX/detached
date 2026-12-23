//! The tour's card beside the control it speaks of, over a veil that leaves the control clear.

use std::time::Duration;

use gpui_kit::base::{ElementExt, FocusTrapElement, POPUP_PRIORITY, TestSupportExt};
use gpui_kit::{
    AnyView, App, AppContext, Bounds, Context, Entity, EventEmitter, FocusHandle, Global,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Point,
    Render, Role, Size, StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window,
    WindowId, anchored, canvas, deferred, div, point, px, size,
};

use kit::basis::{heading, panel, row, small, tiny};
use kit::controls::{button, keys};
use kit::tokens::{RING, height, radius, space, width};

use super::{Step, record_finished};
use crate::pages::{self, Page};
use crate::{keymap, settings, shell};

/// How often and how many times a step looks for a control that is not there yet.
const LOOK: Duration = Duration::from_millis(50);
const LOOKS: usize = 20;

struct Start {
    window: WindowId,
    guide: &'static str,
    steps: Vec<Step>,
    store_version: Option<String>,
}

struct Controller;

impl EventEmitter<Start> for Controller {}

struct GlobalController(Entity<Controller>);

impl Global for GlobalController {}

pub(super) fn init(cx: &mut App) {
    let controller = cx.new(|_| Controller);
    cx.set_global(GlobalController(controller));
}

pub(super) fn start(
    guide: &'static str,
    steps: Vec<Step>,
    store_version: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    if steps.is_empty() {
        return;
    }
    let Some(ctrl) = cx.try_global::<GlobalController>().map(|g| g.0.clone()) else {
        return;
    };
    let id = window.window_handle().window_id();
    ctrl.update(cx, |_, cx| {
        cx.emit(Start {
            window: id,
            guide,
            steps,
            store_version,
        });
    });
}

pub(super) fn layer(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let id = window.window_handle().window_id();
        let ctrl = cx.global::<GlobalController>().0.clone();
        let _start = cx.subscribe_in(
            &ctrl,
            window,
            move |host: &mut TourOverlay, _, e: &Start, window, cx| {
                if e.window == id {
                    host.begin(
                        e.guide,
                        e.steps.clone(),
                        e.store_version.clone(),
                        window,
                        cx,
                    );
                }
            },
        );
        let _bounds = cx.observe_window_bounds(window, |this, _, cx| {
            if this.active.is_some() {
                cx.notify();
            }
        });
        TourOverlay {
            focus: cx.focus_handle(),
            return_focus: None,
            began: None,
            active: None,
            _start,
            _bounds,
        }
    })
    .into()
}

struct Active {
    guide: &'static str,
    steps: Vec<Step>,
    store_version: Option<String>,
    index: usize,
    history: Vec<usize>,
    dir: i8,
    /// Leaves the step out if its control does not come up.
    waits: Option<Task<()>>,
    card_size: Size<Pixels>,
}

struct TourOverlay {
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    /// The page the tour began on, and whether the menu was shown.
    began: Option<(Page, bool)>,
    active: Option<Active>,
    _start: Subscription,
    _bounds: Subscription,
}

impl TourOverlay {
    fn begin(
        &mut self,
        guide: &'static str,
        steps: Vec<Step>,
        store_version: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if steps.is_empty() {
            return;
        }
        settings::close(cx);
        if self.active.is_none() {
            self.return_focus = window.focused(cx);
            let page = pages::current(window, cx);
            self.began = Some((page, shell::menu_shown(window, cx)));
        }
        self.active = Some(Active {
            guide,
            steps,
            store_version,
            index: 0,
            history: Vec::new(),
            dir: 1,
            waits: None,
            card_size: size(width::notice(), height::menu() / 2.),
        });
        self.enter_step(0, 1, window, cx);
    }

    fn enter_step(&mut self, index: usize, dir: i8, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = &mut self.active else {
            return;
        };
        active.index = index;
        active.dir = dir;
        active.waits = None;
        let prepare = active.steps.get(index).map(|step| step.prepare);
        if let Some(prepare) = prepare {
            prepare(window, cx);
        }
        let focus = self.focus.clone();
        window.focus(&focus, cx);
        window.defer(cx, move |w, cx| w.focus(&focus, cx));
        cx.notify();
        window.refresh();
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = {
            let Some(active) = &mut self.active else {
                return;
            };
            if active.index + 1 >= active.steps.len() {
                None
            } else {
                active.history.push(active.index);
                Some(active.index + 1)
            }
        };
        match next {
            Some(index) => self.enter_step(index, 1, window, cx),
            None => self.finish(window, cx),
        }
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prev = self.active.as_mut().and_then(|a| a.history.pop());
        if let Some(index) = prev {
            self.enter_step(index, -1, window, cx);
        }
    }

    fn skip_missing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = {
            let Some(active) = &self.active else {
                return;
            };
            if active.dir >= 0 {
                (active.index + 1 < active.steps.len()).then_some((active.index + 1, 1))
            } else if active.index > 0 {
                Some((active.index - 1, -1))
            } else {
                (active.index + 1 < active.steps.len()).then_some((active.index + 1, 1))
            }
        };
        match next {
            Some((index, dir)) => self.enter_step(index, dir, window, cx),
            None => self.finish(window, cx),
        }
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.active.take() else {
            return;
        };
        record_finished(active.guide, active.store_version.as_deref(), cx);
        settings::close(cx);
        shell::close_overlay(window, cx);
        if let Some((page, menu)) = self.began.take() {
            if page != pages::current(window, cx) {
                pages::open_page(page, window, cx);
            }
            shell::set_menu(menu, window, cx);
        }
        if let Some(focus) = self.return_focus.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
        window.refresh();
    }
}

pub(crate) fn place_card(
    target: Bounds<Pixels>,
    card: Size<Pixels>,
    vp: Size<Pixels>,
    gap: Pixels,
    margin: Pixels,
) -> Point<Pixels> {
    let max_x = (vp.width - card.width - margin).max(margin);
    let max_y = (vp.height - card.height - margin).max(margin);
    let clamp_x = |x: Pixels| x.max(margin).min(max_x);
    let clamp_y = |y: Pixels| y.max(margin).min(max_y);

    let right_x = target.right() + gap;
    let left_x = target.left() - gap - card.width;
    let below_y = target.bottom() + gap;
    let above_y = target.top() - gap - card.height;

    let fits_right = right_x + card.width <= vp.width - margin;
    let fits_left = left_x >= margin;
    let fits_below = below_y + card.height <= vp.height - margin;
    let fits_above = above_y >= margin;

    let prefer_vertical = target.size.width > vp.width * 0.45 || target.bottom() <= height::bar();
    let candidates = if prefer_vertical {
        [
            (fits_below, point(clamp_x(target.left()), below_y)),
            (fits_above, point(clamp_x(target.left()), above_y)),
            (fits_right, point(right_x, clamp_y(target.top()))),
            (fits_left, point(left_x, clamp_y(target.top()))),
        ]
    } else {
        [
            (fits_right, point(right_x, clamp_y(target.top()))),
            (fits_left, point(left_x, clamp_y(target.top()))),
            (fits_below, point(clamp_x(target.left()), below_y)),
            (fits_above, point(clamp_x(target.left()), above_y)),
        ]
    };
    if let Some((_, at)) = candidates.into_iter().find(|(fits, _)| *fits) {
        return at;
    }

    let spaces = [
        (
            vp.width - target.right(),
            point(clamp_x(right_x), clamp_y(target.top())),
        ),
        (target.left(), point(clamp_x(left_x), clamp_y(target.top()))),
        (
            vp.height - target.bottom(),
            point(clamp_x(target.left()), clamp_y(below_y)),
        ),
        (
            target.top(),
            point(clamp_x(target.left()), clamp_y(above_y)),
        ),
    ];
    spaces
        .into_iter()
        .max_by(|(a, _), (b, _)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
        .map_or(point(margin, margin), |(_, p)| p)
}

/// The part of the window the step speaks of.
fn hole(target: Bounds<Pixels>, vp: Size<Pixels>) -> Bounds<Pixels> {
    let pad = space::XS;
    let from = point(
        (target.left() - pad).max(px(0.)),
        (target.top() - pad).max(px(0.)),
    );
    let to = point(
        (target.right() + pad).min(vp.width),
        (target.bottom() + pad).min(vp.height),
    );
    Bounds::from_corners(from, to)
}

/// The veil around `hole`, which no press goes through.
fn veil(hole: Bounds<Pixels>, vp: Size<Pixels>, cx: &App) -> impl IntoElement + use<> {
    let color = kit::colors(cx).veil();
    let part = move |x: Pixels, y: Pixels, w: Pixels, h: Pixels| {
        div()
            .absolute()
            .left(x)
            .top(y)
            .w(w.max(px(0.)))
            .h(h.max(px(0.)))
            .bg(color)
            .occlude()
    };
    let (none, high) = (px(0.), hole.size.height);
    div()
        .absolute()
        .size_full()
        .child(part(none, none, vp.width, hole.top()))
        .child(part(
            none,
            hole.bottom(),
            vp.width,
            vp.height - hole.bottom(),
        ))
        .child(part(none, hole.top(), hole.left(), high))
        .child(part(
            hole.right(),
            hole.top(),
            vp.width - hole.right(),
            high,
        ))
}

/// Draws again once the control has moved, so that a resize takes the card along at once.
fn follow(
    target: &'static str,
    drawn: Bounds<Pixels>,
    me: WeakEntity<TourOverlay>,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, w, cx| {
            if ui::anchors::bounds(target, w, cx) == Some(drawn) {
                return;
            }
            w.defer(cx, move |w, cx| {
                let _ = me.update(cx, |_, cx| cx.notify());
                w.refresh();
            });
        },
    )
    .absolute()
    .size_0()
}

impl TourOverlay {
    /// Where the control of the open step is. A step whose control does not come up is left out.
    fn target(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let active = self.active.as_mut()?;
        let target = active.steps[active.index].target;
        if let Some(bounds) = ui::anchors::bounds(target, window, cx) {
            active.waits = None;
            return Some(bounds);
        }
        if active.waits.is_none() {
            active.waits = Some(cx.spawn_in(window, async move |this, cx| {
                for _ in 0..LOOKS {
                    cx.background_executor().timer(LOOK).await;
                    let found = this.update_in(cx, |_, window, cx| {
                        let found = ui::anchors::bounds(target, window, cx).is_some();
                        if found {
                            cx.notify();
                        }
                        found
                    });
                    if !matches!(found, Ok(false)) {
                        return;
                    }
                }
                let _ = this.update_in(cx, |this, window, cx| this.skip_missing(window, cx));
            }));
        }
        None
    }

    fn card(
        &self,
        step: Step,
        active: &Active,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let counter = format!("{} of {}", active.index + 1, active.steps.len());
        let last = active.index + 1 == active.steps.len();
        let chord = step.key.and_then(|id| {
            let chord = keymap::keystroke_for(id, cx).unwrap_or_else(|| keymap::chord_for(id, cx));
            (!chord.is_empty()).then(|| {
                div()
                    .id("tour.chord")
                    .test_support()
                    .aria_label(keymap::chord_for(id, cx))
                    .flex_none()
                    .child(keys(chord))
            })
        });
        let words = |id: &'static str, text: &'static str| {
            div().id(id).test_support().aria_label(text).min_w_0()
        };
        let next = button("tour.next", if last { "Done" } else { "Next" }).main();
        let back = button("tour.back", "Back").quiet();
        let skip = button("tour.skip", "Skip tour").plain();
        panel(cx)
            .id("tour.card")
            .test_support()
            .role(Role::Dialog)
            .aria_label(step.title)
            .occlude()
            .p(space::LG)
            .gap(space::SM)
            .child(
                row()
                    .child(words("tour.title", step.title).child(heading(step.title)))
                    .children(chord),
            )
            .child(words("tour.body", step.body).child(small(step.body).dim().wraps()))
            .child(
                row()
                    .pt(space::SM)
                    .gap(space::XS)
                    .child(
                        div()
                            .id("tour.step")
                            .test_support()
                            .aria_label(counter.clone())
                            .flex_1()
                            .child(tiny(counter).faint()),
                    )
                    .child(skip.on_click(cx.listener(|this, _, w, cx| this.finish(w, cx))))
                    .child(
                        back.disabled(active.history.is_empty())
                            .on_click(cx.listener(|this, _, w, cx| this.back(w, cx))),
                    )
                    .child(next.on_click(cx.listener(|this, _, w, cx| this.next(w, cx)))),
            )
    }

    fn measured(&mut self, card: Size<Pixels>, cx: &mut Context<Self>) {
        if let Some(active) = &mut self.active
            && ((active.card_size.width - card.width).abs() > px(1.)
                || (active.card_size.height - card.height).abs() > px(1.))
        {
            active.card_size = card;
            cx.notify();
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        match e.keystroke.key.as_str() {
            "escape" => self.finish(window, cx),
            "enter" if self.focus.is_focused(window) => self.next(window, cx),
            "right" => self.next(window, cx),
            "left" => self.back(window, cx),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for TourOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(target) = self.target(window, cx) else {
            return div().into_any_element();
        };
        let Some(active) = &self.active else {
            return div().into_any_element();
        };
        if !self.focus.contains_focused(window, cx) {
            let focus = self.focus.clone();
            window.defer(cx, move |w, cx| w.focus(&focus, cx));
        }
        let step = active.steps[active.index];
        let vp = window.viewport_size();
        let (hole, edge) = (hole(target, vp), space::MD);
        let most = size(vp.width - edge * 2., vp.height - edge * 2.);
        let wide = width::notice().min(most.width);
        let card = size(wide, active.card_size.height.min(most.height));
        let at = place_card(hole, card, vp, space::MD, edge);
        let me = cx.weak_entity();
        let measure = me.clone();
        let card = div()
            .absolute()
            .left(at.x)
            .top(at.y)
            .w(wide)
            .max_h(most.height)
            .on_prepaint(move |bounds, window, cx| {
                let me = measure.clone();
                window.defer(cx, move |_, cx| {
                    let _ = me.update(cx, |this, cx| this.measured(bounds.size, cx));
                });
            })
            .child(self.card(step, active, cx));
        let highlight = div()
            .id("tour.highlight")
            .test_support()
            .absolute()
            .left(hole.left())
            .top(hole.top())
            .w(hole.size.width)
            .h(hole.size.height)
            .rounded(radius::PANE)
            .border(RING)
            .border_color(kit::colors(cx).pri)
            .occlude();
        let overlay = div()
            .id("tour.overlay")
            .test_support()
            .key_context("Tour")
            .track_focus(&self.focus)
            .tab_group()
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .relative()
            .w(vp.width)
            .h(vp.height)
            .child(follow(step.target, target, me))
            .child(veil(hole, vp, cx))
            .child(highlight)
            .child(card);
        let trapped = div().child(overlay).focus_trap("tour.trap", &self.focus);
        // Above `ui::Overlay` (`POPUP_PRIORITY + 1`) so that a tour can speak of what is open.
        deferred(anchored().position(point(px(0.), px(0.))).child(trapped))
            .with_priority(POPUP_PRIORITY + 2)
            .into_any_element()
    }
}
