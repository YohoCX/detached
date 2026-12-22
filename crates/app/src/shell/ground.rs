//! What is behind the window.

use gpui_kit::{App, Corners, Empty, IntoElement, Pixels, px};
use kit::frame::{Frame, Ground, Over, Zones, ground, mist};
use kit::patterns::{GroundPicker, ground_picker};
use kit::theme::Colors;
use kit::tokens::{radius, width, window as size};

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

/// Lets the ground through the page and the panel, or leaves them solid.
pub(super) fn dim(frame: Frame, panel: bool, plain: Colors, cx: &App) -> Frame {
    let now = background(cx);
    if now.ground == Ground::None || !now.behind_chat {
        return frame.ground_beside(Empty, plain);
    }
    let (none, corner) = (px(0.), radius::PANE);
    let left = Corners {
        top_left: corner,
        bottom_left: corner,
        top_right: if panel { none } else { corner },
        bottom_right: if panel { none } else { corner },
    };
    let right = Corners {
        top_left: none,
        bottom_left: none,
        top_right: corner,
        bottom_right: corner,
    };
    frame.ground(Empty, mist(Over::Chat, left), mist(Over::Panel, right))
}

pub(super) fn grounded(cx: &App) -> bool {
    background(cx).ground != Ground::None
}

pub(super) fn picker(cx: &App) -> GroundPicker {
    ground_picker(tiles(cx))
}
