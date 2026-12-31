//! What stands behind the window's content, kept in `ui.json` under `ground.`.

use std::path::PathBuf;

use gpui::App;
use serde::{Deserialize, Serialize};

use crate::ui_state::{get, set};

const SNOW_OFFER: &str = "ground.snow_offer";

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

fn snow_season(ms: u64) -> bool {
    let tm = detached_core::os::local((ms / 1000) as i64);
    (tm.tm_mon == 11 && tm.tm_mday >= 25) || (tm.tm_mon == 0 && (1..=7).contains(&tm.tm_mday))
}

/// Whether the Background popover should offer Snow now: 25 Dec to 7 Jan, once until answered
/// or another ground is picked.
pub fn offers_snow(cx: &App) -> bool {
    snow_season(crate::clock::now(cx))
        && !get::<bool>(SNOW_OFFER, cx).unwrap_or(false)
        && !matches!(ground(cx).kind, Kind::Snow | Kind::Night)
}

/// Records the answer to the Snow offer, turning Snow on only when accepted.
pub fn answer_snow_offer(accept: bool, cx: &mut App) {
    set(SNOW_OFFER, true, cx);
    if accept {
        let now = ground(cx);
        set_ground(
            Choice {
                kind: Kind::Snow,
                ..now
            },
            cx,
        );
    } else {
        cx.refresh_windows();
    }
}

pub fn set_ground(choice: Choice, cx: &mut App) {
    let was = ground(cx);
    if (choice.kind, &choice.picture) != (was.kind, &was.picture)
        && snow_season(crate::clock::now(cx))
    {
        set(SNOW_OFFER, true, cx);
    }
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

    #[gpui::test]
    fn snow_is_offered_from_25_december_to_7_january_until_answered_or_changed(
        cx: &mut TestAppContext,
    ) {
        // 2026-12-25T12:00:00Z, adjusted to local noon so boundaries match in any time zone.
        let dec_25 = (-15..=15)
            .map(|h| 1_798_200_000 + h * 3600)
            .find(|&t| {
                let tm = detached_core::os::local(t);
                tm.tm_mon == 11 && tm.tm_mday == 25 && tm.tm_hour == 12
            })
            .unwrap();
        let day = |offset: i64| (dec_25 + offset * 86_400) as u64 * 1000;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            init(dir.path(), cx);
            for (offset, want) in [
                (-1, false),
                (0, true),
                (6, true),
                (7, true),
                (13, true),
                (14, false),
            ] {
                crate::clock::set(cx, day(offset));
                assert_eq!(offers_snow(cx), want, "offset {offset}");
            }
            assert_eq!(ground(cx).kind, Kind::Depth);

            // Toggling motion or behind_chat keeps the offer open.
            crate::clock::set(cx, day(0));
            set_ground(
                Choice {
                    motion: false,
                    ..ground(cx)
                },
                cx,
            );
            assert!(offers_snow(cx));

            // Picking another ground ends the offer and persists across launches.
            set_ground(
                Choice {
                    kind: Kind::Aurora,
                    ..ground(cx)
                },
                cx,
            );
            assert!(!offers_snow(cx));
            flush(cx);
            init(dir.path(), cx);
            assert!(!offers_snow(cx));
        });

        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            init(dir.path(), cx);
            crate::clock::set(cx, day(7));
            assert!(offers_snow(cx));
            answer_snow_offer(false, cx);
            assert_eq!(ground(cx).kind, Kind::Depth);
            assert!(!offers_snow(cx));
            flush(cx);
            init(dir.path(), cx);
            assert!(!offers_snow(cx));
        });

        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            init(dir.path(), cx);
            crate::clock::set(cx, day(13));
            assert!(offers_snow(cx));
            answer_snow_offer(true, cx);
            assert_eq!(ground(cx).kind, Kind::Snow);
            assert!(!offers_snow(cx));
        });
    }
}
