//! What is behind the window, kept in `ui.json` under `ground.`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{App, Corners, Empty, IntoElement, PathPromptOptions, Pixels, Window, px};
use kernel::ui_state;
use kit::frame::{Frame, Ground, Over, Zones, ground, mist};
use kit::patterns::{Background, GroundPicker, ground_picker, ground_tiles};
use kit::theme::Colors;
use kit::tokens::{radius, width, window as size};

pub(super) fn chosen(cx: &App) -> Background {
    let picture: Option<PathBuf> = ui_state::get("ground.picture", cx);
    let picture: Option<Arc<Path>> = picture.map(|p| p.as_path().into());
    let kind: Option<String> = ui_state::get("ground.kind", cx);
    let ground = match (kind.as_deref(), &picture) {
        (Some("none"), _) => Ground::None,
        (Some("aurora"), _) => Ground::Aurora,
        (Some("sunset"), _) => Ground::Sunset,
        (Some("snow"), _) => Ground::Snow,
        (Some("picture"), Some(picture)) => Ground::Picture(picture.clone()),
        _ => Ground::Depth,
    };
    Background {
        ground,
        picture,
        motion: ui_state::get("ground.motion", cx).unwrap_or(true),
        behind_chat: ui_state::get("ground.behind_chat", cx).unwrap_or(true),
    }
}

fn choose(to: Background, cx: &mut App) {
    let kind = match to.ground {
        Ground::None => "none",
        Ground::Depth => "depth",
        Ground::Aurora => "aurora",
        Ground::Sunset => "sunset",
        Ground::Snow => "snow",
        Ground::Picture(_) => "picture",
    };
    ui_state::set("ground.kind", kind, cx);
    ui_state::set("ground.picture", to.picture.as_deref(), cx);
    ui_state::set("ground.motion", to.motion, cx);
    ui_state::set("ground.behind_chat", to.behind_chat, cx);
    cx.refresh_windows();
}

/// The ground under everything; `panel` is how wide the panel is.
pub(super) fn behind(menu: bool, panel: Pixels, c: Colors, cx: &App) -> impl IntoElement + use<> {
    let now = chosen(cx);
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
    let now = chosen(cx);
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
    chosen(cx).ground != Ground::None
}

pub(super) fn picker(cx: &App) -> GroundPicker {
    let change = |to, _: &mut Window, cx: &mut App| choose(to, cx);
    ground_picker(ground_tiles(chosen(cx), change, ask))
}

/// Asks for a picture of one's own.
fn ask(window: &mut Window, cx: &mut App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Choose a picture".into()),
    });
    crate::spawn_window(window, cx, async move |cx| {
        let Ok(Ok(Some(paths))) = paths.await else {
            return;
        };
        let Some(path) = paths.first() else {
            return;
        };
        let picture: Arc<Path> = path.as_path().into();
        _ = cx.update(|_, cx| {
            let to = Background {
                ground: Ground::Picture(picture.clone()),
                picture: Some(picture),
                ..chosen(cx)
            };
            choose(to, cx);
        });
    })
    .detach();
}
