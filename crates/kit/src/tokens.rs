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
    /// Between an icon and its words.
    pub const ICON: Pixels = px(6.);
    /// Beside the words of a button.
    pub const WORDS: Pixels = px(10.);
    pub const MD: Pixels = px(12.);
    pub const LG: Pixels = px(16.);
    pub const XL: Pixels = px(24.);
}

pub mod radius {
    use gpui_kit::{Pixels, px};

    /// What is no bigger than a letter: a check box, a key.
    pub const XS: Pixels = px(4.);
    pub const SM: Pixels = px(7.);
    pub const MD: Pixels = px(10.);
    pub const LG: Pixels = px(12.);
    /// The frame around a message being written: the radius of its well and the space beside it.
    pub const XL: Pixels = px(16.);
}

pub mod text {
    use gpui_kit::Pixels;

    use super::grown;

    pub fn title() -> Pixels {
        grown(24.)
    }

    pub fn heading() -> Pixels {
        grown(15.)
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

    /// A message being written.
    pub fn message() -> Pixels {
        grown(15.)
    }

    /// Code to read or edit, and a diff.
    pub fn code() -> Pixels {
        grown(13.)
    }
}

/// Text that is read: an answer, a file.
pub mod prose {
    use gpui_kit::{Pixels, px};

    use super::grown;

    pub const LEADING: f32 = 1.6;
    /// The mark beside a quotation.
    pub const QUOTE: Pixels = px(3.);

    pub fn body() -> Pixels {
        grown(15.)
    }

    /// The column of a whole file.
    pub fn width() -> Pixels {
        grown(820.)
    }

    pub fn h1() -> Pixels {
        grown(26.)
    }

    pub fn h2() -> Pixels {
        grown(20.)
    }

    /// The headings of an answer.
    pub fn h3() -> Pixels {
        grown(16.)
    }
}

pub mod height {
    use gpui_kit::Pixels;

    use super::grown;

    /// A line of code.
    pub fn line() -> Pixels {
        grown(20.)
    }

    /// A tag, a key, the cross of a tab.
    pub fn tag() -> Pixels {
        grown(18.)
    }

    /// A button, a field, a select: they stand side by side.
    pub fn control() -> Pixels {
        grown(28.)
    }

    /// The button that sends it, bigger than what is around it.
    pub fn send() -> Pixels {
        grown(32.)
    }

    /// A line of a message, with room for a mark in it.
    pub fn message() -> Pixels {
        grown(26.)
    }

    /// A row of a list, a menu, a tree or a table.
    pub fn row() -> Pixels {
        grown(26.)
    }

    /// The strip at the top of a window.
    pub fn bar() -> Pixels {
        grown(36.)
    }

    /// The most a menu takes; the rest scrolls.
    pub fn menu() -> Pixels {
        grown(420.)
    }
}

pub mod width {
    use gpui_kit::Pixels;

    use super::grown;

    /// The most a tag or a tab takes before its words are cut.
    pub fn tag() -> Pixels {
        grown(160.)
    }

    pub fn menu() -> Pixels {
        grown(200.)
    }

    pub fn menu_most() -> Pixels {
        grown(320.)
    }

    /// The column of a chat.
    pub fn chat() -> Pixels {
        grown(736.)
    }

    /// A page's text is not read wider.
    pub fn page() -> Pixels {
        grown(760.)
    }

    /// The bar that finds words in code.
    pub fn find() -> Pixels {
        grown(400.)
    }

    pub fn meter() -> Pixels {
        grown(120.)
    }

    /// Room for `n` letters or digits of a table.
    pub fn letters(n: usize) -> Pixels {
        grown(8. * n as f32)
    }
}

pub const ICON: Pixels = px(14.);
pub const SPINNER: Pixels = px(10.);
/// A signal, an unsaved file.
pub const DOT: Pixels = px(7.);
/// A check box and the mark in it.
pub const BOX: Pixels = px(15.);
pub const CHECK: Pixels = px(10.);
/// The track of a switch and the knob in it.
pub const SWITCH: (Pixels, Pixels) = (px(32.), px(19.));
pub const KNOB: Pixels = px(15.);
/// A menu's edge around its rows.
pub const MENU: Pixels = px(4.);
/// How thick a meter is.
pub const METER: Pixels = px(3.);
/// How wide a caret is.
pub const CARET: Pixels = px(2.);
/// The ring around what has the keyboard.
pub const RING: Pixels = px(2.);
/// An edge or a separator: one dot of any screen, as a stroke never gets thinner.
pub const HAIR: Pixels = px(0.5);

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

/// Choosing what is behind the window.
pub mod grounds {
    use gpui_kit::{Pixels, px};

    use super::grown;

    pub fn width() -> Pixels {
        grown(296.)
    }

    pub const TILE: Pixels = px(52.);
    /// A star of the snow's tile.
    pub const FLAKE: Pixels = px(2.);
}
