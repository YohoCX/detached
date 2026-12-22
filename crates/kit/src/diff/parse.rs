// Moved from gpui-component 0.9.0, `diff/parser.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! The hunks of a unified diff.

use std::fmt;

use super::{
    Side,
    file::{Hunk, Pair, Text},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// In the patch, from 1.
    pub line: usize,
    pub message: &'static str,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Line {} of the patch: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

type Parsed = (Vec<Hunk>, Vec<Pair>, [Text; 2]);

pub(super) fn parse(patch: &str) -> Result<Parsed, ParseError> {
    let mut reader = Reader {
        lines: patch.split_terminator('\n').collect(),
        next: [1, 1],
        ..Default::default()
    };
    let is_patch = |line: &&str| ["diff ", "--- ", "@@"].iter().any(|p| line.starts_with(p));
    if !patch.trim().is_empty() && !reader.lines.iter().any(is_patch) {
        return Err(reader.error("this is no patch"));
    }
    while let Some(&line) = reader.lines.get(reader.at) {
        let is_change = line.starts_with(['+', '-', ' ']) && !line.starts_with("--- ");
        if line.starts_with("@@@") {
            return Err(reader.error("a merge's combined diff is not supported"));
        } else if line.starts_with("@@ ") {
            reader.hunk()?;
            continue;
        } else if !reader.hunks.is_empty() && is_change {
            return Err(reader.error("more lines than the hunk says"));
        } else if !reader.hunks.is_empty() && ["diff ", "--- "].iter().any(|p| line.starts_with(p))
        {
            return Err(reader.error("the patch has more than one file"));
        }
        reader.at += 1;
    }
    Ok((reader.hunks, reader.pairs, reader.texts))
}

#[derive(Default)]
struct Reader<'a> {
    lines: Vec<&'a str>,
    at: usize,
    hunks: Vec<Hunk>,
    pairs: Vec<Pair>,
    texts: [Text; 2],
    /// The number of the next line of each side.
    next: [usize; 2],
    /// Changed lines still without their pairs.
    changed: [Vec<usize>; 2],
}

impl Reader<'_> {
    fn error(&self, message: &'static str) -> ParseError {
        ParseError {
            line: self.at + 1,
            message,
        }
    }

    fn hunk(&mut self) -> Result<(), ParseError> {
        let header = header(self.lines[self.at]);
        let sides = header.ok_or_else(|| self.error("a hunk's header is broken"))?;
        // A side without lines names the line before its place.
        let first = sides.map(|(start, count)| start + usize::from(count == 0));
        if first[0] < self.next[0] || first[1] < self.next[1] {
            return Err(self.error("hunks overlap or are out of order"));
        }
        let hidden = first[0] - self.next[0];
        let start = self.pairs.len();
        self.next = first;
        self.at += 1;
        self.body(sides.map(|(_, count)| count))?;
        self.pair_changed();
        self.hunks.push(Hunk {
            pairs: start..self.pairs.len(),
            hidden,
        });
        Ok(())
    }

    /// Reads as many lines of each side as `left` says.
    fn body(&mut self, mut left: [usize; 2]) -> Result<(), ParseError> {
        let mut last: &[Side] = &[];
        while let Some(&line) = self.lines.get(self.at) {
            if line.starts_with('\\') {
                for side in last {
                    self.texts[*side as usize].drop_last_newline();
                }
                last = &[];
                self.at += 1;
                continue;
            }
            if left == [0, 0] {
                return Ok(());
            }
            let (sides, text): (&[Side], _) = match line.as_bytes().first() {
                Some(b' ') => (&[Side::Old, Side::New], &line[1..]),
                // Editors and mail strip the space of an empty line.
                None => (&[Side::Old, Side::New], ""),
                Some(b'-') => (&[Side::Old], &line[1..]),
                Some(b'+') => (&[Side::New], &line[1..]),
                _ => break,
            };
            if sides.len() == 2 {
                self.pair_changed();
            }
            for &side in sides {
                let ix = side as usize;
                if left[ix] == 0 || self.texts[ix].is_ended() {
                    return Err(self.error("more lines than the hunk says"));
                }
                left[ix] -= 1;
                self.changed[ix].push(self.texts[ix].push(self.next[ix], text));
                self.next[ix] += 1;
            }
            if let [_, _] = sides {
                let [old, new] = self.changed.each_mut().map(Vec::pop);
                let changed = false;
                self.pairs.push(Pair { old, new, changed });
            }
            last = sides;
            self.at += 1;
        }
        match left {
            [0, 0] => Ok(()),
            _ => Err(self.error("the hunk ends early")),
        }
    }

    fn pair_changed(&mut self) {
        let [old, new] = std::mem::take(&mut self.changed);
        for ix in 0..old.len().max(new.len()) {
            self.pairs.push(Pair {
                old: old.get(ix).copied(),
                new: new.get(ix).copied(),
                changed: true,
            });
        }
    }
}

/// The start and the count of each side in `@@ -1,2 +3,4 @@`; a count of one is left out.
fn header(line: &str) -> Option<[(usize, usize); 2]> {
    let mut parts = line.split(' ').skip(1);
    let mut side = |sign| {
        let range = parts.next()?.strip_prefix(sign)?;
        let (start, count) = range.split_once(',').unwrap_or((range, "1"));
        let number = |n: &str| n.parse::<u32>().ok().map(|n| n as usize);
        Some((number(start)?, number(count)?))
    };
    let sides = [side('-')?, side('+')?];
    (parts.next() == Some("@@")).then_some(sides)
}
