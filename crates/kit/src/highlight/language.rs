// Moved from gpui-component 0.9.0, `highlighter/languages.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! The languages we highlight, and how a file or a code fence names them.

use std::sync::OnceLock;

use tree_sitter_language::LanguageFn;

use super::grammar::Grammar;

pub struct Language {
    pub name: &'static str,
    /// Names for it that are neither its own nor an extension.
    aliases: &'static [&'static str],
    extensions: &'static [&'static str],
    pub(super) source: Option<Source>,
    pub(super) grammar: OnceLock<Option<Grammar>>,
}

pub(super) struct Source {
    pub parser: LanguageFn,
    pub highlights: &'static str,
    pub injections: &'static str,
}

impl PartialEq for Language {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl std::fmt::Debug for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

impl Language {
    /// What has no grammar.
    pub fn plain() -> &'static Self {
        &PLAIN
    }

    pub fn all() -> &'static [Self] {
        &LANGUAGES
    }

    /// By the file's name or extension, plain text for one we do not know.
    pub fn of_path(path: &str) -> &'static Self {
        let name = path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(path)
            .to_lowercase();
        let extension = match name.as_str() {
            "dockerfile" => "dockerfile",
            "jakefile" => "js",
            _ => match name.rsplit_once('.') {
                Some((stem, extension)) if !stem.is_empty() => extension,
                _ => return &PLAIN,
            },
        };
        LANGUAGES
            .iter()
            .find(|l| l.extensions.contains(&extension))
            .unwrap_or(&PLAIN)
    }

    /// By what a code fence, an injection or an editor calls it: a name, an alias or an extension.
    pub fn of_tag(tag: &str) -> Option<&'static Self> {
        let tag = tag.to_lowercase();
        let tag = tag.as_str();
        let named = |l: &&Self| l.name == tag || l.aliases.contains(&tag);
        LANGUAGES
            .iter()
            .find(named)
            .or_else(|| LANGUAGES.iter().find(|l| l.extensions.contains(&tag)))
    }

    const fn new(name: &'static str, parser: LanguageFn, highlights: &'static str) -> Self {
        Self {
            name,
            aliases: &[],
            extensions: &[],
            source: Some(Source {
                parser,
                highlights,
                injections: "",
            }),
            grammar: OnceLock::new(),
        }
    }

    const fn aliases(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }

    const fn extensions(mut self, extensions: &'static [&'static str]) -> Self {
        self.extensions = extensions;
        self
    }

    const fn injections(mut self, query: &'static str) -> Self {
        if let Some(source) = &mut self.source {
            source.injections = query;
        }
        self
    }
}

static PLAIN: Language = Language {
    name: "text",
    aliases: &[],
    extensions: &[],
    source: None,
    grammar: OnceLock::new(),
};

static LANGUAGES: [Language; 23] = [
    Language::new(
        "bash",
        tree_sitter_bash::LANGUAGE,
        tree_sitter_bash::HIGHLIGHT_QUERY,
    )
    .aliases(&["shell"])
    .extensions(&["sh", "bash"]),
    Language::new("c", tree_sitter_c::LANGUAGE, tree_sitter_c::HIGHLIGHT_QUERY)
        .extensions(&["c", "h"]),
    Language::new(
        "cpp",
        tree_sitter_cpp::LANGUAGE,
        tree_sitter_cpp::HIGHLIGHT_QUERY,
    )
    .aliases(&["c++"])
    .extensions(&["cpp", "cc", "cxx", "hpp", "hh", "hxx"]),
    Language::new(
        "csharp",
        tree_sitter_c_sharp::LANGUAGE,
        tree_sitter_c_sharp::HIGHLIGHTS_QUERY,
    )
    .aliases(&["c#"])
    .extensions(&["cs", "csx", "cake"]),
    Language::new(
        "css",
        tree_sitter_css::LANGUAGE,
        tree_sitter_css::HIGHLIGHTS_QUERY,
    )
    .extensions(&["css", "scss"]),
    Language::new(
        "dockerfile",
        tree_sitter_containerfile::LANGUAGE,
        tree_sitter_containerfile::HIGHLIGHTS_QUERY,
    )
    .extensions(&["dockerfile"])
    .injections(tree_sitter_containerfile::INJECTIONS_QUERY),
    Language::new(
        "go",
        tree_sitter_go::LANGUAGE,
        include_str!("languages/go/highlights.scm"),
    )
    .extensions(&["go"]),
    Language::new(
        "graphql",
        tree_sitter_graphql::LANGUAGE,
        include_str!("languages/graphql/highlights.scm"),
    )
    .extensions(&["graphql", "gql"]),
    Language::new(
        "html",
        tree_sitter_html::LANGUAGE,
        include_str!("languages/html/highlights.scm"),
    )
    .extensions(&[
        "html", "htm", "shtml", "xhtml", "mdoc", "jsp", "asp", "aspx", "jshtm", "svelte", "vue",
        "astro",
    ])
    .injections(include_str!("languages/html/injections.scm")),
    Language::new(
        "java",
        tree_sitter_java::LANGUAGE,
        tree_sitter_java::HIGHLIGHTS_QUERY,
    )
    .extensions(&["java", "jav"]),
    Language::new(
        "javascript",
        tree_sitter_javascript::LANGUAGE,
        include_str!("languages/javascript/highlights.scm"),
    )
    .extensions(&["js", "es6", "jsx", "mjs", "cjs"])
    .injections(include_str!("languages/javascript/injections.scm")),
    Language::new(
        "json",
        tree_sitter_json::LANGUAGE,
        include_str!("languages/json/highlights.scm"),
    )
    .aliases(&["jsonc"])
    .extensions(&[
        "json", "bowerrc", "jshintrc", "jscsrc", "eslintrc", "babelrc", "har",
    ]),
    Language::new(
        "lua",
        tree_sitter_lua::LANGUAGE,
        include_str!("languages/lua/highlights.scm"),
    )
    .extensions(&["lua"])
    .injections(tree_sitter_lua::INJECTIONS_QUERY),
    Language::new(
        "markdown",
        tree_sitter_md::LANGUAGE,
        include_str!("languages/markdown/highlights.scm"),
    )
    .aliases(&["mdx"])
    .extensions(&[
        "md", "markdown", "mdown", "mkdn", "mkd", "mdwn", "mdtxt", "mdtext",
    ])
    .injections(include_str!("languages/markdown/injections.scm")),
    Language::new(
        "markdown_inline",
        tree_sitter_md::INLINE_LANGUAGE,
        include_str!("languages/markdown_inline/highlights.scm"),
    ),
    Language::new(
        "php",
        tree_sitter_php::LANGUAGE_PHP,
        tree_sitter_php::HIGHLIGHTS_QUERY,
    )
    .aliases(&["php3"])
    .extensions(&["php", "php4", "php5", "phtml", "ctp"])
    .injections(include_str!("languages/php/injections.scm")),
    Language::new(
        "proto",
        tree_sitter_proto::LANGUAGE,
        include_str!("languages/proto/highlights.scm"),
    )
    .aliases(&["protobuf"])
    .extensions(&["proto"]),
    Language::new(
        "python",
        tree_sitter_python::LANGUAGE,
        tree_sitter_python::HIGHLIGHTS_QUERY,
    )
    .extensions(&["py", "rpy", "pyw", "cpy", "gyp", "gypi"]),
    Language::new(
        "rust",
        tree_sitter_rust::LANGUAGE,
        include_str!("languages/rust/highlights.scm"),
    )
    .extensions(&["rs", "rlib"])
    .injections(include_str!("languages/rust/injections.scm")),
    Language::new(
        "sql",
        tree_sitter_sequel::LANGUAGE,
        tree_sitter_sequel::HIGHLIGHTS_QUERY,
    )
    .extensions(&["sql"]),
    Language::new(
        "tsx",
        tree_sitter_typescript::LANGUAGE_TSX,
        concat!(
            include_str!("languages/tsx/jsx.scm"),
            include_str!("languages/typescript/highlights.scm"),
        ),
    )
    .extensions(&["tsx"])
    .injections(include_str!("languages/javascript/injections.scm")),
    Language::new(
        "typescript",
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        include_str!("languages/typescript/highlights.scm"),
    )
    .extensions(&["ts", "cts", "mts"])
    .injections(include_str!("languages/javascript/injections.scm")),
    Language::new(
        "yaml",
        tree_sitter_yaml::LANGUAGE,
        tree_sitter_yaml::HIGHLIGHTS_QUERY,
    )
    .extensions(&["yaml", "yml"]),
];
