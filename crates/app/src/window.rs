//! Main-window overlay helpers shared by frame and feature modules.

use gpui_kit::{App, Window};

/// Opens `layer`, replacing any active overlay in place instead of pushing to Back history.
pub(crate) fn show_overlay(layer: ui::Layer, window: &mut Window, cx: &mut App) {
    if let Some(overlay) = ui::overlay::of(window, cx) {
        overlay.update(cx, |o, cx| {
            if o.active().is_some() {
                o.replace(layer, window, cx);
            } else {
                o.open(layer, window, cx);
            }
        });
    }
}
