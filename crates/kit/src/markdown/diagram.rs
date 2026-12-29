//! Mermaid blocks, drawn as pictures.

use std::sync::Arc;

use gpui_kit::base::markdown_ast::Node;
use gpui_kit::base::{MarkdownNode, MarkdownParseContext, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Hsla, Image, ImageFormat, InteractiveElement, IntoElement, ParentElement,
    Rgba, SharedString, StatefulInteractiveElement, Styled, WeakEntity, div, img, relative,
};

use mermaid_rs_renderer::{RenderOptions, Theme, render_strict};

use super::Markdown;
use crate::basis::{code, column};
use crate::theme::{Colors, Tone, colors};
use crate::tokens::{radius, space};

pub(super) type Diagram = Result<Arc<Image>, SharedString>;

struct Mermaid {
    start: usize,
    source: String,
}

pub(super) fn block(node: &Node, cx: &MarkdownParseContext) -> Option<MarkdownNode> {
    match node {
        Node::Code(c) if c.lang.as_deref() == Some("mermaid") => {
            let start = node
                .position()
                .map_or(0, |at| cx.offset() + at.start.offset);
            Some(
                MarkdownNode::new(
                    "mermaid",
                    Mermaid {
                        start,
                        source: c.value.clone(),
                    },
                )
                .text(c.value.clone()),
            )
        }
        _ => None,
    }
}

/// Off the UI thread.
pub(super) fn draw(source: &str, c: Colors) -> Diagram {
    let hex = |c: Hsla| format!("#{:06x}", u32::from(Rgba::from(c)) >> 8);
    let (ink, node, group) = (
        hex(c.t1),
        hex(c.pane.blend(c.sel)),
        hex(c.pane.blend(c.card)),
    );
    let edge = hex(c.pane.blend(c.t1.opacity(0.4)));
    let base = match c.dark() {
        true => Theme::dark(),
        false => Theme::mermaid_default(),
    };
    let theme = Theme {
        font_family: "Inter, sans-serif".into(),
        background: "none".into(),
        primary_color: node.clone(),
        primary_text_color: ink.clone(),
        primary_border_color: edge.clone(),
        text_color: ink,
        line_color: hex(c.t2),
        edge_label_background: hex(c.pane),
        cluster_background: group.clone(),
        cluster_border: edge.clone(),
        sequence_actor_fill: node.clone(),
        sequence_actor_border: edge.clone(),
        sequence_actor_line: edge.clone(),
        sequence_note_fill: group,
        sequence_note_border: edge.clone(),
        sequence_activation_fill: node,
        sequence_activation_border: edge,
        ..base
    };
    let options = RenderOptions {
        theme,
        ..RenderOptions::default()
    };
    let svg = render_strict(source, options).map_err(|e| e.to_string())?;
    let image = Image::from_bytes(ImageFormat::Svg, svg.into_bytes());
    Ok(Arc::new(image))
}

/// The picture, or its source until there is one, with the reason when there can be none.
pub(super) fn diagram(
    this: &WeakEntity<Markdown>,
    node: &MarkdownNode,
    cx: &mut App,
) -> AnyElement {
    let Some(mermaid) = node.data::<Mermaid>() else {
        return div().into_any_element();
    };
    let (start, source) = (mermaid.start, mermaid.source.clone());
    let c = colors(cx);
    let (whole, drawn) = this.upgrade().map_or((false, None), |m| {
        let m = m.read(cx);
        (m.closed.contains(&source), m.diagrams.get(&source).cloned())
    });
    if whole && drawn.as_ref().is_none_or(|d| d.0 != c) {
        let (this, source) = (this.clone(), source.clone());
        cx.defer(move |cx| {
            this.update(cx, |m, cx| m.draw(source, c, cx)).ok();
        });
    }
    let body = if let Some((_, Ok(image))) = drawn {
        div()
            .id("md.diagram")
            .test_support()
            .aria_label("Diagram")
            .flex()
            .justify_center()
            .child(img(image).max_w(relative(1.)))
            .into_any_element()
    } else {
        let fault = drawn.and_then(|(_, d)| d.err());
        column()
            .gap(space::XS)
            .child(
                div()
                    .id("md.diagram.source")
                    .test_support()
                    .p(space::MD)
                    .rounded(radius::CARD)
                    .bg(c.code)
                    .child(code(source).wraps()),
            )
            .children(fault.map(|e| code(e).tone(Tone::Bad).wraps()))
            .into_any_element()
    };
    div()
        .id(("md.mermaid", start))
        .w_full()
        .child(body)
        .into_any_element()
}
