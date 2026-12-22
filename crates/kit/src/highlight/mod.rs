// Moved from gpui-component 0.9.0, `highlighter/mod.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
mod highlighter;
mod input_adapter;
mod language_name;
mod languages;
mod registry;

pub use highlighter::*;
pub use input_adapter::input_highlighter_factory;
pub(crate) use language_name::language_name;
pub use languages::*;
pub use registry::*;
