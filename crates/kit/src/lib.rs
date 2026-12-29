//! What every screen of Detached is built from. Each layer knows only those before it: tokens and
//! theme, basis, controls, patterns, big views, frame.

pub mod basis;
pub mod caret;
pub mod code;
pub mod controls;
pub mod diff;
pub mod find;
pub mod fmt;
pub mod frame;
pub mod fuzzy;
pub mod gallery;
pub mod highlight;
pub mod markdown;
pub mod patterns;
#[cfg(test)]
mod stage;
pub mod theme;
pub mod tokens;

/// The state of a field and the actions of its keys.
pub use gpui_kit::base::input;
pub use gpui_kit::base::{ElementExt, TestSupportExt, TestTextExt};
pub use theme::{Theme, Tone, colors, theme};

/// Binds the kit's keys and gives it a theme until the app's own comes. Call it once, after
/// `gpui_kit::init`.
pub fn init(cx: &mut gpui_kit::App) {
    if !cx.has_global::<Theme>() {
        Theme::default().install(cx);
    }
    basis::init(cx);
    highlight::init(cx);
    find::init(cx);
    code::init(cx);
    diff::init(cx);
    patterns::init(cx);
    frame::init(cx);
}
