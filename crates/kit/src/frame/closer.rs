use gpui_kit::{
    App, DispatchPhase, IntoElement, PinchEvent, Pixels, Point, ScrollEvent, Styled, TouchPhase,
    Window, canvas, point, px,
};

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

/// `at`, moved so that nothing beside the picture shows.
fn inside(at: Point<Pixels>, by: f32, window: &Window) -> Point<Pixels> {
    let most = window.viewport_size().map(|v| v * (1. - 1. / by));
    point(
        at.x.clamp(px(0.), most.width),
        at.y.clamp(px(0.), most.height),
    )
}
