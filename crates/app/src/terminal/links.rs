//! Terminal link detection (visible text and OSC 8), hover plate and hint overlays.
//! Visible-text link detection is ported from shellio (MIT, see `LICENSE-shellio.txt`).

use std::rc::Rc;

use detached_core::links::LinkKind;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, ClickEvent, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    Size, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::calls::Scope;
use kit::basis::{Press, target, tiny};
use kit::colors;
use kit::tokens::{HAIR, radius, space};

use super::ghostty::ViewportLinkMeta;
use crate::files;

const SCHEMES: [&str; 4] = ["https://", "http://", "mailto:", "file://"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LinkSpan {
    pub row: u16,
    pub col: u16,
    pub len: u16,
}

impl LinkSpan {
    fn contains(self, row: u16, col: u16) -> bool {
        self.row == row && col >= self.col && col < self.col.saturating_add(self.len)
    }

    fn overlaps(self, other: Self) -> bool {
        self.row == other.row
            && self.col < other.col.saturating_add(other.len)
            && other.col < self.col.saturating_add(self.len)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TerminalLink {
    /// Address or clean file path.
    pub target: String,
    /// Label shown on the hover plate (preserves `:line(:col)` for paths).
    pub display: String,
    pub kind: LinkKind,
    pub spans: Vec<LinkSpan>,
}

impl TerminalLink {
    pub(super) fn contains(&self, row: usize, col: usize) -> bool {
        let (Ok(row), Ok(col)) = (u16::try_from(row), u16::try_from(col)) else {
            return false;
        };
        self.spans.iter().any(|s| s.contains(row, col))
    }

    pub(super) fn primary_span(&self) -> Option<LinkSpan> {
        self.spans.first().copied()
    }
}

/// Opens a link of a terminal, `away` being its place on another machine; a refused one shows a
/// notice.
pub(super) fn open(link: &TerminalLink, away: Option<&Scope>, cx: &mut App) {
    let Some(scope) = away else {
        return crate::util::open_link_as(&link.target, link.kind, cx);
    };
    if path_prefix_len(&link.target).is_none() {
        return files::open_link_in(scope, &link.target, cx);
    }
    let (_, line) = detached_core::links::split_place(&link.display);
    files::open_file_in(scope, link.target.clone().into(), line, cx);
}

/// Returns the link covering viewport cell `(row, col)`, if any.
pub(super) fn at_cell(links: &[TerminalLink], row: usize, col: usize) -> Option<&TerminalLink> {
    links.iter().find(|link| link.contains(row, col))
}

/// Combines OSC 8 hyperlinks and visible-text links across the viewport. OSC 8 takes precedence
/// on any overlapping cell so an explicit program hyperlink never downgrades to `LinkKind::Text`.
pub(super) fn collect(
    row_texts: &[String],
    meta: ViewportLinkMeta,
    cols: u16,
) -> Vec<TerminalLink> {
    let ViewportLinkMeta { wrapped, osc8 } = meta;
    let cols = usize::from(cols.max(1));
    let mut visible = Vec::new();
    let mut idx = 0;
    while idx < row_texts.len() {
        let row0 = idx;
        let mut line = String::new();
        while idx < row_texts.len() {
            if wrapped.get(idx).copied().unwrap_or(false) {
                line.push_str(&row_texts[idx]);
                idx += 1;
            } else {
                line.push_str(row_texts[idx].trim_end_matches(' '));
                idx += 1;
                break;
            }
        }
        scan_line(&line, row0, cols, &mut visible);
    }

    let mut all: Vec<TerminalLink> = osc8
        .into_iter()
        .filter(|link| !link.spans.is_empty())
        .map(|link| TerminalLink {
            target: link.url.clone(),
            display: link.url,
            kind: LinkKind::Hyperlink,
            spans: link
                .spans
                .into_iter()
                .map(|s| LinkSpan {
                    row: s.row,
                    col: s.col,
                    len: s.len,
                })
                .collect(),
        })
        .collect();
    let osc8_count = all.len();
    for link in visible {
        let overlaps_osc8 = all[..osc8_count].iter().any(|o| {
            o.spans
                .iter()
                .any(|os| link.spans.iter().any(|ls| os.overlaps(*ls)))
        });
        if !overlaps_osc8 {
            all.push(link);
        }
    }
    all.sort_by_key(|link| {
        link.primary_span()
            .map_or((u16::MAX, u16::MAX), |s| (s.row, s.col))
    });
    all
}

/// Finds URLs (allowlisted schemes) and local file paths (with optional `:line(:col)`)
/// in one logical line anchored at viewport row `row0`.
fn scan_line(line: &str, row0: usize, cols: usize, links: &mut Vec<TerminalLink>) {
    let cells = cell_starts(line, cols);
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (start, _) = chars[i];
        let previous = i.checked_sub(1).map(|j| chars[j].1);
        let Some(prefix) = link_start(&line[start..], previous) else {
            i += 1;
            continue;
        };
        let end = chars[i..]
            .iter()
            .find(|(_, ch)| ch.is_whitespace() || ch.is_control())
            .map_or(line.len(), |(at, _)| *at);
        let raw = trim_tail(&line[start..end], previous);
        let count = raw.chars().count();
        if count <= prefix {
            i += 1;
            continue;
        }
        let first = cells[i];
        let last = cells[i + count - 1];
        let last_width = cell_width(chars[i + count - 1].1).max(1);
        let spans = wrap_spans(row0, first, last + last_width, cols);
        let target = strip_path_location(raw);
        links.push(TerminalLink {
            target: target.to_owned(),
            display: raw.to_owned(),
            kind: LinkKind::Text,
            spans,
        });
        i += count;
    }
}

fn wrap_spans(row0: usize, first: usize, end_cell: usize, cols: usize) -> Vec<LinkSpan> {
    let mut spans = Vec::new();
    let mut pos = first;
    while pos < end_cell {
        let row = pos / cols;
        let col = pos % cols;
        let seg_end = end_cell.min((row + 1) * cols);
        spans.push(LinkSpan {
            row: clamp(row0 + row),
            col: clamp(col),
            len: clamp(seg_end - pos),
        });
        pos = seg_end;
    }
    spans
}

fn path_prefix_len(s: &str) -> Option<usize> {
    if s.starts_with("~/") || s.starts_with(r"~\") {
        Some(2)
    } else if s.starts_with('/') && !s.starts_with("//") {
        Some(1)
    } else if detached_core::any_path::is_drive(s) {
        Some(3)
    } else {
        None
    }
}

fn strip_path_location(raw: &str) -> &str {
    if path_prefix_len(raw).is_none() {
        return raw;
    }
    let (path, line) = detached_core::links::split_place(raw);
    if line.is_some() && is_non_empty_path(path) {
        path
    } else {
        raw
    }
}

fn is_non_empty_path(path: &str) -> bool {
    path_prefix_len(path).is_some_and(|prefix| path.len() > prefix)
}

fn cell_starts(line: &str, cols: usize) -> Vec<usize> {
    let mut at = 0usize;
    line.chars()
        .map(|ch| {
            let width = cell_width(ch);
            if width == 2 && at % cols == cols - 1 {
                at += 1;
            }
            let start = at;
            at += width;
            start
        })
        .collect()
}

fn link_start(rest: &str, previous: Option<char>) -> Option<usize> {
    if previous.is_none_or(|ch| !ch.is_alphanumeric()) {
        for scheme in SCHEMES {
            if rest
                .get(..scheme.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
            {
                return Some(scheme.len());
            }
        }
    }
    let path_boundary = previous.is_none_or(|ch| {
        ch.is_whitespace() || matches!(ch, '(' | '[' | '{' | '<' | '"' | '\'' | '`')
    });
    if !path_boundary {
        return None;
    }
    path_prefix_len(rest)
}

fn trim_tail(mut url: &str, previous: Option<char>) -> &str {
    let closing = match previous {
        Some('<') => Some('>'),
        Some('"') => Some('"'),
        Some('\'') => Some('\''),
        Some('`') => Some('`'),
        _ => None,
    };
    loop {
        let Some(last) = url.chars().next_back() else {
            return url;
        };
        let unpaired = |open: char, close: char| {
            last == close && url.matches(open).count() < url.matches(close).count()
        };
        if matches!(last, '.' | ',' | ':' | ';')
            || closing == Some(last)
            || unpaired('(', ')')
            || unpaired('[', ']')
        {
            url = &url[..url.len() - last.len_utf8()];
        } else {
            return url;
        }
    }
}

fn clamp(value: usize) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

fn cell_width(ch: char) -> usize {
    let code = u32::from(ch);
    if code < 0x300 {
        return 1;
    }
    if matches!(
        code,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xE0100..=0xE01EF
    ) {
        return 0;
    }
    if matches!(
        code,
        0x1100..=0x115F
            | 0x231A..=0x231B
            | 0x2329..=0x232A
            | 0x23E9..=0x23EC
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F680..=0x1F6FF
            | 0x1F900..=0x1F9FF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

/// Interactive hint targets and hover underlines over detected terminal links.
pub(super) fn render_overlays(
    links: &[TerminalLink],
    hovered: Option<&TerminalLink>,
    away: Option<&Scope>,
    cell: Size<Pixels>,
    line: Pixels,
    fg: Hsla,
) -> Vec<AnyElement> {
    let mut out = Vec::with_capacity(links.len());
    for (i, link) in links.iter().enumerate() {
        let Some(first) = link.primary_span() else {
            continue;
        };
        let is_hovered = hovered == Some(link);
        let (pinned, away) = (link.clone(), away.cloned());
        // Mouse Mod+click is handled by the terminal surface; hints fire keyboard clicks.
        let press: Press = Rc::new(move |e, _, cx| {
            if matches!(e, ClickEvent::Keyboard(_)) {
                open(&pinned, away.as_ref(), cx);
            }
        });
        let click = press.clone();
        out.push(
            div()
                .id(("terminal.href", i))
                .test_support()
                .aria_label(link.display.clone())
                .absolute()
                .left(cell.width * f32::from(first.col))
                .top(line * f32::from(first.row))
                .w(cell.width * f32::from(first.len))
                .h(line)
                .cursor_pointer()
                .when(is_hovered, |d| d.border_b(HAIR).border_color(fg))
                .on_click(move |e, w, cx| click(e, w, cx))
                .child(target(Some(press), Some(link.display.clone().into())))
                .into_any_element(),
        );
        if is_hovered {
            for span in link.spans.iter().skip(1) {
                out.push(
                    div()
                        .absolute()
                        .left(cell.width * f32::from(span.col))
                        .top(line * f32::from(span.row))
                        .w(cell.width * f32::from(span.len))
                        .h(line)
                        .cursor_pointer()
                        .border_b(HAIR)
                        .border_color(fg)
                        .into_any_element(),
                );
            }
        }
    }
    out
}

/// Opaque plate showing the hovered link target, anchored away from the hovered row.
pub(super) fn render_hover_plate(
    hovered: &TerminalLink,
    total_rows: usize,
    cx: &App,
) -> AnyElement {
    let c = colors(cx);
    let at_top = total_rows > 2
        && hovered
            .spans
            .iter()
            .any(|s| usize::from(s.row) + 2 >= total_rows);
    div()
        .id("terminal.link-hover")
        .test_support()
        .aria_label(hovered.display.clone())
        .absolute()
        .left(space::XS)
        .max_w_full()
        .map(|d| {
            if at_top {
                d.top(space::XS)
            } else {
                d.bottom(space::XS)
            }
        })
        .px(space::SM)
        .py(space::XS / 2.)
        .rounded(radius::ROW)
        .bg(c.popover)
        .border(HAIR)
        .border_color(c.ring)
        .child(tiny(hovered.display.clone()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use detached_core::links::{self, FileFacts, Refusal};

    use super::super::ghostty::{Osc8Link, Osc8Span};
    use super::*;

    fn visible_links(text: &str, cols: u16) -> Vec<TerminalLink> {
        let mut links = Vec::new();
        for (row0, line) in text.split('\n').enumerate() {
            scan_line(
                line.strip_suffix('\r').unwrap_or(line),
                row0,
                usize::from(cols.max(1)),
                &mut links,
            );
        }
        links
    }

    #[test]
    fn detects_urls_and_local_paths_with_line_numbers() {
        let text = "$ see https://example.invalid/a. and /tmp/main.rs:42:7 and ~/notes.md:12:";
        let found = visible_links(text, 120);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].target, "https://example.invalid/a");
        assert_eq!(found[0].kind, LinkKind::Text);
        assert_eq!(
            found[0].spans,
            vec![LinkSpan {
                row: 0,
                col: 6,
                len: 25
            }]
        );

        assert_eq!(found[1].target, "/tmp/main.rs");
        assert_eq!(found[1].display, "/tmp/main.rs:42:7");
        assert_eq!(found[1].kind, LinkKind::Text);
        assert_eq!(strip_path_location(&found[1].display), "/tmp/main.rs");

        assert_eq!(found[2].target, "~/notes.md");
        assert_eq!(found[2].display, "~/notes.md:12");
        assert_eq!(strip_path_location(&found[2].display), "~/notes.md");
    }

    #[test]
    fn detects_path_line_ranges_and_hash_anchors() {
        let text = "/tmp/a.rs:10-20 /tmp/b.rs#L12 /tmp/c.rs#L12-L20 /tmp/d.rs#L12C5";
        let found: Vec<_> = visible_links(text, 120)
            .into_iter()
            .map(|l| (l.target, l.display))
            .collect();
        assert_eq!(
            found,
            vec![
                ("/tmp/a.rs".into(), "/tmp/a.rs:10-20".into()),
                ("/tmp/b.rs".into(), "/tmp/b.rs#L12".into()),
                ("/tmp/c.rs".into(), "/tmp/c.rs#L12-L20".into()),
                ("/tmp/d.rs".into(), "/tmp/d.rs#L12C5".into()),
            ]
        );
    }

    #[test]
    fn detects_windows_drive_paths_with_line_and_column() {
        let text = r"at (C:\repo\src\main.rs:42:7), d:/work/lib.rs:9 and C:\123; bare C:\";
        let found: Vec<_> = visible_links(text, 120)
            .into_iter()
            .map(|l| (l.target, l.display))
            .collect();
        assert_eq!(
            found,
            vec![
                (
                    r"C:\repo\src\main.rs".into(),
                    r"C:\repo\src\main.rs:42:7".into(),
                ),
                ("d:/work/lib.rs".into(), "d:/work/lib.rs:9".into()),
                (r"C:\123".into(), r"C:\123".into()),
            ]
        );
    }

    #[test]
    fn collect_anchors_rows_across_wrapped_blanks_and_grapheme_clusters() {
        let rows = vec![
            "12345678901234567890".to_owned(),
            "                    ".to_owned(),
            "https://example.invalid/after-wrap".to_owned(),
        ];
        let meta = ViewportLinkMeta {
            wrapped: vec![true, false, false],
            osc8: Vec::new(),
        };
        let found = collect(&rows, meta, 20);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].spans[0].row, 2);

        let emoji_rows = vec![
            "👍🏽👍🏽👍🏽👍🏽👍🏽👍🏽".to_owned(),
            "https://example.invalid/after-emoji".to_owned(),
        ];
        let meta = ViewportLinkMeta {
            wrapped: vec![false, false],
            osc8: Vec::new(),
        };
        let found = collect(&emoji_rows, meta, 16);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].spans[0].row, 1);
    }

    #[test]
    fn wrapped_links_produce_spans_on_every_row() {
        let wrapped = "12345678901234 https://example.invalid/long";
        let found = visible_links(wrapped, 20);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].target, "https://example.invalid/long");
        assert_eq!(
            found[0].spans,
            vec![
                LinkSpan {
                    row: 0,
                    col: 15,
                    len: 5,
                },
                LinkSpan {
                    row: 1,
                    col: 0,
                    len: 20,
                },
                LinkSpan {
                    row: 2,
                    col: 0,
                    len: 3,
                },
            ]
        );
        assert!(found[0].contains(0, 19));
        assert!(found[0].contains(1, 0));
        assert!(found[0].contains(2, 2));
        assert!(!found[0].contains(2, 3));
    }

    #[test]
    fn osc8_links_take_precedence_and_keep_hyperlink_kind() {
        let rows = vec!["https://visible.invalid/x".to_owned()];
        let meta = ViewportLinkMeta {
            wrapped: vec![false],
            osc8: vec![Osc8Link {
                url: "https://actual.invalid/osc8".into(),
                spans: vec![Osc8Span {
                    row: 0,
                    col: 0,
                    len: 25,
                }],
            }],
        };
        let found = collect(&rows, meta, 80);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].target, "https://actual.invalid/osc8");
        assert_eq!(found[0].kind, LinkKind::Hyperlink);
    }

    #[test]
    fn policy_refuses_bidi_characters_and_osc8_scripts() {
        let bidi = "https://example.invalid/\u{202E}gpj.exe";
        let found = visible_links(bidi, 80);
        assert_eq!(found.len(), 1);
        assert_eq!(
            links::policy(&found[0].target, Some(Path::new("/home/tester"))),
            Err(Refusal::Characters)
        );

        let script = FileFacts {
            exists: true,
            script: true,
            ..FileFacts::default()
        };
        assert_eq!(
            links::file_check(script, LinkKind::Hyperlink),
            Err(Refusal::Script)
        );
        let text = links::file_check(script, LinkKind::Text);
        assert_eq!(
            text,
            if cfg!(windows) {
                Err(Refusal::Script)
            } else {
                Ok(())
            }
        );
    }

    #[test]
    fn skips_non_links_and_trims_quotes_and_unpaired_brackets() {
        assert!(visible_links("https:// nothing a/b/c // comment / alone", 80).is_empty());
        let found: Vec<_> = visible_links(
            "(<https://example.invalid/wiki/A_(b)>), '/tmp/run.sh:9'",
            120,
        )
        .into_iter()
        .map(|l| (l.target, l.display))
        .collect();
        assert_eq!(
            found,
            vec![
                (
                    "https://example.invalid/wiki/A_(b)".into(),
                    "https://example.invalid/wiki/A_(b)".into(),
                ),
                ("/tmp/run.sh".into(), "/tmp/run.sh:9".into()),
            ]
        );
    }
}
