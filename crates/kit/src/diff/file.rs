// Moved from gpui-component 0.9.0, `diff/document.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! The two texts of a patch and how their lines pair up.

use std::{ops::Range, sync::Arc};

use gpui_kit::SharedString;
use unicode_width::UnicodeWidthStr;

use super::{Line, Side, parse::ParseError};
use crate::highlight::Language;

const TAB: usize = 4;
/// Longer lines are drawn cut, so shaping stays off multi-megabyte lines.
pub(super) const DRAW_LIMIT: usize = 4_000;

/// Cheap to clone.
#[derive(Clone)]
pub struct File(pub(super) Arc<Parts>);

pub(super) struct Parts {
    pub language: &'static Language,
    pub hunks: Vec<Hunk>,
    pub pairs: Vec<Pair>,
    pub has_changes: bool,
    /// What the longest line shows, to know the width before every line is drawn.
    pub widest: SharedString,
    sides: [Text; 2],
}

/// A run of lines the patch has, and how many it left out before them.
#[derive(Debug, PartialEq)]
pub(super) struct Hunk {
    pub pairs: Range<usize>,
    pub hidden: usize,
}

/// Lines beside each other, by their index in each side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pair {
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub changed: bool,
}

impl Pair {
    pub fn on(&self, side: Side) -> Option<usize> {
        match side {
            Side::Old => self.old,
            Side::New => self.new,
        }
    }
}

impl File {
    /// Reads a patch of one file, as Git writes it. A long one takes a while, so not on the UI
    /// thread.
    pub fn parse(patch: &str, language: &'static Language) -> Result<Self, ParseError> {
        let (hunks, pairs, sides) = super::parse::parse(patch)?;
        Ok(Self::new(language, hunks, pairs, sides))
    }

    /// A text without changes, the same on both sides.
    pub fn unchanged(text: &str, language: &'static Language) -> Self {
        let sides = [text; 2].map(Text::of);
        let count = sides[0].lines.len();
        let pair = |ix| Pair {
            old: Some(ix),
            new: Some(ix),
            changed: false,
        };
        let hunk = Hunk {
            pairs: 0..count,
            hidden: 0,
        };
        Self::new(language, vec![hunk], (0..count).map(pair).collect(), sides)
    }

    fn new(
        language: &'static Language,
        hunks: Vec<Hunk>,
        pairs: Vec<Pair>,
        sides: [Text; 2],
    ) -> Self {
        let lines = sides.iter().flat_map(|side| &side.lines);
        let widest = lines.max_by_key(|line| line.drawn().0.width());
        Self(Arc::new(Parts {
            language,
            has_changes: pairs.iter().any(|pair| pair.changed),
            widest: widest
                .map(|line| line.drawn().0.clone())
                .unwrap_or_default(),
            hunks,
            pairs,
            sides,
        }))
    }

    /// Whether there is no line to show, as for a rename or an empty file.
    pub fn is_empty(&self) -> bool {
        self.0.pairs.is_empty()
    }

    pub(super) fn side(&self, side: Side) -> &Text {
        &self.0.sides[side as usize]
    }

    pub(super) fn line(&self, side: Side, ix: usize) -> &SourceLine {
        &self.side(side).lines[ix]
    }

    pub(super) fn at(&self, side: Side, ix: usize) -> Line {
        Line::new(side, self.line(side, ix).number)
    }

    /// The index of a line, or of the next one the patch has.
    pub(super) fn index(&self, line: Line) -> Option<usize> {
        let lines = &self.side(line.side).lines;
        let ix = lines.partition_point(|l| l.number < line.number);
        Some(ix.min(lines.len().checked_sub(1)?))
    }

    /// How many digits the longest line number has.
    pub(super) fn digits(&self) -> usize {
        let last = |side: &Text| side.lines.last().map_or(1, |line| line.number);
        let widest = self.0.sides.iter().map(last).max().unwrap_or(1);
        widest.ilog10() as usize + 1
    }

    /// What to say under a line about how it ends: that no newline does, or which one when the line
    /// changed in nothing else.
    pub(super) fn ending(
        &self,
        side: Side,
        ix: usize,
        other: Option<usize>,
    ) -> Option<&'static str> {
        let text = |side: Side, ix: usize| {
            let line = self.line(side, ix);
            let source = &self.side(side).source;
            (
                &source[line.bytes.clone()],
                &source[line.bytes.end..line.end],
            )
        };
        let (line, ending) = text(side, ix);
        let only_ending = other
            .map(|ix| text(side.other(), ix))
            .is_some_and(|(other, end)| other == line && !end.is_empty() && end != ending);
        match ending {
            "" => Some("No newline at the end"),
            "\r\n" if only_ending => Some("Ends with CRLF"),
            _ if only_ending => Some("Ends with LF"),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Text {
    pub source: String,
    pub lines: Vec<SourceLine>,
}

#[derive(Debug)]
pub(super) struct SourceLine {
    pub number: usize,
    /// In the source, without the line's ending.
    pub bytes: Range<usize>,
    /// Where the next line starts.
    pub end: usize,
    /// The text with its tabs as spaces.
    pub shown: SharedString,
    /// Cut text with "…" and its cut byte offset in `shown` when longer than `DRAW_LIMIT`.
    drawn: Option<Box<(SharedString, usize)>>,
    /// Where each tab is in the line, and where its spaces end in `shown`.
    tabs: Vec<(usize, usize)>,
}

impl Text {
    fn of(source: &str) -> Self {
        let mut text = Self::default();
        for (ix, line) in source.split_terminator('\n').enumerate() {
            text.push(ix + 1, line);
        }
        if !source.ends_with('\n') {
            text.drop_last_newline();
        }
        text
    }

    pub fn push(&mut self, number: usize, line: &str) -> usize {
        let start = self.source.len();
        self.source.push_str(line);
        self.source.push('\n');
        let text = line.strip_suffix('\r').unwrap_or(line);
        let (shown, tabs) = without_tabs(text);
        let drawn = (shown.len() > DRAW_LIMIT).then(|| {
            let cut = shown.floor_char_boundary(DRAW_LIMIT);
            let mut out = String::with_capacity(cut + '…'.len_utf8());
            out.push_str(&shown[..cut]);
            out.push('…');
            Box::new((out.into(), cut))
        });
        self.lines.push(SourceLine {
            number,
            bytes: start..start + text.len(),
            end: self.source.len(),
            shown,
            drawn,
            tabs,
        });
        self.lines.len() - 1
    }

    pub fn drop_last_newline(&mut self) {
        if let Some(line) = self.lines.last_mut() {
            self.source.pop();
            line.end -= 1;
        }
    }

    pub fn is_ended(&self) -> bool {
        !self.source.is_empty() && !self.source.ends_with('\n')
    }
}

fn without_tabs(text: &str) -> (SharedString, Vec<(usize, usize)>) {
    let (mut shown, mut tabs, mut column) = (String::with_capacity(text.len()), Vec::new(), 0);
    for (ix, c) in text.char_indices() {
        if c == '\t' {
            let spaces = TAB - column % TAB;
            shown.extend(std::iter::repeat_n(' ', spaces));
            tabs.push((ix, shown.len()));
            column += spaces;
        } else {
            shown.push(c);
            column += 1;
        }
    }
    (shown.into(), tabs)
}

impl SourceLine {
    /// Text as drawn, and its cut byte offset in `shown` if truncated.
    pub fn drawn(&self) -> (&SharedString, Option<usize>) {
        match &self.drawn {
            Some(drawn) => (&drawn.0, Some(drawn.1)),
            None => (&self.shown, None),
        }
    }

    /// Where bytes of the line are in what is shown.
    pub fn shown(&self, bytes: Range<usize>) -> Range<usize> {
        let at = |byte: usize| match self.tabs.partition_point(|(tab, _)| *tab < byte) {
            0 => byte,
            before => {
                let (tab, end) = self.tabs[before - 1];
                end + byte - tab - 1
            }
        };
        at(bytes.start)..at(bytes.end)
    }

    /// The byte of the line that `shown` has at `at`; a tab for each of its spaces.
    pub fn byte(&self, at: usize) -> usize {
        let before = self.tabs.partition_point(|(_, end)| *end <= at);
        let byte = match before.checked_sub(1).map(|ix| self.tabs[ix]) {
            Some((tab, end)) => tab + 1 + at - end,
            None => at,
        };
        self.tabs
            .get(before)
            .map_or(byte, |(tab, _)| byte.min(*tab))
    }
}
