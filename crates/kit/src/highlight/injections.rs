// Moved from gpui-component 0.9.0, `highlighter/highlighter.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! Other languages inside a text: a fence in Markdown, a script in HTML, a macro in Rust.

use std::{collections::HashMap, ops};

use gpui_kit::base::input::Rope;
use tree_sitter::{InputEdit, QueryCursor, QueryMatch, Range, StreamingIterator, Tree};

use super::{
    Language,
    grammar::{Injections, Pace, node_text},
};

const MAX_RANGES: usize = 4096;
const MAX_BYTES: usize = 512 * 1024;
const MAX_NAME_BYTES: usize = 64;
/// Layers with a tree of their own; the text of later ones keeps the host's colors.
pub(super) const MAX_LAYERS: usize = 512;

#[derive(Clone)]
pub(super) struct Layer {
    pub language: &'static Language,
    pub tree: Tree,
    pub bytes: ops::Range<usize>,
    part: Part,
}

/// What one layer is to parse.
#[derive(Clone)]
pub(super) struct Part {
    pub ranges: Vec<Range>,
    /// One tree over the ranges of every match, as the pieces of HTML between PHP blocks need.
    combined: bool,
}

impl Layer {
    pub fn edit(&mut self, edit: &InputEdit) {
        self.tree.edit(edit);
        for range in &mut self.part.ranges {
            edit.edit_range(range);
        }
        self.bytes = bounds(&self.part.ranges);
    }

    #[cfg(test)]
    pub fn ranges(&self) -> &[Range] {
        &self.part.ranges
    }
}

/// The layers of `text` in the order they start, reusing the trees of `old`; None when `pace` ran out.
pub(super) fn layers(
    injections: &Injections,
    tree: &Tree,
    text: &Rope,
    old: &[Layer],
    pace: &Pace,
) -> Option<Vec<Layer>> {
    let mut reusable: HashMap<_, _> = old
        .iter()
        .map(|layer| (key(layer.language, &layer.part), &layer.tree))
        .collect();
    let mut layers = Vec::new();
    for (language, part) in parts(injections, tree, text, pace)? {
        if !pace.allows(language) {
            return None;
        }
        let Some(grammar) = language.grammar() else {
            continue;
        };
        let old = reusable.remove(&key(language, &part));
        let Some(tree) = grammar.parse(text, &part.ranges, old, pace) else {
            if pace.is_over() {
                return None;
            }
            continue;
        };
        layers.push(Layer {
            language,
            tree,
            bytes: bounds(&part.ranges),
            part,
        });
    }
    layers.sort_by_key(|layer| layer.bytes.start);
    Some(layers)
}

type Key = (&'static str, Option<(usize, usize)>);

/// A layer of its own is the same while its place is; a combined one, for as long as there is one.
fn key(language: &'static Language, part: &Part) -> Key {
    let bytes = bounds(&part.ranges);
    (
        language.name,
        (!part.combined).then_some((bytes.start, bytes.end)),
    )
}

fn parts(
    injections: &Injections,
    tree: &Tree,
    text: &Rope,
    pace: &Pace,
) -> Option<Vec<(&'static Language, Part)>> {
    let mut parts = Vec::new();
    let mut joined: Vec<(&'static Language, Vec<Range>)> = Vec::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&injections.query, tree.root_node(), node_text(text));
    while let Some(found) = matches.next() {
        if pace.is_over() {
            return None;
        }
        let Some((language, all)) = injected(injections, found, text) else {
            continue;
        };
        let mut ranges: Vec<_> = found
            .captures
            .iter()
            .filter(|capture| Some(capture.index) == injections.content)
            .map(|capture| capture.node.range())
            .filter(|range| language.name != "markdown_inline" || has_inline(text, range))
            .collect();
        if ranges.is_empty() {
            continue;
        }
        if all {
            match joined.iter_mut().find(|(l, _)| *l == language) {
                Some((_, all)) => all.extend(ranges),
                None => joined.push((language, ranges)),
            }
        } else if parts.len() < MAX_LAYERS && within_limits(&ranges) == ranges.len() {
            ranges.sort_unstable_by_key(|r| (r.start_byte, r.end_byte));
            let combined = false;
            parts.push((language, Part { ranges, combined }));
        }
    }
    for (language, mut ranges) in joined {
        ranges.sort_unstable_by_key(|r| (r.start_byte, r.end_byte));
        if language.name == "markdown_inline" {
            ranges = with_gaps(ranges);
        }
        ranges.truncate(within_limits(&ranges));
        if !ranges.is_empty() {
            let combined = true;
            parts.push((language, Part { ranges, combined }));
        }
    }
    Some(parts)
}

/// The language a match names and whether its ranges join those of the other matches.
fn injected(
    injections: &Injections,
    found: &QueryMatch,
    text: &Rope,
) -> Option<(&'static Language, bool)> {
    let settings = injections.query.property_settings(found.pattern_index);
    let set = |key: &str| settings.iter().find(|s| s.key.as_ref() == key);
    let language = match set("injection.language") {
        Some(setting) => Language::of_tag(setting.value.as_deref()?)?,
        None => {
            let named = |c: &&tree_sitter::QueryCapture| Some(c.index) == injections.language;
            let capture = found.captures.iter().find(named)?;
            Language::of_tag(&name_at(text, capture.node.byte_range())?)?
        }
    };
    Some((language, set("injection.combined").is_some()))
}

/// None for what is too long to be a name, or cut off a character by an old tree.
pub(super) fn name_at(text: &Rope, bytes: ops::Range<usize>) -> Option<String> {
    let is_name = bytes.end <= text.len()
        && bytes.len() <= MAX_NAME_BYTES
        && text.is_char_boundary(bytes.start)
        && text.is_char_boundary(bytes.end);
    is_name.then(|| text.slice(bytes).to_string().trim().to_owned())
}

/// Whether anything in the range can start what the inline query colors, so prose is not parsed
/// again. Keep the bytes in step with `languages/markdown_inline/highlights.scm`.
pub(super) fn has_inline(text: &Rope, range: &Range) -> bool {
    let mut at = range.start_byte;
    let end = range.end_byte.min(text.len());
    while at < end {
        let bytes = super::grammar::bytes_from(text, at);
        let bytes = &bytes[..bytes.len().min(end - at)];
        if bytes.iter().any(|b| b"*_`[]()<>!~$".contains(b)) {
            return true;
        }
        at += bytes.len();
    }
    false
}

/// Keeps the text between inline ranges, or a backtick closing one list item would pair with the
/// one opening the next.
fn with_gaps(ranges: Vec<Range>) -> Vec<Range> {
    let mut all: Vec<Range> = Vec::with_capacity(ranges.len() * 2);
    for range in ranges {
        if let Some(last) = all.last()
            && last.end_byte < range.start_byte
        {
            all.push(Range {
                start_byte: last.end_byte,
                end_byte: range.start_byte,
                start_point: last.end_point,
                end_point: range.start_point,
            });
        }
        all.push(range);
    }
    all
}

/// How many of the ranges we take.
fn within_limits(ranges: &[Range]) -> usize {
    let mut bytes = 0;
    ranges
        .iter()
        .take(MAX_RANGES)
        .take_while(|range| {
            bytes += range.end_byte.saturating_sub(range.start_byte);
            bytes <= MAX_BYTES
        })
        .count()
}

fn bounds(ranges: &[Range]) -> ops::Range<usize> {
    let start = ranges.first().map_or(0, |range| range.start_byte);
    start..ranges.last().map_or(start, |range| range.end_byte)
}
