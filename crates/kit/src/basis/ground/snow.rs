//! Snow: where every flake is comes from the time alone.

use std::f32::consts::PI;
use std::sync::Arc;

use gpui_kit::{Bounds, ContentMask, Pixels, RenderImage, Window, point, px, size};
use image::{Frame, Rgba, RgbaImage};

use super::Zones;
use super::light::along;

const FLAKES: usize = 150;
/// Its size in px, how clear it is, and the seconds it falls through the window.
const KINDS: [(f32, f32, f32); 3] = [(3., 0.6, 30.), (5., 0.75, 21.), (8., 0.85, 14.)];
/// Where a flake starts above the window and leaves it below.
const PAST: f32 = 20.;
/// GPUI paints a picture with no opacity of its own, so every size is drawn at each of these steps.
const STEPS: usize = 16;

struct Flake {
    kind: usize,
    /// In parts of the window's width.
    x: f32,
    /// In parts of its way down.
    start: f32,
    fall: f32,
    sway: f32,
    sway_time: f32,
}

pub(super) struct Snow {
    flakes: Vec<Flake>,
    pub(super) sprites: Arc<RenderImage>,
}

/// The same numbers from 0 to 1 every time.
fn numbers() -> impl FnMut() -> f32 {
    let mut state = 7_u32;
    move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as f32 / (1 << 24) as f32
    }
}

impl Snow {
    pub fn new() -> Self {
        let mut next = numbers();
        let mut between = move |from: f32, to: f32| from + (to - from) * next();
        let flakes = (0..FLAKES).map(|_| {
            let kind = match between(0., 1.) {
                z if z < 0.5 => 0,
                z if z < 0.84 => 1,
                _ => 2,
            };
            Flake {
                kind,
                x: between(0., 1.),
                start: between(0., 1.),
                fall: KINDS[kind].2 * between(0.85, 1.2),
                sway: between(8., 26.) * between(-1., 1.).signum(),
                sway_time: between(3., 6.),
            }
        });
        let sprites = KINDS.iter().flat_map(|(size, ..)| {
            (1..=STEPS).map(move |step| sprite(*size, step as f32 / STEPS as f32))
        });
        Self {
            flakes: flakes.collect(),
            sprites: Arc::new(RenderImage::new(sprites.collect::<Vec<_>>())),
        }
    }

    pub fn paint(&self, time: f32, place: Bounds<Pixels>, zones: Zones, window: &mut Window) {
        let scale = window.scale_factor();
        let (width, height) = (f32::from(place.size.width), f32::from(place.size.height));
        let dot = |v: f32| px((v * scale).round() / scale);
        let mask = Some(ContentMask { bounds: place });
        window.with_content_mask(mask, |window| {
            window.paint_layer(place, |window| {
                for flake in &self.flakes {
                    let (px_size, clear, _) = KINDS[flake.kind];
                    let (x, y) = flake.at(time, width, height);
                    let clear = clear * zones.dim(x + px_size / 2., y, width, height);
                    let step = (clear * STEPS as f32).round().max(1.) as usize - 1;
                    let at = Bounds::new(
                        place.origin + point(dot(x), dot(y)),
                        size(dot(px_size), dot(px_size)),
                    );
                    let (all, one) = (self.sprites.clone(), flake.kind * STEPS + step);
                    // It fails only when the atlas is full, and then there is no snow.
                    let _ = window.paint_image(at, at, Default::default(), all, one, false);
                }
            });
        });
    }
}

impl Flake {
    fn at(&self, time: f32, width: f32, height: f32) -> (f32, f32) {
        let down = (time / self.fall + self.start).fract();
        let sway = (1. - (time / self.sway_time * PI).cos()) / 2.;
        (
            self.x * width + self.sway * sway,
            down * (height + 2. * PAST) - PAST,
        )
    }
}

/// White, clear in the middle, at twice its size for a sharp screen.
fn sprite(size: f32, clear: f32) -> Frame {
    let side = size as u32 * 2;
    let middle = side as f32 / 2.;
    Frame::new(RgbaImage::from_fn(side, side, |x, y| {
        let off = (x as f32 + 0.5 - middle).hypot(y as f32 + 0.5 - middle) / middle;
        let alpha = along(&[(0., 1.), (0.35, 0.85), (1., 0.)], off);
        Rgba([255, 255, 255, (alpha * clear * 255.).round() as u8])
    }))
}

impl Zones {
    /// How clear a flake is at a point of the window: dimmer behind words, full at the edges and in the
    /// lower part.
    pub(super) fn dim(self, x: f32, y: f32, width: f32, height: f32) -> f32 {
        let [menu, text, panel] = [self.menu, self.text, self.panel].map(f32::from);
        let down = y / height;
        if x < menu {
            return along(&[(0., 1.), (0.11, 0.35), (0.66, 0.35), (0.8, 1.)], down);
        }
        if x > width - panel {
            return along(&[(0.7, 0.6), (0.84, 1.)], down);
        }
        let off = (x - (menu + width - panel) / 2.).abs();
        along(&[(text / 2. - 32., 0.5), (text / 2. + 26., 1.)], off)
    }
}
