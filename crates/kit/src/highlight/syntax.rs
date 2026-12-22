// Moved from gpui-component 0.9.0, `highlighter/highlighter.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! A text and the trees its grammars made of it.

use std::{
    ops::Range,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use gpui_kit::base::input::{HighlightStyleResolver, Rope};
use tree_sitter::{InputEdit, Query, QueryCursor, StreamingIterator, Tree};

use super::{
    Language, Styles, flatten,
    grammar::{Pace, node_text},
    injections::{Layer, layers},
};

/// What a parse may take of the UI thread.
pub(super) const AT_ONCE: Duration = Duration::from_millis(2);

/// A named part of a text.
pub(crate) type Capture = (Range<usize>, &'static str);

#[derive(Clone)]
pub struct Syntax {
    pub language: &'static Language,
    pub(super) text: Rope,
    pub(super) tree: Option<Tree>,
    pub(super) layers: Vec<Layer>,
}

impl Syntax {
    pub fn new(language: &'static Language) -> Self {
        Self {
            language,
            text: Rope::new(),
            tree: None,
            layers: Vec::new(),
        }
    }

    /// Parses all of `text`, so not for the UI thread.
    pub fn of(language: &'static Language, text: &str) -> Self {
        let mut syntax = Self::new(language);
        syntax.text = Rope::from_str(text);
        let parsed = syntax.parsed(&Pace::Unless(&AtomicBool::new(false)));
        parsed.unwrap_or(syntax)
    }

    /// As `of`, for the UI thread: None when it takes longer than a frame can spare.
    pub fn at_once(language: &'static Language, text: &str) -> Option<Self> {
        let mut syntax = Self::new(language);
        syntax.text = Rope::from_str(text);
        syntax.parsed(&Pace::Until(Instant::now() + AT_ONCE))
    }

    /// Moves the trees along with the edits that led to `text`. They are old until the next parse,
    /// and good enough to draw with.
    pub(super) fn edit(&mut self, edits: &[InputEdit], text: &Rope) {
        for edit in edits {
            if let Some(tree) = &mut self.tree {
                tree.edit(edit);
            }
            self.layers.iter_mut().for_each(|layer| layer.edit(edit));
        }
        self.text = text.clone();
    }

    /// The same text with fresh trees; None when `pace` ran out.
    pub(super) fn parsed(&self, pace: &Pace) -> Option<Self> {
        if !pace.allows(self.language) {
            return None;
        }
        let Some(grammar) = self.language.grammar() else {
            return Some(self.clone());
        };
        let tree = grammar.parse(&self.text, &[], self.tree.as_ref(), pace)?;
        let layers = match &grammar.injections {
            Some(injections) => layers(injections, &tree, &self.text, &self.layers, pace)?,
            None => Vec::new(),
        };
        Some(Self {
            tree: Some(tree),
            layers,
            ..self.clone()
        })
    }

    /// Runs that cover `range`, each with its style.
    pub fn styles(&self, range: Range<usize>, colors: &dyn HighlightStyleResolver) -> Styles {
        let styles = self.captures(range.clone()).into_iter();
        let styles = styles.filter_map(|(part, name)| {
            // An old tree can end a part inside a character, which text shaping does not survive.
            let start = self
                .text
                .floor_char_boundary(part.start.min(self.text.len()));
            let end = self.text.ceil_char_boundary(part.end.min(self.text.len()));
            let part = start.max(range.start)..end.min(range.end);
            Some((part, colors.style(name)?))
        });
        flatten(range.clone(), styles.collect())
    }

    /// The named parts in `range`, each on top of those before it: first by their start, then those
    /// of an injected language, which knows its text better than the host.
    pub(crate) fn captures(&self, range: Range<usize>) -> Vec<Capture> {
        let mut captures = Vec::new();
        if let (Some(grammar), Some(tree)) = (self.language.grammar.get(), &self.tree)
            && let Some(grammar) = grammar
        {
            capture(&grammar.highlights, tree, &self.text, &range, &mut captures);
        }
        for layer in &self.layers {
            if layer.bytes.end > range.start
                && layer.bytes.start < range.end
                && let Some(grammar) = layer.language.grammar()
            {
                capture(
                    &grammar.highlights,
                    &layer.tree,
                    &self.text,
                    &range,
                    &mut captures,
                );
            }
        }
        captures.sort_by_key(|(bytes, _)| bytes.start);
        captures
    }
}

fn capture(
    query: &'static Query,
    tree: &Tree,
    text: &Rope,
    range: &Range<usize>,
    captures: &mut Vec<Capture>,
) {
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(range.clone());
    let mut matches = cursor.matches(query, tree.root_node(), node_text(text));
    while let Some(found) = matches.next() {
        for part in found.captures {
            let bytes = part.node.byte_range();
            // Of several names for one part the first is the most exact.
            if captures.last().is_none_or(|(last, _)| *last != bytes) {
                captures.push((bytes, query.capture_names()[part.index as usize]));
            }
        }
    }
}
