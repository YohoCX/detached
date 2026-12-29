use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{
    App, AppContext, Bounds, Context, Global, IntoElement, Pixels, Render, RenderImage, Size,
    Styled, Subscription, Task, Window, canvas, fill, point, px, size,
};
use image::Frame;

use super::light::{MARGIN, Sky};
use super::snow::Snow;
use super::{Fault, Ground, Look, picture};
use crate::theme::colors;

/// The time between frames. A frame waits for the screen after it, so the timer is shorter than what
/// is seen: 30 a second for snow, 10 for an aurora, whose slow drift shows no more.
const SNOW: Duration = Duration::from_millis(26);
const AURORA: Duration = Duration::from_millis(92);

/// Lights are smooth: a picture this many times smaller than the window looks the same.
const COARSE: f32 = 2.;
/// The size of a picture grows by steps, not with every px of the window.
const STEP: u32 = 128;
/// The widest picture of a person that is kept, in dots of the screen.
const WIDEST: f32 = 2880.;

struct PictureRetry;

impl Global for PictureRetry {}

/// Forgets a custom picture that was already asked for, so choosing the same file loads it again.
pub fn retry_picture(cx: &mut App) {
    cx.set_global(PictureRetry);
}

/// What a picture was made for.
#[derive(Clone, PartialEq)]
struct Wanted {
    kind: Ground,
    dark: bool,
    size: (u32, u32),
}

struct Shown {
    kind: Ground,
    layers: Vec<Arc<RenderImage>>,
}

pub(super) struct Scene {
    look: Look,
    on_fault: Option<Fault>,
    /// The last picture asked for, ready or not.
    asked: Option<Wanted>,
    loading: Option<Task<()>>,
    shown: Option<Shown>,
    /// Pictures to take from the graphics card once a frame without them is drawn.
    gone: Vec<Arc<RenderImage>>,
    snow: Option<Snow>,
    /// How long it has moved, so that it goes on from where it stopped.
    moved: Duration,
    seen: Option<std::time::Instant>,
    tick: Option<Task<()>>,
    _watch: [Subscription; 3],
}

impl Scene {
    pub fn new(look: Look, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let left = cx.on_release_in(window, |s, window, cx| {
            s.drop_shown();
            let snow = s.snow.take().map(|snow| snow.sprites);
            for picture in s.gone.drain(..).chain(snow) {
                cx.drop_image(picture, Some(window));
            }
        });
        let seen = cx.observe_window_visibility(window, |_, _, _, cx| cx.notify());
        let retried = cx.observe_global::<PictureRetry>(|s, cx| {
            if matches!(s.asked.as_ref().map(|w| &w.kind), Some(Ground::Picture(_))) {
                s.asked = None;
                cx.notify();
            }
        });
        Self {
            look,
            on_fault: None,
            asked: None,
            loading: None,
            shown: None,
            gone: Vec::new(),
            snow: None,
            moved: Duration::ZERO,
            seen: None,
            tick: None,
            _watch: [left, seen, retried],
        }
    }

    pub fn set(&mut self, look: Look, on_fault: Option<Fault>) {
        (self.look, self.on_fault) = (look, on_fault);
    }

    fn drop_shown(&mut self) {
        self.gone
            .extend(self.shown.take().into_iter().flat_map(|s| s.layers));
    }

    pub(super) fn moves(&self, window: &Window, cx: &App) -> bool {
        self.look.kind.moves()
            && self.look.motion
            && window.visibility().is_visible()
            && !cx.reduce_motion()
    }

    fn pass(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.moves(window, cx) {
            (self.seen, self.tick) = (None, None);
            return;
        }
        let pace = if self.look.kind.snows() { SNOW } else { AURORA };
        let now = cx.background_executor().now();
        if let Some(seen) = self.seen.replace(now) {
            // A window that was away does not jump.
            self.moved += (now - seen).min(pace * 4);
        }
        if self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(pace).await;
                let _ = this.update(cx, |s, cx| {
                    s.tick = None;
                    cx.notify();
                });
            }));
        }
    }

    /// Has the picture for a place of this size made, unless it is there. The one before stays, stretched,
    /// until the new one is ready.
    fn ask(&mut self, place: Size<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Look { kind, dark, .. } = self.look.clone();
        if kind == Ground::None {
            (self.asked, self.loading) = (None, None);
            self.drop_shown();
            return;
        }
        let dots = match &kind {
            Ground::Picture(_) => window
                .scale_factor()
                .min(WIDEST / f32::from(place.width).max(1.)),
            _ => 1. / COARSE,
        };
        let side = |s: Pixels| (f32::from(s) * dots).max(1.).ceil() as u32;
        let size = (
            side(place.width).next_multiple_of(STEP),
            side(place.height).next_multiple_of(STEP),
        );
        let wanted = Wanted { kind, dark, size };
        if let Some(asked) = &self.asked {
            let same = asked.kind == wanted.kind && asked.dark == wanted.dark;
            let broken = self.loading.is_none() && self.shown.is_none();
            if *asked == wanted || same && (broken || self.loading.is_some()) {
                return;
            }
        }
        self.asked = Some(wanted.clone());
        let made = cx.background_spawn({
            let wanted = wanted.clone();
            async move { wanted.draw() }
        });
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            let _ = this.update_in(cx, |s, window, cx| {
                s.loading = None;
                s.drop_shown();
                match made {
                    Ok(layers) => {
                        let layers = layers.into_iter().map(|l| RenderImage::new(vec![l]));
                        s.shown = Some(Shown {
                            kind: wanted.kind,
                            layers: layers.map(Arc::new).collect(),
                        });
                    }
                    Err((path, why)) => {
                        if let Some(f) = s.on_fault.clone() {
                            f(&path, why.into(), window, cx);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    fn paint(&mut self, place: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        for picture in self.gone.drain(..) {
            cx.drop_image(picture, Some(window));
        }
        let corners = self.look.corners;
        let sky = Sky::of(&self.look.kind, self.look.dark);
        let base = sky.map_or(colors(cx).bg, Sky::base);
        window.paint_quad(fill(place, base).corner_radii(corners));
        let time = self.moved.as_secs_f32();
        if let Some(shown) = &self.shown {
            for (n, layer) in shown.layers.iter().enumerate() {
                let whole = match shown.kind {
                    Ground::Picture(_) => cover(layer, place),
                    _ => spread(
                        place,
                        if shown.kind.moves() {
                            drift(n, time)
                        } else {
                            (0., 0.)
                        },
                    ),
                };
                // It fails only when the atlas is full, and then the plain color stays.
                let _ = window.paint_image(place, whole, corners.into(), layer.clone(), 0, false);
            }
        }
        if let Some(zones) = self.look.zones.filter(|_| self.look.kind.snows()) {
            let snow = self.snow.get_or_insert_with(Snow::new);
            snow.paint(time, place, zones, window);
        }
    }
}

impl Wanted {
    fn draw(&self) -> Result<Vec<Frame>, (Arc<Path>, String)> {
        let (width, height) = self.size;
        match &self.kind {
            Ground::Picture(path) => picture::load(path, width, height, self.dark)
                .map(|frame| vec![frame])
                .map_err(|e| (path.clone(), e.to_string())),
            kind => Ok(Sky::of(kind, self.dark)
                .map(|sky| sky.draw(width, height))
                .unwrap_or_default()),
        }
    }
}

/// Where the lights' picture stands: past every side of `place`, moved by parts of it.
fn spread(place: Bounds<Pixels>, by: (f32, f32)) -> Bounds<Pixels> {
    let Size { width, height } = place.size;
    Bounds::new(
        place.origin + point(width * (by.0 - MARGIN.0), height * (by.1 - MARGIN.1)),
        size(width * (1. + 2. * MARGIN.0), height * (1. + 2. * MARGIN.1)),
    )
}

/// Where the whole picture stands so that it fills `place` and keeps its shape.
fn cover(picture: &RenderImage, place: Bounds<Pixels>) -> Bounds<Pixels> {
    let own = picture.size(0).map(|s| i32::from(s) as f32);
    let (width, height) = (f32::from(place.size.width), f32::from(place.size.height));
    let scale = (width / own.width).max(height / own.height);
    Bounds::centered_at(place.center(), own.map(|s| px(s * scale)))
}

/// The two layers of an aurora go to and fro against each other, in parts of the window.
fn drift(layer: usize, time: f32) -> (f32, f32) {
    let (way, start) = if layer == 0 { (34., 1.) } else { (26., 0.) };
    let there = (1. - ((time / way + start) * std::f32::consts::PI).cos()) / 2.;
    ((90. * there - 40.) / 1440., 24. * there / 900.)
}

impl Render for Scene {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.pass(window, cx);
        let (asks, paints) = (cx.entity(), cx.entity());
        canvas(
            move |place, window, cx| asks.update(cx, |s, cx| s.ask(place.size, window, cx)),
            move |place, (), window, cx| paints.update(cx, |s, cx| s.paint(place, window, cx)),
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}
