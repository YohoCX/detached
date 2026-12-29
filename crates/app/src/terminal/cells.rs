//! The cells of a screen as styled texts, row by row.

use gpui_kit::{
    Div, Font, FontStyle, FontWeight, Hsla, ParentElement, Pixels, StrikethroughStyle, Styled,
    StyledText, TextRun, UnderlineStyle, div, rgb, transparent_black,
};
use kit::find::mark;
use kit::theme::Colors;
use kit::tokens::HAIR;

use super::ghostty::{Cell, Cursor, MatchSpan, Rgb, Shape, Term};
use super::shapes::{self, Fills};

#[derive(Clone, Copy, PartialEq)]
struct Style {
    fg: Hsla,
    /// A shape is painted in the place of its glyph.
    shape: bool,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    /// A cell of its own, so the cells after it keep their columns whatever its font's advance.
    Alone,
    /// Words for search, links and screen readers, not drawn.
    Shapes,
}

/// Cells from a column on, drawn as one text.
pub(super) struct Piece {
    col: usize,
    kind: Kind,
    wide: bool,
    pub text: String,
    runs: Vec<(usize, Style)>,
}

impl Piece {
    pub fn drawn(self, cell: Pixels, font: &Font) -> Option<Div> {
        if self.kind == Kind::Shapes {
            return None;
        }
        let runs = self.runs.into_iter().map(|r| run(r, font)).collect();
        let text = StyledText::new(self.text).with_runs(runs);
        let left = cell * self.col as f32;
        Some(div().absolute().left(left).child(text))
    }

    /// Column and cell width of each character in `self.text`.
    pub(super) fn char_cells(&self) -> impl Iterator<Item = (usize, usize)> {
        let alone = self.kind == Kind::Alone;
        let width = 1 + usize::from(self.wide);
        self.text.chars().enumerate().map(move |(i, _)| {
            if alone {
                (self.col, width)
            } else {
                (self.col + i, 1)
            }
        })
    }

    pub(super) fn plain(text: String) -> Self {
        Self {
            col: 0,
            kind: Kind::Text,
            wide: false,
            text,
            runs: Vec::new(),
        }
    }
}

/// Appends a cell to its row.
fn push(row: &mut Vec<Piece>, col: usize, text: &str, style: Style, wide: bool) {
    let kind = if style.shape && !style.underline && !style.strike {
        Kind::Shapes
    } else if wide || !text.is_ascii() {
        Kind::Alone
    } else {
        Kind::Text
    };
    if kind == Kind::Alone || row.last().is_none_or(|p| p.kind != kind) {
        row.push(Piece {
            col,
            kind,
            wide,
            text: String::new(),
            runs: Vec::new(),
        });
    }
    let Some(p) = row.last_mut() else {
        return;
    };
    p.text.push_str(text);
    match p.runs.last_mut() {
        Some((n, s)) if *s == style => *n += text.len(),
        _ => p.runs.push((text.len(), style)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchKind {
    None,
    Hit,
    Selected,
}

fn match_at(matches: &[&MatchSpan], col: usize) -> MatchKind {
    let mut kind = MatchKind::None;
    for m in matches {
        if (m.start_col..=m.end_col).contains(&col) {
            if m.selected {
                return MatchKind::Selected;
            }
            kind = MatchKind::Hit;
        }
    }
    kind
}

/// A cell's style and ground; no ground is the default one.
fn style(c: &Cell, focused: bool, hit: MatchKind, t: Colors) -> (Style, Option<Hsla>) {
    let a = c.attrs;
    let (mut fg, mut bg) = (c.fg.map_or(t.t1, hsla), c.bg.map(hsla));
    if a.inverse {
        (fg, bg) = (bg.unwrap_or(t.bg.blend(t.pane)), Some(fg));
    }
    if a.dim {
        fg = fg.opacity(0.7);
    }
    if a.hidden {
        fg = transparent_black();
    }
    let is_drawn = shapes::drawn(c.text).is_some();
    let over = match hit {
        _ if c.selected => Some(t.selection()),
        MatchKind::None => None,
        MatchKind::Hit => Some(mark(t.wait, false)),
        MatchKind::Selected => Some(mark(t.wait, true)),
    };
    if let Some(over) = over {
        // A shape may hide the whole ground, so its cell is tinted, ground and all.
        let under = bg.filter(|_| is_drawn);
        bg = Some(under.map_or(over, |bg| bg.blend(over)));
        if is_drawn {
            fg = fg.blend(over);
        }
    }
    let cursor = c.cursor.map(|c| c.shape);
    if cursor == Some(Shape::Block) && focused {
        (fg, bg) = (bg.unwrap_or(t.bg.blend(t.pane)), Some(t.t1));
    }
    let style = Style {
        fg,
        shape: is_drawn,
        bold: a.bold,
        italic: a.italic,
        underline: a.underline || cursor.is_some_and(|s| s == Shape::Underline || !focused),
        strike: a.strike,
    };
    (style, bg)
}

pub(super) fn row_labels(rows: &[Vec<Piece>], active: bool) -> Option<Vec<String>> {
    active.then(|| {
        rows.iter()
            .map(|pieces| {
                let mut text: String = pieces.iter().map(|p| p.text.as_str()).collect();
                text.truncate(text.trim_end().len());
                text
            })
            .collect()
    })
}

/// The screen's rows, wide characters at their columns.
pub(super) fn rows(
    term: &mut Term,
    focused: bool,
    matches: &[MatchSpan],
    t: Colors,
) -> (Vec<Vec<Piece>>, Fills, Option<Cursor>) {
    let mut cursor = None;
    let mut rows: Vec<Vec<Piece>> = Vec::new();
    let mut fills = Fills::default();
    let mut in_row = (None, Vec::new());
    term.screen(|c| {
        cursor = cursor.or(c.cursor);
        if rows.len() <= c.row {
            rows.resize_with(c.row + 1, Vec::new);
        }
        if in_row.0 != Some(c.row) {
            let matches = matches.iter().filter(|m| m.row == c.row);
            in_row = (Some(c.row), matches.collect());
        }
        let hit = match_at(&in_row.1, c.col);
        let (style, ground) = style(&c, focused, hit, t);
        if let Some(ground) = ground {
            fills.ground(c.row, c.col, 1 + usize::from(c.wide), ground);
        }
        if let Some(shape) = shapes::drawn(c.text) {
            fills.shape(c.row, c.col, shape, style.fg);
        }
        push(&mut rows[c.row], c.col, c.text, style, c.wide);
    });
    (rows, fills, cursor)
}

fn run((len, s): (usize, Style), font: &Font) -> TextRun {
    TextRun {
        len,
        font: Font {
            weight: if s.bold {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            },
            style: if s.italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..font.clone()
        },
        color: if s.shape { transparent_black() } else { s.fg },
        background_color: None,
        underline: s.underline.then_some(UnderlineStyle {
            thickness: HAIR,
            color: Some(s.fg),
            wavy: false,
        }),
        strikethrough: s.strike.then_some(StrikethroughStyle {
            thickness: HAIR,
            color: Some(s.fg),
        }),
    }
}

fn hsla(c: Rgb) -> Hsla {
    rgb(u32::from_be_bytes([0, c.r, c.g, c.b])).into()
}

#[cfg(test)]
mod tests {
    use kit::theme::{colors_of, file};

    use super::super::ghostty::Attrs;
    use super::*;

    const PLAIN: Style = Style {
        fg: transparent_black(),
        shape: false,
        bold: false,
        italic: false,
        underline: false,
        strike: false,
    };

    #[test]
    fn shapes_keep_their_words_and_are_drawn_as_text_only_for_a_line_under_them() {
        let shape = Style {
            shape: true,
            ..PLAIN
        };
        let lined = Style {
            underline: true,
            ..shape
        };
        let mut row = Vec::new();
        for (col, (c, style)) in [("a", PLAIN), ("█", shape), ("─", shape), ("█", lined)]
            .into_iter()
            .enumerate()
        {
            push(&mut row, col, c, style, false);
        }
        let drawn = |p: &Piece| (p.kind != Kind::Shapes, p.text.clone());
        let got: Vec<_> = row.iter().map(drawn).collect();
        let want = [(true, "a"), (false, "█─"), (true, "█")];
        assert_eq!(got, want.map(|(is_drawn, text)| (is_drawn, text.into())));
        assert_eq!(row_labels(&[row], true), Some(vec!["a█─█".into()]));
    }

    #[test]
    fn a_selected_shape_stands_out_from_its_ground() {
        for t in [true, false].map(|dark| colors_of(file::DEFAULT, dark).unwrap()) {
            let page = t.bg.blend(t.pane);
            let cell = Cell {
                row: 0,
                col: 0,
                text: "▀",
                wide: false,
                fg: None,
                bg: None,
                attrs: Attrs {
                    inverse: true,
                    ..Attrs::default()
                },
                selected: true,
                cursor: None,
            };
            let (style, ground) = style(&cell, true, MatchKind::None, t);
            let ground = page.blend(ground.unwrap());
            assert!((style.fg.l - ground.l).abs() > 0.3);
        }
    }

    #[test]
    fn a_non_ascii_cell_and_the_one_after_it_start_at_their_columns() {
        let mut row = Vec::new();
        for (col, c) in ["a", "b", "│", "\u{f07b}", "c", "d"]
            .into_iter()
            .enumerate()
        {
            push(&mut row, col, c, PLAIN, false);
        }
        let got: Vec<_> = row.iter().map(|p| (p.col, p.text.as_str())).collect();
        assert_eq!(got, [(0, "ab"), (2, "│"), (3, "\u{f07b}"), (4, "cd")]);
    }

    #[test]
    fn row_labels_only_build_when_a11y_is_active() {
        let mut r0 = Vec::new();
        for (col, c) in ["h", "i", " ", " "].into_iter().enumerate() {
            push(&mut r0, col, c, PLAIN, false);
        }
        let mut r1 = Vec::new();
        for (col, c) in ["o", "k"].into_iter().enumerate() {
            push(&mut r1, col, c, PLAIN, false);
        }
        let grid = vec![r0, r1];
        assert!(row_labels(&grid, false).is_none());
        assert_eq!(
            row_labels(&grid, true),
            Some(vec!["hi".to_string(), "ok".to_string()])
        );
    }
}
