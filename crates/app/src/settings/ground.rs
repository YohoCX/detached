//! Choosing what stands behind the window, over the choice the kernel keeps.

use std::sync::Arc;

use gpui_kit::{App, PathPromptOptions};
use kernel::ground::{Choice, Kind, ground, set_ground};
use kit::basis::Ground;
use kit::patterns::{Background, GroundTiles, ground_tiles};

pub(crate) fn background(cx: &App) -> Background {
    let choice = ground(cx);
    let picture = choice.picture.map(Arc::from);
    let ground = match choice.kind {
        Kind::None => Ground::None,
        Kind::Depth => Ground::Depth,
        Kind::Aurora => Ground::Aurora,
        Kind::Sunset => Ground::Sunset,
        Kind::Snow => Ground::Snow,
        Kind::Picture => picture.clone().map_or(Ground::None, Ground::Picture),
    };
    Background {
        ground,
        picture,
        motion: choice.motion,
        behind_chat: choice.behind_chat,
    }
}

pub(crate) fn set_background(to: Background, cx: &mut App) {
    let kind = match to.ground {
        Ground::None => Kind::None,
        Ground::Depth => Kind::Depth,
        Ground::Aurora => Kind::Aurora,
        Ground::Sunset => Kind::Sunset,
        Ground::Snow => Kind::Snow,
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
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    kernel::spawn(cx, async move |cx| {
        let Ok(Ok(Some(paths))) = picked.await else {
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
