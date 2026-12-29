//! Choosing what stands behind the window, over the choice the kernel keeps.

use std::sync::Arc;

use gpui_kit::{AnyElement, App, Corners, Empty, IntoElement, PathPromptOptions, px};
use kernel::ground::{Choice, Kind, ground, set_ground};
use kit::basis::{Ground, retry_picture};
use kit::frame::{Frame, Over, mist};
use kit::patterns::{Background, GroundTiles, ground_tiles};
use kit::theme::within;
use kit::tokens::radius;

pub(crate) fn background(cx: &App) -> Background {
    let choice = ground(cx);
    let picture = choice.picture.map(Arc::from);
    let ground = match choice.kind {
        Kind::None => Ground::None,
        Kind::Depth => Ground::Depth,
        Kind::Aurora => Ground::Aurora,
        Kind::Sunset => Ground::Sunset,
        Kind::Snow => Ground::Snow,
        Kind::Night => Ground::Night,
        Kind::Picture => picture.clone().map_or(Ground::None, Ground::Picture),
    };
    Background {
        ground,
        picture,
        motion: choice.motion,
        behind_chat: choice.behind_chat,
    }
}

/// `frame` on the ground the window draws under it: the page and the panel are a mist, or solid.
/// `over` is what the page shows.
pub(crate) fn on_ground(frame: Frame, over: Over, panel: bool, cx: &App) -> AnyElement {
    let (now, plain) = (background(cx), kit::theme(cx).colors);
    let on = now.ground != Ground::None;
    let framed = if on && now.behind_chat {
        let (none, corner) = (px(0.), radius::PANE);
        let end = if panel { none } else { corner };
        let left = Corners {
            top_left: corner,
            bottom_left: corner,
            top_right: end,
            bottom_right: end,
        };
        let right = Corners {
            top_left: none,
            bottom_left: none,
            top_right: corner,
            bottom_right: corner,
        };
        frame.ground(Empty, mist(over, left), mist(Over::Panel, right))
    } else {
        frame.ground_beside(Empty, plain)
    };
    let colors = match on && !plain.grounded {
        true => plain.over_ground(),
        false => plain,
    };
    within(colors, framed).into_any_element()
}

pub(crate) fn set_background(to: Background, cx: &mut App) {
    let kind = match to.ground {
        Ground::None => Kind::None,
        Ground::Depth => Kind::Depth,
        Ground::Aurora => Kind::Aurora,
        Ground::Sunset => Kind::Sunset,
        Ground::Snow => Kind::Snow,
        Ground::Night => Kind::Night,
        Ground::Picture(_) => Kind::Picture,
    };
    let choice = Choice {
        kind,
        picture: to.picture.map(|p| p.to_path_buf()),
        motion: to.motion,
        behind_chat: to.behind_chat,
    };
    set_ground(choice, cx);
}

fn choose_picture(cx: &mut App) {
    let options = PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Choose".into()),
    };
    kernel::spawn(cx, async move |cx| {
        let Some(paths) = crate::util::ask_paths(options, cx).await else {
            return;
        };
        if let Some(path) = paths.into_iter().next() {
            let picture: Arc<std::path::Path> = path.into();
            cx.update(|cx| {
                let to = Background {
                    ground: Ground::Picture(picture.clone()),
                    picture: Some(picture),
                    ..background(cx)
                };
                set_background(to, cx);
                retry_picture(cx);
            });
        }
    })
    .detach();
}

/// The grounds side by side, each picked with a click.
pub(crate) fn tiles(cx: &App) -> GroundTiles {
    ground_tiles(
        background(cx),
        |to, _, cx| set_background(to, cx),
        |_, cx| choose_picture(cx),
    )
}
