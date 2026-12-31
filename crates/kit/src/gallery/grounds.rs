use gpui_kit::{AnyElement, App, Corners, IntoElement, ParentElement, Pixels, Styled, div, px};

use super::{Cell, Section};
use crate::frame::{Ground, Over, Zones, ground, mist};
use crate::patterns::{Background, ground_picker, ground_tiles};
use crate::theme::colors;
use crate::tokens::{radius, sheet, space, window as frame};

/// The menu, the chat and the panel over a ground, without what is in them.
fn small(kind: Ground, cx: &App) -> AnyElement {
    let c = colors(cx);
    let menu = frame::rail() / 3.;
    let zones = Zones {
        menu,
        text: menu * 2.5,
        panel: menu * 1.4,
    };
    let place =
        |over, corners: Corners<Pixels>| div().relative().my(space::SM).child(mist(over, corners));
    let left = Corners {
        top_left: radius::PANE,
        bottom_left: radius::PANE,
        ..Corners::default()
    };
    let right = Corners {
        top_right: radius::PANE,
        bottom_right: radius::PANE,
        ..Corners::default()
    };
    let panel = place(Over::Panel, right).flex_none();
    div()
        .relative()
        .flex()
        .w(sheet::USUAL)
        .h(sheet::USUAL / 1.6)
        .child(ground(kind, c.dark(), true, zones))
        .child(div().flex_none().w(menu))
        .child(place(Over::Chat, left).flex_1())
        .child(panel.ml(px(1.)).mr(space::SM).w(zones.panel - space::SM))
        .into_any_element()
}

fn picker(now: Background) -> AnyElement {
    let tiles = ground_tiles(now, |_, _, _| {}, |_, _| {});
    ground_picker(tiles).into_any_element()
}

pub const SECTIONS: &[Section] = &[
    Section {
        name: "Grounds",
        cells: &[
            Cell {
                state: "Depth",
                draw: |_, cx| small(Ground::Depth, cx),
            },
            Cell {
                state: "Aurora",
                draw: |_, cx| small(Ground::Aurora, cx),
            },
            Cell {
                state: "Sunset",
                draw: |_, cx| small(Ground::Sunset, cx),
            },
            Cell {
                state: "Snow",
                draw: |_, cx| small(Ground::Snow, cx),
            },
            Cell {
                state: "Night snow",
                draw: |_, cx| small(Ground::Night, cx),
            },
        ],
    },
    Section {
        name: "Choosing a ground",
        cells: &[
            Cell {
                state: "It moves",
                draw: |_, _| {
                    let ground = Ground::Snow;
                    picker(Background {
                        ground,
                        ..Default::default()
                    })
                },
            },
            Cell {
                state: "It is still",
                draw: |_, _| picker(Background::default()),
            },
            Cell {
                state: "With the Snow offer",
                draw: |_, _| {
                    let tiles = ground_tiles(Background::default(), |_, _, _| {}, |_, _| {});
                    ground_picker(tiles)
                        .offer(|_, _| {}, |_, _| {})
                        .into_any_element()
                },
            },
        ],
    },
];
