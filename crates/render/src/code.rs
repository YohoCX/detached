//! Syntax-highlighted code rendering and tree-sitter language lookup.

use std::sync::Once;

use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::{AppContext, Context, Entity, IntoElement, Render, Styled, Window};
use ui::util::base_name;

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

const NAMES: &[(&str, &str)] = &[("dockerfile", "dockerfile"), ("jakefile", "javascript")];

/// By extension; `.svelte`, `.vue` and `.astro` as HTML.
const EXTENSIONS: &[(&str, &[&str])] = &[
    ("bash", &[".sh", ".bash"]),
    ("c", &[".c", ".h"]),
    ("cpp", &[".cpp", ".cc", ".cxx", ".hpp", ".hh", ".hxx"]),
    ("csharp", &[".cs", ".csx", ".cake"]),
    ("css", &[".css", ".scss"]),
    ("dockerfile", &[".dockerfile"]),
    ("go", &[".go"]),
    ("graphql", &[".graphql", ".gql"]),
    (
        "html",
        &[
            ".html", ".htm", ".shtml", ".xhtml", ".mdoc", ".jsp", ".asp", ".aspx", ".jshtm",
            ".svelte", ".vue", ".astro",
        ],
    ),
    ("java", &[".java", ".jav"]),
    ("javascript", &[".js", ".es6", ".jsx", ".mjs", ".cjs"]),
    (
        "json",
        &[
            ".json",
            ".bowerrc",
            ".jshintrc",
            ".jscsrc",
            ".eslintrc",
            ".babelrc",
            ".har",
        ],
    ),
    ("lua", &[".lua"]),
    (
        "markdown",
        &[
            ".md",
            ".markdown",
            ".mdown",
            ".mkdn",
            ".mkd",
            ".mdwn",
            ".mdtxt",
            ".mdtext",
        ],
    ),
    ("php", &[".php", ".php4", ".php5", ".phtml", ".ctp"]),
    ("proto", &[".proto"]),
    ("python", &[".py", ".rpy", ".pyw", ".cpy", ".gyp", ".gypi"]),
    ("rust", &[".rs", ".rlib"]),
    ("sql", &[".sql"]),
    ("tsx", &[".tsx"]),
    ("typescript", &[".ts", ".cts", ".mts"]),
    ("yaml", &[".yaml", ".yml"]),
];

/// The kit's name for `path`'s language: by file name, then by the last extension (none when the
/// name starts with the dot), else plain text.
pub fn language_for(path: &str) -> &'static str {
    ensure_dockerfile();
    let name = base_name(path).to_lowercase();
    let ext = name.rfind('.').filter(|&i| i > 0).map(|i| &name[i..]);
    let by_ext = || {
        let ext = ext?;
        EXTENSIONS.iter().find(|(_, exts)| exts.contains(&ext))
    };
    NAMES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, lang)| *lang)
        .or_else(|| by_ext().map(|(lang, _)| *lang))
        .unwrap_or("plaintext")
}

const ALIASES: &[(&str, &str)] = &[("shell", "bash"), ("c++", "cpp"), ("c#", "csharp")];

/// A code fence's language as the kit names it: by name, alias or extension; None for plain text.
pub fn fence_language(tag: &str) -> Option<&'static str> {
    ensure_dockerfile();
    let tag = tag.to_lowercase();
    let lang = EXTENSIONS
        .iter()
        .map(|(lang, _)| *lang)
        .find(|lang| *lang == tag)
        .or_else(|| ALIASES.iter().find(|(a, _)| *a == tag).map(|(_, l)| *l))
        .unwrap_or_else(|| language_for(&format!("x.{tag}")));
    (lang != "plaintext").then_some(lang)
}

/// The kit ships no Dockerfile grammar.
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

    #[test]
    fn maps_fence_tags_to_kit_languages() {
        let tags = [
            "ts",
            "TypeScript",
            "shell",
            "py",
            "Dockerfile",
            "mermaid",
            "",
        ];
        assert_eq!(
            tags.map(fence_language),
            [
                Some("typescript"),
                Some("typescript"),
                Some("bash"),
                Some("python"),
                Some("dockerfile"),
                None,
                None
            ]
        );
        assert!(
            LanguageRegistry::singleton()
                .language("dockerfile")
                .is_some()
        );
    }
}
