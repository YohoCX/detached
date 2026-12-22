//! The app's colors, fonts and text size: four themes of its own, each dark and light, or the
//! user's.

mod palettes;

use gpui_kit::base::input::CursorBlink;
use gpui_kit::base::{ScrollbarStyles, ScrollbarTheme, Theme as Base};
use gpui_kit::{App, Global, Hsla, SharedString, rgb};

use crate::tokens;
use palettes::PALETTES;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    /// Behind everything, and the menu on the left.
    pub ground: Hsla,
    pub sheet: Hsla,
    /// Cards, menus and fields on a sheet, and a row under the pointer.
    pub raised: Hsla,
    /// Ordinary buttons, and what is under the pointer on a raised surface.
    pub fill: Hsla,
    pub picked: Hsla,
    pub ink: Hsla,
    /// Second lines and what is not picked.
    pub dim: Hsla,
    /// Names of groups, times, a field's hint: read last. Not for a button or a picked row.
    pub faint: Hsla,
    /// The main answer of a place.
    pub main: Hsla,
    pub on_main: Hsla,
    /// Sending a message and what is switched on.
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub waits: Hsla,
    pub runs: Hsla,
    pub good: Hsla,
    pub bad: Hsla,
    pub added: Hsla,
    pub removed: Hsla,
    pub keyword: Hsla,
    pub string: Hsla,
    pub number: Hsla,
}

impl Colors {
    fn new(numbers: [u32; 21]) -> Self {
        let [
            ground,
            sheet,
            raised,
            fill,
            picked,
            ink,
            dim,
            faint,
            main,
            on_main,
            accent,
            on_accent,
            waits,
            runs,
            good,
            bad,
            added,
            removed,
            keyword,
            string,
            number,
        ] = numbers.map(|n| rgb(n).into());
        Self {
            ground,
            sheet,
            raised,
            fill,
            picked,
            ink,
            dim,
            faint,
            main,
            on_main,
            accent,
            on_accent,
            waits,
            runs,
            good,
            bad,
            added,
            removed,
            keyword,
            string,
            number,
        }
    }

    /// A button at rest: lighter than what it stands on.
    pub fn face(&self) -> Hsla {
        if self.dark() { self.fill } else { self.raised }
    }

    /// What is typed into, and code.
    pub fn well(&self) -> Hsla {
        if self.dark() {
            self.ground
        } else {
            self.raised
        }
    }

    pub fn dark(&self) -> bool {
        self.sheet.l < 0.5
    }

    /// Edges and separators.
    pub fn line(&self) -> Hsla {
        self.ink.opacity(0.18)
    }

    /// The lines of a table in a text, which are thicker than an edge.
    pub fn grid(&self) -> Hsla {
        self.ink.opacity(0.1)
    }

    /// Behind selected text.
    pub fn selection(&self) -> Hsla {
        self.runs.opacity(0.3)
    }
}

#[derive(Clone)]
pub struct Theme {
    pub colors: Colors,
    pub font: SharedString,
    pub mono: SharedString,
    /// The body's text size, from which every size follows.
    pub text: f32,
}

impl Global for Theme {}

pub fn names() -> impl Iterator<Item = &'static str> {
    PALETTES.iter().map(|p| p.name)
}

pub fn colors_of(name: &str, dark: bool) -> Option<Colors> {
    let palette = PALETTES.iter().find(|p| p.name == name)?;
    Some(Colors::new(if dark { palette.dark } else { palette.light }))
}

impl Theme {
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
            .thumb(|t| t.bg(c.ink.opacity(0.2)))
            .thumb_hover(|t| t.bg(c.ink.opacity(0.35)))
            .thumb_active(|t| t.bg(c.ink.opacity(0.35)));
        base.scrollbar = ScrollbarTheme::new().with_styles(styles);
        base.tokens.typography.sans = self.font.clone();
        base.tokens.typography.mono = self.mono.clone();
        let to = &mut base.tokens.colors;
        (to.background, to.foreground, to.surface) = (c.sheet, c.ink, c.raised);
        (to.primary, to.primary_foreground, to.ring) = (c.accent, c.on_accent, c.runs);
        (to.muted_foreground, to.border) = (c.dim, c.line());
        to.selection = c.selection();
        self.share(cx);
        cx.refresh_windows();
    }
}

pub fn theme(cx: &App) -> &Theme {
    cx.global::<Theme>()
}

pub fn colors(cx: &App) -> Colors {
    theme(cx).colors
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
    pub fn color(self, cx: &App) -> Hsla {
        let c = colors(cx);
        match self {
            Tone::Ink => c.ink,
            Tone::Dim => c.dim,
            Tone::Faint => c.faint,
            Tone::Waits => c.waits,
            Tone::Runs => c.runs,
            Tone::Good => c.good,
            Tone::Bad => c.bad,
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::Rgba;

    use super::*;

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let light = |c: Hsla| {
            let c = Rgba::from(c);
            let part = |v: f32| match v {
                v if v <= 0.03928 => v / 12.92,
                v => ((v + 0.055) / 1.055).powf(2.4),
            };
            0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b) + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn text_is_readable_on_every_surface_it_stands_on() {
        for (name, dark) in names().flat_map(|n| [(n, true), (n, false)]) {
            let c = colors_of(name, dark).unwrap();
            let surfaces = [c.ground, c.sheet, c.raised, c.fill, c.picked];
            let code = [c.well(), c.added, c.removed];
            let on = |inks: &[Hsla], under: &[Hsla]| {
                for (ink, under) in inks.iter().flat_map(|i| under.iter().map(move |u| (i, u))) {
                    let is = contrast(*ink, *under);
                    assert!(
                        is >= 4.5,
                        "{name}, dark {dark}: {ink:?} on {under:?} is {is}"
                    );
                }
            };
            on(&[c.ink, c.dim], &surfaces);
            on(&[c.waits, c.runs, c.good, c.bad], &surfaces[..3]);
            on(&[c.faint], &surfaces[..3]);
            on(&[c.on_main], &[c.main]);
            on(&[c.on_accent], &[c.accent]);
            on(&[c.ink, c.dim, c.keyword, c.string, c.number], &code);
        }
    }
}
