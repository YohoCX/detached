//! Markdown, mermaid diagrams and syntax-highlighted code rendering on `ui`'s theme.
#![deny(clippy::unwrap_used, clippy::expect_used)]

pub mod code;
pub mod markdown;
pub mod mermaid;

pub use code::{CodeView, fence_language, language_for};
pub use markdown::{
    ImageFetch, ImageLoader, ImagePolicy, LinkHandler, LinkMenuHandler, Markdown, MarkdownMode,
    MarkdownOptions, UrlResolver, data_image, has_scheme, is_markdown, is_secure_image, is_web,
    percent_decode,
};
