//! The cells of a screen as styled texts, row by row.

use gpui_kit::{
    Font, FontStyle, FontWeight, Hsla, StrikethroughStyle, TextRun, UnderlineStyle, rgb,
    transparent_black,
};
use kit::find::mark;
use kit::theme::Colors;
use kit::tokens::HAIR;

use super::ghostty::{Cell, Cursor, MatchSpan, Rgb, Shape, Term};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Style {
    fg: Hsla,
    bg: Option<Hsla>,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

/// Cells from a column on, drawn as one text.
pub(super) struct Piece {
    pub col: usize,
    alone: bool,
    pub text: String,
    pub runs: Vec<(usize, Style)>,
}

/// Appends a cell to its row. A wide or non-ASCII one gets a piece of its own, so the cells after
/// it keep their columns whatever its font's advance.
fn push(row: &mut Vec<Piece>, col: usize, text: &str, style: Style, wide: bool) {
    let alone = wide || !text.is_ascii();
    if alone || row.last().is_none_or(|p| p.alone) {
        row.push(Piece {
            col,
            alone,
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

fn match_at(matches: &[MatchSpan], row: usize, col: usize) -> MatchKind {
    let mut kind = MatchKind::None;
    for m in matches {
        if m.row == row && (m.start_col..=m.end_col).contains(&col) {
            if m.selected {
                return MatchKind::Selected;
            }
            kind = MatchKind::Hit;
        }
    }
    kind
}

/// A cell's style; no background is the default one.
fn style(c: &Cell, focused: bool, hit: MatchKind, t: Colors) -> Style {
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
    match hit {
        MatchKind::None => {}
        MatchKind::Hit => bg = Some(mark(t.wait, false)),
        MatchKind::Selected => bg = Some(mark(t.wait, true)),
    }
    if c.selected {
        bg = Some(t.selection());
    }
    let shape = c.cursor.map(|c| c.shape);
    if shape == Some(Shape::Block) && focused {
        (fg, bg) = (bg.unwrap_or(t.bg.blend(t.pane)), Some(t.t1));
    }
    Style {
        fg,
        bg,
        bold: a.bold,
        italic: a.italic,
        underline: a.underline || shape.is_some_and(|s| s == Shape::Underline || !focused),
        strike: a.strike,
    }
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
) -> (Vec<Vec<Piece>>, Option<Cursor>) {
    let mut cursor = None;
    let mut rows: Vec<Vec<Piece>> = Vec::new();
    term.screen(|c| {
        cursor = cursor.or(c.cursor);
        if rows.len() <= c.row {
            rows.resize_with(c.row + 1, Vec::new);
        }
        let hit = match_at(matches, c.row, c.col);
        push(
            &mut rows[c.row],
            c.col,
            c.text,
            style(&c, focused, hit, t),
            c.wide,
        );
    });
    (rows, cursor)
}

pub(super) fn run((len, s): (usize, Style), font: &Font) -> TextRun {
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
        color: s.fg,
        background_color: s.bg,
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
    use super::*;

    #[test]
    fn a_non_ascii_cell_and_the_one_after_it_start_at_their_columns() {
        let style = Style {
            fg: transparent_black(),
            bg: None,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
        };
        let mut row = Vec::new();
        for (col, c) in ["a", "b", "│", "\u{f07b}", "c", "d"]
            .into_iter()
            .enumerate()
        {
            push(&mut row, col, c, style, false);
        }
        let got: Vec<_> = row.iter().map(|p| (p.col, p.text.as_str())).collect();
        assert_eq!(got, [(0, "ab"), (2, "│"), (3, "\u{f07b}"), (4, "cd")]);
    }

    #[test]
    fn row_labels_only_build_when_a11y_is_active() {
        let style = Style {
            fg: transparent_black(),
            bg: None,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
        };
        let mut r0 = Vec::new();
        for (col, c) in ["h", "i", " ", " "].into_iter().enumerate() {
            push(&mut r0, col, c, style, false);
        }
        let mut r1 = Vec::new();
        for (col, c) in ["o", "k"].into_iter().enumerate() {
            push(&mut r1, col, c, style, false);
        }
        let grid = vec![r0, r1];
        assert!(row_labels(&grid, false).is_none());
        assert_eq!(
            row_labels(&grid, true),
            Some(vec!["hi".to_string(), "ok".to_string()])
        );
    }
}
