//! Mermaid diagram rendering to SVG images.

use std::sync::Arc;

use gpui_kit::base::markdown_ast::Node;
use gpui_kit::base::{MarkdownNode, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Image, ImageFormat, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, div, img, relative,
};
use ui::theme::{self, radius, space, text};

use crate::markdown::Markdown;

pub type Diagram = Result<Arc<Image>, SharedString>;

pub(crate) fn block(node: &Node) -> Option<MarkdownNode> {
    match node {
        Node::Code(c) if c.lang.as_deref() == Some("mermaid") => {
            Some(MarkdownNode::new("mermaid", c.value.clone()).text(c.value.clone()))
        }
        _ => None,
    }
}

/// Renders a mermaid source to an SVG image for the requested theme appearance.
pub fn render(source: &str, dark: bool) -> Diagram {
    use mermaid_rs_renderer::{RenderOptions, Theme};
    let theme = if dark {
        Theme::dark()
    } else {
        Theme::mermaid_default()
    };
    let theme = Theme {
        background: "none".into(),
        ..theme
    };
    let options = RenderOptions {
        theme,
        ..RenderOptions::default()
    };
    let svg = mermaid_rs_renderer::render_strict(source, options).map_err(|e| e.to_string())?;
    Ok(Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        svg.into_bytes(),
    )))
}

/// A mermaid block: the diagram, or its source until drawn and with the error when it cannot be.
pub(crate) fn diagram(
    this: &WeakEntity<Markdown>,
    node: &MarkdownNode,
    cx: &mut App,
) -> AnyElement {
    let source = node.data::<String>().cloned().unwrap_or_default();
    let dark = theme::is_dark(cx);
    let (ready, drawn) = this.upgrade().map_or((false, None), |m| {
        let m = m.read(cx);
        (m.is_mermaid_ready(&source), m.diagram(&source))
    });
    if ready && drawn.as_ref().is_none_or(|d| d.0 != dark) {
        let (this, source) = (this.clone(), source.clone());
        cx.defer(move |cx| {
            this.update(cx, |m, cx| m.draw_mermaid(source, dark, cx))
                .ok();
        });
    }
    let t = theme::theme(cx);
    let pre = div()
        .id("md.mermaid.source")
        .test_support()
        .aria_label(source.clone())
        .p(space::LG)
        .rounded(radius::ITEM)
        .bg(t.hover)
        .font_family(theme::mono(cx))
        .text_size(text::small())
        .child(source);
    match drawn {
        Some((dark, Ok(image))) => div()
            .id("md.mermaid")
            .test_support()
            .aria_label("Diagram")
            .aria_description(if dark { "dark" } else { "light" })
            .flex()
            .justify_center()
            .child(img(image).max_w(relative(1.)))
            .into_any_element(),
        Some((_, Err(e))) => div()
            .flex()
            .flex_col()
            .gap(space::XS)
            .child(pre)
            .child(
                div()
                    .id("md.mermaid.error")
                    .test_support()
                    .aria_label(e.clone())
                    .text_color(t.error)
                    .font_family(theme::mono(cx))
                    .text_size(text::small())
                    .child(e),
            )
            .into_any_element(),
        None => pre.into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_diagram_and_reports_syntax_errors() {
        assert!(render("graph TD; A-->B", true).is_ok());
        let error = render("graph TD; A-->", false).unwrap_err();
        assert!(error.contains("invalid flowchart edge syntax"), "{error}");
    }
}
