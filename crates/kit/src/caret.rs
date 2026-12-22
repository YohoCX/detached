//! One caret for fields, the editor and the terminal: it glides to its place and fades at rest.

use std::time::{Duration, Instant};

use gpui_kit::base::input::{
    AddCursorAbove, AddCursorBelow, Escape, InputBaseState, InputEditorStyle, InputEditsEvent,
    InputModeKind,
};
use gpui_kit::{
    App, Bounds, ContentMask, Context, Div, ElementId, Entity, Focusable, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Point, Styled, Subscription, Task, Window,
    canvas, div, fill, point, size,
};

use crate::tokens;

pub const GLIDE: Duration = Duration::from_millis(90);
/// Lit after a move, then one fade out and in per period until it stays lit.
const REST: Duration = Duration::from_millis(500);
const FADE: Duration = Duration::from_millis(150);
const HOLD: Duration = Duration::from_millis(350);
const PERIODS: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub color: Hsla,
    /// How long the way to a new place takes; none for a caret that must be there at once.
    pub glide: Duration,
    pub fades: bool,
}

/// Where a caret stands in its text, and how that text is scrolled in its view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// The caret's place in the characters: when it stays, the text moved and not the caret.
    pub offset: usize,
    /// From the text's own start, so a scroll carries the caret along.
    pub at: Point<Pixels>,
    pub height: Pixels,
    pub scroll: Point<Pixels>,
    pub view: Bounds<Pixels>,
}

impl Place {
    fn bounds(&self, at: Point<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            self.view.origin + self.scroll + at,
            size(tokens::CARET, self.height),
        )
    }
}

struct Motion {
    from: Point<Pixels>,
    to: Place,
    since: Instant,
    glide: Duration,
    wake: Option<(Instant, Task<()>)>,
}

impl Motion {
    fn at(&self, now: Instant) -> Point<Pixels> {
        let left = 1. - part(now.saturating_duration_since(self.since), self.glide);
        self.to.at + (self.from - self.to.at) * (left * left * left)
    }

    /// Turns to `place` from wherever the caret is, or goes at once when the view moved with it.
    fn head_for(&mut self, place: Place, now: Instant, glide: Duration) {
        if self.to.at != place.at {
            let here = self.at(now);
            let glides = self.to.offset != place.offset
                && self.to.scroll == place.scroll
                && place.view.intersects(&place.bounds(here));
            self.from = if glides { here } else { place.at };
            (self.since, self.glide) = (now, glide);
        }
        self.to = place;
    }
}

fn part(spent: Duration, whole: Duration) -> f32 {
    if whole.is_zero() {
        return 1.;
    }
    (spent.as_secs_f32() / whole.as_secs_f32()).min(1.)
}

/// How lit a caret is after `rest` without a move, and how long that lasts: zero while it fades,
/// `None` for good.
fn light(rest: Duration) -> (f32, Option<Duration>) {
    let period = (FADE + HOLD) * 2;
    let Some(blinking) = rest.checked_sub(REST) else {
        return (1., Some(REST - rest));
    };
    if blinking >= period * PERIODS {
        return (1., None);
    }
    let t = Duration::from_nanos((blinking.as_nanos() % period.as_nanos()) as u64);
    let half = FADE + HOLD;
    let (dark, t) = (t < half, if t < half { t } else { t - half });
    let faded = if dark { 0. } else { 1. };
    if t >= FADE {
        return (faded, Some(half - t));
    }
    let p = part(t, FADE);
    let eased = p * p * (3. - 2. * p);
    (if dark { 1. - eased } else { eased }, Some(Duration::ZERO))
}

/// Draws the caret where `place` says, over the element painted before it. No place, no caret, and
/// the next one appears where it stands.
pub fn caret(
    id: impl Into<ElementId>,
    look: Look,
    place: impl FnOnce(Bounds<Pixels>, &Window, &App) -> Option<Place> + 'static,
) -> impl IntoElement {
    let id = id.into();
    canvas(
        move |bounds, window, cx| {
            let place = place(bounds, window, cx);
            let motion = window.use_keyed_state(id, cx, |_, _| None::<Motion>);
            draw(place, look, &motion, window, cx)
        },
        |_, drawn, window, _| {
            if let Some((bounds, view, color)) = drawn {
                window.with_content_mask(Some(ContentMask { bounds: view }), |window| {
                    window.paint_quad(fill(bounds, color).corner_radii(tokens::CARET / 2.));
                });
            }
        },
    )
    .absolute()
    .inset_0()
}

type Drawn = Option<(Bounds<Pixels>, Bounds<Pixels>, Hsla)>;

fn draw(
    place: Option<Place>,
    look: Look,
    motion: &Entity<Option<Motion>>,
    window: &mut Window,
    cx: &mut App,
) -> Drawn {
    let now = cx.background_executor().now();
    let Some(place) = place else {
        motion.update(cx, |m, _| *m = None);
        return None;
    };
    let still = cx.reduce_motion();
    let glide = if still { Duration::ZERO } else { look.glide };
    let (at, rest) = motion.update(cx, |m, _| {
        let m = m.get_or_insert_with(|| Motion {
            from: place.at,
            to: place,
            since: now,
            glide,
            wake: None,
        });
        m.head_for(place, now, glide);
        (m.at(now), now.saturating_duration_since(m.since))
    });
    let (lit, lasts) = match light(rest) {
        _ if !look.fades => (1., None),
        (lit, lasts) if still => (lit.round(), lasts),
        light => light,
    };
    if at != place.at || lasts == Some(Duration::ZERO) {
        window.request_animation_frame();
    } else if let Some(lasts) = lasts {
        wake(motion, now + lasts, lasts, cx);
    }
    let mut bounds = place.bounds(at);
    if at == place.at {
        let scale = window.scale_factor();
        bounds.origin.x = (bounds.origin.x * scale).round() / scale;
    }
    Some((bounds, place.view, look.color.opacity(lit)))
}

/// Draws again at `due`, when the light changes.
fn wake(motion: &Entity<Option<Motion>>, due: Instant, lasts: Duration, cx: &mut App) {
    if (motion.read(cx).as_ref()).is_some_and(|m| m.wake.as_ref().is_some_and(|w| w.0 == due)) {
        return;
    }
    let weak = motion.downgrade();
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(lasts).await;
        weak.update(cx, |_, cx| cx.notify()).ok();
    });
    motion.update(cx, |m, _| {
        if let Some(m) = m {
            m.wake = Some((due, task));
        }
    });
}

/// Whether an editor has several carets, which its state does not tell. A wrong yes only costs the
/// motion until the next edit or click.
struct Several {
    on: bool,
    _edits: Subscription,
}

impl Several {
    fn new<M: InputModeKind>(state: &Entity<InputBaseState<M>>, cx: &mut Context<Self>) -> Self {
        let edits = cx.subscribe(state, |s, _, e: &InputEditsEvent, cx| {
            s.set(e.edits().len() > 1, cx);
        });
        Self {
            on: false,
            _edits: edits,
        }
    }

    fn set(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.on != on {
            self.on = on;
            cx.notify();
        }
    }
}

/// A field or an editor with our caret over it, in `style.caret`. Several carets are the outside
/// kit's own, without motion.
pub fn around<M: InputModeKind>(
    state: &Entity<InputBaseState<M>>,
    input: impl IntoElement,
    style: InputEditorStyle,
    glide: Duration,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let key = state.entity_id();
    let several = window.use_keyed_state(("carets", key), cx, |_, cx| Several::new(state, cx));
    let on = several.read(cx).on;
    let look = Look {
        color: style.caret,
        glide,
        fades: true,
    };
    // The outside kit takes a fully clear caret as unset and draws it in the text's color.
    let own = if on {
        look.color
    } else {
        look.color.opacity(0.001)
    };
    state.update(cx, |s, _| {
        s.set_editor_style(InputEditorStyle {
            caret: own,
            ..style
        })
    });
    let many = state.read(cx).is_multi_line();
    let set = move |to: bool| {
        let several = several.clone();
        move |cx: &mut App| several.update(cx, |s, cx| s.set(to && many, cx))
    };
    let (above, below, one, click) = (set(true), set(true), set(false), [set(false), set(true)]);
    let text = state.clone();
    div()
        .relative()
        .capture_action(move |_: &AddCursorAbove, _, cx| above(cx))
        .capture_action(move |_: &AddCursorBelow, _, cx| below(cx))
        .capture_action(move |_: &Escape, _, cx| one(cx))
        .capture_any_mouse_down(move |e, _, cx| {
            if e.button == MouseButton::Left {
                click[usize::from(e.modifiers.alt || on && e.modifiers.shift)](cx);
            }
        })
        .child(input)
        .child(caret(("caret", key), look, move |_, window, cx| {
            let s = text.read(cx);
            let shown = !on
                && s.presentation().is_editable()
                && s.focus_handle(cx).is_focused(window)
                && window.is_window_active();
            let now = s.prepaint_caret_geometry().filter(|_| shown)?;
            let (stands, scroll, view) =
                (now.cursor_bounds(), now.scroll_offset(), now.input_bounds());
            Some(Place {
                offset: s.cursor(),
                // The horizontal scroll is in the caret's place already, the vertical one is not.
                at: point(
                    stands.left() - view.left() - scroll.x,
                    stands.top() - view.top(),
                ),
                height: stands.size.height,
                scroll,
                view,
            })
        }))
}

#[cfg(test)]
mod tests;
