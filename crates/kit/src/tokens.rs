//! Every size and time the kit draws with. Sizes tied to text grow with it.

use std::cell::Cell;

use gpui_kit::{Pixels, px};

/// Ordinary words.
pub const BODY: f32 = 13.;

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

/// The same to half a pixel, for letters.
fn halved(at: f32) -> Pixels {
    grown(at * 2.) / 2.
}

pub mod space {
    use gpui_kit::{Pixels, px};

    pub const XS: Pixels = px(4.);
    pub const SM: Pixels = px(8.);
    /// Between an icon and its words in a button.
    pub const ICON: Pixels = px(6.);
    /// The same in a row.
    pub const ROW: Pixels = px(9.);
    /// Beside the words of a tab.
    pub const TAB: Pixels = px(11.);
    /// Beside the words of a button.
    pub const WORDS: Pixels = px(12.);
    pub const MD: Pixels = px(12.);
    /// Over the text of the message box.
    pub const INPUT: Pixels = px(13.);
    /// Over and under what is in a card.
    pub const CARD: Pixels = px(14.);
    pub const LG: Pixels = px(16.);
    pub const XL: Pixels = px(24.);
}

/// Buttons, tabs and tags have round ends instead.
pub mod radius {
    use gpui_kit::{Pixels, px};

    /// Where the halves of a split button meet.
    pub const JOINT: Pixels = px(3.);
    /// What is no bigger than a letter: a check box, a key.
    pub const LETTER: Pixels = px(5.);
    /// A row of a menu, a popover, the palette.
    pub const MENU_ROW: Pixels = px(6.);
    pub const ROW: Pixels = px(8.);
    /// A menu, a popover, the palette.
    pub const MENU: Pixels = px(10.);
    /// A small picture to choose by.
    pub const TILE: Pixels = px(10.);
    /// The chat and the panel where they meet the window's edge.
    pub const PANE: Pixels = px(12.);
    /// A card, code, a message of mine; the window itself where the app draws it.
    pub const CARD: Pixels = px(14.);
    /// A menu, a popover, a sheet.
    pub const POPOVER: Pixels = px(16.);
    /// The box a message is written in.
    pub const INPUT: Pixels = px(22.);
}

pub mod text {
    use gpui_kit::Pixels;

    use super::{grown, halved};

    pub fn title() -> Pixels {
        grown(20.)
    }

    /// A name over a page's part, a question, a chat.
    pub fn body() -> Pixels {
        grown(14.)
    }

    /// Ordinary words: rows, buttons, fields.
    pub fn small() -> Pixels {
        grown(13.)
    }

    /// Small words: times, counts, names of groups.
    pub fn tiny() -> Pixels {
        grown(12.)
    }

    /// Code to read or edit, a command, a diff.
    pub fn code() -> Pixels {
        halved(12.5)
    }

    /// How many lines were added and removed.
    pub fn count() -> Pixels {
        halved(11.5)
    }

    /// Two letters inside a workspace badge.
    pub fn badge() -> Pixels {
        halved(10.)
    }
}

/// Text that is read: an answer, a file.
pub mod prose {
    use gpui_kit::{Pixels, px};

    use super::grown;

    pub const LEADING: f32 = 23. / 14.;
    /// The mark beside a quotation.
    pub const QUOTE: Pixels = px(3.);

    pub fn body() -> Pixels {
        grown(14.)
    }

    /// The column of a whole file.
    pub fn width() -> Pixels {
        grown(820.)
    }

    pub fn h1() -> Pixels {
        grown(24.)
    }

    pub fn h2() -> Pixels {
        grown(19.)
    }

    /// The headings of an answer.
    pub fn h3() -> Pixels {
        grown(16.)
    }
}

pub mod height {
    use gpui_kit::Pixels;

    use super::grown;

    /// A line of ordinary words.
    pub fn words() -> Pixels {
        grown(20.)
    }

    /// A line of a chat.
    pub fn prose() -> Pixels {
        grown(23.)
    }

    /// A line of code.
    pub fn line() -> Pixels {
        grown(21.)
    }

    /// A key, the cross of a tab.
    pub fn letter() -> Pixels {
        grown(18.)
    }

    /// A square workspace badge.
    pub fn badge() -> Pixels {
        grown(20.)
    }

    pub fn tag() -> Pixels {
        grown(22.)
    }

    /// A button, a field, a select, a tab: they stand side by side.
    pub fn control() -> Pixels {
        grown(28.)
    }

    pub fn send() -> Pixels {
        grown(32.)
    }

    /// A line of the message box, with room for a tag in it.
    pub fn message() -> Pixels {
        grown(24.)
    }

    /// A file, a check, a process.
    pub fn row() -> Pixels {
        grown(28.)
    }

    /// A row of the menu on the left, of a popover, of the palette.
    pub fn menu_row() -> Pixels {
        grown(26.)
    }

    /// Over a block of code.
    pub fn code_head() -> Pixels {
        grown(36.)
    }

    /// The top of a sheet, a setting.
    pub fn bar() -> Pixels {
        grown(44.)
    }

    /// The line over the window, the strip of the panel.
    pub fn head() -> Pixels {
        grown(48.)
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
        grown(180.)
    }

    pub fn menu_most() -> Pixels {
        grown(420.)
    }

    /// The text of a chat.
    pub fn chat() -> Pixels {
        grown(664.)
    }

    /// The box a message is written in.
    pub fn input() -> Pixels {
        grown(688.)
    }

    /// The most a message of mine takes.
    pub fn bubble() -> Pixels {
        grown(470.)
    }

    /// A page's text is not read wider.
    pub fn page() -> Pixels {
        grown(740.)
    }

    /// The most a page of rows with columns takes.
    pub fn table() -> Pixels {
        grown(1080.)
    }

    /// The bar that finds words in code.
    pub fn find() -> Pixels {
        grown(400.)
    }

    /// A card that tells what happened.
    pub fn notice() -> Pixels {
        grown(340.)
    }

    pub fn meter() -> Pixels {
        grown(120.)
    }

    /// The lines removed, so that a column of them is even.
    pub fn count() -> Pixels {
        grown(34.)
    }

    /// Room for `n` letters or digits of a table.
    pub fn letters(n: usize) -> Pixels {
        grown(8. * n as f32)
    }
}

pub const ICON: Pixels = px(15.);
/// An icon in a button, and in what is as small.
pub const ICON_SMALL: Pixels = px(14.);
pub const ICON_SEND: Pixels = px(17.);
pub const CHEVRON: Pixels = px(12.);
pub const SPINNER: Pixels = px(10.);
/// The mark of a mission.
pub const MARK: Pixels = px(16.);
/// A signal, an unsaved file.
pub const DOT: Pixels = px(7.);
/// A check box and the mark in it.
pub const BOX: Pixels = px(15.);
pub const CHECK: Pixels = px(10.);
/// The track of a switch and the knob in it.
pub const SWITCH: (Pixels, Pixels) = (px(32.), px(19.));
pub const KNOB: Pixels = px(15.);
/// A menu's edge around its rows.
pub const MENU: Pixels = px(6.);
/// How thick a meter is.
pub const METER: Pixels = px(3.);
/// How wide a caret is.
pub const CARET: Pixels = px(2.);
/// The ring around what has the keyboard, and how far away it is.
pub const RING: Pixels = px(2.);
/// A line of a drawn graph.
pub const LINE: Pixels = px(1.5);
/// An edge or a separator.
pub const HAIR: Pixels = px(1.);

pub mod window {
    use gpui_kit::Pixels;

    use super::grown;

    /// The menu on the left.
    pub fn rail() -> Pixels {
        grown(250.)
    }

    /// The panel on the right, at first.
    pub fn panel() -> Pixels {
        grown(420.)
    }

    /// Under these, until one drags the line between them, the chat or the panel has the page.
    pub fn chat_first() -> Pixels {
        grown(420.)
    }

    pub fn panel_first() -> Pixels {
        grown(400.)
    }

    /// The button in the middle of the line over the window that opens the search.
    pub fn search(all: Pixels) -> Pixels {
        (all * 0.25).clamp(grown(220.), grown(340.))
    }

    /// Under this the line over the window has no middle.
    pub fn no_middle() -> Pixels {
        grown(1200.)
    }

    /// What the system's buttons take of the line on macOS.
    pub const LIGHTS: Pixels = gpui_kit::px(76.);
    /// Distance from AppKit's `traffic_light_position.y` to the lights' center line.
    pub const LIGHTS_CENTER: Pixels = gpui_kit::px(13.);

    /// Under this the menu goes over the page.
    pub fn narrow() -> Pixels {
        grown(900.)
    }

    /// The room around it for its shadow, where the app draws it.
    pub const SHADOW: Pixels = gpui_kit::px(20.);
    /// How far from its line, to either side, it is resized.
    pub const REACH: Pixels = gpui_kit::px(4.);
}

/// The parts of a page with a line between them that one drags.
pub mod part {
    use gpui_kit::{Pixels, px};

    use super::grown;

    /// The least of any part, what the buttons of the message box need; one dragged to half of it
    /// folds away.
    pub fn least() -> Pixels {
        grown(156.)
    }

    /// The same for its height.
    pub const LOW: Pixels = px(80.);
}

/// The tree of files beside an open one.
pub mod files {
    use gpui_kit::Pixels;

    use super::grown;

    /// The tree, until one drags its edge.
    pub fn tree() -> Pixels {
        grown(240.)
    }

    /// With less room for the code, it or the tree is in sight.
    pub fn code_least() -> Pixels {
        grown(320.)
    }

    /// With less room a form has nothing at its side until it is asked for.
    pub fn form_beside() -> Pixels {
        grown(1000.)
    }

    /// From this width of its own a diff has two sides.
    pub fn diff_split() -> Pixels {
        grown(800.)
    }
}

/// A chart of bars: its height and how narrow a bar gets.
pub mod bars {
    use gpui_kit::{Pixels, px};

    pub const HIGH: Pixels = px(112.);
    pub const LEAST: Pixels = px(4.);
}

/// A theme as a small picture.
pub mod theme_tile {
    use gpui_kit::{Pixels, px};

    pub const HIGH: Pixels = px(72.);
    pub const MENU: Pixels = px(40.);
}

pub mod sheet {
    use gpui_kit::{Pixels, Size, px, size};

    /// A compact chooser, such as workspaces.
    pub const NARROW: Pixels = px(440.);
    pub const USUAL: Pixels = px(480.);
    /// The palette.
    pub const FIND: Pixels = px(640.);
    pub const WIDE: Pixels = px(760.);
    /// A file or a commit over the page.
    pub const WHOLE: Pixels = px(1080.);

    pub const OVER_MIN_W: Pixels = px(720.);
    pub const OVER_MIN_H: Pixels = px(480.);
    /// A page over the window with little in it.
    pub const OVER_LEAST: Pixels = px(320.);
    pub const OVER_MAX_W: Pixels = px(1240.);
    pub const OVER_MAX_H: Pixels = px(900.);

    /// Bounds of a page floating over the window, and whether it takes the whole window.
    pub fn over(viewport: Size<Pixels>) -> (Size<Pixels>, bool) {
        if viewport.width < OVER_MIN_W || viewport.height < OVER_MIN_H {
            return (viewport, true);
        }
        let w = (viewport.width * 0.78).clamp(OVER_MIN_W, OVER_MAX_W);
        let h = (viewport.height * 0.82).clamp(OVER_MIN_H, OVER_MAX_H);
        (size(w, h), false)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{px, size};

    use super::sheet;

    #[test]
    fn over_size_scales_clamps_and_fills_small_windows() {
        let (mid, full) = sheet::over(size(px(1400.), px(900.)));
        assert!(!full);
        assert_eq!(mid, size(px(1092.), px(738.)));

        let (big, full) = sheet::over(size(px(2000.), px(1400.)));
        assert!(!full);
        assert_eq!(big, size(px(1240.), px(900.)));

        let (tight, full) = sheet::over(size(px(800.), px(500.)));
        assert!(!full);
        assert_eq!(tight, size(px(720.), px(480.)));

        let (small_w, full) = sheet::over(size(px(700.), px(600.)));
        assert!(full);
        assert_eq!(small_w, size(px(700.), px(600.)));

        let (small_h, full) = sheet::over(size(px(900.), px(420.)));
        assert!(full);
        assert_eq!(small_h, size(px(900.), px(420.)));
    }
}

/// The terminal strip under the chat.
pub mod terminal {
    use gpui_kit::Pixels;

    use super::grown;

    pub fn split() -> Pixels {
        grown(360.)
    }
}

/// A terminal that stands on a page for one command.
pub const CONSOLE: Pixels = px(220.);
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
