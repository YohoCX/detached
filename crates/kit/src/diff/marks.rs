// Moved from gpui-component 0.9.0, `diff/presentation.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! What takes too long for the UI thread: the names of a file's parts and the words that changed.

use std::ops::Range;

use similar::{ChangeTag, TextDiff};

use super::{File, Side, file::SourceLine};
use crate::highlight::{Capture, Syntax};

/// A longer line stays plain.
const MAX_LINE: usize = 1000;
/// Above either cap a side skips syntax highlighting and huge diffs skip word diffing.
const MAX_SYNTAX_BYTES: usize = 512 * 1024;
const MAX_SYNTAX_LINES: usize = 20_000;
/// Lines with less in common are changed as a whole.
const MIN_SIMILARITY: f32 = 0.25;

type PerLine<T> = [Vec<Vec<T>>; 2];

/// By line, in places of what the line shows.
pub(super) struct Marks {
    pub parts: PerLine<Capture>,
    pub words: PerLine<Range<usize>>,
}

impl Marks {
    pub fn of(file: &File) -> Self {
        Self {
            parts: [Side::Old, Side::New].map(|side| parts(file, side)),
            words: words(file),
        }
    }
}

/// Each hunk is parsed for itself, so what one leaves open does not color the next.
fn parts(file: &File, side: Side) -> Vec<Vec<Capture>> {
    let text = file.side(side);
    let mut parts = vec![Vec::new(); text.lines.len()];
    if text.source.len() > MAX_SYNTAX_BYTES || text.lines.len() > MAX_SYNTAX_LINES {
        return parts;
    }
    for hunk in &file.0.hunks {
        let pairs = &file.0.pairs[hunk.pairs.clone()];
        let first = pairs.iter().find_map(|pair| pair.on(side));
        let last = pairs.iter().rev().find_map(|pair| pair.on(side));
        let (Some(first), Some(last)) = (first, last) else {
            continue;
        };
        if !text.lines[first..=last]
            .iter()
            .any(|line| line.bytes.len() <= MAX_LINE)
        {
            continue;
        }
        let start = text.lines[first].bytes.start;
        let source = &text.source[start..text.lines[last].end];
        let syntax = Syntax::of(file.0.language, source);
        for (bytes, name) in syntax.captures(0..source.len()) {
            let bytes = bytes.start + start..bytes.end + start;
            let from = first + text.lines[first..=last].partition_point(|l| l.end <= bytes.start);
            for ix in from..=last {
                let line = &text.lines[ix];
                if line.bytes.start >= bytes.end {
                    break;
                }
                if let Some(shown) = shown(line, &bytes) {
                    parts[ix].push((shown, name));
                }
            }
        }
    }
    parts
}

fn shown(line: &SourceLine, bytes: &Range<usize>) -> Option<Range<usize>> {
    let start = bytes.start.max(line.bytes.start);
    let end = bytes.end.min(line.bytes.end);
    let is_marked = start < end && line.bytes.len() <= MAX_LINE;
    is_marked.then(|| line.shown(start - line.bytes.start..end - line.bytes.start))
}

fn words(file: &File) -> PerLine<Range<usize>> {
    let mut words =
        [Side::Old, Side::New].map(|side| vec![Vec::new(); file.side(side).lines.len()]);
    if file.0.pairs.iter().filter(|pair| pair.changed).count() > MAX_SYNTAX_LINES {
        return words;
    }
    for pair in file.0.pairs.iter().filter(|pair| pair.changed) {
        if let (Some(old_ix), Some(new_ix)) = (pair.old, pair.new) {
            let old = &file.line(Side::Old, old_ix).shown;
            let new = &file.line(Side::New, new_ix).shown;
            if old.len() <= MAX_LINE && new.len() <= MAX_LINE {
                [words[0][old_ix], words[1][new_ix]] = changed_words(old, new);
            }
        }
    }
    words
}

pub(super) fn changed_words(old: &str, new: &str) -> [Vec<Range<usize>>; 2] {
    let diff = TextDiff::from_unicode_words(old, new);
    let mut runs = [Vec::new(), Vec::new()];
    if diff.ratio() < MIN_SIMILARITY {
        return runs;
    }
    let mut at = [0, 0];
    for change in diff.iter_all_changes() {
        for (side, other) in [(0, ChangeTag::Insert), (1, ChangeTag::Delete)] {
            if change.tag() == other {
                continue;
            }
            let run = at[side]..at[side] + change.value().len();
            at[side] = run.end;
            if change.tag() != ChangeTag::Equal {
                push(&mut runs[side], run, [old, new][side]);
            }
        }
    }
    runs
}

/// Joins runs with only spaces between them.
fn push(runs: &mut Vec<Range<usize>>, run: Range<usize>, text: &str) {
    match runs.last_mut() {
        Some(last) if text[last.end..run.start].trim().is_empty() => last.end = run.end,
        _ => runs.push(run),
    }
}
