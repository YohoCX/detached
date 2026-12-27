//! What stands behind the window's content, kept in `ui.json` under `ground.`.

use std::path::PathBuf;

use gpui::App;
use serde::{Deserialize, Serialize};

use crate::ui_state::{get, set};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    None,
    #[default]
    Depth,
    Aurora,
    Sunset,
    Snow,
    Night,
    Picture,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub kind: Kind,
    /// The owner's file, kept while another kind is chosen.
    pub picture: Option<PathBuf>,
    pub motion: bool,
    pub behind_chat: bool,
}

impl Choice {
    /// Whether the chat and the panel stand on the ground and not on a solid sheet.
    pub fn shows_through(&self) -> bool {
        self.kind != Kind::None && self.behind_chat
    }
}

pub fn ground(cx: &App) -> Choice {
    Choice {
        kind: get("ground.kind", cx).unwrap_or_default(),
        picture: get("ground.picture", cx).unwrap_or_default(),
        motion: get("ground.motion", cx).unwrap_or(true),
        behind_chat: get("ground.behind_chat", cx).unwrap_or(true),
    }
}

pub fn set_ground(choice: Choice, cx: &mut App) {
    set("ground.kind", choice.kind, cx);
    set("ground.picture", choice.picture, cx);
    set("ground.motion", choice.motion, cx);
    set("ground.behind_chat", choice.behind_chat, cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::ui_state::{flush, init};

    #[gpui::test]
    fn a_ground_is_depth_until_chosen_and_kept_across_launches(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            init(dir.path(), cx);
            let first = ground(cx);
            assert_eq!((first.kind, &first.picture), (Kind::Depth, &None));
            assert!(first.motion && first.shows_through());
            let own = Choice {
                kind: Kind::Picture,
                picture: Some("/pictures/lake.jpg".into()),
                motion: false,
                behind_chat: false,
            };
            set_ground(own.clone(), cx);
            flush(cx);
            init(dir.path(), cx);
            assert_eq!(ground(cx), own);
            assert!(!own.shows_through());
            let none = Choice {
                kind: Kind::None,
                ..first
            };
            assert!(!none.shows_through());
        });
    }

    #[gpui::test]
    fn an_unknown_ground_reads_as_the_default(cx: &mut TestAppContext) {
        cx.update(|cx| {
            set("ground.kind", "lava", cx);
            assert_eq!(ground(cx).kind, Kind::Depth);
        });
    }
}
