//! A picture of the person's own.

use std::path::Path;

use image::{DynamicImage, Frame, ImageDecoder, ImageReader, RgbaImage, imageops::FilterType};

use super::mist::{DARK, LIGHT};

/// The longest side the graphics card takes everywhere.
const MOST: f32 = 8192.;
/// Ground luminance bounds that keep the quietest words (menu, head, chat, panel, code) >= 4.5:1.
const MAX_DARK: f32 = 0.07;
const MIN_LIGHT: f32 = 0.58;

fn to_linear(v: u8) -> f32 {
    let v = f32::from(v) / 255.;
    if v <= 0.03928 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(v: f32) -> f32 {
    let v = v.clamp(0., 1.);
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}

fn mean_lightness(pixels: &RgbaImage) -> f32 {
    let total = pixels.pixels().len();
    if total == 0 {
        return 0.;
    }
    let sum: f64 = pixels
        .pixels()
        .map(|p| {
            let [r, g, b, _] = p.0;
            0.2126 * f64::from(to_linear(r))
                + 0.7152 * f64::from(to_linear(g))
                + 0.0722 * f64::from(to_linear(b))
        })
        .sum();
    (sum / total as f64) as f32
}

/// Minimum opacity of the mode's mist over a picture of `mean` luminance to keep words >= 4.5:1.
fn veil(mean: f32, dark: bool) -> f32 {
    let g = to_srgb(mean);
    if dark {
        if mean <= MAX_DARK {
            return 0.;
        }
        let target = to_srgb(MAX_DARK);
        let [_, r, gr, b] = DARK.color.to_be_bytes();
        let mist = to_srgb(0.2126 * to_linear(r) + 0.7152 * to_linear(gr) + 0.0722 * to_linear(b));
        ((g - target) / (g - mist).max(f32::EPSILON)).clamp(0., 1.)
    } else {
        if mean >= MIN_LIGHT {
            return 0.;
        }
        let target = to_srgb(MIN_LIGHT);
        ((target - g) / (1. - g).max(f32::EPSILON)).clamp(0., 1.)
    }
}

/// The picture in a file, no bigger than what covers `width` by `height`, misted for `dark`.
pub(super) fn load(path: &Path, width: u32, height: u32, dark: bool) -> image::ImageResult<Frame> {
    let mut decoder = ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    let turned = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(turned);
    let (w, h) = (picture.width() as f32, picture.height() as f32);
    let scale = (width as f32 / w).max(height as f32 / h);
    let scale = scale.min(MOST / w.max(h)).min(1.);
    if scale < 1. {
        let side = |s: f32| (s * scale).round().max(1.) as u32;
        picture = picture.resize_exact(side(w), side(h), FilterType::Triangle);
    }
    let mut pixels = picture.into_rgba8();
    let alpha = veil(mean_lightness(&pixels), dark);
    let shade = if dark { DARK } else { LIGHT };
    let [_, mr, mg, mb] = shade.color.to_be_bytes().map(f32::from);
    // GPUI takes blue first.
    for pixel in pixels.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        let (r, g, b) = if alpha > 0. {
            let mix = |c: u8, m: f32| (m * alpha + f32::from(c) * (1. - alpha)).round() as u8;
            (mix(r, mr), mix(g, mg), mix(b, mb))
        } else {
            (r, g, b)
        };
        pixel.0 = [b, g, r, a];
    }
    Ok(Frame::new(pixels))
}
