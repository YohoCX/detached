//! Spotlight overlay: dimmed scrim with cutout around the target, outline, and positioned card.

use gpui_kit::base::{ElementExt, FocusTrapElement, POPUP_PRIORITY, TestSupportExt};
use gpui_kit::{
    AnyView, App, AppContext, Bounds, BoxShadow, Context, Entity, EventEmitter, FocusHandle,
    FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Pixels, Point, Render, Role, Size, StatefulInteractiveElement, Styled, Subscription, Window,
    WindowId, anchored, canvas, deferred, div, point, prelude::FluentBuilder, px, size,
};

use ui::key_hints::HintClick;
use ui::{self, radius, space, text, theme};

use super::{Step, record_finished};
use crate::pages::{self, Page};
use crate::{settings, shell};

struct Start {
    window: WindowId,
    guide_ids: Vec<&'static str>,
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
    guide_ids: Vec<&'static str>,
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
            guide_ids,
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
                        e.guide_ids.clone(),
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
    guide_ids: Vec<&'static str>,
    steps: Vec<Step>,
    store_version: Option<String>,
    index: usize,
    history: Vec<usize>,
    dir: i8,
    pending: u8,
    viewport: Size<Pixels>,
    card_size: Size<Pixels>,
}

struct TourOverlay {
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    /// The page the tour began on, and whether the menu was in sight.
    began: Option<(Page, bool)>,
    active: Option<Active>,
    _start: Subscription,
    _bounds: Subscription,
}

impl TourOverlay {
    fn begin(
        &mut self,
        guide_ids: Vec<&'static str>,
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
            guide_ids,
            steps,
            store_version,
            index: 0,
            history: Vec::new(),
            dir: 1,
            pending: 3,
            viewport: window.viewport_size(),
            card_size: size(theme::tour::card_width(), theme::tour::card_est_height()),
        });
        self.enter_step(0, 1, window, cx);
    }

    fn enter_step(&mut self, index: usize, dir: i8, window: &mut Window, cx: &mut Context<Self>) {
        let (target, prepare) = {
            let Some(active) = &mut self.active else {
                return;
            };
            active.index = index;
            active.dir = dir;
            active.pending = 3;
            active
                .steps
                .get(index)
                .map_or((None, None), |s| (Some(s.target), s.prepare))
        };
        cx.set_global(super::ActiveTarget(target));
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
        cx.set_global(super::ActiveTarget(None));
        record_finished(&active.guide_ids, active.store_version.as_deref(), cx);
        settings::close(cx);
        shell::close_overlay(window, cx);
        if let Some((page, menu)) = self.began.take() {
            pages::open_page(page, window, cx);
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

    let prefer_vertical = target.size.width > vp.width * 0.45
        || target.bottom() <= theme::rail::titlebar() + space::MD;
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

impl Render for TourOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(active) = &mut self.active else {
            return div().into_any_element();
        };
        let Some(step) = active.steps.get(active.index).cloned() else {
            let me = cx.weak_entity();
            window.defer(cx, move |w, cx| {
                let _ = me.update(cx, |this, cx| this.finish(w, cx));
            });
            return div().into_any_element();
        };

        let vp = window.viewport_size();
        if active.viewport != vp {
            active.viewport = vp;
            active.pending = active.pending.max(3);
            // A narrow window hides the menu.
            if let Some(prepare) = step.prepare {
                window.defer(cx, prepare);
            }
        }

        let me = cx.weak_entity();
        let Some(target) = ui::anchors::bounds(step.target, window, cx) else {
            if active.pending > 0 {
                active.pending -= 1;
                window.defer(cx, move |w, cx| {
                    let _ = me.update(cx, |_, cx| cx.notify());
                    w.refresh();
                });
                return div().into_any_element();
            }
            window.defer(cx, move |w, cx| {
                let _ = me.update(cx, |this, cx| this.skip_missing(w, cx));
            });
            return div().into_any_element();
        };

        active.pending = 0;
        if !self.focus.contains_focused(window, cx) {
            let focus = self.focus.clone();
            window.defer(cx, move |w, cx| w.focus(&focus, cx));
        }

        let t = theme(cx);
        let pad = space::XS;
        let left = (target.left() - pad).max(px(0.));
        let top = (target.top() - pad).max(px(0.));
        let right = (target.right() + pad).min(vp.width);
        let bottom = (target.bottom() + pad).min(vp.height);
        let hole_w = (right - left).max(px(0.));
        let hole_h = (bottom - top).max(px(0.));
        let hole = Bounds::new(point(left, top), size(hole_w, hole_h));

        let margin = space::MD;
        let max_card_w = (vp.width - margin * 2.).max(theme::tour::card_min_width());
        let card_w = theme::tour::card_width().min(max_card_w);
        let card_size = size(card_w, active.card_size.height.min(vp.height - margin * 2.));
        let card_pos = place_card(hole, card_size, vp, space::MD, margin);

        let step_num = active.index + 1;
        let total = active.steps.len();
        let can_back = !active.history.is_empty();
        let is_last = active.index + 1 >= total;
        let caps = step.chord.map(|c| c.caps(cx)).unwrap_or_default();

        let scrim = |x: Pixels, y: Pixels, w: Pixels, h: Pixels| {
            div()
                .absolute()
                .left(x)
                .top(y)
                .w(w.max(px(0.)))
                .h(h.max(px(0.)))
                .bg(t.scrim)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };

        let highlight = div()
            .id("tour.highlight")
            .test_support()
            .absolute()
            .left(left)
            .top(top)
            .w(hole_w)
            .h(hole_h)
            .rounded(radius::ITEM)
            .border(theme::tour::RING)
            .border_color(t.accent)
            .shadow(vec![
                BoxShadow::new(px(0.), px(0.), t.accent.opacity(0.35))
                    .spread_radius(theme::tour::RING),
            ])
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        let counter = format!("{step_num} / {total}");
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .child(
                div()
                    .id("tour.step")
                    .test_support()
                    .aria_label(counter.clone())
                    .font_family(theme::mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(counter),
            )
            .child(
                ui::quiet_button("tour.skip", "Skip tour", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Skip tour")
                    .on_hint_click(cx.listener(|this, _, w, cx| this.finish(w, cx))),
            );

        let title = div()
            .id("tour.title")
            .test_support()
            .aria_label(step.title)
            .text_size(text::title())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.fg)
            .child(step.title);

        let chord_el = (!caps.is_empty()).then(|| {
            let joined = caps.join(" ");
            div()
                .id("tour.chord")
                .test_support()
                .aria_label(joined)
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space::XS)
                .children(caps.into_iter().map(|cap| ui::kbd(cap, cx)))
        });

        let body = div()
            .id("tour.body")
            .test_support()
            .aria_label(step.body)
            .text_size(text::small())
            .text_color(t.muted)
            .child(step.body);

        let back = ui::disabled(
            ui::button("tour.back", "Back", cx)
                .role(Role::Button)
                .aria_label("Back")
                .when(!can_back, |b| b.opacity(0.5).cursor_default())
                .when(can_back, |b| {
                    b.on_hint_click(cx.listener(|this, _, w, cx| this.back(w, cx)))
                }),
            !can_back,
        )
        .test_support();

        let next_label = if is_last { "Done" } else { "Next" };
        let next = ui::primary_button("tour.next", next_label, cx)
            .test_support()
            .role(Role::Button)
            .aria_label(next_label)
            .on_hint_click(cx.listener(|this, _, w, cx| this.next(w, cx)));

        let footer = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(space::SM)
            .child(back)
            .child(next);

        let card_measure = me.clone();
        let card = ui::glass(div(), cx)
            .id("tour.card")
            .test_support()
            .role(Role::Dialog)
            .aria_label(step.title)
            .absolute()
            .left(card_pos.x)
            .top(card_pos.y)
            .w(card_w)
            .max_h(vp.height - margin * 2.)
            .p(space::LG)
            .flex()
            .flex_col()
            .gap(space::MD)
            .border_1()
            .border_color(t.line)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_prepaint(move |bounds, window, cx| {
                let measured = bounds.size;
                let update = card_measure.clone();
                window.defer(cx, move |_, cx| {
                    let _ = update.update(cx, |this, cx| {
                        if let Some(active) = &mut this.active
                            && ((active.card_size.width - measured.width).abs() > px(1.)
                                || (active.card_size.height - measured.height).abs() > px(1.))
                        {
                            active.card_size = measured;
                            cx.notify();
                        }
                    });
                });
            })
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .child(title)
                    .children(chord_el)
                    .child(body),
            )
            .child(footer);

        // Re-check anchor bounds after normal and overlay anchors paint so resizes snap at once.
        let target_id = step.target;
        let rendered_target = Some(target);
        let probe_me = me.clone();
        let probe = canvas(
            |_, _, _| {},
            move |_, _, w, cx| {
                let live = ui::anchors::bounds(target_id, w, cx);
                if live != rendered_target {
                    let notify_me = probe_me.clone();
                    w.defer(cx, move |w, cx| {
                        let _ = notify_me.update(cx, |_, cx| cx.notify());
                        w.refresh();
                    });
                }
            },
        )
        .absolute()
        .size_0();

        let overlay = div()
            .id("tour.overlay")
            .test_support()
            .key_context("Tour")
            .track_focus(&self.focus)
            .tab_group()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" => {
                        this.finish(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    "enter" if this.focus.is_focused(window) => {
                        this.next(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    "right" => {
                        this.next(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    "left" => {
                        this.back(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .relative()
            .w(vp.width)
            .h(vp.height)
            .child(probe)
            .child(scrim(px(0.), px(0.), vp.width, top))
            .child(scrim(px(0.), bottom, vp.width, vp.height - bottom))
            .child(scrim(px(0.), top, left, hole_h))
            .child(scrim(right, top, vp.width - right, hole_h))
            .child(highlight)
            .child(card);

        let trapped = div().child(overlay).focus_trap("tour.trap", &self.focus);
        // Above `ui::Overlay` (`POPUP_PRIORITY + 1`) so tours can highlight open screens.
        deferred(anchored().position(point(px(0.), px(0.))).child(trapped))
            .with_priority(POPUP_PRIORITY + 2)
            .into_any_element()
    }
}
