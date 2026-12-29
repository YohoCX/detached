//! A table with more columns than its place has room for: it keeps its words whole and scrolls
//! sideways.

use gpui_kit::base::markdown_ast::{Node, Table};
use gpui_kit::base::{MarkdownNode, MarkdownParseContext, Scrollbar, TestSupportExt};
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div,
};

use super::quote::{Defs, clean_blocks, clean_inline, inner};
use super::{Markdown, acts};
use crate::controls::copy;
use crate::tokens::width;

/// A table as wide as so many letters fits a narrow window, and stays a part of the text.
const FITS: usize = 40;
/// A longer word may break, or an address would take the whole table.
const WORD: usize = 48;
/// The room at the sides of a cell, in letters.
const SIDES: usize = 4;

struct Wide {
    start: usize,
    source: String,
    letters: usize,
}

pub(super) fn block(node: &Node, cx: &MarkdownParseContext) -> Option<MarkdownNode> {
    let (Node::Table(table), Some(at)) = (node, node.position()) else {
        return None;
    };
    let source = cx.source().get(at.start.offset..at.end.offset)?;
    let letters = letters(table);
    (letters > FITS).then(|| {
        let start = cx.offset() + at.start.offset;
        let source = source.lines().map(str::trim).collect::<Vec<_>>().join("\n");
        let text = clean_blocks(std::slice::from_ref(node), &Defs::new());
        MarkdownNode::new(
            "table",
            Wide {
                start,
                source,
                letters,
            },
        )
        .text(text)
    })
}

/// The least it can be wide with every word whole. The text view narrows the widest columns alone,
/// all of them to one width, which is then that of the longest word.
fn letters(table: &Table) -> usize {
    let mut columns: Vec<usize> = Vec::new();
    let mut longest = 0;
    for row in &table.children {
        for (n, cell) in inner(row).iter().enumerate() {
            let text = clean_inline(inner(cell), &Defs::new());
            let words = text.split_inclusive([' ', '/', '-']);
            longest = words
                .map(|w| w.trim().chars().count())
                .fold(longest, usize::max);
            columns.resize(columns.len().max(n + 1), 0);
            columns[n] = columns[n].max(text.chars().count());
        }
    }
    let longest = longest.min(WORD);
    columns.iter().map(|n| n.min(&longest) + SIDES).sum()
}

pub(super) fn table(
    this: &WeakEntity<Markdown>,
    node: &MarkdownNode,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (Some(wide), Some(md)) = (node.data::<Wide>(), this.upgrade()) else {
        return div().into_any_element();
    };
    let id = |what: &str| -> SharedString {
        format!("md.table.{what}.{:?}.{}", this.entity_id(), wide.start).into()
    };
    let text = md.read(cx).defined(&wide.source);
    let body = Markdown::part(&md, id("text"), &text, window, cx);
    let handle = window.use_keyed_state(id("scroll"), cx, |_, _| ScrollHandle::new());
    let handle = handle.read(cx).clone();
    let rows = div()
        .id(("md.table", wide.start))
        .test_support()
        .w_full()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(&handle)
        .child(
            div()
                .min_w_full()
                .w(width::letters(wide.letters))
                .child(body),
        );
    div()
        .id(("md.wide", wide.start))
        .w_full()
        .child(
            div()
                .relative()
                .child(rows)
                .child(Scrollbar::horizontal(&handle).id("bar")),
        )
        .child(acts(
            None,
            copy("md.copy", "Copy the table", wide.source.clone()),
            cx,
        ))
        .into_any_element()
}
