use gpui_kit::{
    App, DispatchPhase, IntoElement, PinchEvent, Point, ScrollEvent, Styled, TouchPhase, Window,
    canvas,
};

use crate::basis::inside;

const MOST: f32 = 4.;
/// Glyphs are drawn anew at every size, so sizes go in steps.
const STEP: f32 = 1.02;
/// How much a pinch grows for one step of the text.
const TEXT_STEP: f32 = 1.1;

/// Goes first in a window's root: a pinch draws the whole picture larger at the fingers, two
/// fingers move it until its edge and then scroll what is under them. With `text` the picture stays,
/// and `text` is given the steps of each movement, up or down.
pub fn closer(
    text: Option<fn(i32, TouchPhase, &mut App)>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let raw = window.use_state(cx, |_, _| 1f32);
    let gathered = window.use_state(cx, |_, _| 0f32);
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            window.on_mouse_event(move |e: &PinchEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                cx.stop_propagation();
                if let Some(text) = text {
                    let steps = gathered.update(cx, |gathered, _| text_steps(gathered, e));
                    return text(steps, e.phase, cx);
                }
                let (old, at) = window.magnification();
                let to = raw.update(cx, |raw, _| {
                    // Another way back to the usual size starts it over.
                    let from = if old == 1. { raw.min(STEP) } else { *raw };
                    *raw = (from * (1. + e.delta)).clamp(1., MOST);
                    stepped(*raw)
                });
                if to != old {
                    let under = at + e.position.map(|v| v * (1. - old / to));
                    window.magnify(to, inside(under, to, window));
                }
            });
            window.on_mouse_event(|e: &ScrollEvent, phase, window, cx| {
                let (by, at) = window.magnification();
                if phase != DispatchPhase::Capture || by == 1. {
                    return;
                }
                let delta = e.delta.pixel_delta(window.line_height());
                let to = inside(at - delta, by, window);
                let moved = match delta.x.abs() > delta.y.abs() {
                    true => to.x != at.x,
                    false => to.y != at.y,
                };
                if moved {
                    window.magnify(by, to);
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Back to the usual size; false when it was that already.
pub fn whole(window: &mut Window) -> bool {
    let larger = window.magnification().0 != 1.;
    if larger {
        window.magnify(1., Point::default());
    }
    larger
}

/// The whole steps of what is `gathered`; the rest waits for the next movement.
fn text_steps(gathered: &mut f32, e: &PinchEvent) -> i32 {
    if e.phase == TouchPhase::Started {
        *gathered = 0.;
    }
    *gathered += (1. + e.delta).max(0.1).ln() / TEXT_STEP.ln();
    let steps = gathered.trunc();
    *gathered -= steps;
    steps as i32
}

fn stepped(raw: f32) -> f32 {
    STEP.powf((raw.ln() / STEP.ln()).round()).min(MOST)
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        InputEvent, ParentElement, Pixels, ScrollDelta, TestAppContext, VisualTestContext, div,
        point, px, size,
    };

    use super::*;
    use crate::controls::button;
    use crate::stage::stage;

    fn sends(cx: &mut VisualTestContext, event: impl InputEvent) {
        cx.update(|w, cx| {
            w.dispatch_event(event.to_platform_input(), cx);
            w.render_frame(cx);
        });
    }

    fn pinches(cx: &mut VisualTestContext, position: Point<Pixels>, delta: f32) {
        let event = PinchEvent {
            position,
            delta,
            ..Default::default()
        };
        sends(cx, event);
    }

    fn scrolls(cx: &mut VisualTestContext, x: f32, y: f32) {
        let event = ScrollEvent {
            position: point(px(300.), px(200.)),
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            ..Default::default()
        };
        sends(cx, event);
    }

    fn picture(cx: &mut VisualTestContext) -> (f32, Point<Pixels>) {
        cx.update(|w, _| w.magnification())
    }

    #[gpui_kit::test]
    fn a_picture_grows_under_the_fingers_and_stays_inside_the_window(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |window, cx| {
            let there = div().absolute().top(px(120.)).left(px(200.));
            div()
                .child(closer(None, window, cx))
                .child(there.child(button("there", "There")))
        });
        let cx = &mut cx;
        cx.simulate_resize(size(px(1400.), px(900.)));
        let there = |cx: &mut VisualTestContext| cx.update(|w, _| w.find("there").bounds());
        scrolls(cx, 0., -50.);
        assert_eq!(picture(cx), (1., Point::default()));
        let before = there(cx);
        pinches(cx, before.center(), 1.);
        let (by, at) = picture(cx);
        assert!((1.9..2.1).contains(&by), "{by}");
        let moved = (before.center() - at).map(|v| v * by) - before.center();
        assert!(
            moved.x.abs() < px(2.) && moved.y.abs() < px(2.),
            "{moved:?}"
        );

        scrolls(cx, -40., -10.);
        assert_eq!(picture(cx).1, at + point(px(40.), px(10.)));
        let edge = |x: f32, y: f32, by: f32| point(px(x), px(y)).map(|v| v * (1. - 1. / by));
        scrolls(cx, -9000., -9000.);
        assert_eq!(picture(cx).1, edge(1400., 900., by));
        cx.simulate_resize(size(px(900.), px(600.)));
        assert_eq!(picture(cx).1, edge(900., 600., by));

        pinches(cx, Point::default(), -0.9);
        assert_eq!(picture(cx), (1., Point::default()));
    }
}
