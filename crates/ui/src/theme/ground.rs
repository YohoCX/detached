//! A theme's tokens for screens that stand on the ground behind the window: greys see through,
//! what opens above them stays solid.

use gpui_kit::{Hsla, rgb, rgba};

use super::Theme;

impl Theme {
    /// `fill` as a panel shows it, opaque: for what must cover the text under it.
    pub fn on_panel(&self, fill: Hsla) -> Hsla {
        self.window_bg.blend(self.panel_bg).blend(fill)
    }

    pub(super) fn over_ground(mut self, dark: bool) -> Self {
        let opaque = |n: u32| Hsla::from(rgb(n));
        let clear = |n: u32| Hsla::from(rgba(n));
        [self.fg, self.muted, self.faint] = if dark {
            [0xf2f3f5, 0xc2c6ce, 0xa3a8b3].map(opaque)
        } else {
            [0x17171a, 0x474a52, 0x565a64].map(opaque)
        };
        [
            self.line,
            self.ring,
            self.lift,
            self.lift_hover,
            self.hover,
            self.selected,
            self.selected_inactive,
            self.tag,
            self.bubble,
            self.code,
        ] = if dark {
            [
                0xffffff14, 0xffffff1c, 0xffffff14, 0xffffff21, 0xffffff0f, 0xffffff1c, 0xffffff14,
                0xffffff1f, 0xffffff17, 0x0b0c0fb8,
            ]
            .map(clear)
        } else {
            [
                0x0b1b2b14, 0x0b1b2b1f, 0xffffffd9, 0xffffffff, 0x0b1b2b0d, 0x0b1b2b12, 0x0b1b2b0d,
                0x0000000d, 0x0b1b2b0f, 0xffffffa6,
            ]
            .map(clear)
        };
        self.window_bg = opaque(if dark { 0x121419 } else { 0xf7f9fb });
        self.popover_bg = opaque(if dark { 0x1d2025 } else { 0xffffff });
        self.panel_bg = self.panel_bg.opacity(0.);
        (self.input, self.card_inset) = (self.lift, self.lift);
        (self.card, self.header_bg) = (self.hover, self.hover);
        (self.card_hover, self.panel_line) = (self.selected, self.line);
        self.fills()
    }
}
