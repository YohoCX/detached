//! Every component in every state, for the owner's eye and for the layout test.

mod basis;
mod choices;
mod composer;
mod controls;
mod frame;
mod grounds;
mod markdown;
mod overlays;
mod patterns;
mod screen;
mod views;

use std::borrow::Cow;
use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Context, ElementId, Entity,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, Result, Size, Styled, Window,
    WindowAppearance, WindowBounds, WindowOptions, div, point, px,
};

use crate::basis::{column, divider, heading, row, scroll, small, surface, title};
use crate::controls::button;
use crate::frame::Ground;
use crate::patterns::Background;
use crate::theme::{Theme, colors, colors_of, names};
use crate::tokens::space;

const FONTS: [&[u8]; 6] = [
    include_bytes!("../../app/fonts/Inter-Regular.ttf"),
    include_bytes!("../../app/fonts/Inter-Medium.ttf"),
    include_bytes!("../../app/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../../app/fonts/Inter-Bold.ttf"),
    include_bytes!("../../app/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../../app/fonts/JetBrainsMono-Bold.ttf"),
];

/// Text sizes a person can pick, the usual one in the middle.
pub const TEXTS: [f32; 3] = [11., 13., 17.];

/// A component in one of its states.
pub struct Cell {
    pub state: &'static str,
    pub draw: fn(&mut Window, &mut App) -> AnyElement,
}

pub struct Section {
    pub name: &'static str,
    pub cells: &'static [Cell],
}

pub fn sections() -> impl Iterator<Item = &'static Section> {
    [
        composer::SECTIONS,
        basis::SECTIONS,
        controls::SECTIONS,
        choices::SECTIONS,
        patterns::SECTIONS,
        overlays::SECTIONS,
        markdown::SECTIONS,
        views::SECTIONS,
        frame::SECTIONS,
        grounds::SECTIONS,
    ]
    .into_iter()
    .flatten()
}

#[derive(Clone)]
pub struct Gallery {
    pub theme: &'static str,
    pub dark: bool,
    pub text: f32,
    /// A whole screen rather than the components.
    pub screen: bool,
    /// The sections before this one are left out.
    pub first: usize,
    /// The buttons over the screen that change its look.
    pub bar: bool,
    pub ground: Background,
}

pub fn open(size: Size<Pixels>, cx: &mut App) -> Result<(AnyWindowHandle, Entity<Gallery>)> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size,
        ))),
        ..WindowOptions::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        let gallery = Gallery::new(window, cx);
        cx.new(|_| gallery)
    })
}

impl Gallery {
    fn new(window: &Window, cx: &mut App) -> Self {
        if let Err(e) = cx
            .text_system()
            .add_fonts(FONTS.map(Cow::Borrowed).to_vec())
        {
            eprintln!("the gallery's fonts did not load: {e}");
        }
        let gallery = Self {
            theme: "Graphite",
            dark: matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
            text: TEXTS[1],
            screen: true,
            first: 0,
            bar: true,
            ground: Background::default(),
        };
        gallery.install(cx);
        gallery
    }

    pub fn install(&self, cx: &mut App) {
        let Some(colors) = colors_of(self.theme, self.dark) else {
            return;
        };
        Theme {
            colors: match self.ground.ground {
                Ground::None => colors,
                _ => colors.over_ground(),
            },
            ansi: colors.ansi(),
            lanes: colors.lanes(),
            font: "Inter".into(),
            mono: "JetBrains Mono".into(),
            text: self.text,
        }
        .install(cx);
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let set = |change: fn(&mut Self, usize), n| {
            cx.listener(move |s, _, _, cx| {
                change(s, n);
                s.install(cx);
            })
        };
        let themes = names().enumerate().map(|(n, name)| {
            button(("theme", n), name)
                .quiet()
                .picked(self.theme == name)
                .on_click(set(|s, n| s.theme = names().nth(n).unwrap_or(s.theme), n))
        });
        let modes = ["Dark", "Light"].into_iter().enumerate().map(|(n, mode)| {
            button(("mode", n), mode)
                .quiet()
                .picked(self.dark == (n == 0))
                .on_click(set(|s, n| s.dark = n == 0, n))
        });
        let texts = TEXTS.into_iter().enumerate().map(|(n, text)| {
            button(("text", n), format!("{text}"))
                .quiet()
                .picked(self.text == text)
                .on_click(set(|s, n| s.text = TEXTS[n], n))
        });
        let views = ["Mission", "Components"]
            .into_iter()
            .enumerate()
            .map(|(n, view)| {
                button(("view", n), view)
                    .quiet()
                    .picked(self.screen == (n == 0))
                    .on_click(set(|s, n| s.screen = n == 0, n))
            });
        row()
            .flex_wrap()
            .p(space::MD)
            .gap(space::XL)
            .child(row().gap(space::XS).children(views))
            .child(row().gap(space::XS).children(themes))
            .child(row().gap(space::XS).children(modes))
            .child(row().gap(space::XS).children(texts))
    }
}

pub fn cell_id(section: &Section, cell: &Cell) -> ElementId {
    format!("{}, {}", section.name, cell.state).into()
}

fn section(section: &'static Section, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let cells: Vec<_> = (section.cells.iter())
        .map(|cell| {
            let drawn = (cell.draw)(window, cx);
            column()
                .gap(space::XS)
                .max_w_full()
                .child(small(cell.state).dim())
                .child(div().id(cell_id(section, cell)).test_support().child(drawn))
        })
        .collect();
    column().gap(space::SM).child(heading(section.name)).child(
        row()
            .flex_wrap()
            .items_start()
            .gap_x(space::XL)
            .gap_y(space::MD)
            .children(cells),
    )
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.screen {
            let bar = self.bar.then(|| self.bar(cx).into_any_element());
            let change = cx.listener(|s, to: &Background, _, cx| {
                s.ground = to.clone();
                s.install(cx);
            });
            let change = Rc::new(change);
            let change = move |to, window: &mut Window, cx: &mut App| change(&to, window, cx);
            return screen::mission(self, bar, change, window, cx).into_any_element();
        }
        let all: Vec<_> = sections()
            .skip(self.first)
            .map(|s| section(s, window, cx).into_any_element())
            .collect();
        let c = colors(cx);
        let font = crate::theme(cx).font.clone();
        column()
            .size_full()
            .p(space::SM)
            .bg(c.bg)
            .text_color(c.t1)
            .font_family(font)
            .child(
                surface(cx)
                    .size_full()
                    .child(self.bar(cx))
                    .child(divider(cx))
                    .child(scroll(
                        "gallery",
                        column()
                            .p(space::XL)
                            .gap(space::XL)
                            .child(title("Components"))
                            .children(all),
                    )),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_component_and_state_are_shown_once() {
        let mut ids: Vec<String> = sections()
            .flat_map(|s| s.cells.iter().map(move |c| cell_id(s, c).to_string()))
            .collect();
        let all = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all);
    }
}
