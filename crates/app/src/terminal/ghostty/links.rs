//! OSC 8 hyperlinks and soft-wrap flags read from libghostty-vt's viewport grid.

use std::ffi::c_int;
use std::ptr::null_mut;

use super::{Coord, GridRef, OK, Point, PointValue, Term, ghostty_terminal_grid_ref};

unsafe extern "C" {
    fn detached_ghostty_row_flags(
        ref_: *const GridRef,
        wrapped: *mut bool,
        hyperlink: *mut bool,
    ) -> bool;
    fn detached_ghostty_cell_hyperlink_uri(
        ref_: *const GridRef,
        buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> c_int;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::terminal) struct Osc8Span {
    pub row: u16,
    pub col: u16,
    pub len: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::terminal) struct Osc8Link {
    pub url: String,
    pub spans: Vec<Osc8Span>,
}

pub(in crate::terminal) struct ViewportLinkMeta {
    pub wrapped: Vec<bool>,
    pub osc8: Vec<Osc8Link>,
}

impl Term {
    /// Per-row soft-wrap flags and merged OSC 8 hyperlink spans across the visible viewport.
    pub(in crate::terminal) fn viewport_link_meta(&self) -> ViewportLinkMeta {
        let rows = self.grid.rows;
        let cols = self.grid.cols;
        let mut wrapped = vec![false; rows];
        let mut osc8: Vec<Osc8Link> = Vec::new();
        let mut buf = vec![0u8; 256];

        for row in 0..rows {
            let Ok(row_u16) = u16::try_from(row) else {
                break;
            };
            let Some(first) = self.viewport_grid_ref(0, row as u32) else {
                continue;
            };
            let (mut row_wrapped, mut has_hyperlink) = (false, false);
            // SAFETY: `first` comes from this live terminal and out pointers are local bools.
            let ok =
                unsafe { detached_ghostty_row_flags(&first, &mut row_wrapped, &mut has_hyperlink) };
            if !ok {
                continue;
            }
            wrapped[row] = row_wrapped;
            if !has_hyperlink {
                continue;
            }

            let prev_wrapped = row > 0 && wrapped[row - 1];
            for col in 0..cols {
                let Ok(col_u16) = u16::try_from(col) else {
                    break;
                };
                let at = if col == 0 {
                    first
                } else {
                    let Some(at) = self.viewport_grid_ref(col_u16, row as u32) else {
                        continue;
                    };
                    at
                };
                let Some(uri) = read_hyperlink_uri(&at, &mut buf) else {
                    continue;
                };
                push_osc8_cell(&mut osc8, row_u16, col_u16, cols, prev_wrapped, uri);
            }
        }

        ViewportLinkMeta { wrapped, osc8 }
    }

    fn viewport_grid_ref(&self, col: u16, row: u32) -> Option<GridRef> {
        let point = Point {
            tag: 1, // VIEWPORT
            value: PointValue {
                coord: Coord { x: col, y: row },
            },
        };
        let mut at = GridRef {
            node: null_mut(),
            x: 0,
            y: 0,
        };
        // SAFETY: live terminal handle and local GridRef out pointer.
        let rc = unsafe { ghostty_terminal_grid_ref(self.t, point, &mut at) };
        (rc == OK).then_some(at)
    }
}

fn push_osc8_cell(
    links: &mut Vec<Osc8Link>,
    row: u16,
    col: u16,
    cols: usize,
    prev_wrapped: bool,
    uri: String,
) {
    if let Some(last) = links.last_mut()
        && last.url == uri
        && let Some(span) = last.spans.last_mut()
    {
        if span.row == row && span.col.saturating_add(span.len) == col {
            span.len = span.len.saturating_add(1);
            return;
        }
        if col == 0
            && prev_wrapped
            && span.row.saturating_add(1) == row
            && usize::from(span.col.saturating_add(span.len)) == cols
        {
            last.spans.push(Osc8Span { row, col, len: 1 });
            return;
        }
    }
    links.push(Osc8Link {
        url: uri,
        spans: vec![Osc8Span { row, col, len: 1 }],
    });
}

fn read_hyperlink_uri(at: &GridRef, buf: &mut Vec<u8>) -> Option<String> {
    if buf.is_empty() {
        buf.resize(256, 0);
    }
    let mut len = 0usize;
    // SAFETY: `at` is valid for this call and `buf` owns its backing buffer.
    let mut rc =
        unsafe { detached_ghostty_cell_hyperlink_uri(at, buf.as_mut_ptr(), buf.len(), &mut len) };
    if rc == 1 {
        buf.resize(len, 0);
        // SAFETY: `buf` has been resized to the exact byte length reported by libghostty-vt.
        rc = unsafe {
            detached_ghostty_cell_hyperlink_uri(at, buf.as_mut_ptr(), buf.len(), &mut len)
        };
    }
    if rc != 0 || len == 0 {
        return None;
    }
    let uri = &buf[..len.min(buf.len())];
    Some(String::from_utf8_lossy(uri).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Grid;

    #[test]
    fn osc8_hyperlinks_are_extracted_with_spans_and_long_uris() {
        let mut term = Term::new(None, None).unwrap();
        term.resize(Grid { cols: 20, rows: 6 }, 8, 16);
        let long_uri = format!("https://example.invalid/{}", "a".repeat(320));
        let seq = format!(
            "see \x1b]8;;https://example.invalid/one\x07click\x1b]8;;\x07!\r\n\
             \x1b]8;;{long_uri}\x07long\x1b]8;;\x07"
        );
        term.advance(seq.as_bytes());
        let meta = term.viewport_link_meta();
        assert_eq!(
            meta.osc8,
            vec![
                Osc8Link {
                    url: "https://example.invalid/one".into(),
                    spans: vec![Osc8Span {
                        row: 0,
                        col: 4,
                        len: 5,
                    }],
                },
                Osc8Link {
                    url: long_uri,
                    spans: vec![Osc8Span {
                        row: 1,
                        col: 0,
                        len: 4,
                    }],
                },
            ]
        );
    }

    #[test]
    fn wrapped_osc8_hyperlink_merges_across_rows() {
        let mut term = Term::new(None, None).unwrap();
        term.resize(Grid { cols: 10, rows: 4 }, 8, 16);
        term.advance(b"1234567\x1b]8;;https://example.invalid/wrap\x07abcdef\x1b]8;;\x07");
        let meta = term.viewport_link_meta();
        assert!(meta.wrapped[0]);
        assert_eq!(
            meta.osc8,
            vec![Osc8Link {
                url: "https://example.invalid/wrap".into(),
                spans: vec![
                    Osc8Span {
                        row: 0,
                        col: 7,
                        len: 3,
                    },
                    Osc8Span {
                        row: 1,
                        col: 0,
                        len: 3,
                    },
                ],
            }]
        );
    }
}
