// Moved from gpui-component 0.9.0, `highlighter/highlighter.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! A language's grammar with its compiled queries, and one parse with it.

use std::{
    ops::ControlFlow,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use gpui_kit::base::input::Rope;
use tree_sitter::{Node, ParseOptions, Parser, Query, Range, Tree};

use super::Language;

pub struct Grammar {
    language: tree_sitter::Language,
    pub highlights: Query,
    pub injections: Option<Injections>,
}

pub struct Injections {
    pub query: Query,
    pub content: Option<u32>,
    pub language: Option<u32>,
}

/// How long a parse may go on.
pub enum Pace<'a> {
    /// On the UI thread: until then, and with no grammar that is still to compile.
    Until(Instant),
    /// Off it: until nobody wants the result.
    Unless(&'a AtomicBool),
}

impl Pace<'_> {
    pub fn is_over(&self) -> bool {
        match self {
            Self::Until(end) => Instant::now() > *end,
            Self::Unless(cancelled) => cancelled.load(Ordering::Relaxed),
        }
    }

    pub fn allows(&self, language: &Language) -> bool {
        matches!(self, Self::Unless(_)) || language.is_ready()
    }
}

impl Language {
    pub(super) fn is_ready(&self) -> bool {
        self.source.is_none() || self.grammar.get().is_some()
    }

    /// Compiles the queries at the first call, which can take tens of milliseconds.
    pub(super) fn grammar(&self) -> Option<&Grammar> {
        let source = self.source.as_ref()?;
        self.grammar
            .get_or_init(|| {
                let language = tree_sitter::Language::new(source.parser);
                let highlights = Query::new(&language, source.highlights).ok()?;
                let injections = Query::new(&language, source.injections).ok()?;
                Some(Grammar {
                    highlights,
                    injections: (injections.pattern_count() > 0).then(|| Injections {
                        content: injections.capture_index_for_name("injection.content"),
                        language: injections.capture_index_for_name("injection.language"),
                        query: injections,
                    }),
                    language,
                })
            })
            .as_ref()
    }
}

impl Grammar {
    /// The tree of `text`, or of the given ranges of it, reusing `old` where nothing changed.
    pub fn parse(
        &self,
        text: &Rope,
        ranges: &[Range],
        old: Option<&Tree>,
        pace: &Pace,
    ) -> Option<Tree> {
        let mut parser = Parser::new();
        parser.set_language(&self.language).ok()?;
        parser.set_included_ranges(ranges).ok()?;
        let mut progress = |_: &tree_sitter::ParseState| match pace.is_over() {
            true => ControlFlow::Break(()),
            false => ControlFlow::Continue(()),
        };
        parser.parse_with_options(
            &mut |at, _| bytes_from(text, at),
            old,
            Some(ParseOptions::new().progress_callback(&mut progress)),
        )
    }
}

/// Bytes and not a `str`: an old tree can ask from inside a character, and a panic in tree-sitter's
/// callback aborts the process.
pub fn bytes_from(text: &Rope, at: usize) -> &[u8] {
    if at >= text.len() {
        return &[];
    }
    let (chunk, start) = text.chunk(at);
    &chunk.as_bytes()[at - start..]
}

/// What the queries' predicates read of a node.
pub fn node_text<'a>(text: &'a Rope) -> impl FnMut(Node) -> NodeBytes<'a> {
    move |node| NodeBytes {
        text,
        at: node.start_byte(),
        end: node.end_byte(),
    }
}

pub struct NodeBytes<'a> {
    text: &'a Rope,
    at: usize,
    end: usize,
}

impl<'a> Iterator for NodeBytes<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = bytes_from(self.text, self.at);
        let bytes = &bytes[..bytes.len().min(self.end.saturating_sub(self.at))];
        self.at += bytes.len();
        (!bytes.is_empty()).then_some(bytes)
    }
}
