//! The lights of each ground. GPUI has no radial gradient, so they are a picture, stretched over the
//! window: everything here is in parts of the window.

use gpui_kit::{Hsla, rgb};
use image::{Frame, Rgba, RgbaImage};

use super::Ground;

pub(super) struct Glow {
    at: (f32, f32),
    radii: (f32, f32),
    color: u32,
    strength: f32,
}

/// The center is in percent, the radii in px of a window of 1440 by 900.
const fn glow(x: f32, y: f32, rx: f32, ry: f32, color: u32, strength: f32) -> Glow {
    Glow {
        at: (x / 100., y / 100.),
        radii: (rx / 1440., ry / 900.),
        color,
        strength,
    }
}

/// The first glow is on top. Those in front drift apart from those at the back.
pub(super) struct Sky {
    base: u32,
    front: &'static [Glow],
    back: &'static [Glow],
}

const DEPTH: [Sky; 2] = [
    Sky {
        base: 0x0e151d,
        front: &[],
        back: &[
            glow(8., -6., 1000., 700., 0x335d7d, 0.92),
            glow(104., 108., 900., 620., 0x247078, 0.85),
        ],
    },
    Sky {
        base: 0xe2eaf1,
        front: &[],
        back: &[
            glow(8., -6., 1000., 700., 0xa9cde8, 1.),
            glow(104., 108., 900., 620., 0xffd6c2, 0.9),
        ],
    },
];

const AURORA: [Sky; 2] = [
    Sky {
        base: 0x0a1216,
        front: &[
            glow(26., -14., 980., 580., 0x1f735f, 0.92),
            glow(2., 110., 700., 420., 0x1b4a5c, 0.8),
        ],
        back: &[glow(78., -16., 940., 540., 0x2b6f98, 0.9)],
    },
    Sky {
        base: 0xe6f0ee,
        front: &[
            glow(22., -12., 980., 560., 0xa4e0c9, 1.),
            glow(2., 108., 700., 420., 0xcfe9f2, 0.9),
        ],
        back: &[glow(78., -16., 940., 520., 0xb1daf0, 1.)],
    },
];

const SUNSET: [Sky; 2] = [
    Sky {
        base: 0x10141c,
        front: &[],
        back: &[
            glow(100., 112., 1050., 640., 0xc4694a, 0.8),
            glow(52., 122., 1050., 560., 0xa04a4c, 0.7),
            glow(6., -10., 1000., 640., 0x2c4866, 0.9),
        ],
    },
    Sky {
        base: 0xf3eeec,
        front: &[],
        back: &[
            glow(100., 112., 1050., 640., 0xffb58d, 1.),
            glow(52., 122., 1050., 560., 0xffc4bd, 0.9),
            glow(6., -10., 1000., 640., 0xc3d7ea, 1.),
        ],
    },
];

const SNOW: [Sky; 2] = [
    Sky {
        base: 0x0d141d,
        front: &[],
        back: &[
            glow(30., -20., 1300., 800., 0x33506f, 0.95),
            glow(60., 120., 1300., 520., 0x4a6178, 0.6),
        ],
    },
    Sky {
        base: 0xd3dee8,
        front: &[],
        back: &[
            glow(30., -20., 1300., 800., 0xaec4d8, 1.),
            glow(60., 120., 1300., 520., 0xeef3f8, 1.),
        ],
    },
];

const NIGHT: Sky = Sky {
    base: 0x000000,
    front: &[],
    back: &[],
};

/// How a glow fades from its center to its edge.
const FADE: [(f32, f32); 8] = [
    (0., 1.),
    (0.14, 0.93),
    (0.28, 0.78),
    (0.42, 0.58),
    (0.56, 0.37),
    (0.7, 0.19),
    (0.84, 0.06),
    (1., 0.),
];

/// The value at `x` on the line through `stops`, flat before the first and after the last.
pub(super) fn along(stops: &[(f32, f32)], x: f32) -> f32 {
    let next = stops.partition_point(|(at, _)| *at <= x);
    match (next.checked_sub(1).map(|n| stops[n]), stops.get(next)) {
        (Some((a, from)), Some((b, to))) => from + (to - from) * (x - a) / (b - a),
        (Some((_, last)), None) => last,
        (None, first) => first.map_or(0., |f| f.1),
    }
}

/// Red, green, blue and alpha, each to 1, the colors multiplied by alpha.
pub(super) type Light = [f32; 4];

fn solid(color: u32) -> Light {
    let [_, r, g, b] = color.to_be_bytes().map(|c| f32::from(c) / 255.);
    [r, g, b, 1.]
}

fn glows(all: &[Glow], under: Light, x: f32, y: f32) -> Light {
    all.iter().rev().fold(under, |under, g| {
        let off = ((x - g.at.0) / g.radii.0).hypot((y - g.at.1) / g.radii.1);
        over(solid(g.color), g.strength * along(&FADE, off), under)
    })
}

fn over(color: Light, strength: f32, under: Light) -> Light {
    std::array::from_fn(|n| color[n] * strength + under[n] * (1. - strength))
}

/// How far a picture of lights goes past each side of the window, so that it can drift.
pub(super) const MARGIN: (f32, f32) = (60. / 1440., 60. / 900.);

impl Sky {
    pub fn of(kind: &Ground, dark: bool) -> Option<&'static Self> {
        let [night, day] = match kind {
            Ground::Depth => &DEPTH,
            Ground::Aurora => &AURORA,
            Ground::Sunset => &SUNSET,
            Ground::Night if dark => return Some(&NIGHT),
            Ground::Snow | Ground::Night => &SNOW,
            Ground::None | Ground::Picture(_) => return None,
        };
        Some(if dark { night } else { day })
    }

    pub fn base(&self) -> Hsla {
        rgb(self.base).into()
    }

    #[cfg(test)]
    pub fn at(&self, x: f32, y: f32) -> Light {
        glows(self.front, glows(self.back, solid(self.base), x, y), x, y)
    }

    /// The back and, if it is apart, the front.
    pub fn draw(&self, width: u32, height: u32) -> Vec<Frame> {
        let back = draw(self.back, solid(self.base), width, height);
        let front = (!self.front.is_empty()).then(|| draw(self.front, [0.; 4], width, height));
        [back].into_iter().chain(front).collect()
    }
}

fn draw(all: &[Glow], under: Light, width: u32, height: u32) -> Frame {
    let place =
        |n: u32, of: u32, margin: f32| (n as f32 + 0.5) / of as f32 * (1. + 2. * margin) - margin;
    Frame::new(RgbaImage::from_fn(width, height, |x, y| {
        let at = (place(x, width, MARGIN.0), place(y, height, MARGIN.1));
        let [r, g, b, a] = glows(all, under, at.0, at.1);
        if a == 0. {
            return Rgba([0; 4]);
        }
        // Two steps deep, as the mist over it takes most of it away.
        let grain = grain(x, y);
        let part = |c: f32| (c / a * 255. + grain * 2. - 0.5) as u8;
        // A step of alpha changes a dark color by less than one of its own steps.
        Rgba([part(b), part(g), part(r), (a * 255. + grain * 3.) as u8])
    }))
}

/// Even noise from 0 to 1 that hides the steps between dark colors: interleaved gradient noise.
fn grain(x: u32, y: u32) -> f32 {
    (52.982_92 * (0.067_110_56 * x as f32 + 0.005_837_15 * y as f32).fract()).fract()
}
