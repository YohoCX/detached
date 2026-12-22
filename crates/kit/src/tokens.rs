//! Every size and time the kit draws with. Sizes tied to text grow with it.

use std::cell::Cell;

use gpui_kit::{Pixels, px};

const BODY: f32 = 14.;

thread_local! {
    static TEXT: Cell<f32> = const { Cell::new(BODY) };
}

pub(crate) fn set_text(size: f32) {
    TEXT.set(size);
}

/// `at` as drawn at the user's text size; it is given for the usual one.
fn grown(at: f32) -> Pixels {
    px((at * TEXT.get() / BODY).round())
}

pub mod space {
    use gpui_kit::{Pixels, px};

    pub const XS: Pixels = px(4.);
    pub const SM: Pixels = px(8.);
    pub const MD: Pixels = px(12.);
    pub const LG: Pixels = px(16.);
    pub const XL: Pixels = px(24.);
}

pub mod radius {
    use gpui_kit::{Pixels, px};

    pub const SM: Pixels = px(8.);
    pub const MD: Pixels = px(12.);
    pub const LG: Pixels = px(16.);
}

pub mod text {
    use gpui_kit::Pixels;

    use super::grown;

    pub fn title() -> Pixels {
        grown(28.)
    }

    pub fn heading() -> Pixels {
        grown(16.)
    }

    pub fn body() -> Pixels {
        grown(14.)
    }

    pub fn small() -> Pixels {
        grown(13.)
    }

    pub fn tiny() -> Pixels {
        grown(12.)
    }
}

pub mod height {
    use gpui_kit::Pixels;

    use super::grown;

    pub fn control() -> Pixels {
        grown(30.)
    }

    pub fn field() -> Pixels {
        grown(34.)
    }

    pub fn row() -> Pixels {
        grown(32.)
    }

    /// The strip at the top of a window.
    pub fn bar() -> Pixels {
        grown(36.)
    }
}

pub const ICON: Pixels = px(16.);
pub const SPINNER: Pixels = px(10.);
/// How wide a caret is.
pub const CARET: Pixels = px(2.);
/// The ring around what has the keyboard.
pub const RING: Pixels = px(2.);
pub mod window {
    use gpui_kit::Pixels;

    use super::grown;

    /// The menu on the left.
    pub fn rail() -> Pixels {
        grown(256.)
    }

    /// Under this the menu goes over the page.
    pub fn narrow() -> Pixels {
        grown(900.)
    }
}

pub mod sheet {
    use gpui_kit::{Pixels, px};

    pub const USUAL: Pixels = px(480.);
    pub const WIDE: Pixels = px(760.);
}

/// The length of the mark on an edge that is dragged.
pub const GRIP: Pixels = px(32.);
/// A tooltip's text wraps past this.
pub const TIP: Pixels = px(320.);
