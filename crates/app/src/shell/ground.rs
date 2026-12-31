//! What is behind the window.

use gpui_kit::{App, IntoElement, Pixels};
use kit::frame::{Zones, ground};
use kit::patterns::{GroundPicker, ground_picker};
use kit::theme::Colors;
use kit::tokens::width;

use crate::settings::{background, tiles};

/// The ground under everything; `menu` and `panel` are how wide those are.
pub(super) fn behind(menu: Pixels, panel: Pixels, c: Colors, cx: &App) -> impl IntoElement + use<> {
    let now = background(cx);
    let zones = Zones {
        menu,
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
    let picker = ground_picker(tiles(cx));
    if kernel::ground::offers_snow(cx) {
        picker.offer(
            |_, cx| kernel::ground::answer_snow_offer(true, cx),
            |_, cx| kernel::ground::answer_snow_offer(false, cx),
        )
    } else {
        picker
    }
}
