//! A picture of the person's own.

use std::path::Path;

use image::{DynamicImage, Frame, ImageDecoder, ImageReader, imageops::FilterType};

/// The longest side the graphics card takes everywhere.
const MOST: f32 = 8192.;

/// The picture in a file, no bigger than what covers `width` by `height`.
pub(super) fn load(path: &Path, width: u32, height: u32) -> image::ImageResult<Frame> {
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
    // GPUI takes blue first.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(Frame::new(pixels))
}
