// Moved from gpui-component 0.9.0, `input/language_config.rs` and `input/syntax_context.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! Which brackets and quotes an editor closes and what opens an indent, by language.

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, SharedString,
    base::input::{
        AutoClosingPair, BracketPair, IndentationRules, LanguageProvider, Rope, SyntaxContext,
        SyntaxContextProvider, language_config::LanguageConfig, set_language_provider,
    },
};
use regex::Regex;
use ropey::extra::esoterica::ropes_are_instances;
use tree_sitter::{Node, Tree};

use super::{Language, grammar::Pace};

const PARSE: Duration = Duration::from_millis(5);

type Pair = (&'static str, &'static str);

const JSON: [Pair; 3] = [("{", "}"), ("[", "]"), ("\"", "\"")];
const USUAL: [Pair; 5] = [("(", ")"), ("{", "}"), ("[", "]"), ("\"", "\""), ("'", "'")];

/// What closes `open` in a language, by its name.
pub(crate) fn closing(language: &str, open: &str) -> Option<&'static str> {
    let pairs: &[Pair] = match Language::of_tag(language)?.name {
        "json" => &JSON,
        _ => &USUAL,
    };
    pairs.iter().find(|pair| pair.0 == open).map(|pair| pair.1)
}

struct Languages {
    plain: Rc<LanguageConfig>,
    json: Rc<LanguageConfig>,
    python: Rc<LanguageConfig>,
    other: Rc<LanguageConfig>,
}

/// Tells every editor the rules of its language.
pub(crate) fn init(cx: &mut App) {
    let usual = LanguageConfig::default;
    let closing = JSON.map(|(open, close)| {
        AutoClosingPair::new(open, close).not_in([SyntaxContext::String, SyntaxContext::Comment])
    });
    let brackets = JSON[..2]
        .iter()
        .map(|pair| BracketPair::new(pair.0, pair.1));
    let colon = Regex::new(r"[\{\(\[:]\s*$").ok();
    let colon = colon.zip(Regex::new(r"^\s*[\}\)\]]").ok());
    let python = match colon {
        Some((opens, closes)) => usual().indentation_rules(IndentationRules::new(opens, closes)),
        None => usual(),
    };
    let languages = Languages {
        plain: Rc::new(usual().brackets([]).auto_closing_pairs([])),
        json: Rc::new(usual().brackets(brackets).auto_closing_pairs(closing)),
        python: Rc::new(python),
        other: Rc::default(),
    };
    set_language_provider(Rc::new(languages), cx);
}

impl LanguageProvider for Languages {
    fn language_name(&self, name: &str) -> SharedString {
        Language::of_tag(name)
            .unwrap_or(Language::plain())
            .name
            .into()
    }

    fn config(&self, name: &str) -> Rc<LanguageConfig> {
        let config = match name {
            "text" => &self.plain,
            "json" => &self.json,
            "python" => &self.python,
            _ => &self.other,
        };
        config.clone()
    }

    fn syntax_context_provider(&self, name: &str) -> Option<Rc<dyn SyntaxContextProvider>> {
        let language = Language::of_tag(name)?;
        Some(Rc::new(Context {
            language,
            parsed: RefCell::default(),
        }))
    }
}

/// Whether a place is in a string or a comment.
struct Context {
    language: &'static Language,
    /// The last text asked about, and its tree unless that took too long.
    parsed: RefCell<Option<(Rope, Option<Tree>)>>,
}

impl SyntaxContextProvider for Context {
    fn context_at(&self, text: &Rope, offset: usize) -> SyntaxContext {
        let pace = Pace::Until(Instant::now() + PARSE);
        if !pace.allows(self.language) {
            return SyntaxContext::Code;
        }
        let mut parsed = self.parsed.borrow_mut();
        if !matches!(&*parsed, Some((last, _)) if ropes_are_instances(last, text)) {
            let grammar = self.language.grammar();
            let tree = grammar.and_then(|g| g.parse(text, &[], None, &pace));
            *parsed = Some((text.clone(), tree));
        }
        match &*parsed {
            Some((_, Some(tree))) => context(tree, text, offset.min(text.len())),
            _ => SyntaxContext::Code,
        }
    }
}

fn context(tree: &Tree, text: &Rope, at: usize) -> SyntaxContext {
    let root = tree.root_node();
    let around = |from, to| {
        let first = root.descendant_for_byte_range(from, to);
        std::iter::successors(first, Node::parent).filter(Node::is_named)
    };
    // Before its opening quote is still outside a string.
    let holds = |(node, kind): &(Node, _)| *kind != SyntaxContext::String || node.start_byte() < at;
    let here = around(at, at).filter_map(|node| Some((node, kind(&node)?)));
    match here.into_iter().find(holds) {
        Some((_, context)) => context,
        // What is typed at the end of a line comment goes into it, though it is past the node.
        None if at > 0 && around(at - 1, at).any(|node| ends_line_comment(&node, text, at)) => {
            SyntaxContext::Comment
        }
        None => SyntaxContext::Code,
    }
}

fn kind(node: &Node) -> Option<SyntaxContext> {
    match node.kind() {
        "interpolation" | "template_substitution" => Some(SyntaxContext::Code),
        kind if kind.contains("comment") => Some(SyntaxContext::Comment),
        kind if kind.contains("string") => Some(SyntaxContext::String),
        _ => None,
    }
}

fn ends_line_comment(node: &Node, text: &Rope, at: usize) -> bool {
    let start = node.start_byte();
    let sign = |ix| text.get_byte(ix);
    node.end_byte() == at
        && kind(node) == Some(SyntaxContext::Comment)
        && !matches!(sign(at - 1), Some(b'\n' | b'\r'))
        && (sign(start) == Some(b'#') || sign(start) == Some(b'/') && sign(start + 1) == Some(b'/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_in_code_in_a_string_or_in_a_comment() {
        use SyntaxContext::{Code, Comment, String};
        let json = r#"{"key": "value"}"#;
        for (tag, text, at, expected) in [
            ("json", json, 0, Code),
            ("json", json, 7, Code),
            ("json", json, 8, Code),
            ("json", json, 9, String),
            ("json", json, 14, String),
            ("json", json, 15, Code),
            ("typescript", "`a ${b} c`", 6, Code),
            ("python", "# note", 6, Comment),
            ("python", "# note\n", 7, Code),
            ("rust", "// note", 7, Comment),
            ("rust", "/// note\n", 8, Comment),
            ("rust", "/// note\n", 9, Code),
            ("rust", "/* note */", 10, Code),
        ] {
            let language = Language::of_tag(tag).unwrap();
            let tree = language.grammar().unwrap();
            let text = Rope::from_str(text);
            let end = Instant::now() + Duration::from_secs(60);
            let tree = tree.parse(&text, &[], None, &Pace::Until(end)).unwrap();
            assert_eq!(context(&tree, &text, at), expected, "{text:?} at {at}");
        }
    }
}
