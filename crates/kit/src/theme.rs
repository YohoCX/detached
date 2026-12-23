//! The app's colors, fonts and text size: four themes of its own, each dark and light, or the
//! user's.

mod palettes;
mod within;

use gpui_kit::base::input::CursorBlink;
use gpui_kit::base::{ScrollbarStyles, ScrollbarTheme, Theme as Base};
use gpui_kit::{App, Global, Hsla, SharedString, black, rgb};

use crate::tokens;
use palettes::PALETTES;
pub use within::within;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    /// The window, and the menu that stands straight on it.
    pub bg: Hsla,
    /// The chat, the panel, a page.
    pub pane: Hsla,
    /// What asks for an answer.
    pub card: Hsla,
    pub code: Hsla,
    /// My message.
    pub bub: Hsla,
    /// The box a message is written in.
    pub input: Hsla,
    /// What floats over everything: a menu, a sheet, a tip.
    pub popover: Hsla,
    pub t1: Hsla,
    /// Second words, and what is not picked.
    pub t2: Hsla,
    /// Small words: names of groups, times, counts. Not on a button or a picked row.
    pub t3: Hsla,
    /// Separators.
    pub line: Hsla,
    /// The edge of a button or a field.
    pub ring: Hsla,
    /// An ordinary button.
    pub lift: Hsla,
    /// The same under the pointer.
    pub lift2: Hsla,
    /// A row under the pointer.
    pub hov: Hsla,
    /// A picked row or tab, a pressed button.
    pub sel: Hsla,
    /// A tag.
    pub at: Hsla,
    /// The main button of a place.
    pub pri: Hsla,
    pub pri2: Hsla,
    pub onpri: Hsla,
    pub good: Hsla,
    pub bad: Hsla,
    /// The mark of what waits for the person; its words are `wait_word`.
    pub wait: Hsla,
    /// The mark of what runs, and the ring around what has the keyboard.
    pub run: Hsla,
    pub wait_word: Hsla,
    pub run_word: Hsla,
    /// Code: keywords, types, functions, strings, numbers.
    pub kw: Hsla,
    pub ty: Hsla,
    pub func: Hsla,
    pub string: Hsla,
    pub number: Hsla,
    /// A switch: its track when on, the knob on it, its track when off.
    pub tog: Hsla,
    pub knob: Hsla,
    pub off: Hsla,
    /// Whether a ground shows through what stands on it.
    pub grounded: bool,
}

/// `at` when `dark`, else the other one: a color and how strong it is, in percent.
fn pick(dark: bool, at: (u32, f32), light: (u32, f32)) -> Hsla {
    let (color, strength) = if dark { at } else { light };
    Hsla::from(rgb(color)).opacity(strength / 100.)
}

const WHITE: u32 = 0xffffff;
const BLACK: u32 = 0x000000;
/// The black of a light ground, a little blue.
const NIGHT: u32 = 0x0b1b2b;

impl Colors {
    fn new(dark: bool, numbers: [u32; 24]) -> Self {
        let [
            bg,
            pane,
            card,
            code,
            bub,
            input,
            popover,
            t1,
            t2,
            t3,
            pri,
            pri2,
            onpri,
            good,
            bad,
            wait,
            run,
            wait_word,
            run_word,
            kw,
            ty,
            func,
            string,
            number,
        ] = numbers.map(|n| rgb(n).into());
        let by = |d, l| pick(dark, (WHITE, d), (BLACK, l));
        Self {
            bg,
            pane,
            card,
            code,
            bub,
            input,
            popover,
            t1,
            t2,
            t3,
            line: by(7., 7.),
            ring: by(8., 9.),
            lift: pick(dark, (WHITE, 5.), (WHITE, 100.)),
            lift2: pick(dark, (WHITE, 9.), (0xf6f6f7, 100.)),
            hov: by(4., 4.),
            sel: by(7., 6.),
            at: by(8., 5.),
            pri,
            pri2,
            onpri,
            good,
            bad,
            wait,
            run,
            wait_word,
            run_word,
            kw,
            ty,
            func,
            string,
            number,
            tog: pri,
            knob: onpri,
            off: by(14., 15.),
            grounded: false,
        }
    }

    /// The same theme where a ground is behind the window.
    pub fn over_ground(self) -> Self {
        let by = |dark, light| pick(self.dark(), dark, light);
        Self {
            t1: by((0xf2f3f5, 100.), (0x17171a, 100.)),
            t2: by((0xc2c6ce, 100.), (0x474a52, 100.)),
            t3: by((0xa3a8b3, 100.), (0x565a64, 100.)),
            line: by((WHITE, 8.), (NIGHT, 8.)),
            ring: by((WHITE, 11.), (NIGHT, 12.)),
            lift: by((WHITE, 8.), (WHITE, 85.)),
            lift2: by((WHITE, 13.), (WHITE, 100.)),
            hov: by((WHITE, 6.), (NIGHT, 5.)),
            sel: by((WHITE, 11.), (WHITE, 72.)),
            at: by((WHITE, 12.), (BLACK, 5.)),
            bub: by((WHITE, 9.), (NIGHT, 6.)),
            code: by((0x0b0c0f, 72.), (WHITE, 65.)),
            card: by((0x1c1f24, 90.), (WHITE, 92.)),
            input: by((0x212429, 100.), (WHITE, 100.)),
            popover: by((0x1d2025, 100.), (WHITE, 100.)),
            grounded: true,
            ..self
        }
    }

    /// For the menu, whose words stand straight on the ground.
    pub fn menu(self) -> Self {
        if !self.grounded {
            return self;
        }
        let by = |dark, light| pick(self.dark(), (dark, 100.), (light, 100.));
        Self {
            t2: by(0xdde1e7, 0x363a42),
            t3: by(0xbfc5ce, 0x444954),
            ..self
        }
    }

    /// For the page and the panel, whose light mist would hide a white fill.
    pub fn panel(self) -> Self {
        match self.grounded && !self.dark() {
            true => Self {
                sel: pick(false, (NIGHT, 7.), (NIGHT, 7.)),
                ..self
            },
            false => self,
        }
    }

    pub fn dark(&self) -> bool {
        self.t1.l > 0.5
    }

    /// Behind selected text.
    pub fn selection(&self) -> Hsla {
        self.run.opacity(0.3)
    }

    /// Behind a line that was added or removed, over `code`.
    pub fn added(&self) -> Hsla {
        self.good.opacity(0.1)
    }

    pub fn removed(&self) -> Hsla {
        self.bad.opacity(0.1)
    }

    /// The colors of a terminal's programs, for a theme that names none of its own.
    pub fn ansi(&self) -> [Hsla; 16] {
        let [red, green, blue] = [self.bad, self.good, self.run_word];
        let (yellow, magenta, cyan) = (self.wait_word, self.kw, self.ty);
        let hues = [self.t3, red, green, yellow, blue, magenta, cyan, self.t2];
        std::array::from_fn(|n| if n == 15 { self.t1 } else { hues[n % 8] })
    }

    /// The lines of a history's graph, for a theme that names none of its own.
    pub fn lanes(&self) -> [Hsla; 8] {
        [
            self.run,
            self.good,
            self.wait,
            self.kw,
            self.ty,
            self.func,
            self.bad,
            self.string,
        ]
    }

    /// Behind a sheet.
    pub fn veil(&self) -> Hsla {
        black().opacity(if self.dark() { 0.5 } else { 0.25 })
    }
}

#[derive(Clone)]
pub struct Theme {
    pub colors: Colors,
    /// What a program in a terminal paints with, in the order of its sixteen numbers.
    pub ansi: [Hsla; 16],
    /// The lines of a history's graph.
    pub lanes: [Hsla; 8],
    pub font: SharedString,
    pub mono: SharedString,
    /// The size of ordinary words, from which every size follows.
    pub text: f32,
}

impl Global for Theme {}

/// The dark one of the first palette, until the app gives its own.
impl Default for Theme {
    fn default() -> Self {
        let colors = Colors::new(true, PALETTES[0].dark);
        Self {
            colors,
            ansi: colors.ansi(),
            lanes: colors.lanes(),
            font: "Inter".into(),
            mono: "JetBrains Mono".into(),
            text: 13.,
        }
    }
}

pub fn names() -> impl Iterator<Item = &'static str> {
    PALETTES.iter().map(|p| p.name)
}

pub fn colors_of(name: &str, dark: bool) -> Option<Colors> {
    let palette = PALETTES.iter().find(|p| p.name == name)?;
    Some(match dark {
        true => Colors::new(true, palette.dark),
        false => Colors::new(false, palette.light),
    })
}

impl Theme {
    pub fn lane(&self, n: u32) -> Hsla {
        self.lanes[n as usize % self.lanes.len()]
    }

    /// For the kit alone, in an app whose windows still belong to another one.
    pub fn share(self, cx: &mut App) {
        tokens::set_text(self.text);
        cx.set_global(self);
    }

    pub fn install(self, cx: &mut App) {
        let c = self.colors;
        let base = Base::global_mut(cx);
        base.cursor_blink = CursorBlink::steady();
        let styles = ScrollbarStyles::default()
            .thumb(|t| t.bg(c.t1.opacity(0.2)))
            .thumb_hover(|t| t.bg(c.t1.opacity(0.35)))
            .thumb_active(|t| t.bg(c.t1.opacity(0.35)));
        base.scrollbar = ScrollbarTheme::new().with_styles(styles);
        base.tokens.typography.sans = self.font.clone();
        base.tokens.typography.mono = self.mono.clone();
        let to = &mut base.tokens.colors;
        (to.background, to.foreground, to.surface) = (c.pane, c.t1, c.card);
        (to.primary, to.primary_foreground, to.ring) = (c.pri, c.onpri, c.run);
        (to.muted_foreground, to.border) = (c.t2, c.line);
        to.selection = c.selection();
        self.share(cx);
        cx.refresh_windows();
    }
}

pub fn theme(cx: &App) -> &Theme {
    cx.global::<Theme>()
}

/// Those of the place that is drawn, see [`within`].
pub fn colors(cx: &App) -> Colors {
    within::current().unwrap_or(theme(cx).colors)
}

/// What a color says. A signal never stands alone: a word is beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Ink,
    Dim,
    Faint,
    Waits,
    Runs,
    Good,
    Bad,
}

impl Tone {
    /// Of a mark.
    pub fn color(self, cx: &App) -> Hsla {
        let c = colors(cx);
        match self {
            Tone::Waits => c.wait,
            Tone::Runs => c.run,
            _ => self.word(cx),
        }
    }

    /// Of words, which take more contrast than a mark.
    pub fn word(self, cx: &App) -> Hsla {
        let c = colors(cx);
        match self {
            Tone::Ink => c.t1,
            Tone::Dim => c.t2,
            Tone::Faint => c.t3,
            Tone::Waits => c.wait_word,
            Tone::Runs => c.run_word,
            Tone::Good => c.good,
            Tone::Bad => c.bad,
        }
    }
}

#[cfg(test)]
mod tests;
