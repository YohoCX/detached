use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::{
    Hsla, Rgba, TestAppContext, VisualTestContext, WindowVisibility, div, prelude::*, px,
};
use image::RgbImage;

use super::light::{Sky, along};
use super::mist::{DARK, LIGHT, SIDE};
use super::snow::Snow;
use super::*;
use crate::stage::{settle, stage};
use crate::theme::{colors_of, names};

const LIT: [Ground; 5] = [
    Ground::Depth,
    Ground::Aurora,
    Ground::Sunset,
    Ground::Snow,
    Ground::Night,
];
/// The window the design is drawn on.
const WINDOW: (f32, f32) = (1440., 900.);
const ZONES: Zones = Zones {
    menu: px(250.),
    text: px(664.),
    panel: px(358.),
};

type Rgb = [f32; 3];

fn part(color: Hsla) -> Rgb {
    let c = Rgba::from(color);
    [c.r, c.g, c.b]
}

fn rgb(color: u32) -> Rgb {
    let [_, r, g, b] = color.to_be_bytes().map(|c| f32::from(c) / 255.);
    [r, g, b]
}

fn contrast(a: Rgb, b: Rgb) -> f32 {
    let light = |c: Rgb| {
        let part = |v: f32| match v {
            v if v <= 0.03928 => v / 12.92,
            v => ((v + 0.055) / 1.055).powf(2.4),
        };
        0.2126 * part(c[0]) + 0.7152 * part(c[1]) + 0.0722 * part(c[2]) + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

/// A place with words: how thick the mist is at `x`, and the words' colors.
struct Place {
    name: &'static str,
    across: (f32, f32),
    down: (f32, f32),
    words: Vec<Hsla>,
}

fn places(theme: &str, dark: bool) -> [Place; 4] {
    let c = colors_of(theme, dark).unwrap().over_ground();
    let m = c.menu();
    let menu = vec![m.t1, m.t2, m.t3];
    let page = vec![c.t1, c.t2, c.t3];
    let panel = vec![c.t1, c.t2, c.t3, c.good, c.bad];
    let place = |name, across, down, words| Place {
        name,
        across,
        down,
        words,
    };
    [
        place("menu", (8., 250.), (8., 892.), menu),
        place("chat", (334., 998.), (8., 892.), page.clone()),
        place("head", (262., 1070.), (8., 60.), page),
        place("panel", (1090., 1432.), (8., 892.), panel),
    ]
}

/// How thick the mist is at `x` px of the window.
fn thick(place: &Place, x: f32, dark: bool) -> f32 {
    let shade = if dark { DARK } else { LIGHT };
    match place.name {
        "menu" => 0.,
        "panel" => shade.words,
        _ => {
            let at = (x - 250.) / 832.;
            let stops = [(0., shade.side), (SIDE, shade.words)];
            along(&stops, at.min(1. - at))
        }
    }
}

#[test]
fn words_are_readable_everywhere_on_every_ground() {
    for (kind, dark) in LIT.iter().flat_map(|k| [(k, true), (k, false)]) {
        let sky = Sky::of(kind, dark).unwrap();
        let mist = rgb(if dark { DARK } else { LIGHT }.color);
        let all = names().flat_map(|t| places(t, dark).map(|p| (t, p)));
        for (theme, place) in all {
            let (left, right) = place.across;
            let (top, bottom) = place.down;
            for (x, y) in (0..=20).flat_map(|x| (0..=30).map(move |y| (x, y))) {
                let x = left + (right - left) * x as f32 / 20.;
                let y = top + (bottom - top) * y as f32 / 30.;
                let [r, g, b, _] = sky.at(x / WINDOW.0, y / WINDOW.1);
                let mist_is = thick(&place, x, dark);
                let under = [r, g, b];
                let under = std::array::from_fn(|n| mist[n] * mist_is + under[n] * (1. - mist_is));
                for word in &place.words {
                    let is = contrast(part(*word), under);
                    let name = place.name;
                    assert!(
                        is >= 4.5,
                        "{}, {theme}, dark {dark}, {name} at {x}, {y}: {word:?} is {is}",
                        kind.name()
                    );
                }
            }
        }
    }
}

#[test]
fn code_is_readable_across_a_page_on_every_ground() {
    for (kind, dark) in LIT.iter().flat_map(|k| [(k, true), (k, false)]) {
        let sky = Sky::of(kind, dark).unwrap();
        let shade = if dark { DARK } else { LIGHT };
        let mist = gpui_kit::rgb(shade.color).opacity(shade.words);
        for name in names() {
            let c = colors_of(name, dark).unwrap().over_ground();
            let inks = [c.t2, c.plain(), c.kw, c.ty, c.func, c.string, c.number];
            for (x, y) in (0..=24).flat_map(|x| (0..=18).map(move |y| (x, y))) {
                let (x, y) = (250. + 1190. * x as f32 / 24., 900. * y as f32 / 18.);
                let [r, g, b, a] = sky.at(x / WINDOW.0, y / WINDOW.1);
                let page = Hsla::from(Rgba { r, g, b, a }).blend(mist.into());
                let check = |ink: Hsla, under: Hsla| {
                    let is = contrast(part(ink), part(under));
                    let kind = kind.name();
                    assert!(
                        is >= 4.5,
                        "{kind}, {name}, dark {dark} at {x}, {y}: {ink:?} is {is}"
                    );
                };
                check(c.t3, page);
                for under in [page, page.blend(c.added()), page.blend(c.removed())] {
                    inks.iter().for_each(|ink| check(*ink, under));
                }
            }
        }
    }
}

#[test]
fn words_are_readable_on_a_white_and_a_black_picture() {
    let dir = std::env::temp_dir().join(format!("ground-contrast-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let samples = [
        ("white", dir.join("white.png"), image::Rgb([255, 255, 255])),
        ("black", dir.join("black.png"), image::Rgb([0, 0, 0])),
    ];
    for (_, path, color) in &samples {
        RgbImage::from_pixel(40, 20, *color).save(path).unwrap();
    }
    for (label, path, _) in &samples {
        for dark in [true, false] {
            let frame = picture::load(path, 40, 20, dark).unwrap();
            let [b, g, r, _] = frame.buffer()[(20, 10)].0.map(|c| f32::from(c) / 255.);
            let pixel = [r, g, b];
            let shade = if dark { DARK } else { LIGHT };
            let mist = rgb(shade.color);
            let all = names().flat_map(|t| places(t, dark).map(|p| (t, p)));
            for (theme, place) in all {
                let (left, right) = place.across;
                for x in [left, (left + right) / 2., right] {
                    let mist_is = thick(&place, x, dark);
                    let under =
                        std::array::from_fn(|n| mist[n] * mist_is + pixel[n] * (1. - mist_is));
                    for word in &place.words {
                        let is = contrast(part(*word), under);
                        let name = place.name;
                        assert!(
                            is >= 4.5,
                            "{label} picture, {theme}, dark {dark}, {name} at {x}: {word:?} is {is}"
                        );
                    }
                }
            }
            let mist = gpui_kit::rgb(shade.color).opacity(shade.words);
            let base = Hsla::from(Rgba {
                r: pixel[0],
                g: pixel[1],
                b: pixel[2],
                a: 1.,
            })
            .blend(mist.into());
            for name in names() {
                let c = colors_of(name, dark).unwrap().over_ground();
                let inks = [c.t2, c.plain(), c.kw, c.ty, c.func, c.string, c.number];
                let check = |ink: Hsla, under: Hsla| {
                    let is = contrast(part(ink), part(under));
                    assert!(
                        is >= 4.5,
                        "{label} picture, {name}, dark {dark}: {ink:?} is {is}"
                    );
                };
                check(c.t3, base);
                for under in [base, base.blend(c.added()), base.blend(c.removed())] {
                    inks.iter().for_each(|ink| check(*ink, under));
                }
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_picture_of_lights_shows_what_is_defined() {
    for (kind, dark) in LIT.iter().flat_map(|k| [(k, true), (k, false)]) {
        let sky = Sky::of(kind, dark).unwrap();
        let layers = sky.draw(120, 80);
        assert_eq!(layers.len(), if *kind == Ground::Aurora { 2 } else { 1 });
        for (x, y) in (0..120).flat_map(|x| (0..80).map(move |y| (x, y))) {
            let shown = layers.iter().fold([0.; 3], |under, layer| {
                let [b, g, r, a] = layer.buffer()[(x, y)].0.map(|c| f32::from(c) / 255.);
                let color = [r, g, b];
                std::array::from_fn(|n| color[n] * a + under[n] * (1. - a))
            });
            let part = |n: u32, of: f32, m: f32| (n as f32 + 0.5) / of * (1. + 2. * m) - m;
            let at = sky.at(
                part(x, 120., light::MARGIN.0),
                part(y, 80., light::MARGIN.1),
            );
            for (shown, meant) in shown.into_iter().zip(at) {
                assert!((shown - meant).abs() * 255. < 2.5, "{kind:?} at {x}, {y}");
            }
        }
    }
}

#[test]
fn snow_is_dimmer_behind_words() {
    let dim = |x, y| ZONES.dim(x, y, WINDOW.0, WINDOW.1);
    assert_eq!(dim(100., 300.), 0.35);
    assert_eq!(dim(666., 300.), 0.5);
    assert_eq!(dim(1300., 300.), 0.6);
    for (x, y) in [(100., 0.), (100., 880.), (255., 300.), (1300., 880.)] {
        assert_eq!(dim(x, y), 1., "{x}, {y}");
    }
    assert_eq!(Snow::new().sprites.frame_count(), 48);
}

struct Shown {
    cx: VisualTestContext,
    frames: Rc<Cell<usize>>,
    /// The pictures that could not be shown.
    faults: Rc<RefCell<Vec<PathBuf>>>,
}

fn shown(kind: Ground, motion: bool, cx: &mut TestAppContext) -> Shown {
    let (frames, faults) = (Rc::new(Cell::new(0)), Rc::new(RefCell::new(Vec::new())));
    let (count, said) = (frames.clone(), faults.clone());
    let mut cx = stage(cx, move |_, _| {
        count.set(count.get() + 1);
        let said = said.clone();
        let ground = ground(kind.clone(), true, motion, ZONES)
            .on_fault(move |path, _, _, _| said.borrow_mut().push(path.into()));
        div().relative().size_full().child(ground)
    });
    settle(&mut cx);
    Shown { cx, frames, faults }
}

impl Shown {
    /// Whether time alone brings frames.
    fn goes(&mut self) -> bool {
        settle(&mut self.cx);
        let before = self.frames.get();
        for _ in 0..3 {
            self.cx.executor().advance_clock(Duration::from_millis(100));
            self.cx.run_until_parked();
        }
        self.frames.get() > before
    }
}

#[gpui_kit::test]
fn only_a_moving_ground_asks_for_frames(cx: &mut TestAppContext) {
    for (kind, motion, moves) in [
        (Ground::None, true, false),
        (Ground::Depth, true, false),
        (Ground::Aurora, true, true),
        (Ground::Snow, true, true),
        (Ground::Night, true, true),
        (Ground::Snow, false, false),
    ] {
        let mut shown = shown(kind.clone(), motion, cx);
        assert_eq!(shown.goes(), moves, "{kind:?}, motion {motion}");
    }
}

#[gpui_kit::test]
fn motion_goes_on_while_the_window_is_seen_and_the_system_lets_it(cx: &mut TestAppContext) {
    let mut shown = shown(Ground::Snow, true, cx);
    shown.cx.deactivate_window();
    assert!(shown.goes());
    (shown.cx).simulate_visibility_change(WindowVisibility::Hidden);
    assert!(!shown.goes());
    (shown.cx).simulate_visibility_change(WindowVisibility::Visible);
    assert!(shown.goes());
    shown.cx.update(|_, cx| cx.set_reduce_motion(true));
    assert!(!shown.goes());
}

#[gpui_kit::test]
fn a_broken_picture_is_told_once_and_a_good_one_is_not(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ground-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (good, broken) = (dir.join("good.png"), dir.join("broken.jpg"));
    RgbImage::new(40, 20).save(&good).unwrap();
    std::fs::write(&broken, "not a picture").unwrap();
    cx.executor().allow_parking();
    for (path, told) in [(good, 0), (broken, 1), (dir.join("gone.webp"), 1)] {
        let Shown { mut cx, faults, .. } = shown(Ground::Picture(path.as_path().into()), true, cx);
        settle(&mut cx);
        cx.simulate_resize(gpui_kit::size(px(1500.), px(1000.)));
        settle(&mut cx);
        assert_eq!(*faults.borrow(), vec![path; told]);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui_kit::test]
fn a_failed_picture_loads_after_fixing_and_retrying(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ground-retry-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("wall.png");
    std::fs::write(&path, "not a picture").unwrap();
    cx.executor().allow_parking();

    let Shown { mut cx, faults, .. } = shown(Ground::Picture(path.as_path().into()), true, cx);
    settle(&mut cx);
    assert_eq!(*faults.borrow(), vec![path.clone()]);

    cx.simulate_resize(gpui_kit::size(px(1500.), px(1000.)));
    settle(&mut cx);
    assert_eq!(*faults.borrow(), vec![path.clone()]);

    cx.update(|_, cx| retry_picture(cx));
    settle(&mut cx);
    settle(&mut cx);
    assert_eq!(*faults.borrow(), vec![path.clone(), path.clone()]);

    RgbImage::new(40, 20).save(&path).unwrap();
    cx.update(|_, cx| retry_picture(cx));
    settle(&mut cx);
    settle(&mut cx);
    assert_eq!(*faults.borrow(), vec![path.clone(), path.clone()]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_big_picture_shrinks_to_what_covers_and_keeps_its_shape() {
    let path = std::env::temp_dir().join(format!("wide-{}.png", std::process::id()));
    RgbImage::new(400, 100).save(&path).unwrap();
    let size = |w, h| {
        picture::load(&path, w, h, true)
            .unwrap()
            .buffer()
            .dimensions()
    };
    assert_eq!(size(100, 50), (200, 50));
    assert_eq!(size(4000, 50), (400, 100));
    std::fs::remove_file(path).unwrap();
}
