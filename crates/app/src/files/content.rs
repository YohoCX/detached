use std::path::Path;
use std::sync::Arc;

use detached_core::error::Result as CoreResult;
use detached_core::types::Content;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Image, ImageFormat, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    RenderImage, StatefulInteractiveElement, Styled, StyledImage, SvgRenderer, div, img,
};

use crate::ui::{space, theme};

pub(super) enum Loaded {
    File(Content),
    Image(Arc<RenderImage>),
}

impl Loaded {
    pub(super) fn read(
        path: &Path,
        renderer: SvgRenderer,
        image: Option<impl FnOnce() -> CoreResult<Option<Vec<u8>>>>,
        file: impl FnOnce() -> CoreResult<Content>,
    ) -> Result<Self, String> {
        if let (Some(format), Some(image)) = (format(path), image)
            && let Some(bytes) = image().map_err(|e| e.to_string())?
        {
            return Image::from_bytes(format, bytes)
                .to_image_data(renderer)
                .map(Self::Image)
                .map_err(|_| "Could not decode image".into());
        }
        file().map(Self::File).map_err(|e| e.to_string())
    }
}

fn format(path: &Path) -> Option<ImageFormat> {
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => ImageFormat::Png,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "webp" => ImageFormat::Webp,
            "gif" => ImageFormat::Gif,
            "svg" => ImageFormat::Svg,
            "bmp" => ImageFormat::Bmp,
            "tif" | "tiff" => ImageFormat::Tiff,
            "ico" => ImageFormat::Ico,
            "pbm" | "ppm" | "pgm" | "pam" => ImageFormat::Pnm,
            _ => return None,
        },
    )
}

pub(super) fn image(data: &Arc<RenderImage>, label: &str, cx: &App) -> impl IntoElement {
    div()
        .id("file.image")
        .test_support()
        .aria_label(label.to_string())
        .size_full()
        .p(space::LG)
        .bg(theme(cx).code)
        .child(
            img(data.clone())
                .id("image")
                .size_full()
                .object_fit(ObjectFit::ScaleDown),
        )
}
