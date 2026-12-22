//! What is behind the window.

use gpui_kit::{App, IntoElement, Pixels, px};
use kit::frame::{Zones, ground};
use kit::patterns::{GroundPicker, ground_picker};
use kit::theme::Colors;
use kit::tokens::{width, window as size};

use crate::settings::ground::{background, tiles};

/// The ground under everything; `panel` is how wide the panel is.
pub(super) fn behind(menu: bool, panel: Pixels, c: Colors, cx: &App) -> impl IntoElement + use<> {
    let now = background(cx);
    let zones = Zones {
        menu: if menu { size::rail() } else { px(0.) },
        text: width::chat(),
        panel,
    };
    ground(now.ground, c.dark(), now.motion, zones).on_fault(|path, fault, _, cx| {
        let name = path.file_name().unwrap_or(path.as_os_str());
        let text = format!("Could not show {}: {fault}", name.to_string_lossy());
        kernel::activity::say(text, true, cx);
    })
}

pub(super) fn picker(cx: &App) -> GroundPicker {
    ground_picker(tiles(cx))
}
