//! Multi-line quotes with an always-visible Copy button and clean plain-text extraction.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::base::markdown_ast::{List, Node};
use gpui_kit::base::{MarkdownNode, MarkdownParseContext, TestSupportExt, TextView, TextViewState};
use gpui_kit::{
    AnyElement, App, ClipboardItem, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Styled, WeakEntity, Window, div, relative,
};
use markdown::ParseOptions;

use super::prepare::{Def, visit};
use super::{Markdown, style};
use crate::basis::row;
use crate::controls::{Menu, Shared, copy, item, menu};
use crate::theme::colors;
use crate::tokens::{prose, space};

struct Quoted {
    start: usize,
    source: String,
}

/// A quote of more than one line.
pub(super) fn block(node: &Node, cx: &MarkdownParseContext) -> Option<MarkdownNode> {
    let (Node::Blockquote(_), Some(at)) = (node, node.position()) else {
        return None;
    };
    let source = cx.source().get(at.start.offset..at.end.offset)?;
    (at.end.line > at.start.line).then(|| {
        let start = cx.offset() + at.start.offset;
        MarkdownNode::new(
            "quote",
            Quoted {
                start,
                source: source.to_owned(),
            },
        )
        .text(clean_quote(source))
    })
}

/// The lines of a quote without its own `>`.
fn inside(source: &str) -> String {
    let line = |l: &str| {
        let l = l.trim_start_matches(' ');
        let l = l.strip_prefix('>').unwrap_or(l);
        l.strip_prefix(' ').unwrap_or(l).to_owned()
    };
    source.lines().map(line).collect::<Vec<_>>().join("\n")
}

pub(super) fn quote(
    this: &WeakEntity<Markdown>,
    node: &MarkdownNode,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (Some(quoted), Some(md)) = (node.data::<Quoted>(), this.upgrade()) else {
        return div().into_any_element();
    };
    let m = md.read(cx);
    let painter = m.paint.as_ref().map(|p| p.painter.clone());
    let image_source = m.image_source();
    let defs = m.defs.iter().filter_map(|d| match d {
        Def::Link(id, url, _) => Some(format!("\n\n[{id}]: {url}")),
        _ => None,
    });
    let text = inside(&quoted.source) + &defs.collect::<String>();
    let id = |what: &str| format!("md.quote.{what}.{:?}.{}", this.entity_id(), quoted.start);

    let state = window.use_keyed_state(SharedString::from(id("text")), cx, |_, cx| {
        TextViewState::markdown(&text, cx)
    });
    if state.read(cx).rendered_text().source() != text.as_str() {
        state.update(cx, |s, cx| s.set_text(&text, cx));
    }
    let click = this.clone();
    let mut body = TextView::new(&state)
        .style(style(false, cx))
        .text_size(prose::body())
        .line_height(relative(prose::LEADING))
        .image_source(image_source)
        .on_link_click(move |url, event, window, cx| {
            click
                .update(cx, |m, cx| m.click(url, event, window, cx))
                .ok();
        });
    if let Some(painter) = painter {
        body = body.shared_code_block_highlighter(painter);
    }

    let raw = quoted.source.clone();
    let make: Rc<dyn Fn(&mut App) -> Menu> = Rc::new(move |_| {
        let raw = raw.clone();
        menu().item(
            item("md.quote.copyMarkdown", "Copy as Markdown").on_click(move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(raw.clone()));
            }),
        )
    });
    let shared = Shared::of(SharedString::from(id("menu")).into(), make, window, cx);
    let drawn_menu = shared.drawn(window, cx);
    let owner = this.clone();
    let copy = copy("md.copy", "Copy the quote", clean_quote(&text));
    row()
        .id(("md.quote", quoted.start))
        .test_support()
        .relative()
        .w_full()
        .items_start()
        .gap(space::SM)
        .border_l(prose::QUOTE)
        .border_color(colors(cx).line)
        .pl(space::MD)
        .on_mouse_up(MouseButton::Right, move |e, window, cx| {
            cx.stop_propagation();
            let link = owner.update(cx, |m, _| m.took_link_menu(e.position));
            if !link.unwrap_or(false) {
                shared.at(e.position, window, cx);
            }
        })
        .child(div().flex_1().min_w_0().child(body))
        .child(div().flex_none().child(copy))
        .children(drawn_menu)
        .into_any_element()
}

/// Markdown as plain text ready to send: no quote marks, emphasis or backticks, lists keep their
/// signs, a link is its address.
pub fn clean_quote(source: &str) -> String {
    let Ok(root) = markdown::to_mdast(source, &ParseOptions::gfm()) else {
        return source.trim().to_owned();
    };
    let mut defs = HashMap::new();
    visit(&root, &mut |n| {
        if let Node::Definition(d) = n {
            defs.entry(d.identifier.clone()).or_insert(d.url.clone());
        }
    });
    clean_blocks(inner(&root), &defs)
}

fn inner(node: &Node) -> &[Node] {
    node.children().map_or(&[], Vec::as_slice)
}

type Defs = HashMap<String, String>;

fn clean_blocks(nodes: &[Node], defs: &Defs) -> String {
    let cells = |row: &Node| {
        let cells = inner(row).iter().map(|c| clean_inline(inner(c), defs));
        cells.collect::<Vec<_>>().join(" | ")
    };
    let blocks = nodes.iter().map(|node| match node {
        Node::Blockquote(q) => clean_blocks(&q.children, defs),
        Node::Code(c) => c.value.clone(),
        Node::List(l) => clean_list(l, defs),
        Node::Table(t) => t.children.iter().map(cells).collect::<Vec<_>>().join("\n"),
        Node::ThematicBreak(_) => "---".into(),
        Node::Html(h) => h.value.clone(),
        Node::Definition(_) | Node::FootnoteDefinition(_) => String::new(),
        text => clean_inline(inner(text), defs),
    });
    let blocks: Vec<_> = blocks.filter(|b| !b.is_empty()).collect();
    blocks.join("\n\n")
}

fn clean_list(list: &List, defs: &Defs) -> String {
    let items = list.children.iter().enumerate().map(|(i, node)| {
        let checked = match node {
            Node::ListItem(item) => item.checked,
            _ => None,
        };
        let sign = match (list.ordered, checked) {
            (true, _) => format!("{}. ", list.start.unwrap_or(1) + i as u32),
            (_, Some(true)) => "- [x] ".into(),
            (_, Some(false)) => "- [ ] ".into(),
            _ => "- ".into(),
        };
        let parts = inner(node)
            .iter()
            .map(|n| clean_blocks(std::slice::from_ref(n), defs));
        let text = parts.collect::<Vec<_>>().join("\n");
        sign + &text.replace('\n', "\n  ")
    });
    items.collect::<Vec<_>>().join("\n")
}

fn clean_inline(nodes: &[Node], defs: &Defs) -> String {
    let words = nodes.iter().map(|node| match node {
        Node::Text(t) => t.value.clone(),
        Node::InlineCode(c) => c.value.clone(),
        Node::Html(h) => h.value.clone(),
        Node::Link(l) => l.url.clone(),
        Node::LinkReference(r) => match defs.get(&r.identifier) {
            Some(url) => url.clone(),
            None => clean_inline(&r.children, defs),
        },
        Node::Image(i) if i.alt.is_empty() => i.url.clone(),
        Node::Image(i) => i.alt.clone(),
        Node::ImageReference(r) => r.alt.clone(),
        Node::Break(_) => "\n".into(),
        other => clean_inline(inner(other), defs),
    });
    words.collect()
}
