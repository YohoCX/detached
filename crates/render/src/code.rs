//! Syntax-highlighted code rendering and tree-sitter language lookup.

use std::sync::Once;

use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::{AppContext, Context, Entity, IntoElement, Render, Styled, Window};
use kit::highlight::Language;

/// A read-only syntax-highlighted code view.
pub struct CodeView {
    editor: Entity<EditorState>,
}

impl CodeView {
    pub fn new(
        lang: &'static str,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        ensure_dockerfile();
        let text = text.into();
        let editor = cx.new(|cx| {
            let mut e = EditorState::new(window, cx);
            e.set_highlighter(lang, cx);
            e.set_value(text, window, cx);
            e
        });
        Self { editor }
    }
}

impl Render for CodeView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Editor::new(&self.editor)
            .readonly(true)
            .bordered(false)
            .h_full()
    }
}

/// The old kit's name for the language of `path`.
pub fn language_for(path: &str) -> &'static str {
    ensure_dockerfile();
    let language = Language::of_path(path);
    if language == Language::plain() {
        return "plaintext";
    }
    language.name
}

/// The old kit ships no Dockerfile grammar.
fn ensure_dockerfile() {
    static DOCKERFILE: Once = Once::new();
    DOCKERFILE.call_once(|| {
        use tree_sitter_containerfile as ts;
        let config = LanguageConfig::new(
            "dockerfile",
            ts::LANGUAGE.into(),
            vec!["bash".into(), "json".into()],
            ts::HIGHLIGHTS_QUERY,
            ts::INJECTIONS_QUERY,
            "",
        );
        LanguageRegistry::singleton().register("dockerfile", &config);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_file_names_then_extensions_then_plaintext() {
        assert_eq!(language_for("src/App.ts"), "typescript");
        assert_eq!(language_for("docker/Dockerfile"), "dockerfile");
        assert_eq!(language_for("App.svelte"), "html");
        assert_eq!(language_for(".env"), "plaintext");
        assert_eq!(language_for("lib/x.MJS"), "javascript");
        assert!(
            LanguageRegistry::singleton()
                .language("dockerfile")
                .is_some()
        );
    }
}
